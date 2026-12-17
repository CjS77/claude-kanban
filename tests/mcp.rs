//! MCP smoke test: drive the real binary's `mcp` subcommand over stdio with raw JSON-RPC frames — the same wire Claude
//! Code speaks. Covers initialize, tools/list, a read tool, a mutating tool, and the version-conflict recovery message.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
};

use serde_json::{Value, json};

struct McpSession {
    child: Child,
    reader: BufReader<std::process::ChildStdout>,
    /// The `file://` URIs this client answers a server's `roots/list` with.
    roots: Vec<String>,
}

impl McpSession {
    fn spawn(store: &std::path::Path) -> McpSession {
        let mut command = Command::new(env!("CARGO_BIN_EXE_claude-kanban"));
        command.args(["--store", store.to_str().unwrap(), "mcp"]);
        Self::from_command(command)
    }

    fn from_command(mut command: Command) -> McpSession {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("binary must start");
        let reader = BufReader::new(child.stdout.take().unwrap());
        McpSession {
            child,
            reader,
            roots: vec![],
        }
    }

    fn start(store: &std::path::Path) -> McpSession {
        let mut session = Self::spawn(store);

        let init = session.request(
            1,
            "initialize",
            &json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "smoke", "version": "0" } }),
        );
        assert!(
            init["result"]["capabilities"]["tools"].is_object(),
            "server must advertise tools: {init}"
        );
        let instructions = init["result"]["instructions"].as_str().unwrap_or_default();
        assert!(
            instructions.contains("kanban_next"),
            "instructions must carry the workflow contract"
        );
        assert!(
            instructions.contains("kanban_move to review") && instructions.contains("Done is not yours to declare"),
            "instructions must carry the v2 close-out contract: {instructions}"
        );
        session.notify("notifications/initialized", &json!({}));
        session
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn request(&mut self, id: u64, method: &str, params: &Value) -> Value {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            self.reader.read_line(&mut line).unwrap();
            assert!(!line.is_empty(), "server closed the stream waiting for a reply to {method}");
            let value: Value = serde_json::from_str(&line).expect("every stdout line must be protocol JSON");
            if value["method"] == "roots/list" {
                let roots: Vec<Value> = self.roots.iter().map(|uri| json!({ "uri": uri })).collect();
                self.send(&json!({ "jsonrpc": "2.0", "id": value["id"], "result": { "roots": roots } }));
            } else if value["method"].is_null() && value["id"] == json!(id) {
                return value;
            }
        }
    }

    fn call_tool(&mut self, id: u64, name: &str, args: &Value) -> Value {
        let res = self.request(id, "tools/call", &json!({ "name": name, "arguments": args }));
        assert!(res["error"].is_null(), "tools/call {name} must not be a protocol error: {res}");
        res["result"].clone()
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn the_mcp_face_reads_claims_and_recovers_from_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();

    let mut mcp = McpSession::start(&store_dir);

    // The advertised tool set.
    let tools = mcp.request(2, "tools/list", &json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "kanban_board",
        "kanban_next",
        "kanban_claim",
        "kanban_release",
        "kanban_move",
        "kanban_create_ticket",
        "kanban_create_epic",
        "kanban_update_epic",
        "kanban_note",
        "kanban_review_comment",
        "kanban_review",
        "kanban_refine",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}; got {names:?}");
    }

    // Create a ready ticket (explicit status overrides the review default), then read the board.
    let created = mcp.call_tool(
        3,
        "kanban_create_ticket",
        &json!({ "title": "From Claude", "status": "ready", "expected_version": 0 }),
    );
    assert_eq!(created["structuredContent"]["id"], "K-1", "{created}");
    assert_eq!(created["structuredContent"]["version"], 1);

    let board = mcp.call_tool(4, "kanban_board", &json!({}));
    assert_eq!(board["structuredContent"]["tickets"][0]["title"], "From Claude");
    assert_eq!(
        board["structuredContent"]["max_workers"], 1,
        "unconfigured board defaults to one worker: {board}"
    );
    assert_eq!(
        board["structuredContent"]["idle_time"], 300,
        "unconfigured board defaults to a five-minute idle: {board}"
    );
    let aliases = json!(["opus", "sonnet", "haiku", "fable"]);
    assert_eq!(
        board["structuredContent"]["models"], aliases,
        "unconfigured board suggests the Claude aliases: {board}"
    );
    assert!(
        board["structuredContent"]["implement_model"].is_null(),
        "no role default means inherit the session: {board}"
    );
    assert!(board["structuredContent"]["refine_model"].is_null(), "{board}");

    // max_workers, idle_time, models and the role defaults come from config.json at read time — no server restart needed.
    let config = r#"{ "max_workers": 2, "idle_time": 60, "models": ["venice/zai-org-glm-5-2"],
                      "implement_model": "venice/deepseek-v4-flash", "refine_model": "venice/z-ai-glm-5-3" }"#;
    std::fs::write(store_dir.join("config.json"), config).unwrap();
    let board = mcp.call_tool(40, "kanban_board", &json!({}));
    assert_eq!(board["structuredContent"]["max_workers"], 2, "{board}");
    assert_eq!(board["structuredContent"]["idle_time"], 60, "{board}");
    assert_eq!(
        board["structuredContent"]["models"],
        json!(["venice/zai-org-glm-5-2"]),
        "a configured list replaces the defaults: {board}"
    );
    assert_eq!(board["structuredContent"]["implement_model"], "venice/deepseek-v4-flash", "{board}");
    assert_eq!(
        board["structuredContent"]["refine_model"], "venice/z-ai-glm-5-3",
        "a role default need not appear in the models vocabulary: {board}"
    );

    // kanban_next nominates it; claim it; next then reports nothing eligible.
    let next = mcp.call_tool(5, "kanban_next", &json!({}));
    assert_eq!(next["structuredContent"]["ticket"]["id"], "K-1");
    assert_eq!(next["structuredContent"]["tickets"][0]["ticket"]["id"], "K-1", "{next}");
    assert_eq!(next["structuredContent"]["tickets"][0]["action"], "implement", "{next}");
    let claimed = mcp.call_tool(6, "kanban_claim", &json!({ "ticket": "K-1", "expected_version": 1 }));
    assert_eq!(claimed["structuredContent"]["owner"], "claude");
    let next = mcp.call_tool(7, "kanban_next", &json!({}));
    assert!(next["structuredContent"]["ticket"].is_null(), "{next}");
    assert_eq!(next["structuredContent"]["tickets"], json!([]), "{next}");

    // A stale expected_version is a TOOL error (Claude reads it), naming the current version.
    let conflicted = mcp.call_tool(8, "kanban_move", &json!({ "ticket": "K-1", "to": "done", "expected_version": 0 }));
    assert_eq!(conflicted["isError"], true, "{conflicted}");
    let text = conflicted["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("expected_version=2"),
        "the recovery instruction names the live version: {text}"
    );

    // Tickets created without an explicit status land in review — the user's gate.
    let vetted = mcp.call_tool(
        9,
        "kanban_create_ticket",
        &json!({ "title": "Needs vetting", "expected_version": 2 }),
    );
    assert_eq!(vetted["structuredContent"]["id"], "K-2");
    let board = store.read_board().unwrap();
    assert_eq!(
        board.ticket(&claude_kanban::store::model::TicketId("K-2".into())).unwrap().status,
        claude_kanban::store::model::Status::Review
    );

    // And a refine splits atomically over MCP.
    let refined = mcp.call_tool(
        10,
        "kanban_refine",
        &json!({
            "target": "K-2", "body": "# Real spec", "expected_version": 3,
            "split_tickets": [ { "title": "part one" }, { "title": "part two", "depends_on": ["new:0"] } ]
        }),
    );
    assert_eq!(refined["structuredContent"]["created"], json!(["K-3", "K-4"]), "{refined}");
}

