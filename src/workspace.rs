//! Which project an MCP session belongs to, for the harnesses that do not say so through the working directory.
//!
//! Claude Code and opencode start `claude-kanban mcp` in the project, so the git anchor in [`Store::resolve`] is enough.
//! Antigravity (`agy`) starts every plugin MCP server in the plugin's own directory (`PLUGIN_ROOT`) and passes no
//! workspace variable, so anchoring on the cwd would find the plugin's checkout — and whatever `.kanban/` a local install
//! copied into it — instead of the user's project. The MCP server therefore resolves its store in this order:
//!
//! 1. `--store` / `KANBAN_STORE`;
//! 2. the client's MCP roots, when it offers them (applied later by [`crate::mcp`], once the handshake says so);
//! 3. the working directory, unless it lies inside the plugin directory;
//! 4. the parent process's working directory — the harness that launched us (`bin/kanban-mcp` `exec`s the binary);
//! 5. otherwise an error: a board under the plugin directory is never served silently.

use std::path::{Path, PathBuf};

use crate::store::Store;

/// Where a resolved store came from — logged at startup so a misrouted session is diagnosable from the harness's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Flag,
    Roots,
    Cwd,
    ParentCwd,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Source::Flag => "flag",
            Source::Roots => "roots",
            Source::Cwd => "cwd",
            Source::ParentCwd => "parent-cwd",
        })
    }
}

/// A store together with how it was found.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub store: Store,
    pub source: Source,
}

/// Steps 1, 3, 4 and 5 of the module's order, against the real process environment.
pub fn resolve_without_roots(flag: Option<PathBuf>) -> Result<Resolved, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("cannot read the working directory: {e}"))?;
    choose(flag, &cwd, plugin_root().as_deref(), parent_cwd)
}

/// The decision itself, with its inputs passed in so it is testable without touching the process environment.
pub fn choose(
    flag: Option<PathBuf>,
    cwd: &Path,
    plugin_root: Option<&Path>,
    parent_cwd: impl FnOnce() -> Option<PathBuf>,
) -> Result<Resolved, String> {
    if let Some(dir) = flag {
        return Ok(Resolved {
            store: Store::at(dir),
            source: Source::Flag,
        });
    }
    let Some(root) = plugin_root.filter(|root| inside(cwd, root)) else {
        let store = Store::anchored_at(cwd).unwrap_or_else(|| Store::at(cwd.join(".kanban")));
        return Ok(Resolved {
            store,
            source: Source::Cwd,
        });
    };
    parent_cwd()
        .filter(|dir| !inside(dir, root))
        .and_then(|dir| store_for_dir(&dir))
        .map(|store| Resolved {
            store,
            source: Source::ParentCwd,
        })
        .ok_or_else(|| unknown_project(root))
}

/// The store a project directory implies: its git anchor, or — outside git — a `.kanban/` that already exists there.
#[must_use]
pub fn store_for_dir(dir: &Path) -> Option<Store> {
    Store::anchored_at(dir).or_else(|| {
        let local = dir.join(".kanban");
        local.is_dir().then(|| Store::at(local))
    })
}

/// The store implied by a client's MCP roots: the first `file://` root outside the plugin directory that resolves to one.
#[must_use]
pub fn store_from_roots<'a>(uris: impl IntoIterator<Item = &'a str>, plugin_root: Option<&Path>) -> Option<Store> {
    uris.into_iter()
        .filter_map(file_uri_to_path)
        .filter(|dir| plugin_root.is_none_or(|root| !inside(dir, root)))
        .find_map(|dir| store_for_dir(&dir))
}

fn unknown_project(plugin_root: &Path) -> String {
    format!(
        "cannot tell which project this session belongs to: the MCP server was started inside the plugin directory {} and \
         the client supplied no usable workspace root. Start the agent from inside the project, or set KANBAN_STORE to \
         the project's .kanban directory.",
        plugin_root.display()
    )
}

/// The plugin's install directory, as the harness announces it: `PLUGIN_ROOT` (Antigravity), else `CLAUDE_PLUGIN_ROOT`
/// (Claude Code). Canonicalised so it compares against a canonical cwd.
#[must_use]
pub fn plugin_root() -> Option<PathBuf> {
    ["PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT"]
        .into_iter()
        .filter_map(std::env::var_os)
        .filter(|v| !v.is_empty())
        .find_map(|v| std::fs::canonicalize(v).ok())
}

/// Whether `dir` is `root` or lies beneath it, comparing canonical paths so symlinks cannot hide the containment.
#[must_use]
pub fn inside(dir: &Path, root: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canonical(dir).starts_with(canonical(root))
}

