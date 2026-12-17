//! The store: one board, two files, one write discipline.
//!
//! `.kanban/board.json` (committed) holds the durable board; `.kanban/claims.json` (gitignored) holds machine-local live
//! claims. Every mutation — from the HTTP server, the MCP server, or the worktree CLI, possibly in different processes —
//! goes through [`Store::mutate`]: take the cross-process advisory lock, read fresh state, check the caller's expected
//! version, apply, validate, bump the version, and write atomically. A failing step leaves both files untouched.
//!
//! Reads never lock: writes replace files by rename, so a reader always sees a complete file (see [`io`]).
//!
//! # Where the store lives
//!
//! The store always resolves to the **main working tree's** `.kanban/`, wherever the process runs — the binary asks git
//! rather than trusting its own working directory, so a process launched deep inside a ticket worktree still reads and
//! writes the one true board. `--store` / `KANBAN_STORE` remain as explicit overrides, and outside a git repo the store
//! falls back to `./.kanban`.

mod claims;
pub mod derive;
mod io;
mod lock;
pub mod model;
mod validate;

use std::{
    fs,
    path::{Path, PathBuf},
};

pub use claims::{
    Claim, ClaimKind, LANDING_STALE_AFTER, find as find_claim, landing_in_flight, remove as remove_claim, remove_landing,
    upsert as upsert_claim,
};
use model::Board;