#[test]
fn kanban_ticket_and_kanban_epic_read_a_single_slice() {
    use claude_kanban::{
        ops::{self, Op},
        store::model::{EpicId, Status},
    };

    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();

    ops::apply(
        &store,
        None,
        Op::CreateEpic {
            title: "auth".into(),
            color: None,
            body: "epic body".into(),
            status: Status::Ready,
            auto_merge: false,
        },
    )
    .unwrap();
    let create = |title: &str, epic: Option<EpicId>| Op::CreateTicket {
        title: title.into(),
        body: "some spec text".into(),
        epic,
        labels: vec![],
        depends_on: vec![],
        status: Status::Ready,
        model: None,
        effort: None,
        auto_merge: false,
    };
    ops::apply(&store, None, create("in the epic", Some(EpicId("EP-1".into())))).unwrap();
    ops::apply(&store, None, create("outside the epic", None)).unwrap();

    let mut mcp = McpSession::start(&store_dir);

    // Both tools are advertised.
    let tools = mcp.request(1, "tools/list", &json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"kanban_ticket"), "missing kanban_ticket; got {names:?}");
    assert!(names.contains(&"kanban_epic"), "missing kanban_epic; got {names:?}");

    // Found: a ticket by id, the same shape as one entry of kanban_board's tickets array.
    let ticket = mcp.call_tool(2, "kanban_ticket", &json!({ "ticket": "K-1" }));
    let content = &ticket["structuredContent"];
    assert_eq!(content["id"], "K-1");
    assert_eq!(content["title"], "in the epic");
    assert_eq!(content["blocked"], false);
    assert_eq!(content["auto_merge_effective"], false);

    // Not found: a clear tool error naming the missing id, not a panic or a protocol error.
    let missing = mcp.call_tool(3, "kanban_ticket", &json!({ "ticket": "K-99" }));
    assert_eq!(missing["isError"], true, "{missing}");
    assert!(missing["content"][0]["text"].as_str().unwrap().contains("K-99"), "{missing}");

    // Found: the epic plus its tickets in full — not just the checklist kanban_board's epics array carries.
    let epic = mcp.call_tool(4, "kanban_epic", &json!({ "epic": "EP-1" }));
    let content = &epic["structuredContent"];
    assert_eq!(content["epic"]["id"], "EP-1");
    assert_eq!(content["epic"]["title"], "auth");
    assert_eq!(
        content["epic"]["column"], "todo",
        "the epic's derived column rides along, like kanban_board's"
    );
    let ticket_ids: Vec<&str> = content["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ticket_ids, ["K-1"], "only the ticket that belongs to the epic: {content}");
    assert_eq!(content["tickets"][0]["title"], "in the epic");
    assert_eq!(
        content["tickets"][0]["body"], "some spec text",
        "the full ticket, not just a checklist line: {content}"
    );

    // Not found: the same clear error shape as kanban_ticket.
    let missing_epic = mcp.call_tool(5, "kanban_epic", &json!({ "epic": "EP-99" }));
    assert_eq!(missing_epic["isError"], true, "{missing_epic}");
    assert!(
        missing_epic["content"][0]["text"].as_str().unwrap().contains("EP-99"),
        "{missing_epic}"
    );

    // An epic that owns no tickets answers with an empty array — a real, empty epic, not an omission.
    ops::apply(
        &store,
        None,
        Op::CreateEpic {
            title: "empty".into(),
            color: None,
            body: String::new(),
            status: Status::Ready,
            auto_merge: false,
        },
    )
    .unwrap();
    let empty = mcp.call_tool(6, "kanban_epic", &json!({ "epic": "EP-2" }));
    assert_eq!(empty["structuredContent"]["tickets"], json!([]), "{empty}");
}