/// The working directory of the process that launched this one.
#[must_use]
pub fn parent_cwd() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        cwd_of(std::os::unix::process::parent_id())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The working directory of process `pid`: `/proc` on Linux, `lsof` on the other unixes, unknown elsewhere.
#[must_use]
pub fn cwd_of(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let out = std::process::Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| line.strip_prefix('n'))
            .map(PathBuf::from)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// A local path from a `file://` URI (`file:///p`, `file://localhost/p`); `None` for any other scheme or host.
#[must_use]
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None; // a remote host, or a malformed URI
    }
    let decoded = percent_decode(path)?;
    // file:///C:/x on Windows: drop the slash before the drive letter.
    let windows_drive = decoded.len() > 2 && decoded.as_bytes()[2] == b':' && cfg!(windows);
    Some(PathBuf::from(if windows_drive { &decoded[1..] } else { &decoded }))
}

/// `%XX` escapes to bytes, then UTF-8. `None` on a malformed escape or non-UTF-8 result.
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        crate::git::git(dir.path(), &["init", "-q"]).unwrap();
        dir
    }

    fn canonical(p: &Path) -> PathBuf {
        std::fs::canonicalize(p).unwrap()
    }

    #[test]
    fn flag_beats_everything() {
        let plugin = tempfile::tempdir().unwrap();
        let r = choose(Some("/x/.kanban".into()), plugin.path(), Some(plugin.path()), || {
            panic!("not consulted")
        })
        .unwrap();
        assert_eq!(r.source, Source::Flag);
        assert_eq!(r.store.dir(), Path::new("/x/.kanban"));
    }

    #[test]
    fn cwd_outside_the_plugin_anchors_through_git() {
        let repo = git_repo();
        let sub = repo.path().join("src");
        std::fs::create_dir(&sub).unwrap();
        let plugin = tempfile::tempdir().unwrap();
        let r = choose(None, &sub, Some(plugin.path()), || panic!("not consulted")).unwrap();
        assert_eq!(r.source, Source::Cwd);
        assert_eq!(canonical(r.store.dir().parent().unwrap()), canonical(repo.path()));
    }

    #[test]
    fn cwd_inside_the_plugin_falls_back_to_the_parent_cwd() {
        let plugin = git_repo(); // a git clone of the plugin: anchoring on it is exactly the bug
        let workspace = git_repo();
        let ws = workspace.path().to_path_buf();
        let r = choose(None, plugin.path(), Some(plugin.path()), || Some(ws)).unwrap();
        assert_eq!(r.source, Source::ParentCwd);
        assert_eq!(canonical(r.store.dir().parent().unwrap()), canonical(workspace.path()));
    }

    #[test]
    fn no_usable_parent_cwd_is_an_error_not_the_plugin_board() {
        let plugin = git_repo();
        let not_a_project = tempfile::tempdir().unwrap();
        let p = not_a_project.path().to_path_buf();
        let err = choose(None, plugin.path(), Some(plugin.path()), || Some(p)).unwrap_err();
        assert!(err.contains("cannot tell which project"), "{err}");
        let inner = plugin.path().join("bin");
        let err = choose(None, plugin.path(), Some(plugin.path()), || Some(inner)).unwrap_err();
        assert!(
            err.contains("cannot tell which project"),
            "a parent inside the plugin is no better: {err}"
        );
        assert!(choose(None, plugin.path(), Some(plugin.path()), || None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn containment_sees_through_symlinks() {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        let link = links.path().join("plugin");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        std::fs::create_dir(real.path().join("bin")).unwrap();
        assert!(inside(&real.path().join("bin"), &link));
        assert!(inside(&link, real.path()));
        assert!(!inside(links.path(), real.path()));
    }

    #[test]
    fn file_uris_decode_to_paths() {
        assert_eq!(file_uri_to_path("file:///home/me/proj"), Some(PathBuf::from("/home/me/proj")));
        assert_eq!(file_uri_to_path("file://localhost/a%20b/c"), Some(PathBuf::from("/a b/c")));
        assert_eq!(file_uri_to_path("file:///caf%C3%A9"), Some(PathBuf::from("/café")));
        assert_eq!(file_uri_to_path("https://example.com/x"), None);
        assert_eq!(file_uri_to_path("file://server/share"), None);
        assert_eq!(file_uri_to_path("file:///bad%2"), None);
    }

    #[test]
    fn roots_pick_the_first_that_resolves() {
        let repo = git_repo();
        let uri = format!("file://{}", repo.path().display());
        let store = store_from_roots(["https://nope", "file:///definitely/not/here", uri.as_str()], None).unwrap();
        assert_eq!(canonical(store.dir().parent().unwrap()), canonical(repo.path()));
        assert!(store_from_roots(["file:///definitely/not/here"], None).is_none());
        assert!(
            store_from_roots([uri.as_str()], Some(repo.path())).is_none(),
            "a root inside the plugin is skipped"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cwd_of_reads_a_live_process() {
        assert_eq!(cwd_of(std::process::id()), std::env::current_dir().ok());
    }
}