/// Write a seed file, keeping whatever is already there — `init` seeds defaults, it never overrules a choice.
fn seed_if_absent(path: &Path, contents: &str) -> Result<(), StoreError> {
    if path.exists() {
        return Ok(());
    }
    fs::write(path, contents).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Seed the `merge.sh` land helper beside the board, executable, keeping any customized copy. Like the board it is
/// committed rather than gitignored — it travels with the repo so every checkout has the manual land flow on hand.
fn seed_merge_sh(path: &Path) -> Result<(), StoreError> {
    if path.exists() {
        return Ok(());
    }
    fs::write(path, MERGE_SH).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|source| StoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

/// A file's raw bytes, or `None` when it isn't there. The upgrade path reads the board this way: it needs the original
/// bytes to preserve, and an absent board is nothing to upgrade rather than an error.
fn read_bytes_if_present(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match fs::read(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(StoreError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Lenient JSON read for sibling store files (e.g. `config.json`): the default value when the file is absent, an error when
/// it exists but doesn't parse.
pub(crate) fn read_json_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T, StoreError> {
    io::read_json(path).map(Option::unwrap_or_default)
}

/// File name of the board inside the store directory.
const BOARD_FILE: &str = "board.json";
/// File name of the pre-upgrade board kept beside it when a v1 store is migrated on disk. Committed like the board: it is
/// the escape hatch back to a pre-2.0 binary, so it stays where a colleague pulling the repo can find it.
const BACKUP_V1_FILE: &str = "board-v1.json";
/// File name of the live-claims sidecar inside the store directory.
const CLAIMS_FILE: &str = "claims.json";
/// File name of the append-only archive `kanban:archive` writes beside the board.
const ARCHIVE_FILE: &str = "archive.json";
/// File name of the store config inside the store directory.
pub(crate) const CONFIG_FILE: &str = "config.json";
/// File name of the landing sweep's branch-tip observations, gitignored like the claims sidecar (machine-local facts).
const LAND_STATE_FILE: &str = "land-state.json";
/// Store-local gitignore written by `init`, covering the runtime artifacts (never the board, config, or land helper).
const STORE_GITIGNORE: &str = "# claude-kanban runtime artifacts — machine-local, never committed. (board.json, merge.sh and this file ARE committed.)\n.lock\n*.tmp\nserve.pid\nclaims.json\nland-state.json\n";

/// File name of the manual land helper written by `init`, committed like the board so it travels with the repo.
const MERGE_SH_FILE: &str = "merge.sh";

/// The manual land flow shipped into every project by `init`: rebase a branch onto main, fast-forward main, delete the
/// branch. The canonical copy is `merge.sh` at the repo root; embedding it keeps the shipped copy from drifting.
const MERGE_SH: &str = include_str!("../../merge.sh");

/// Store-local config written by `init`, and committed like the board. Every dial appears explicitly at its default so
/// the file documents itself. `port` is `null`: an explicit port fails loudly when taken, while no choice means "try
/// 4747, then hunt". `main_branch` is detected from the surrounding repo and pinned concretely, falling back to
/// `"main"` outside one. `models` stays `[]` rather than its effective default: which model ids make sense depends on
/// the harness driving the board, so the seed must not pin the Claude aliases. Strict JSON —
/// [`crate::config::Config`] is serde-parsed and a malformed file is a loud error, so this cannot carry comments.
fn seeded_config(store_dir: &Path) -> String {
    let main = store_dir
        .parent()
        .and_then(crate::git::detect_main_branch)
        .unwrap_or_else(|| "main".to_owned());
    format!(
        "{{\n  \"worktree_root\": {root},\n  \"copy_to_worktrees\": [],\n  \"max_workers\": 1,\n  \"idle_time\": 300,\n  \
         \"port\": null,\n  \"main_branch\": {main},\n  \"poll_interval\": 60,\n  \"minesweeper\": false,\n  \
         \"minesweeper_label\": {label},\n  \"minesweeper_flag_labels\": {flags},\n  \"models\": [],\n  \
         \"auto_review\": false\n}}\n",
        root = serde_json::json!(crate::config::DEFAULT_WORKTREE_ROOT),
        main = serde_json::json!(main),
        label = serde_json::json!(crate::config::DEFAULT_MINESWEEPER_LABEL),
        flags = serde_json::json!(crate::config::DEFAULT_MINESWEEPER_FLAG_LABELS),
    )
}

/// Everything that can go wrong below the operation layer.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("no board at {} — run `claude-kanban init` first", .0.display())]
    NotInitialized(PathBuf),
    #[error("{} already exists — refusing to overwrite an existing board", .0.display())]
    AlreadyExists(PathBuf),
    #[error("board changed underneath this write: version is {actual}, expected {expected}")]
    VersionConflict { expected: u64, actual: u64 },
    #[error("{} was written by a newer claude-kanban (schema {found}; this binary understands {supported}) — update the plugin", path.display())]
    SchemaTooNew { path: PathBuf, found: u32, supported: u32 },
    #[error("invalid board in {}:\n  - {problems}", path.display())]
    Invalid { path: PathBuf, problems: String },
    #[error("failed to parse {}: {source}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// A resolved store location. Cheap to clone; holds no open files — locks are taken per mutation.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// Resolve where the store lives: explicit override (`--store` / `KANBAN_STORE`, merged by clap) beats the git anchor
    /// (the main working tree's `.kanban/`) beats `./.kanban` outside a repo.
    #[must_use]
    pub fn resolve(flag: Option<PathBuf>) -> Store {
        flag.map(Store::at)
            .or_else(|| Store::anchored_at(Path::new(".")))
            .unwrap_or_else(|| Store::at(".kanban"))
    }

    /// The store git anchors `dir` to: the `.kanban/` of the main working tree `dir` belongs to. `None` when `dir` is not
    /// inside a git repository.
    #[must_use]
    pub fn anchored_at(dir: &Path) -> Option<Store> {
        crate::git::main_worktree(dir).map(|root| Store::at(root.join(".kanban")))
    }

    /// A store at exactly `dir`, no resolution. Tests and explicit callers only.
    pub fn at(dir: impl Into<PathBuf>) -> Store {
        Store { dir: dir.into() }
    }

    /// The store directory itself.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of `board.json`.
    #[must_use]
    pub fn board_path(&self) -> PathBuf {
        self.dir.join(BOARD_FILE)
    }

    /// Path of the pre-upgrade board copy, written once when a v1 store is migrated on disk.
    #[must_use]
    pub fn backup_v1_path(&self) -> PathBuf {
        self.dir.join(BACKUP_V1_FILE)
    }

    /// Path of the claims sidecar.
    #[must_use]
    pub fn claims_path(&self) -> PathBuf {
        self.dir.join(CLAIMS_FILE)
    }

    /// Path of the archive `kanban:archive` writes.
    #[must_use]
    pub fn archive_path(&self) -> PathBuf {
        self.dir.join(ARCHIVE_FILE)
    }

    /// Path of the store config.
    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.dir.join(CONFIG_FILE)
    }

    /// Path of the landing sweep's observations sidecar.
    #[must_use]
    pub fn land_state_path(&self) -> PathBuf {
        self.dir.join(LAND_STATE_FILE)
    }

    /// Persist the config under the store lock — the settings pane's save. Not an `Op`: the config is not the board and
    /// has no version counter; the lock alone keeps concurrent readers from seeing a torn file, and last-write-wins is
    /// acceptable for a settings form.
    pub fn write_config(&self, config: &crate::config::Config) -> Result<(), StoreError> {
        let _lock = lock::acquire(&self.dir)?;
        io::write_json_atomic(&self.config_path(), config)
    }

    /// The landing sweep's last-observed branch tips (`branch → sha`). Missing file = nothing observed. Lock-free, like
    /// every read.
    pub fn read_land_state(&self) -> Result<std::collections::HashMap<String, String>, StoreError> {
        read_json_or_default(&self.land_state_path())
    }

    /// Persist the observations under the store lock. Machine-local, no version counter — last write wins, and losing an
    /// observation only ever delays a landing until the user confirms by hand.
    pub fn write_land_state(&self, state: &std::collections::HashMap<String, String>) -> Result<(), StoreError> {
        let _lock = lock::acquire(&self.dir)?;
        io::write_json_atomic(&self.land_state_path(), state)
    }

    /// Create the store directory, seed an empty board, a default `config.json`, a store-local `.gitignore` covering the
    /// runtime artifacts, and the `merge.sh` land helper. Refuses to touch an existing board; an existing config,
    /// gitignore, or merge.sh is left alone, so a hand-edited one survives. Runs under the lock so two racing `init`s
    /// can't both win.
    pub fn init(&self) -> Result<(), StoreError> {
        fs::create_dir_all(&self.dir).map_err(|source| StoreError::Io {
            path: self.dir.clone(),
            source,
        })?;
        let _lock = lock::acquire(&self.dir)?;
        if self.board_path().exists() {
            return Err(StoreError::AlreadyExists(self.board_path()));
        }
        io::write_json_atomic(&self.board_path(), &Board::empty())?;
        seed_if_absent(&self.config_path(), &seeded_config(&self.dir))?;
        seed_if_absent(&self.dir.join(".gitignore"), STORE_GITIGNORE)?;
        seed_merge_sh(&self.dir.join(MERGE_SH_FILE))?;
        tracing::info!(path = %self.board_path().display(), "board initialised");
        Ok(())
    }

    /// Eagerly persist a pending schema upgrade: back up the original file verbatim as `board-v1.json`, then rewrite
    /// `board.json` at the current schema. No-op when the board is absent or already current. Returns whether an upgrade
    /// was persisted.
    ///
    /// Every face of the binary calls this at startup, so an old board is upgraded once — visibly, with an escape hatch —
    /// instead of silently on whichever mutation happens to come first. Nothing is destroyed on the way: a corrupt,
    /// invalid or newer-than-supported board comes back as an error with both files untouched, and `board.json` is
    /// replaced only after the backup's rename has returned.
    pub fn upgrade(&self) -> Result<bool, StoreError> {
        // Checked before locking: acquiring would create `.kanban/.lock`, and an uninitialised store must stay untouched
        // so the command behind us can fail with its own "run init first". Re-checked under the lock, where it counts.
        if !self.board_path().exists() {
            return Ok(false);
        }
        let _lock = lock::acquire(&self.dir)?;
        let path = self.board_path();
        let Some(raw) = read_bytes_if_present(&path)? else {
            return Ok(false);
        };
        let mut board: Board = serde_json::from_slice(&raw).map_err(|source| StoreError::Parse {
            path: path.clone(),
            source,
        })?;
        let from = board.schema;
        let migrated = model::migrate(&mut board).map_err(|found| StoreError::SchemaTooNew {
            path: path.clone(),
            found,
            supported: model::CURRENT_SCHEMA,
        })?;
        if !migrated {
            return Ok(false);
        }
        validate::validate(&board).map_err(|problems| StoreError::Invalid {
            path: path.clone(),
            problems: problems.join("\n  - "),
        })?;

        self.back_up_original(&raw)?;
        board.version += 1;
        io::write_json_atomic(&path, &board)?;
        let backup = self.backup_v1_path();
        tracing::info!(from, to = model::CURRENT_SCHEMA, backup = %backup.display(), "board migrated on disk");
        Ok(true)
    }

    /// Preserve the pre-upgrade board as `board-v1.json`, byte for byte — key order, whitespace and hand-edits included.
    /// A re-serialization would already be the migrated shape and so useless as a way back to a pre-2.0 binary. First
    /// backup wins: an existing file is somebody's original, and overwriting it would be the one destructive act here.
    fn back_up_original(&self, raw: &[u8]) -> Result<(), StoreError> {
        let backup = self.backup_v1_path();
        if backup.exists() {
            tracing::warn!(path = %backup.display(), "a board backup already exists — keeping it, migrating anyway");
            return Ok(());
        }
        io::write_bytes_atomic(&backup, raw)
    }

    /// Read, migrate (in memory), and validate the board. Lock-free — see the module docs. The on-disk upgrade is
    /// [`Store::upgrade`]'s job at startup; migrating here too keeps every read correct for library consumers that never
    /// call it. A board written by a *newer* binary refuses to load: misreading it would be worse than stopping.
    pub fn read_board(&self) -> Result<Board, StoreError> {
        let mut board: Board = io::read_json(&self.board_path())?.ok_or_else(|| StoreError::NotInitialized(self.board_path()))?;
        model::migrate(&mut board).map_err(|found| StoreError::SchemaTooNew {
            path: self.board_path(),
            found,
            supported: model::CURRENT_SCHEMA,
        })?;
        validate::validate(&board).map_err(|problems| StoreError::Invalid {
            path: self.board_path(),
            problems: problems.join("\n  - "),
        })?;
        Ok(board)
    }

    /// Read the live claims. A missing sidecar is an empty one. Lock-free.
    pub fn read_claims(&self) -> Result<Vec<Claim>, StoreError> {
        Ok(io::read_json(&self.claims_path())?.unwrap_or_default())
    }

    /// Read the archive, fresh from disk: `kanban:archive` rewrites it behind the server's back. A missing file is an
    /// empty archive — nothing has been retired yet — and, unlike the board, nothing here is migrated or validated: the
    /// tickets are shown, never acted on.
    pub fn read_archive(&self) -> Result<model::Archive, StoreError> {
        read_json_or_default(&self.archive_path())
    }

    /// The one write cycle: lock → read fresh state → check `expected_version` → run `f` → validate → bump version →
    /// atomic write. Returns `f`'s output and the new version.
    ///
    /// `expected_version` is the optimistic-concurrency check: `Some(v)` rejects the write with
    /// [`StoreError::VersionConflict`] if the board on disk is no longer at `v` — the caller was looking at a stale board.
    /// `None` skips the check for server-derived mutations that don't depend on a client's view.
    ///
    /// The claims sidecar is rewritten only when `f` actually changed it; the board is always rewritten (its version bumps
    /// every time). Any error out of `f` or validation leaves both files byte-identical.
    pub fn mutate<T, E>(
        &self,
        expected_version: Option<u64>,
        f: impl FnOnce(&mut Board, &mut Vec<Claim>) -> Result<T, E>,
    ) -> Result<(T, u64), E>
    where
        E: From<StoreError>,
    {
        let _lock = lock::acquire(&self.dir)?;
        let mut board = self.read_board()?;
        if let Some(expected) = expected_version
            && board.version != expected
        {
            tracing::warn!(
                expected,
                actual = board.version,
                "version conflict — the caller acted on a stale board"
            );
            return Err(StoreError::VersionConflict {
                expected,
                actual: board.version,
            }
            .into());
        }
        let mut claims = self.read_claims()?;
        let claims_before = claims.clone();

        let out = f(&mut board, &mut claims)?;

        validate::validate(&board).map_err(|problems| StoreError::Invalid {
            path: self.board_path(),
            problems: problems.join("\n  - "),
        })?;
        board.version += 1;
        let claims_changed = claims != claims_before;
        io::write_json_atomic(&self.board_path(), &board)?;
        if claims_changed {
            io::write_json_atomic(&self.claims_path(), &claims)?;
        }
        tracing::debug!(version = board.version, claims_changed, "store written");
        Ok((out, board.version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Column, Status, Ticket, TicketId};

    /// A board as v1 wrote it: no `schema`, three columns. Shared by the migration tests.
    const V1_BOARD: &str = r#"{
  "version": 7,
  "columns": [
    { "id": "todo", "title": "To do" },
    { "id": "doing", "title": "Doing" },
    { "id": "done", "title": "Done" }
  ],
  "epics": [],
  "tickets": []
}"#;

    fn scratch_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join(".kanban"));
        store.init().unwrap();
        (dir, store)
    }

    /// A store directory holding exactly `board`, with nothing else seeded.
    fn store_holding(board: &str) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join(".kanban"));
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.board_path(), board).unwrap();
        (dir, store)
    }

    fn some_ticket(id: &str) -> Ticket {
        Ticket {
            id: TicketId(id.into()),
            title: "a ticket".into(),
            epic: None,
            status: Status::Ready,
            body: String::new(),
            labels: vec![],
            model: None,
            effort: None,
            auto_merge: false,
            changes_requested: false,
            accepted: false,
            landing_blocked: false,
            depends_on: vec![],
            notes: vec![],
            review: vec![],
            external: None,
            pr: None,
            column: Column::Todo,
        }
    }

    #[test]
    fn init_seeds_an_empty_board_and_refuses_to_run_twice() {
        let (_dir, store) = scratch_store();
        let board = store.read_board().unwrap();
        assert_eq!(board.version, 0);
        assert_eq!(board.columns.len(), 4);
        assert!(matches!(store.init(), Err(StoreError::AlreadyExists(_))));
        assert!(store.dir().join(".gitignore").exists());

        assert!(store.config_path().exists(), "init seeds a config beside the board");
        let config = crate::config::Config::load(store.dir()).expect("the seeded config must parse");
        assert_eq!(config.max_workers(), 1);
        assert_eq!(config.idle_time(), 300);
        assert!(
            config.port.is_none(),
            "port seeds as null: that is what lets serve try 4747 and then hunt"
        );
        assert_eq!(config.poll_interval(), Some(std::time::Duration::from_secs(60)));
        assert!(
            !config.minesweeper(),
            "delegation seeds off — turning it on is a per-project choice"
        );
        assert!(
            !config.auto_review(),
            "auto-review seeds off — letting the machine judge its own work is opt-in"
        );
        assert_eq!(config.minesweeper_label(), crate::config::DEFAULT_MINESWEEPER_LABEL);

        // The seeded file is fully defined: every dial present, port explicitly null, main_branch pinned concretely.
        let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(store.config_path()).unwrap()).unwrap();
        let obj = raw.as_object().unwrap();
        let keys = [
            "worktree_root",
            "copy_to_worktrees",
            "max_workers",
            "idle_time",
            "port",
            "main_branch",
            "poll_interval",
            "minesweeper",
            "minesweeper_label",
            "minesweeper_flag_labels",
            "auto_review",
        ];
        let missing: Vec<_> = keys.iter().filter(|key| !obj.contains_key(**key)).collect();
        assert!(missing.is_empty(), "seeded config missing {missing:?}");
        assert!(obj["port"].is_null());
        assert_eq!(
            obj["main_branch"], "main",
            "no surrounding repo in this test: the fallback is 'main'"
        );

        let gitignore = std::fs::read_to_string(store.dir().join(".gitignore")).unwrap();
        assert!(
            gitignore.contains("land-state.json"),
            "the landing observations sidecar is machine-local"
        );

        // merge.sh ships beside the board — the manual land flow, committed so every checkout has it on hand.
        let merge_sh = store.dir().join("merge.sh");
        assert_eq!(
            std::fs::read_to_string(&merge_sh).unwrap(),
            MERGE_SH,
            "shipped merge.sh matches the embedded copy"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&merge_sh).unwrap().permissions().mode();
            assert!(mode & 0o111 != 0, "merge.sh is executable, got mode {mode:o}");
        }
    }

    #[test]
    fn init_leaves_an_existing_config_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join(".kanban"));
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.config_path(), r#"{ "max_workers": 4, "port": 5050 }"#).unwrap();

        store.init().unwrap();

        let config = crate::config::Config::load(store.dir()).unwrap();
        assert_eq!(config.max_workers(), 4, "a hand-edited config survives init");
        assert_eq!(config.port, Some(5050));
    }

    #[test]
    fn init_leaves_an_existing_merge_sh_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join(".kanban"));
        std::fs::create_dir_all(store.dir()).unwrap();
        let custom = "#!/usr/bin/env bash\n# my own land flow\n";
        std::fs::write(store.dir().join("merge.sh"), custom).unwrap();

        store.init().unwrap();

        assert_eq!(
            std::fs::read_to_string(store.dir().join("merge.sh")).unwrap(),
            custom,
            "a hand-edited merge.sh survives init"
        );
    }

    #[test]
    fn a_v1_board_file_loads_migrated_and_disk_changes_only_on_the_first_write() {
        let (_dir, store) = store_holding(V1_BOARD);

        let board = store.read_board().unwrap();
        assert_eq!(board.schema, crate::store::model::CURRENT_SCHEMA);
        assert_eq!(board.columns.len(), 4, "review arrives in memory");
        assert_eq!(
            std::fs::read_to_string(store.board_path()).unwrap(),
            V1_BOARD,
            "a read never rewrites the file"
        );

        store.mutate(None, |_, _| Ok::<_, StoreError>(())).unwrap();
        let raw = std::fs::read_to_string(store.board_path()).unwrap();
        assert!(
            raw.contains("\"schema\": 2") && raw.contains("\"review\""),
            "the first write persists the upgrade: {raw}"
        );
    }

    #[test]
    fn upgrade_persists_the_v1_board_and_keeps_the_original_verbatim() {
        let (_dir, store) = store_holding(V1_BOARD);

        assert!(store.upgrade().unwrap(), "a v1 board has an upgrade to persist");

        let backup = std::fs::read_to_string(store.backup_v1_path()).unwrap();
        assert_eq!(backup, V1_BOARD, "the backup is the original bytes, not a re-serialization");

        let raw = std::fs::read_to_string(store.board_path()).unwrap();
        assert!(raw.contains("\"schema\": 2"), "the schema is stamped on disk: {raw}");
        assert!(raw.contains("\"review\""), "the review column is on disk: {raw}");

        let board = store.read_board().unwrap();
        assert_eq!(board.version, 8, "the upgrade counts as one mutation");
        assert_eq!(board.columns.len(), 4);
    }

    #[test]
    fn upgrade_is_a_no_op_the_second_time() {
        let (_dir, store) = store_holding(V1_BOARD);
        store.upgrade().unwrap();
        let board_after = std::fs::read(store.board_path()).unwrap();
        let backup_after = std::fs::read(store.backup_v1_path()).unwrap();

        assert!(!store.upgrade().unwrap(), "an already-current board has nothing to persist");
        assert_eq!(std::fs::read(store.board_path()).unwrap(), board_after, "no second write");
        assert_eq!(std::fs::read(store.backup_v1_path()).unwrap(), backup_after, "no second backup");
    }

    #[test]
    fn upgrade_leaves_a_born_v2_board_alone() {
        let (_dir, store) = scratch_store();
        assert!(!store.upgrade().unwrap());
        assert!(
            !store.backup_v1_path().exists(),
            "nothing was migrated, so there is nothing to back up"
        );
    }

    #[test]
    fn upgrade_never_overwrites_an_existing_backup() {
        let (_dir, store) = store_holding(V1_BOARD);
        std::fs::write(store.backup_v1_path(), "the genuine original").unwrap();

        assert!(store.upgrade().unwrap(), "the migration still happens");
        assert_eq!(
            std::fs::read_to_string(store.backup_v1_path()).unwrap(),
            "the genuine original",
            "first backup wins — the existing file is somebody's escape hatch"
        );
        assert!(std::fs::read_to_string(store.board_path()).unwrap().contains("\"schema\": 2"));
    }

    #[test]
    fn upgrade_refuses_a_corrupt_board_without_touching_anything() {
        let (_dir, store) = store_holding("not json");

        let err = store.upgrade().unwrap_err();
        assert!(matches!(err, StoreError::Parse { .. }), "{err}");
        assert!(err.to_string().contains("board.json"), "the error names the file: {err}");
        assert_eq!(
            std::fs::read_to_string(store.board_path()).unwrap(),
            "not json",
            "the board is untouched"
        );
        assert!(!store.backup_v1_path().exists(), "a board that cannot be read is never backed up");
    }

    #[test]
    fn upgrade_refuses_a_newer_schema_without_touching_anything() {
        let mut value: serde_json::Value = serde_json::from_str(V1_BOARD).unwrap();
        value["schema"] = serde_json::json!(9);
        let from_the_future = value.to_string();
        let (_dir, store) = store_holding(&from_the_future);

        let err = store.upgrade().unwrap_err();
        assert!(matches!(err, StoreError::SchemaTooNew { found: 9, .. }), "{err}");
        assert_eq!(
            std::fs::read_to_string(store.board_path()).unwrap(),
            from_the_future,
            "the board is untouched"
        );
        assert!(!store.backup_v1_path().exists());
    }

    #[test]
    fn upgrade_on_an_uninitialised_store_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join(".kanban"));
        assert!(!store.upgrade().unwrap(), "nothing to upgrade without a board");
        assert!(
            !store.dir().exists(),
            "an absent store stays absent — no stray lock file, no directory"
        );
        assert!(
            matches!(store.read_board(), Err(StoreError::NotInitialized(_))),
            "the real error still surfaces"
        );
    }

    #[test]
    fn a_board_from_a_newer_binary_refuses_to_load_with_update_advice() {
        let (_dir, store) = scratch_store();
        let mut value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(store.board_path()).unwrap()).unwrap();
        value["schema"] = serde_json::json!(9);
        std::fs::write(store.board_path(), value.to_string()).unwrap();

        let err = store.read_board().unwrap_err();
        assert!(matches!(err, StoreError::SchemaTooNew { found: 9, .. }), "{err}");
        assert!(err.to_string().contains("update the plugin"), "{err}");
    }

    #[test]
    fn reading_an_uninitialised_store_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join(".kanban"));
        assert!(matches!(store.read_board(), Err(StoreError::NotInitialized(_))));
        assert!(store.read_claims().unwrap().is_empty(), "missing claims file reads as empty");
    }

    #[test]
    fn a_missing_archive_reads_as_empty_and_an_old_one_without_epics_still_loads() {
        let (_dir, store) = scratch_store();
        assert_eq!(store.read_archive().unwrap(), model::Archive::default());
        fs::write(store.archive_path(), r#"{"tickets":[]}"#).unwrap();
        assert_eq!(
            store.read_archive().unwrap(),
            model::Archive::default(),
            "the epics array arrived later than the file"
        );
        fs::write(store.archive_path(), "{").unwrap();
        assert!(store.read_archive().is_err(), "a torn archive is an error, not an empty column");
    }

    #[test]
    fn mutate_bumps_the_version_and_persists() {
        let (_dir, store) = scratch_store();
        let ((), v) = store
            .mutate(None, |board, _| {
                board.tickets.push(some_ticket("K-1"));
                Ok::<_, StoreError>(())
            })
            .unwrap();
        assert_eq!(v, 1);
        let board = store.read_board().unwrap();
        assert_eq!(board.version, 1);
        assert_eq!(board.tickets.len(), 1);
    }

    #[test]
    fn a_stale_expected_version_is_rejected() {
        let (_dir, store) = scratch_store();
        store.mutate(Some(0), |_, _| Ok::<_, StoreError>(())).unwrap();
        let err = store.mutate(Some(0), |_, _| Ok::<_, StoreError>(())).unwrap_err();
        assert!(matches!(err, StoreError::VersionConflict { expected: 0, actual: 1 }), "{err}");
    }

    #[test]
    fn a_failing_mutation_leaves_both_files_byte_identical() {
        let (_dir, store) = scratch_store();
        let board_before = std::fs::read(store.board_path()).unwrap();
        // Failure via the closure…
        let err = store
            .mutate(None, |_, _| Err::<(), _>(StoreError::NotInitialized(store.board_path())))
            .unwrap_err();
        assert!(matches!(err, StoreError::NotInitialized(_)));
        // …and failure via validation (a dangling dependency), even though the closure "succeeded" and touched claims.
        let err = store
            .mutate(None, |board, claims| {
                let mut t = some_ticket("K-1");
                t.depends_on = vec![TicketId("K-99".into())];
                board.tickets.push(t);
                claims.push(Claim {
                    ticket: TicketId("K-1".into()),
                    agent: "x".into(),
                    since: chrono::Utc::now(),
                    path: None,
                    kind: ClaimKind::Work,
                });
                Ok::<_, StoreError>(())
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid { .. }), "{err}");
        assert_eq!(std::fs::read(store.board_path()).unwrap(), board_before);
        assert!(!store.claims_path().exists(), "claims must not be written when the mutation fails");
    }

    #[test]
    fn claims_are_only_rewritten_when_changed() {
        let (_dir, store) = scratch_store();
        store.mutate(None, |_, _| Ok::<_, StoreError>(())).unwrap();
        assert!(!store.claims_path().exists(), "an untouched sidecar is not created");
        store
            .mutate(None, |_, claims| {
                claims.push(Claim {
                    ticket: TicketId("K-1".into()),
                    agent: "claude".into(),
                    since: chrono::Utc::now(),
                    path: None,
                    kind: ClaimKind::Work,
                });
                Ok::<_, StoreError>(())
            })
            .unwrap();
        assert_eq!(store.read_claims().unwrap().len(), 1);
    }

    #[test]
    fn contending_writers_never_lose_an_update() {
        // Each mutate opens its own lock file handle, so threads exercise the same flock path distinct processes use.
        let (_dir, store) = scratch_store();
        let threads = 8;
        let writes_per_thread = 10;
        std::thread::scope(|s| {
            (0..threads).for_each(|_| {
                let store = store.clone();
                s.spawn(move || {
                    (0..writes_per_thread).for_each(|_| {
                        store.mutate(None, |_, _| Ok::<_, StoreError>(())).unwrap();
                    });
                });
            });
        });
        assert_eq!(
            store.read_board().unwrap().version,
            threads * writes_per_thread,
            "every write must be serialized, none lost"
        );
    }

    #[test]
    fn hand_edited_garbage_fails_loudly_with_every_problem_listed() {
        let (_dir, store) = scratch_store();
        store
            .mutate(None, |board, _| {
                board.tickets.push(some_ticket("K-1"));
                Ok::<_, StoreError>(())
            })
            .unwrap();
        // A hand edit introduces two problems at once; both must be reported.
        let text = std::fs::read_to_string(store.board_path()).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value["tickets"][0]["depends_on"] = serde_json::json!(["K-404"]);
        value["tickets"][0]["epic"] = serde_json::json!("EP-404");
        std::fs::write(store.board_path(), value.to_string()).unwrap();
        let err = store.read_board().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("K-404") && msg.contains("EP-404"), "all problems in one report: {msg}");
    }
}