#[test]
fn kanban_version_reports_the_build() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    claude_kanban::store::Store::at(&store_dir).init().unwrap();

    let mut mcp = McpSession::start(&store_dir);

    // Advertised as a tool, not only riding the handshake's serverInfo.
    let tools = mcp.request(1, "tools/list", &json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"kanban_version"), "missing kanban_version; got {names:?}");

    // Reports this build's crate identity, matching what the web UI shows.
    let version = mcp.call_tool(2, "kanban_version", &json!({}));
    let content = &version["structuredContent"];
    assert_eq!(content["name"], env!("CARGO_PKG_NAME"), "{version}");
    assert_eq!(content["version"], env!("CARGO_PKG_VERSION"), "{version}");
    assert_eq!(content["repository"], env!("CARGO_PKG_REPOSITORY"), "{version}");
}

/// A board with one landed ticket carrying a fat spec and a progress log — the shape that dominates a real board — plus
/// one live ticket to prove the default read still answers with the work that matters. Returns the store directory.
fn seed_a_fat_done_ticket(dir: &std::path::Path) -> std::path::PathBuf {
    use claude_kanban::{
        ops::{self, Op},
        store::model::{ColumnId, Status, TicketId},
    };

    let store_dir = dir.join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();

    let create = |title: &str, body: String| Op::CreateTicket {
        title: title.into(),
        body,
        epic: None,
        labels: vec![],
        depends_on: vec![],
        status: Status::Ready,
        model: None,
        effort: None,
        auto_merge: false,
    };
    ops::apply(
        &store,
        None,
        create(
            "landed work",
            "## Refined spec\n".to_owned() + &"every decision, recorded. ".repeat(600),
        ),
    )
    .unwrap();
    let k1 = TicketId("K-1".into());
    let note = |text: &str| Op::AddNote {
        id: k1.clone(),
        text: text.into(),
        author: Some("claude".into()),
    };
    ops::apply(&store, None, note("claimed it, starting on the parser")).unwrap();
    ops::apply(&store, None, note("parser done, wiring the views up next")).unwrap();
    ops::apply(
        &store,
        None,
        Op::MoveTicket {
            id: k1,
            to: ColumnId::Done,
            position: None,
            owner: None,
            branch: None,
        },
    )
    .unwrap();
    ops::apply(&store, None, create("still to do", "short".into())).unwrap();
    store_dir
}

#[test]
fn kanban_board_omits_done_by_default_and_returns_it_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = seed_a_fat_done_ticket(dir.path());
    let mut mcp = McpSession::start(&store_dir);

    let ids = |board: &Value| -> Vec<String> {
        board["structuredContent"]["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect()
    };

    // The default: the done ticket is gone, and a summary says so and names the way back.
    let default = mcp.call_tool(2, "kanban_board", &json!({}));
    assert_eq!(ids(&default), ["K-2"], "the default read carries only unfinished work: {default}");
    let done = &default["structuredContent"]["done"];
    assert_eq!(done["count"], 1, "the summary accounts for the omitted ticket: {default}");
    assert_eq!(
        done["landed"],
        json!(["K-1"]),
        "a plain move to done lands it, so it can unblock dependents"
    );
    assert_eq!(done["discarded"], json!([]));
    assert!(
        done["note"].as_str().unwrap().contains("include_done=true"),
        "the summary must name the way back: {done}"
    );

    // include_done=true: the whole board, spec text intact.
    let full = mcp.call_tool(3, "kanban_board", &json!({ "include_done": true }));
    let mut restored = ids(&full);
    restored.sort(); // array order is board priority, not this tool's concern
    assert_eq!(restored, ["K-1", "K-2"], "include_done restores the done ticket: {full}");
    let landed = full["structuredContent"]["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "K-1")
        .unwrap();
    assert!(
        landed["body"].as_str().unwrap().contains("Refined spec"),
        "and its body comes back whole"
    );
    assert_eq!(landed["notes"].as_array().unwrap().len(), 2, "notes too");
    assert!(
        full["structuredContent"].get("done").is_none(),
        "nothing was omitted, so there is no summary"
    );

    // column="done" is the other way in, unchanged by this ticket.
    let column = mcp.call_tool(4, "kanban_board", &json!({ "column": "done" }));
    assert_eq!(ids(&column), ["K-1"], "asking for the done column answers it verbatim: {column}");
    assert!(
        column["structuredContent"]["tickets"][0]["body"]
            .as_str()
            .unwrap()
            .contains("Refined spec")
    );
    assert!(
        column["structuredContent"].get("done").is_none(),
        "one column was asked for, so no summary is bolted on"
    );

    // The version means the board's version either way — both are valid expected_version tokens.
    assert_eq!(
        default["structuredContent"]["version"], full["structuredContent"]["version"],
        "version is the board's, not the subset's"
    );
}

#[test]
fn the_default_board_read_is_dramatically_smaller() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = seed_a_fat_done_ticket(dir.path());
    let mut mcp = McpSession::start(&store_dir);

    let default = mcp.call_tool(2, "kanban_board", &json!({}));
    let full = mcp.call_tool(3, "kanban_board", &json!({ "include_done": true }));
    let (small, big) = (default.to_string().len(), full.to_string().len());
    assert!(
        small * 10 < big,
        "the default read must be an order of magnitude smaller than the full board: {small} vs {big}"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn kanban_next_lands_merged_review_work_and_the_move_records_companion_branches() {
    use claude_kanban::{
        git::git,
        ops::{self, Op},
        store::model::{Column, ColumnId, Status, TicketId},
    };

    // A real repo: K-1 sits in review on a branch main already contains; K-2 depends on K-1.
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]).unwrap();
    git(
        repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "seed",
        ],
    )
    .unwrap();
    git(repo, &["branch", "k-1/work"]).unwrap();
    let store_dir = repo.join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();

    let seed = |title: &str, deps: Vec<TicketId>| {
        ops::apply(
            &store,
            None,
            Op::CreateTicket {
                title: title.into(),
                body: String::new(),
                epic: None,
                labels: vec![],
                depends_on: deps,
                status: Status::Ready,
                model: None,
                effort: None,
                auto_merge: false,
            },
        )
        .unwrap();
    };
    seed("predecessor", vec![]);
    let k1 = TicketId("K-1".into());
    ops::apply(
        &store,
        None,
        Op::Claim {
            id: k1.clone(),
            agent: "claude".into(),
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::StampWorktree {
            id: k1.clone(),
            branch: "k-1/work".into(),
            path: "/tmp/unused".into(),
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::MoveTicket {
            id: k1,
            to: ColumnId::Review,
            position: None,
            owner: None,
            branch: None,
        },
    )
    .unwrap();
    seed("dependent", vec![TicketId("K-1".into())]); // board version is now 5

    let mut mcp = McpSession::start(&store_dir);

    // kanban_next sweeps first: K-1 lands (its branch tip is an ancestor of main), which unblocks K-2 — and the
    // returned version reflects the landing, so the follow-up claim uses it directly.
    let next = mcp.call_tool(2, "kanban_next", &json!({}));
    assert_eq!(next["structuredContent"]["ticket"]["id"], "K-2", "{next}");
    assert_eq!(next["structuredContent"]["version"], 6, "the sweep's landing bumped the version");
    let board = store.read_board().unwrap();
    assert!(matches!(
        board.ticket(&TicketId("K-1".into())).unwrap().column,
        Column::Done { discarded: false, .. }
    ));

    let claimed = mcp.call_tool(3, "kanban_claim", &json!({ "ticket": "K-2", "expected_version": 6 }));
    assert_eq!(claimed["structuredContent"]["owner"], "claude");

    // Closing out a companion: the move to review accepts a branch and records it; the claim drops on entry.
    let moved = mcp.call_tool(
        4,
        "kanban_move",
        &json!({ "ticket": "K-2", "to": "review", "branch": "k-1/work", "expected_version": 7 }),
    );
    assert_eq!(moved["structuredContent"]["column"], "review", "{moved}");
    let board = store.read_board().unwrap();
    assert!(matches!(&board.ticket(&TicketId("K-2".into())).unwrap().column, Column::Review { branch: Some(b), .. } if b == "k-1/work"));
    assert!(store.read_claims().unwrap().is_empty(), "entering review drops the claim");

    // …and the move itself observed the tip. Without this the proof would depend on another sweep running before
    // whoever merges deletes the branch — and this session's next act may well be to end.
    let tip = git(repo, &["rev-parse", "k-1/work"]).unwrap();
    assert_eq!(
        store.read_land_state().unwrap().get("k-1/work"),
        Some(&tip),
        "the close-out arms the landing proof"
    );
}

/// `kanban_next` serializes a bare `Ticket`, which carries only the ticket's *own* `auto_merge` — an epic-level grant is
/// invisible there. `/kanban:work` reads this one field to decide whether to move main without a user seeing the merge,
/// so the tool has to report the derived answer beside the ticket, not let the caller read it off the ticket.
/// The failure this whole line of work started from: a board whose review column holds code that already landed by a
/// route nothing can prove, and a todo column blocked behind it. `kanban_next` used to answer that with the same
/// sentence it gives an empty board, so a loop idled indefinitely on work that was already merged.
#[test]
fn kanban_next_explains_a_stalled_board_differently_from_an_empty_one() {
    use claude_kanban::{
        git::git,
        ops::{self, Op},
        store::model::{ColumnId, Status, TicketId},
    };

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]).unwrap();
    git(
        repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "seed",
        ],
    )
    .unwrap();
    let store_dir = repo.join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();

    // An empty board says so plainly, and carries no waiting entries to read.
    let mut mcp = McpSession::start(&store_dir);
    let empty = mcp.call_tool(2, "kanban_next", &json!({}));
    let empty_reason = empty["structuredContent"]["reason"].as_str().unwrap().to_owned();
    assert!(empty_reason.contains("nothing is waiting in todo"), "{empty_reason}");

    // Now the stalled shape: K-1 in review on a branch that no longer exists and was never observed, K-2 behind it.
    ops::apply(
        &store,
        None,
        Op::CreateTicket {
            title: "merged elsewhere".into(),
            body: String::new(),
            epic: None,
            labels: vec![],
            depends_on: vec![],
            status: Status::Ready,
            model: None,
            effort: None,
            auto_merge: false,
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::Claim {
            id: TicketId("K-1".into()),
            agent: "claude".into(),
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::MoveTicket {
            id: TicketId("K-1".into()),
            to: ColumnId::Review,
            position: None,
            owner: None,
            branch: Some("k-1/vanished".into()),
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::CreateTicket {
            title: "waiting on it".into(),
            body: String::new(),
            epic: None,
            labels: vec![],
            depends_on: vec![TicketId("K-1".into())],
            status: Status::Ready,
            model: None,
            effort: None,
            auto_merge: false,
        },
    )
    .unwrap();

    let stuck = mcp.call_tool(3, "kanban_next", &json!({}));
    let answer = &stuck["structuredContent"];
    assert!(answer["ticket"].is_null(), "{answer}");
    let reason = answer["reason"].as_str().unwrap();
    assert_ne!(reason, empty_reason, "a stuck board must not answer like an empty one");
    assert!(
        reason.contains("1 ticket in todo") && reason.contains("1 ticket in review"),
        "{reason}"
    );

    let review = &answer["waiting"]["review"]["tickets"];
    assert_eq!(review[0]["ticket"], "K-1");
    assert!(review[0]["reason"].as_str().unwrap().contains("k-1/vanished"), "{answer}");
    let todo = &answer["waiting"]["todo"]["tickets"];
    assert_eq!(todo[0]["ticket"], "K-2");
    assert_eq!(todo[0]["reason"], "blocked by K-1");
}

#[test]
fn kanban_next_reports_auto_merge_inherited_from_the_epic() {
    use claude_kanban::{
        ops::{self, Op},
        store::model::{EpicId, Status},
    };

    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();

    // The epic carries the flag; the ticket does not.
    ops::apply(
        &store,
        None,
        Op::CreateEpic {
            title: "auth".into(),
            color: None,
            body: String::new(),
            status: Status::Ready,
            auto_merge: true,
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::CreateTicket {
            title: "inherits the epic's dial".into(),
            body: String::new(),
            epic: Some(EpicId("EP-1".into())),
            labels: vec![],
            depends_on: vec![],
            status: Status::Ready,
            model: None,
            effort: None,
            auto_merge: false,
        },
    )
    .unwrap();

    let mut mcp = McpSession::start(&store_dir);
    let next = mcp.call_tool(2, "kanban_next", &json!({}))["structuredContent"].clone();

    assert_eq!(next["ticket"]["id"], "K-1", "{next}");
    assert!(
        next["ticket"].get("auto_merge").is_none(),
        "the ticket's own flag is off, so it is absent from its JSON: {next}"
    );
    assert_eq!(
        next["auto_merge"], true,
        "yet the tool must still report the inherited grant — reading it off the ticket would miss it"
    );

    // And the board read carries the same answer under its own name, without the flattened ticket shadowing it.
    let board = mcp.call_tool(3, "kanban_board", &json!({}))["structuredContent"].clone();
    assert_eq!(board["tickets"][0]["auto_merge_effective"], true, "{board}");
    assert!(
        board["tickets"][0].get("auto_merge").is_none(),
        "the stored flag is still absent — the derived one did not overwrite it"
    );

    // The negative twin: clear the epic and the permission is gone from the ticket too, with nothing to un-write.
    ops::apply(
        &store,
        None,
        Op::UpdateEpic {
            id: EpicId("EP-1".into()),
            patch: ops::EpicPatch {
                auto_merge: Some(false),
                ..Default::default()
            },
        },
    )
    .unwrap();
    let next = mcp.call_tool(4, "kanban_next", &json!({}))["structuredContent"].clone();
    assert_eq!(
        next["auto_merge"], false,
        "clearing the epic takes the grant back from every ticket at once: {next}"
    );
}

/// Dependencies were write-once over MCP until `kanban_update_ticket`: creation could set them, nothing could change them.
/// This drives the whole edit lifecycle over the wire — add, rewire, clear — plus the guards that keep the tool from being
/// a way around the board's rules: no cycles, no dangling ids, no touching drafts.
#[test]
#[allow(clippy::too_many_lines)]
fn kanban_update_ticket_rewires_dependencies_and_guards_drafts() {
    use claude_kanban::store::model::{Effort, Status, TicketId};

    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();
    let mut mcp = McpSession::start(&store_dir);
    let deps = |id: &str| store.read_board().unwrap().ticket(&TicketId(id.into())).unwrap().depends_on.clone();

    // The tool is advertised, and its schema really carries depends_on.
    let tools = mcp.request(1, "tools/list", &json!({}));
    let update = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == json!("kanban_update_ticket"))
        .expect("kanban_update_ticket must be advertised")
        .clone();
    assert!(
        update["inputSchema"]["properties"]["depends_on"].is_object(),
        "depends_on must be editable: {update}"
    );

    ["first", "second", "third"].iter().enumerate().for_each(|(i, title)| {
        mcp.call_tool(
            10 + i as u64,
            "kanban_create_ticket",
            &json!({ "title": title, "status": "ready", "expected_version": i }),
        );
    });

    // The edge nobody knew about at creation time.
    let updated = mcp.call_tool(
        20,
        "kanban_update_ticket",
        &json!({ "ticket": "K-3", "depends_on": ["K-1", "K-2"], "expected_version": 3 }),
    );
    assert_eq!(updated["structuredContent"]["id"], "K-3", "{updated}");
    assert_eq!(deps("K-3"), vec![TicketId("K-1".into()), TicketId("K-2".into())]);
    let next = mcp.call_tool(21, "kanban_next", &json!({}));
    assert_eq!(
        next["structuredContent"]["ticket"]["id"], "K-1",
        "K-3 is now blocked behind the others: {next}"
    );

    // Rewire: one edge turned out not to hold.
    mcp.call_tool(
        22,
        "kanban_update_ticket",
        &json!({ "ticket": "K-3", "depends_on": ["K-2"], "expected_version": 4 }),
    );
    assert_eq!(
        deps("K-3"),
        vec![TicketId("K-2".into())],
        "the list is replaced wholesale, not merged"
    );

    // A dangling id and a cycle are both refused, and neither writes.
    let dangling = mcp.call_tool(
        23,
        "kanban_update_ticket",
        &json!({ "ticket": "K-3", "depends_on": ["K-99"], "expected_version": 5 }),
    );
    assert_eq!(dangling["isError"], true, "{dangling}");
    let cyclic = mcp.call_tool(
        24,
        "kanban_update_ticket",
        &json!({ "ticket": "K-2", "depends_on": ["K-3"], "expected_version": 5 }),
    );
    assert_eq!(cyclic["isError"], true, "K-3 already depends on K-2: {cyclic}");
    assert_eq!(
        deps("K-3"),
        vec![TicketId("K-2".into())],
        "a refused edit leaves the graph exactly as it was"
    );

    // And the whole list clears.
    mcp.call_tool(
        25,
        "kanban_update_ticket",
        &json!({ "ticket": "K-3", "depends_on": [], "expected_version": 5 }),
    );
    assert!(deps("K-3").is_empty(), "[] clears every dependency");

    // Drafts stay the user's, even though the ops layer and the browser both allow the edit.
    mcp.call_tool(
        26,
        "kanban_create_ticket",
        &json!({ "title": "user's scratch", "status": "draft", "expected_version": 6 }),
    );
    let draft = mcp.call_tool(
        27,
        "kanban_update_ticket",
        &json!({ "ticket": "K-4", "title": "meddling", "expected_version": 7 }),
    );
    assert_eq!(draft["isError"], true, "{draft}");
    assert!(
        draft["content"][0]["text"].as_str().unwrap().contains("draft"),
        "the refusal says why: {draft}"
    );

    // Omitted leaves a field alone; explicit null clears it — the distinction the patch is built on.
    mcp.call_tool(
        28,
        "kanban_create_ticket",
        &json!({ "title": "tuned", "status": "ready", "model": "opus", "effort": "high", "expected_version": 7 }),
    );
    mcp.call_tool(
        29,
        "kanban_update_ticket",
        &json!({ "ticket": "K-5", "title": "retitled", "expected_version": 8 }),
    );
    let tuned = store.read_board().unwrap().ticket(&TicketId("K-5".into())).unwrap().clone();
    assert_eq!(tuned.title, "retitled");
    assert_eq!(tuned.model.as_deref(), Some("opus"), "an omitted model is left alone");
    assert_eq!(tuned.effort, Some(Effort::High), "an omitted effort is left alone");

    mcp.call_tool(
        30,
        "kanban_update_ticket",
        &json!({ "ticket": "K-5", "model": null, "expected_version": 9 }),
    );
    let cleared = store.read_board().unwrap().ticket(&TicketId("K-5".into())).unwrap().clone();
    assert_eq!(cleared.model, None, "an explicit null clears the model");
    assert_eq!(cleared.effort, Some(Effort::High), "and clears only what was named");
    assert_eq!(
        cleared.status,
        Status::Ready,
        "status is not patchable here — promotion stays the user's call"
    );
}

/// Epics were write-once over MCP: `kanban_create_epic` could set the title, body and colour, nothing could change them.
/// This drives `kanban_update_epic` over the wire — partial edits, an unknown id, and the draft guard.
#[test]
fn kanban_update_epic_edits_fields_and_guards_drafts() {
    use claude_kanban::store::model::{EpicId, Status};

    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    let store = claude_kanban::store::Store::at(&store_dir);
    store.init().unwrap();
    let mut mcp = McpSession::start(&store_dir);
    let epic = |id: &str| store.read_board().unwrap().epic(&EpicId(id.into())).unwrap().clone();

    mcp.call_tool(
        1,
        "kanban_create_epic",
        &json!({ "title": "auth", "body": "the old plan", "color": "#111111", "expected_version": 0 }),
    );

    let updated = mcp.call_tool(
        2,
        "kanban_update_epic",
        &json!({ "epic": "EP-1", "title": "auth rework", "body": "the new plan", "expected_version": 1 }),
    );
    assert_eq!(updated["structuredContent"]["id"], "EP-1", "{updated}");
    let edited = epic("EP-1");
    assert_eq!(edited.title, "auth rework");
    assert_eq!(edited.body, "the new plan");
    assert_eq!(edited.color, "#111111", "an omitted colour is left alone");
    assert_eq!(
        edited.status,
        Status::Review,
        "status is not patchable here — promotion stays the user's call"
    );
    assert!(!edited.auto_merge, "an omitted auto_merge is left alone");

    mcp.call_tool(
        3,
        "kanban_update_epic",
        &json!({ "epic": "EP-1", "color": "#222222", "expected_version": 2 }),
    );
    let recoloured = epic("EP-1");
    assert_eq!(recoloured.color, "#222222");
    assert_eq!(recoloured.title, "auth rework", "and changes only what was named");

    let missing = mcp.call_tool(
        4,
        "kanban_update_epic",
        &json!({ "epic": "EP-9", "title": "ghost", "expected_version": 3 }),
    );
    assert_eq!(missing["isError"], true, "{missing}");

    let stale = mcp.call_tool(
        5,
        "kanban_update_epic",
        &json!({ "epic": "EP-1", "title": "late", "expected_version": 1 }),
    );
    assert_eq!(stale["isError"], true, "a stale version is a conflict: {stale}");
    assert_eq!(epic("EP-1").title, "auth rework");

    // Draft epics stay the user's, as draft tickets do.
    mcp.call_tool(
        6,
        "kanban_create_epic",
        &json!({ "title": "user's scratch", "status": "draft", "expected_version": 3 }),
    );
    let draft = mcp.call_tool(
        7,
        "kanban_update_epic",
        &json!({ "epic": "EP-2", "title": "meddling", "expected_version": 4 }),
    );
    assert_eq!(draft["isError"], true, "{draft}");
    assert!(
        draft["content"][0]["text"].as_str().unwrap().contains("draft"),
        "the refusal says why: {draft}"
    );
    assert_eq!(epic("EP-2").title, "user's scratch");
}

/// MCP 2026-07-28 clients (such as Antigravity) probe with `server/discover` before calling `initialize` (or skip
/// `initialize` altogether in favor of inline per-request `_meta`). Both probes must work without dropping stdio.
#[test]
fn server_discover_supports_inline_lifecycle_and_legacy_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let store_dir = dir.path().join(".kanban");
    claude_kanban::store::Store::at(&store_dir).init().unwrap();

    // 1. Modern 2026-07-28 discovery with inline metadata: answers server/discover and serves tools directly.
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let mut modern = McpSession::spawn(&store_dir);
    let discover = modern.request(1, "server/discover", &json!({ "_meta": meta }));
    assert!(
        discover["error"].is_null(),
        "server/discover with 2026-07-28 metadata must succeed: {discover}"
    );
    assert!(
        discover["result"]["capabilities"]["tools"].is_object(),
        "discovery result must advertise tools: {discover}"
    );
    assert!(
        discover["result"]["instructions"]
            .as_str()
            .unwrap_or_default()
            .contains("kanban_next"),
        "discovery result must carry the workflow instructions: {discover}"
    );
    let tools = modern.request(2, "tools/list", &json!({ "_meta": meta }));
    assert!(
        tools["error"].is_null(),
        "inline tools/list after server/discover must succeed: {tools}"
    );
    let version = modern.request(
        3,
        "tools/call",
        &json!({ "name": "kanban_version", "arguments": {}, "_meta": meta }),
    );
    assert_eq!(version["result"]["structuredContent"]["name"], env!("CARGO_PKG_NAME"));

    // 2. A bare `server/discover` probe without `_meta`: replies with a JSON-RPC error instead of exiting with EOF, leaving the connection
    //    alive for the client's fallback `initialize` handshake.
    let mut fallback = McpSession::spawn(&store_dir);
    let probe = fallback.request(1, "server/discover", &json!({}));
    assert!(
        probe["error"].is_object(),
        "bare server/discover without _meta should answer with a JSON-RPC error, not drop stdio: {probe}"
    );
    let init = fallback.request(
        2,
        "initialize",
        &json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "agy", "version": "0" } }),
    );
    assert!(
        init["result"]["capabilities"]["tools"].is_object(),
        "initialize must still succeed after a failed server/discover probe: {init}"
    );
    fallback.notify("notifications/initialized", &json!({}));
    let version = fallback.call_tool(3, "kanban_version", &json!({}));
    assert_eq!(version["structuredContent"]["name"], env!("CARGO_PKG_NAME"));
}

// ---- which board a session without --store serves ------------------------------------------------------------------------
//
// Antigravity starts plugin MCP servers in the plugin directory (`PLUGIN_ROOT`), not the user's project. These tests
// recreate that: the binary runs with its cwd in a "plugin" checkout holding a decoy board, launched by a shell whose cwd
// stands in for the agy process. No test may resolve to this repository's own `.kanban/`, so every directory is a tempdir.

#[cfg(unix)]
mod workspace_resolution {
    use std::{path::Path, process::Command};

    use serde_json::json;

    use super::McpSession;

    /// A git repository holding an initialised board whose `max_workers` identifies it.
    fn project(max_workers: u32) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        claude_kanban::git::git(dir.path(), &["init", "-q"]).unwrap();
        let store = dir.path().join(".kanban");
        claude_kanban::store::Store::at(&store).init().unwrap();
        std::fs::write(store.join("config.json"), format!(r#"{{ "max_workers": {max_workers} }}"#)).unwrap();
        dir
    }

    /// `claude-kanban mcp` with no store flag, run in `plugin` with `PLUGIN_ROOT` set, as the child of a shell in `parent`.
    fn launch(parent: &Path, plugin: &Path) -> McpSession {
        let mut command = Command::new("sh");
        command
            .args(["-c", r#"cd "$1" && (cd "$2" && exec "$3" mcp); :"#, "sh"])
            .args([parent, plugin, Path::new(env!("CARGO_BIN_EXE_claude-kanban"))])
            .env("PLUGIN_ROOT", plugin)
            .env_remove("CLAUDE_PLUGIN_ROOT")
            .env_remove("KANBAN_STORE");
        McpSession::from_command(command)
    }

    fn handshake(mcp: &mut McpSession, capabilities: &serde_json::Value) {
        let init = mcp.request(
            1,
            "initialize",
            &json!({ "protocolVersion": "2025-06-18", "capabilities": capabilities, "clientInfo": { "name": "agy", "version": "0" } }),
        );
        assert!(init["result"]["capabilities"]["tools"].is_object(), "{init}");
        mcp.notify("notifications/initialized", &json!({}));
    }

    #[test]
    fn the_clients_roots_name_the_board() {
        let plugin = project(99);
        let workspace = project(5);
        let launched_from = tempfile::tempdir().unwrap(); // not a project: without roots there would be no board at all
        let mut mcp = launch(launched_from.path(), plugin.path());
        mcp.roots = vec![format!("file://{}", workspace.path().display())];
        handshake(&mut mcp, &json!({ "roots": { "listChanged": true } }));

        let board = mcp.call_tool(2, "kanban_board", &json!({}));
        assert_eq!(
            board["structuredContent"]["max_workers"], 5,
            "the root's board, not the plugin's: {board}"
        );
    }

    #[test]
    fn without_roots_the_launching_process_names_the_board() {
        let plugin = project(99);
        let workspace = project(5);
        let mut mcp = launch(workspace.path(), plugin.path());
        handshake(&mut mcp, &json!({}));

        let board = mcp.call_tool(2, "kanban_board", &json!({}));
        assert_eq!(
            board["structuredContent"]["max_workers"], 5,
            "the launcher's board, not the plugin's: {board}"
        );
    }

    #[test]
    fn an_unknown_project_is_an_error_never_the_plugins_board() {
        let plugin = project(99);
        let launched_from = tempfile::tempdir().unwrap();
        let mut mcp = launch(launched_from.path(), plugin.path());
        handshake(&mut mcp, &json!({}));

        let board = mcp.call_tool(2, "kanban_board", &json!({}));
        assert_eq!(board["isError"], true, "{board}");
        let text = board["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("cannot tell which project"), "{board}");

        let version = mcp.call_tool(3, "kanban_version", &json!({}));
        assert_eq!(
            version["structuredContent"]["name"],
            env!("CARGO_PKG_NAME"),
            "store-free tools still answer"
        );
    }
}
