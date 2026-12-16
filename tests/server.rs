//! Handler-level tests: the real router, driven with `tower::ServiceExt::oneshot` against a temp store — no sockets, no
//! browser. Covers the rendering path, the mutation funnel, the optimistic-concurrency UX, and the loopback hardening.

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use claude_kanban::{
    git::git,
    ops::{self, Op, VerdictReview},
    server::{App, router},
    store::{
        Store,
        model::{ColumnId, Effort, EpicId, External, PrRef, PrState, ReviewKind, Status, TicketId, Verdict},
    },
};
use http_body_util::BodyExt;
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:4747";

fn test_app() -> (tempfile::TempDir, Router, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);
    (dir, router, store)
}

fn router_for(store: &Store) -> Router {
    let (refresh, _) = tokio::sync::broadcast::channel(4);
    let app = Arc::new(App {
        store: store.clone(),
        assets_dir: None,
        allowed_hosts: vec![HOST.into()],
        allowed_origins: vec![format!("http://{HOST}")],
        title: "test".into(),
        ui_owner: "tester".into(),
        refresh,
        shutdown: tokio_util::sync::CancellationToken::new(),
    });
    router(app)
}

fn get(path: &str) -> Request<Body> {
    Request::builder().uri(path).header(header::HOST, HOST).body(Body::empty()).unwrap()
}

fn post(path: &str, version: u64, form: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, HOST)
        .header("x-board-version", version.to_string())
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .unwrap()
}

async fn body_text(res: Response) -> String {
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

fn seed_ticket(store: &Store, title: &str) -> String {
    ops::apply(
        store,
        None,
        Op::CreateTicket {
            title: title.into(),
            body: "# Spec".into(),
            epic: None,
            labels: vec!["ui".into()],
            depends_on: vec![],
            status: Status::Ready,
            model: None,
            effort: None,
            auto_merge: false,
        },
    )
    .unwrap()
    .created_ids[0]
        .clone()
}

#[tokio::test]
async fn the_board_fragment_renders_seeded_tickets_with_the_version_stamp() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Visible on the board");
    let res = router.oneshot(get("/ui/board")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(html.contains("Visible on the board"), "{html}");
    assert!(html.contains(r#"data-version="1""#), "the fragment must carry the current version");
    assert!(html.contains(r#"data-draggable="true""#));
}

#[tokio::test]
async fn the_header_badges_the_crate_version_and_links_the_repo() {
    let (_dir, router, _store) = test_app();
    let html = body_text(router.oneshot(get("/")).await.unwrap()).await;

    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    assert!(
        html.contains(&format!(">{version}</span>")),
        "the ghost badge must show the real crate version: {html}"
    );
    assert!(
        !html.contains(">claude-kanban</span>"),
        "the badge's old static name must be gone: {html}"
    );
    assert!(
        html.contains(&format!(r#"href="{}""#, env!("CARGO_PKG_REPOSITORY"))),
        "the mark must link the repo: {html}"
    );
    assert!(
        html.contains("<svg viewBox=\"0 0 16 16\""),
        "the GitHub mark is inlined, not fetched: {html}"
    );
}

#[tokio::test]
async fn filters_hide_cards_and_disable_dragging() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Labelled ui");
    ops::apply(
        &store,
        None,
        Op::CreateTicket {
            title: "Unlabelled".into(),
            body: String::new(),
            epic: None,
            labels: vec![],
            depends_on: vec![],
            status: Status::Draft,
            model: None,
            effort: None,
            auto_merge: false,
        },
    )
    .unwrap();
    let html = body_text(router.oneshot(get("/ui/board?q=label:ui")).await.unwrap()).await;
    assert!(html.contains("Labelled ui") && !html.contains("Unlabelled"), "{html}");
    assert!(html.contains(r#"data-draggable="false""#), "a filtered board must not reorder");
}

/// Seed a ticket with a body and labels of its own — `seed_ticket` fixes both, and search is about exactly those.
fn seed_full(store: &Store, title: &str, body: &str, labels: &[&str]) -> String {
    ops::apply(
        store,
        None,
        Op::CreateTicket {
            title: title.into(),
            body: body.into(),
            epic: None,
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            depends_on: vec![],
            status: Status::Ready,
            model: None,
            effort: None,
            auto_merge: false,
        },
    )
    .unwrap()
    .created_ids[0]
        .clone()
}

#[tokio::test]
async fn the_search_bar_matches_free_text_across_every_column() {
    let (_dir, router, store) = test_app();
    for title in ["Alpha", "Beta", "Gamma", "Delta"] {
        seed_full(&store, title, "shares the phrase quantum ledger", &[]);
    }
    seed_full(&store, "Epsilon", "about something else entirely", &[]);

    // One card per column, so a bare phrase has to reach past todo.
    ops::apply(
        &store,
        None,
        Op::Claim {
            id: TicketId("K-2".into()),
            agent: "claude".into(),
        },
    )
    .unwrap();
    to_review_with_branch(&store, "K-3", "k-3/work");
    to_done_with_branch(&store, "K-4", "k-4/work");

    let html = body_text(router.oneshot(get("/ui/board?q=quantum+ledger")).await.unwrap()).await;
    let missing: Vec<&str> = ["Alpha", "Beta", "Gamma", "Delta"]
        .into_iter()
        .filter(|t| !html.contains(t))
        .collect();
    assert!(
        missing.is_empty(),
        "a bare phrase reaches every column, but {missing:?} did not render: {html}"
    );
    assert!(!html.contains("Epsilon"), "a card without the phrase must go: {html}");
}

#[tokio::test]
async fn the_example_query_narrows_to_the_landed_ux_card() {
    let (_dir, router, store) = test_app();
    seed_full(&store, "Landed with the phrase", "realtime results as you type", &["UX"]);
    seed_full(&store, "Discarded with the phrase", "realtime results as you type", &["UX"]);
    seed_full(&store, "Still in review", "realtime results as you type", &["UX"]);
    seed_full(&store, "Landed without the phrase", "batch results, overnight", &["UX"]);

    to_done_with_branch(&store, "K-1", "k-1/work");
    to_review_with_branch(&store, "K-2", "k-2/work");
    ops::apply(
        &store,
        None,
        Op::DiscardTicket {
            id: TicketId("K-2".into()),
            reason: "superseded".into(),
            by: "tester".into(),
            review: VerdictReview::default(),
        },
    )
    .unwrap();
    to_review_with_branch(&store, "K-3", "k-3/work");
    to_done_with_branch(&store, "K-4", "k-4/work");

    let html = body_text(
        router
            .oneshot(get("/ui/board?q=landed:+true,+label:+ux,+realtime+results"))
            .await
            .unwrap(),
    )
    .await;
    assert!(html.contains("Landed with the phrase"), "the acceptance card must render: {html}");
    let leaked: Vec<&str> = ["Discarded with the phrase", "Still in review", "Landed without the phrase"]
        .into_iter()
        .filter(|t| html.contains(t))
        .collect();
    assert!(
        leaked.is_empty(),
        "only the landed ux card may survive, but {leaked:?} did too: {html}"
    );
}

#[tokio::test]
async fn a_blank_query_keeps_the_board_draggable() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Anything at all");

    for query in ["", "%20%20", ",,", "%20,%20", "%22%22"] {
        let html = body_text(router.clone().oneshot(get(&format!("/ui/board?q={query}"))).await.unwrap()).await;
        assert!(
            html.contains(r#"data-draggable="true""#),
            "?q={query} hides nothing, so the board must still drag: {html}"
        );
        assert!(html.contains("Anything at all"), "?q={query} must admit every card: {html}");
    }

    let html = body_text(router.oneshot(get("/ui/board?q=label:ui")).await.unwrap()).await;
    assert!(
        html.contains(r#"data-draggable="false""#),
        "a real query must stop the drag: {html}"
    );
}

#[tokio::test]
async fn the_filter_bar_offers_one_search_box_and_the_epic_dropdown() {
    let (_dir, router, _store) = test_app();
    let html = body_text(router.oneshot(get("/")).await.unwrap()).await;

    assert!(html.contains(r#"name="q""#), "the search box must be there: {html}");
    assert!(
        html.contains("search… or label:ux, status:ready, landed:true"),
        "with its grammar hint: {html}"
    );
    assert!(
        html.contains(r#"id="filter-epic""#),
        "the epic dropdown survives — it is discovery, not filtering: {html}"
    );
    // The create modals also carry a `name="status"`, so assert on the filter bar's own spelling.
    assert!(
        !html.contains(r#"<select name="status" class="select select-sm"#),
        "the status dropdown is gone: {html}"
    );
    assert!(!html.contains(r#"name="label""#), "the label input is gone: {html}");
}

#[tokio::test]
async fn the_search_box_sits_after_the_create_buttons_inside_the_filter_bar() {
    let (_dir, router, _store) = test_app();
    let html = body_text(router.oneshot(get("/")).await.unwrap()).await;

    let filters = html.split_once(r#"id="filters""#).expect("the filter bar must carry #filters").1;
    let (bar, _) = filters.split_once("<main").expect("the filter bar closes before the board");
    let at = |needle: &str| {
        bar.find(needle)
            .unwrap_or_else(|| panic!("{needle} must be inside the filter bar: {bar}"))
    };

    // hx-include="#filters" harvests input/select from #filters, so both controls have to stay within it — while the
    // create buttons, which contribute no values, sit between them.
    assert!(at(r#"id="filter-epic""#) < at("+ Epic"), "the epic dropdown leads: {bar}");
    assert!(at("+ Epic") < at(r#"name="q""#), "the search box follows the create buttons: {bar}");
    assert!(
        at(r#"name="q""#) < at(r#"id="search-help""#),
        "the help affordance trails the search box: {bar}"
    );
}

#[tokio::test]
async fn the_search_box_wears_a_magnifier_and_a_javascript_free_help_popup() {
    let (_dir, router, _store) = test_app();
    let html = body_text(router.oneshot(get("/")).await.unwrap()).await;

    // The magnifier is a decorative inline SVG inside the label that wraps the input — no webfont, no extra asset.
    assert!(
        html.contains(r#"<label class="input input-sm""#),
        "the input is wrapped in a label: {html}"
    );
    assert!(
        html.contains(r#"<circle cx="7" cy="7" r="5"/>"#),
        "the magnifier glass is drawn inline: {html}"
    );

    // <details class="dropdown"> opens on click with no script — daisyUI exempts details from its hide rule.
    let help = html
        .split_once(r#"id="search-help""#)
        .expect("the help popup must be there: {html}")
        .1;
    let (popup, _) = help.split_once("</details>").expect("the help popup closes");
    assert!(
        popup.contains(r#"class="dropdown-content"#),
        "the panel is the dropdown's content: {popup}"
    );
    assert!(
        !popup.contains("onclick") && !popup.contains("hx-"),
        "the popup must need no script to open: {popup}"
    );

    // The keys it documents are exactly the ones search.rs answers to — `merged:` was removed in v2 and must not return.
    let keys = [
        "text:",
        "label:",
        "epic:",
        "id:",
        "note:",
        "status:",
        "col: column:",
        "landed:",
        "discarded:",
        "blocked:",
        "auto-merge:",
        "changes-requested:",
    ];
    let missing: Vec<_> = keys.into_iter().filter(|key| !popup.contains(key)).collect();
    assert!(
        missing.is_empty(),
        "the popup must document every search key — missing {missing:?}: {popup}"
    );
    assert!(!popup.contains("merged:"), "there is no merged: key: {popup}");

    // `epic:` reserves two values, and a reserved value nobody can discover may as well not exist.
    let unlisted: Vec<_> = ["none", "null"].into_iter().filter(|word| !popup.contains(word)).collect();
    assert!(
        unlisted.is_empty(),
        "the popup must spell out epic's reserved values — missing {unlisted:?}: {popup}"
    );

    // The old title= tooltip is folded into the popup, so there is exactly one explanation of the grammar.
    assert!(
        !html.contains("Comma-separated. Bare text searches"),
        "the tooltip must not duplicate the popup: {html}"
    );
}

#[tokio::test]
async fn a_bookmarked_label_parameter_is_inert() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Still visible");
    let stale = body_text(router.clone().oneshot(get("/ui/board?label=ui")).await.unwrap()).await;
    let blank = body_text(router.oneshot(get("/ui/board?q=")).await.unwrap()).await;
    assert_eq!(stale, blank, "a filter that no longer exists must go inert, not error");
}

#[tokio::test]
async fn a_stale_version_conflicts_with_toast_and_corrective_refresh() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "One"); // version is now 1
    let res = router.oneshot(post("/ui/ticket", 0, "title=Stale")).await.unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(res.headers()["hx-retarget"], "#toasts");
    assert_eq!(res.headers()["hx-reswap"], "beforeend");
    assert_eq!(res.headers()["hx-trigger"], "kanban:refresh-now");
    let html = body_text(res).await;
    assert!(html.contains("Board changed"), "{html}");
}

#[tokio::test]
async fn mutations_flow_create_move_status_delete() {
    let (_dir, router, store) = test_app();

    let res = router
        .clone()
        .oneshot(post("/ui/ticket", 0, "title=New+one&status=ready&body=hello"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/move", 1, "to=doing&position=0"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let board = store.read_board().unwrap();
    match &board.tickets[0].column {
        claude_kanban::store::model::Column::Doing { owner, .. } => assert_eq!(owner, "tester", "UI drags stamp the user as owner"),
        other => panic!("expected doing, got {other:?}"),
    }

    // Status buttons answer with the refreshed detail pane, so the open pane never goes stale.
    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/status", 2, "status=review"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(html.contains("review"), "{html}");

    let res = router.clone().oneshot(post("/ui/ticket/K-1/delete", 3, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(store.read_board().unwrap().tickets.is_empty());
}

#[cfg(feature = "minesweeper")]
#[tokio::test]
async fn the_create_modal_hand_to_minesweeper_checkbox_forces_ready_and_reports_handoff_trouble() {
    let (_dir, router, store) = test_app();

    // The checkbox overrides the status dropdown, and the create must succeed even though the handoff cannot (the
    // test app has no git repo): the card comes back to todo wearing the explanation instead of a failed POST.
    let res = router
        .clone()
        .oneshot(post("/ui/ticket", 0, "title=Ship+it&status=draft&minesweeper=on"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let board = store.read_board().unwrap();
    let t = board.ticket(&TicketId("K-1".into())).unwrap();
    assert_eq!(t.status, Status::Ready, "handing over implies the spec is ready");
    assert!(
        matches!(t.column, claude_kanban::store::model::Column::Todo),
        "failed handoff released it: {:?}",
        t.column
    );
    assert!(
        t.notes.last().unwrap().text.contains("handing to minesweeper failed"),
        "{:?}",
        t.notes
    );

    // Unchecked, the dropdown is honoured and no handoff is attempted.
    let version = board.version;
    let res = router
        .clone()
        .oneshot(post("/ui/ticket", version, "title=Just+a+draft&status=draft"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let t2 = store.read_board().unwrap();
    let t2 = t2.ticket(&TicketId("K-2".into())).unwrap();
    assert_eq!(t2.status, Status::Draft);
    assert!(t2.notes.is_empty());

    // And the modal actually offers the checkbox in feature-on builds.
    let html = body_text(router.oneshot(get("/")).await.unwrap()).await;
    assert!(html.contains("Hand to minesweeper"), "{html}");
}

#[cfg(feature = "minesweeper")]
#[tokio::test]
async fn the_edit_modal_offers_the_handoff_checkbox_and_saving_with_it_hands_over() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "grew into something delegable");

    // Offered for an unbound todo ticket…
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1/edit")).await.unwrap()).await;
    assert!(html.contains("Hand to minesweeper"), "{html}");

    // …and saving with it ticked forces ready and attempts the handoff (no repo here, so it comes back noted).
    let version = store.read_board().unwrap().version;
    let form = "title=grew+into+something+delegable&body=spec&minesweeper=on";
    let res = router.clone().oneshot(post("/ui/ticket/K-1", version, form)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let board = store.read_board().unwrap();
    let t = board.ticket(&TicketId("K-1".into())).unwrap();
    assert_eq!(t.status, Status::Ready);
    assert!(
        t.notes.last().unwrap().text.contains("handing to minesweeper failed"),
        "{:?}",
        t.notes
    );

    // A ticket already bound is past handing over — the edit form hides the box.
    ops::apply(
        &store,
        None,
        Op::BindExternal {
            id: TicketId("K-1".into()),
            external: Some(External::github_issue(9)),
        },
    )
    .unwrap();
    let html = body_text(router.oneshot(get("/ui/ticket/K-1/edit")).await.unwrap()).await;
    assert!(!html.contains("Hand to minesweeper"), "{html}");
}

/// Seed an epic and file `titles` under it, returning the epic's id.
fn seed_epic(store: &Store, title: &str, titles: &[&str]) -> EpicId {
    let created = ops::apply(
        store,
        None,
        Op::CreateEpic {
            title: title.into(),
            color: None,
            body: String::new(),
            status: Status::Ready,
            auto_merge: false,
        },
    )
    .unwrap();
    let epic = EpicId(created.created_ids[0].clone());
    let file_under = |title: &&str| {
        let id = TicketId(seed_ticket(store, title));
        let patch = ops::TicketPatch {
            epic: Some(Some(epic.clone())),
            ..ops::TicketPatch::default()
        };
        ops::apply(store, None, Op::UpdateTicket { id, patch }).unwrap();
    };
    titles.iter().for_each(file_under);
    epic
}

/// Extract the single epic checklist `<li>...</li>` for `ticket_id` so assertions target the checklist row rather than
/// unrelated ticket cards elsewhere on `/ui/board`.
fn epic_list_item<'a>(html: &'a str, ticket_id: &str) -> &'a str {
    let needle = format!("hx-get=\"/ui/ticket/{ticket_id}\"");
    html.split("<li ")
        .skip(1)
        .filter_map(|chunk| chunk.split_once("</li>").map(|(li, _)| li))
        .find(|li| li.contains(&needle))
        .unwrap_or_else(|| panic!("no epic checklist <li> for {ticket_id} in:\n{html}"))
}

/// Each ticket line in an epic carries its workflow or spec-status icon, ticket ID, and title (in that order) on both
/// the board card and the epic detail pane; `done` rows omit the icon since the checked checkbox already shows completion.
#[tokio::test]
async fn epic_ticket_lines_show_a_status_icon() {
    let (_dir, router, store) = test_app();
    seed_epic(
        &store,
        "Auth",
        &[
            "Draft one",
            "Stub one",
            "Spec review one",
            "Ready one",
            "Active stub",
            "In code review",
            "Finished one",
        ],
    );

    let set_status = |id: &str, status: Status| {
        ops::apply(
            &store,
            None,
            Op::SetTicketStatus {
                id: TicketId(id.into()),
                status,
            },
        )
        .unwrap();
    };
    let move_to = |id: &str, to: ColumnId| {
        ops::apply(
            &store,
            None,
            Op::MoveTicket {
                id: TicketId(id.into()),
                to,
                position: None,
                owner: (to == ColumnId::Doing).then(|| "worker".into()),
                branch: (to == ColumnId::Review).then(|| "k-6/review".into()),
            },
        )
        .unwrap();
    };

    set_status("K-1", Status::Draft);
    set_status("K-2", Status::Stub);
    set_status("K-3", Status::Review);
    // K-4 stays Todo + Ready.
    // K-5 is a stub moved to Doing: workflow column takes precedence over spec status.
    set_status("K-5", Status::Stub);
    move_to("K-5", ColumnId::Doing);
    move_to("K-6", ColumnId::Review);
    move_to("K-7", ColumnId::Done);

    let board = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    let detail = body_text(router.oneshot(get("/ui/epic/EP-1")).await.unwrap()).await;

    let active_cases = [
        ("K-1", "📝", "draft", "Draft one"),
        ("K-2", "🪵", "stub", "Stub one"),
        ("K-3", "📋", "spec review", "Spec review one"),
        ("K-4", "👍", "ready", "Ready one"),
        ("K-5", "🔨", "being worked on", "Active stub"),
        ("K-6", "👀", "in review", "In code review"),
    ];

    let assert_view = |label: &str, html: &str| {
        let assert_active = |&(id, glyph, tooltip, title): &(&str, &str, &str, &str)| {
            let li = epic_list_item(html, id);
            let icon_tag = format!("<span aria-hidden=\"true\" title=\"{tooltip}\">{glyph}</span>");
            let id_tag = format!(">{id}</span>");
            let title_tag = format!(">{title}</span>");
            let icon_pos = li
                .find(&icon_tag)
                .unwrap_or_else(|| panic!("{label} {id} missing icon {icon_tag}: {li}"));
            let id_pos = li
                .find(&id_tag)
                .unwrap_or_else(|| panic!("{label} {id} missing ticket id {id_tag}: {li}"));
            let title_pos = li
                .find(&title_tag)
                .unwrap_or_else(|| panic!("{label} {id} missing title {title_tag}: {li}"));
            assert!(
                icon_pos < id_pos && id_pos < title_pos,
                "{label} {id} expected icon < id < title: {li}"
            );
            assert!(li.contains("white-space: nowrap"), "{label} {id} missing nowrap on id: {li}");
        };
        active_cases.iter().for_each(assert_active);

        let done_li = epic_list_item(html, "K-7");
        assert!(done_li.contains("checked"), "{label} K-7 should be checked: {done_li}");
        assert!(done_li.contains(">K-7</span>"), "{label} K-7 missing ticket id: {done_li}");
        assert!(done_li.contains("line-through"), "{label} K-7 should be struck through: {done_li}");
        assert!(
            !done_li.contains("aria-hidden=\"true\""),
            "{label} K-7 done row must omit status/workflow icon: {done_li}"
        );
    };

    assert_view("board card", &board);
    assert_view("detail pane", &detail);
}

#[tokio::test]
async fn deleting_an_epic_from_the_board_takes_its_tickets() {
    let (_dir, router, store) = test_app();
    seed_epic(&store, "Auth", &["Inside one", "Inside two"]);
    seed_ticket(&store, "Outside the epic");

    let version = store.read_board().unwrap().version;
    let res = router.oneshot(post("/ui/epic/EP-1/delete", version, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    let board = store.read_board().unwrap();
    let left: Vec<&str> = board.tickets.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(left, vec!["Outside the epic"], "the epic's tickets go with it, the outsider stays");
    assert!(board.epics.is_empty());
}

/// The confirm dialog is the whole safety net for an irreversible cascade, so it has to say what goes — and must no
/// longer promise the tickets survive.
#[tokio::test]
async fn the_epic_delete_confirm_says_the_tickets_go_too() {
    let (_dir, router, store) = test_app();
    seed_epic(&store, "Auth", &["Inside one", "Inside two"]);
    ops::apply(
        &store,
        None,
        Op::MoveTicket {
            id: TicketId("K-1".into()),
            to: ColumnId::Done,
            position: None,
            owner: None,
            branch: None,
        },
    )
    .unwrap();

    let html = body_text(router.clone().oneshot(get("/ui/epic/EP-1")).await.unwrap()).await;
    assert!(
        html.contains("its 2 tickets (1 already done)"),
        "the confirm must count the tickets and the done ones: {html}"
    );
    assert!(html.contains("There is no undo."), "and say the cascade is final: {html}");
    assert!(!html.contains("survive, detached"), "the old promise must be gone: {html}");

    seed_epic(&store, "Empty", &[]);
    let html = body_text(router.oneshot(get("/ui/epic/EP-2")).await.unwrap()).await;
    assert!(
        html.contains("Delete EP-2 — Empty? It has no tickets."),
        "an empty epic gets the short wording: {html}"
    );
}

/// The edit form posts every field, so a save that omits nothing must still be able to *clear* the pair — and a bad
/// effort has to be refused rather than silently dropped, which is the one way a dial like this quietly stops working.
#[tokio::test]
async fn the_edit_form_round_trips_model_and_effort_and_refuses_a_bad_level() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "hard one");
    let model_of = || store.read_board().unwrap().tickets[0].model.clone();
    let effort_of = || store.read_board().unwrap().tickets[0].effort;

    let form = "title=hard+one&body=&epic=&labels=&depends_on=&model=+claude-opus-4-8+&effort=xhigh";
    let res = router.clone().oneshot(post("/ui/ticket/K-1", 1, form)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(model_of().as_deref(), Some("claude-opus-4-8"), "free text, but trimmed");
    assert_eq!(effort_of(), Some(Effort::Xhigh));

    // An emptied model box and an "inherit" effort really do clear them.
    let form = "title=hard+one&body=&epic=&labels=&depends_on=&model=&effort=";
    let res = router.clone().oneshot(post("/ui/ticket/K-1", 2, form)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!((model_of(), effort_of()), (None, None));

    let form = "title=hard+one&body=&epic=&labels=&depends_on=&model=&effort=ludicrous";
    let res = router.clone().oneshot(post("/ui/ticket/K-1", 3, form)).await.unwrap();
    assert_eq!(
        res.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "a level that doesn't exist is a 422 toast, not a shrug"
    );
}

#[tokio::test]
async fn the_auto_merge_toggle_flips_the_flag_and_hands_back_the_refreshed_pane() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "lands itself");
    let flagged = || store.read_board().unwrap().tickets[0].auto_merge;

    let res = router.clone().oneshot(post("/ui/ticket/K-1/auto-merge", 1, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(flagged(), "the click writes the ticket's own flag");
    assert!(
        html.contains("lands itself"),
        "and answers with the refreshed pane, not a bare 204: {html}"
    );
    assert!(html.contains(">auto-merge</span>"), "which now wears the warning badge: {html}");

    let version = store.read_board().unwrap().version;
    let html = body_text(router.oneshot(post("/ui/ticket/K-1/auto-merge", version, "")).await.unwrap()).await;
    assert!(!flagged(), "a second click takes it back off");
    assert!(!html.contains(">auto-merge</span>"), "and the badge goes with it: {html}");
}

/// The whole point of the dedicated route is the dialog on it, so the wording is a test, not a detail: turning it on has
/// to name the ticket and admit that main moves with nobody reviewing the merge. Turning it off carries no scare text.
#[tokio::test]
async fn the_auto_merge_confirm_names_the_ticket_and_says_main_moves_unreviewed() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "risky one");

    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(
        html.contains("Turn on auto-merge for K-1 — risky one?"),
        "the confirm must name the ticket: {html}"
    );
    assert!(
        html.contains("fast-forward main into it with no user review of the merge"),
        "and what it costs: {html}"
    );
    assert!(
        html.contains("There is no undo once main has moved."),
        "and that it is final: {html}"
    );

    router.clone().oneshot(post("/ui/ticket/K-1/auto-merge", 1, "")).await.unwrap();
    let html = body_text(router.oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(
        html.contains("Turn off auto-merge for K-1 — risky one?"),
        "switching it off is the safe direction: {html}"
    );
    assert!(!html.contains("There is no undo"), "so it gets no scare text: {html}");
}

/// An epic's grant reaches its tickets without touching their stored flags, so the badge has to say where it came from —
/// and the ticket's own toggle has to admit it cannot take the epic's grant away.
#[tokio::test]
async fn a_card_credits_the_epic_when_the_grant_is_inherited() {
    let (_dir, router, store) = test_app();
    seed_epic(&store, "Auth", &["under the epic"]);
    seed_ticket(&store, "on its own");
    let patch_ticket = |id: &str, on: bool| {
        let patch = ops::TicketPatch {
            auto_merge: Some(on),
            ..ops::TicketPatch::default()
        };
        ops::apply(
            &store,
            None,
            Op::UpdateTicket {
                id: TicketId(id.into()),
                patch,
            },
        )
        .unwrap();
    };

    patch_ticket("K-2", true);
    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(
        html.contains(">auto-merge</span>"),
        "a ticket flagged in its own right wears the plain badge: {html}"
    );
    assert!(!html.contains("auto-merge (epic)"), "nothing is inherited yet: {html}");

    let patch = ops::EpicPatch {
        auto_merge: Some(true),
        ..ops::EpicPatch::default()
    };
    ops::apply(
        &store,
        None,
        Op::UpdateEpic {
            id: EpicId("EP-1".into()),
            patch,
        },
    )
    .unwrap();
    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(
        html.contains(">auto-merge (epic)</span>"),
        "K-1 never set the flag, so the epic gets the credit: {html}"
    );
    assert!(
        !store.read_board().unwrap().tickets[0].auto_merge,
        "and the epic's grant never wrote itself onto the ticket"
    );

    let html = body_text(router.oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(
        html.contains("Auto-merge (epic)</button>"),
        "the pane's button says where the grant lives: {html}"
    );
    assert!(
        html.contains("still auto-merges — switch it off on the epic instead"),
        "and its confirm says so too: {html}"
    );
}

/// The edit form has no auto-merge control, and `update_ticket` leaves `auto_merge: None` in its patch precisely so that
/// an unrelated save cannot quietly clear a dangerous flag. That `None` is the guarantee this test defends.
#[tokio::test]
async fn an_ordinary_edit_form_save_leaves_auto_merge_alone() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "flagged");
    router.clone().oneshot(post("/ui/ticket/K-1/auto-merge", 1, "")).await.unwrap();
    assert!(store.read_board().unwrap().tickets[0].auto_merge, "precondition: the flag is on");

    let version = store.read_board().unwrap().version;
    let form = "title=flagged+and+renamed&body=&epic=&labels=&depends_on=&model=&effort=";
    assert_eq!(
        router.oneshot(post("/ui/ticket/K-1", version, form)).await.unwrap().status(),
        StatusCode::OK
    );

    let board = store.read_board().unwrap();
    assert_eq!(board.tickets[0].title, "flagged and renamed", "the save landed");
    assert!(
        board.tickets[0].auto_merge,
        "and it left the one field it carries no control for untouched"
    );
}

#[tokio::test]
async fn the_epic_auto_merge_confirm_counts_the_tickets_the_grant_reaches() {
    let (_dir, router, store) = test_app();
    seed_epic(&store, "Auth", &["one", "two"]);

    let html = body_text(router.clone().oneshot(get("/ui/epic/EP-1")).await.unwrap()).await;
    assert!(
        html.contains("Turn on auto-merge for EP-1 — Auth and its 2 tickets?"),
        "one click covers the list: {html}"
    );

    let version = store.read_board().unwrap().version;
    let res = router.oneshot(post("/ui/epic/EP-1/auto-merge", version, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        store.read_board().unwrap().epics[0].auto_merge,
        "the toggle flips the epic's own flag"
    );
    let html = body_text(res).await;
    assert!(
        html.contains(">auto-merge</span>"),
        "the refreshed epic pane wears the badge: {html}"
    );
    assert!(
        html.contains("Turn off auto-merge for EP-1 — Auth?"),
        "and the confirm has flipped with it: {html}"
    );
}

#[tokio::test]
async fn loopback_hardening_rejects_what_it_should() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "target");

    // Wrong Host (DNS rebinding shape) — refused even for reads.
    let req = Request::builder()
        .uri("/ui/board")
        .header(header::HOST, "evil.example:4747")
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.clone().oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);

    // Mutation without the custom header (cross-site form shape) — refused.
    let req = Request::builder()
        .method("POST")
        .uri("/ui/ticket/K-1/delete")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.clone().oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);

    // Mutation with a foreign Origin — refused even with the header present.
    let req = Request::builder()
        .method("POST")
        .uri("/ui/ticket/K-1/delete")
        .header(header::HOST, HOST)
        .header("x-board-version", "1")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.clone().oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);

    assert_eq!(store.read_board().unwrap().tickets.len(), 1, "nothing got through");
}

#[tokio::test]
async fn raw_markdown_is_plain_text_and_assets_are_embedded() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "with body");

    let res = router.clone().oneshot(get("/raw/ticket/K-1")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(body_text(res).await, "# Spec");

    let res = router.clone().oneshot(get("/assets/glue.js")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/javascript; charset=utf-8");
    assert!(
        body_text(res).await.contains("X-Board-Version"),
        "embedded glue.js must be the real one"
    );

    // The diff view's vendored assets ride along in the binary too.
    for asset in [
        "/assets/highlight.min.js",
        "/assets/diff.css",
        "/assets/github.min.css",
        "/assets/github-dark.min.css",
    ] {
        let res = router.clone().oneshot(get(asset)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{asset} must be embedded");
    }

    let res = router.oneshot(get("/assets/../Cargo.toml")).await.unwrap();
    assert_ne!(res.status(), StatusCode::OK, "no traversal");
}

#[tokio::test]
async fn detail_and_edit_panes_render_and_404_cleanly() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Detailed");

    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(html.contains("Detailed") && html.contains("/raw/ticket/K-1"), "{html}");

    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1/edit")).await.unwrap()).await;
    assert!(html.contains("# Spec"), "edit form shows the raw markdown: {html}");

    let res = router.oneshot(get("/ui/ticket/K-99")).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        res.headers()["hx-retarget"],
        "#toasts",
        "a missing ticket toasts instead of breaking the pane"
    );
}

/// Walk a seeded ticket to `review` carrying `branch`, the shape `pr::eligible` inspects.
fn to_review_with_branch(store: &Store, id: &str, branch: &str) {
    let id = TicketId(id.into());
    ops::apply(
        store,
        None,
        Op::Claim {
            id: id.clone(),
            agent: "claude".into(),
        },
    )
    .unwrap();
    ops::apply(
        store,
        None,
        Op::StampWorktree {
            id: id.clone(),
            branch: branch.into(),
            path: "/tmp/unused".into(),
        },
    )
    .unwrap();
    ops::apply(
        store,
        None,
        Op::MoveTicket {
            id,
            to: ColumnId::Review,
            position: None,
            owner: None,
            branch: None,
        },
    )
    .unwrap();
}

/// Walk a seeded ticket all the way to `done` carrying `branch` — the merged-badge shape.
fn to_done_with_branch(store: &Store, id: &str, branch: &str) {
    to_review_with_branch(store, id, branch);
    ops::apply(
        store,
        None,
        Op::MoveTicket {
            id: TicketId(id.into()),
            to: ColumnId::Done,
            position: None,
            owner: None,
            branch: None,
        },
    )
    .unwrap();
}

#[tokio::test]
async fn the_create_pr_button_tracks_eligibility_live() {
    // The store's parent is a real repository with the ticket's branch; the remote arrives mid-test.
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
            "-m",
            "seed",
        ],
    )
    .unwrap();
    git(repo, &["branch", "k-1/work"]).unwrap();
    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);

    seed_ticket(&store, "In review with branch");
    to_review_with_branch(&store, "K-1", "k-1/work");

    // Review + branch, but no remote: no button.
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(!html.contains("Create PR"), "{html}");

    // A remote added mid-session shows the button without a server restart.
    git(repo, &["remote", "add", "origin", "https://example.invalid/repo.git"]).unwrap();
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(html.contains("Create PR") && html.contains("/ui/ticket/K-1/create-pr"), "{html}");

    // A todo ticket never shows it, remote or not.
    seed_ticket(&store, "Still todo");
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-2")).await.unwrap()).await;
    assert!(!html.contains("Create PR"), "{html}");

    // Clicking it on the branchless todo ticket refuses with a toast, not a push.
    let res = router.clone().oneshot(post("/ui/ticket/K-2/create-pr", 5, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.headers()["hx-retarget"], "#toasts");
    let toast = body_text(res).await;
    assert!(toast.contains("not a review ticket with a branch"), "{toast}");

    // A done ticket has landed — the PR moment is over, no button however complete its data.
    git(repo, &["branch", "k-3/landed"]).unwrap();
    seed_ticket(&store, "Already landed");
    to_done_with_branch(&store, "K-3", "k-3/landed");
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-3")).await.unwrap()).await;
    assert!(!html.contains("Create PR"), "{html}");

    // Deleting the local branch (merged and cleaned up) hides the button again.
    git(repo, &["branch", "-D", "k-1/work"]).unwrap();
    let html = body_text(router.oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(!html.contains("Create PR"), "{html}");
}

#[tokio::test]
async fn the_view_diff_button_and_endpoint_work_without_a_remote() {
    // A real repo whose branch carries a change against main. No remote is ever added — a local diff needs none, which
    // is the whole point (Create PR is the button that needs one).
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let commit = |msg: &str| {
        let sign = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
        let args: Vec<&str> = sign.iter().chain(&["commit", "-q", "-m", msg]).copied().collect();
        git(repo, &args).unwrap();
    };
    git(repo, &["init", "-q", "-b", "main"]).unwrap();
    std::fs::write(repo.join("f.rs"), "fn main() {}\n").unwrap();
    git(repo, &["add", "f.rs"]).unwrap();
    commit("seed");
    git(repo, &["checkout", "-q", "-b", "k-1/work"]).unwrap();
    std::fs::write(repo.join("f.rs"), "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
    git(repo, &["add", "f.rs"]).unwrap();
    commit("work");
    git(repo, &["checkout", "-q", "main"]).unwrap();

    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);

    seed_ticket(&store, "In review with a diff");
    to_review_with_branch(&store, "K-1", "k-1/work");

    // The button shows on a review ticket with a local branch — no remote required (contrast Create PR).
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(html.contains("View diff") && html.contains("/ui/ticket/K-1/diff"), "{html}");

    // The endpoint renders the branch's own change against main.
    let res = router.clone().oneshot(get("/ui/ticket/K-1/diff")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let diff = body_text(res).await;
    assert!(
        diff.contains("f.rs") && diff.contains("println!"),
        "the diff names the changed file and its hunk: {diff}"
    );
    // File TOC (K-44): a nav listing files, a per-file anchor id, and the collapsible <details> wrapper.
    assert!(diff.contains("diff-toc"), "the diff has a file-list TOC: {diff}");
    assert!(
        diff.contains("id=\"f0\"") && diff.contains("href=\"#f0\""),
        "each file has an anchor the TOC links to: {diff}"
    );
    assert!(diff.contains("<details"), "each file is a collapsible <details>: {diff}");

    // Inline comments (K-46) anchor on these three attributes alone: the ticket, the file, and the line. Nothing reads
    // them back server-side, so this is the only place their absence would ever be noticed.
    assert!(
        diff.contains("data-ticket=\"K-1\""),
        "the diff names the ticket its comments belong to: {diff}"
    );
    assert!(
        diff.contains("data-path=\"f.rs\""),
        "each file carries its path for the comment reference: {diff}"
    );
    assert!(
        diff.contains("data-new=\"2\""),
        "added lines carry their new-file line number: {diff}"
    );
    assert!(
        diff.contains("data-old=\"1\""),
        "deleted lines carry their old-file line number: {diff}"
    );

    // The review pane is where the comments land, so it offers its own way into the diff and says which ticket it is.
    let review = body_text(router.clone().oneshot(get("/ui/ticket/K-1/review")).await.unwrap()).await;
    assert!(
        review.contains("data-ticket=\"K-1\""),
        "the verdict form names its ticket: {review}"
    );
    assert!(
        review.contains("View diff"),
        "the review pane offers the diff its comments are written in: {review}"
    );

    // A todo ticket has no branch: no button, and the endpoint refuses with a toast rather than an empty modal.
    seed_ticket(&store, "Still todo");
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-2")).await.unwrap()).await;
    assert!(!html.contains("View diff"), "{html}");
    let res = router.clone().oneshot(get("/ui/ticket/K-2/diff")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.headers()["hx-retarget"], "#toasts");

    // Deleting the local branch (merged and cleaned up) hides the button and fails the endpoint cleanly.
    git(repo, &["branch", "-D", "k-1/work"]).unwrap();
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(!html.contains("View diff"), "{html}");
    let res = router.oneshot(get("/ui/ticket/K-1/diff")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn done_tickets_all_show_whatever_their_branch_did() {
    // The store's parent is a real repository, so the git state the withdrawn merged surface used to read is really
    // there — and must now change nothing about the render.
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let commit = |msg: &str| {
        let sign = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
        let args: Vec<&str> = sign.iter().chain(&["commit", "--allow-empty", "-q", "-m", msg]).copied().collect();
        git(repo, &args).unwrap();
    };
    git(repo, &["init", "-q", "-b", "main"]).unwrap();
    commit("seed");
    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);

    // K-1's branch does not exist locally — the merged-and-deleted arm. K-2's branch carries an unmerged commit.
    seed_ticket(&store, "Merged and deleted");
    to_done_with_branch(&store, "K-1", "k-1/gone");
    git(repo, &["checkout", "-q", "-b", "k-2/alive"]).unwrap();
    commit("work");
    git(repo, &["checkout", "-q", "main"]).unwrap();
    seed_ticket(&store, "Branch still alive");
    to_done_with_branch(&store, "K-2", "k-2/alive");

    // Both are done, so both show: done is the record of what shipped, with no badge and no hidden-card hint.
    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(html.contains("Merged and deleted") && html.contains("Branch still alive"), "{html}");
    assert!(
        !html.contains("merged</span>") && !html.contains("#a855f7"),
        "no merged badge survives: {html}"
    );
    assert!(!html.contains("+1 merged"), "no hidden-card hint: {html}");
    assert!(html.contains(r#"data-draggable="true""#), "an unfiltered board still drags: {html}");

    // A bookmarked ?merged=1 is inert, not an error: serde ignores the unknown field.
    let stale = body_text(router.oneshot(get("/ui/board?merged=1")).await.unwrap()).await;
    assert_eq!(stale, html, "the stale parameter changes nothing");
}

#[tokio::test]
async fn the_review_column_renders_with_pr_and_branch_state_badges() {
    // A real repo so branch-existence answers; the review column sits between Doing and Done and its cards carry the
    // PR lifecycle badges plus the branch-gone flag.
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
    git(repo, &["checkout", "-q", "-b", "k-1/alive"]).unwrap();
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
            "work",
        ],
    )
    .unwrap();
    git(repo, &["checkout", "-q", "main"]).unwrap();
    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);

    seed_ticket(&store, "Open PR here");
    to_review_with_branch(&store, "K-1", "k-1/alive");
    ops::apply(
        &store,
        None,
        Op::SetPr {
            id: TicketId("K-1".into()),
            pr: Some(PrRef {
                number: 7,
                url: "https://github.com/x/y/pull/7".into(),
                state: PrState::Open,
                merged_commit: None,
            }),
        },
    )
    .unwrap();
    seed_ticket(&store, "Merged awaiting pull");
    to_review_with_branch(&store, "K-2", "k-2/pushed"); // never a local ref → also wears "branch gone"
    ops::apply(
        &store,
        None,
        Op::SetPr {
            id: TicketId("K-2".into()),
            pr: Some(PrRef {
                number: 8,
                url: "https://github.com/x/y/pull/8".into(),
                state: PrState::Merged,
                merged_commit: Some("0".repeat(40)),
            }),
        },
    )
    .unwrap();

    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    let (doing_at, review_at, done_at) = (
        html.find(">Doing<").unwrap(),
        html.find(">Review<").unwrap(),
        html.find(">Done<").unwrap(),
    );
    assert!(doing_at < review_at && review_at < done_at, "review sits between doing and done");
    assert!(html.contains(">PR #7</a>"), "{html}");
    assert!(html.contains("PR #8 merged — pull main"), "{html}");
    assert!(html.contains(">branch gone</span>"), "{html}");
    assert!(html.contains("k-1/alive"), "review cards show their branch: {html}");

    // The detail pane links the PR and offers Discard on review tickets.
    let html = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(
        html.contains(r#"href="https://github.com/x/y/pull/7""#) && html.contains("/ui/ticket/K-1/discard"),
        "{html}"
    );
}

#[tokio::test]
async fn discard_closes_the_ticket_and_keeps_dependents_blocked_on_the_board() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Doomed work");
    ops::apply(
        &store,
        None,
        Op::CreateTicket {
            title: "Blocked follow-up".into(),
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
    to_review_with_branch(&store, "K-1", "k-1/doomed");

    let res = router.clone().oneshot(post("/ui/ticket/K-1/discard", 5, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let pane = body_text(res).await;
    assert!(pane.contains(">discarded</span>"), "{pane}");

    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(html.contains(">discarded</span>") && html.contains(">blocked</span>"), "{html}");
    assert!(
        !html.contains(">merged</span>"),
        "no card wears a merged badge — the surface is gone: {html}"
    );

    // Discarding anything not in review refuses with a toast.
    let res = router.oneshot(post("/ui/ticket/K-2/discard", 6, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn dragging_a_card_to_review_closes_it_out() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Dragged along");
    ops::apply(
        &store,
        None,
        Op::Claim {
            id: TicketId("K-1".into()),
            agent: "claude".into(),
        },
    )
    .unwrap();

    let res = router
        .oneshot(post("/ui/ticket/K-1/move", 2, "to=review&position=0"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let board = store.read_board().unwrap();
    assert!(matches!(
        board.tickets[0].column,
        claude_kanban::store::model::Column::Review { .. }
    ));
    assert!(store.read_claims().unwrap().is_empty(), "entering review drops the claim");
}

/// The browser is the other way a ticket enters review, and a card dragged there by hand is *more* likely to be merged
/// by hand straight afterwards — so the drop has to arm the landing proof exactly as the MCP close-out does.
#[tokio::test]
async fn dropping_a_card_into_review_observes_its_branch_tip() {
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
    git(repo, &["branch", "k-1/dragged"]).unwrap();
    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);

    seed_ticket(&store, "Dragged to review");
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
        Op::StampWorktree {
            id: TicketId("K-1".into()),
            branch: "k-1/dragged".into(),
            path: "/tmp/unused".into(),
        },
    )
    .unwrap();

    let res = router
        .oneshot(post("/ui/ticket/K-1/move", 3, "to=review&position=0"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let tip = git(repo, &["rev-parse", "k-1/dragged"]).unwrap();
    assert_eq!(store.read_land_state().unwrap().get("k-1/dragged"), Some(&tip));
}

#[tokio::test]
async fn done_cards_carry_no_merged_badge() {
    // An external ticket's branch is whatever the delegate created on the far side and never existed locally — the
    // shape that most tempted the withdrawn badge into guessing. Done cards now say nothing about merge state at all.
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
    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    let router = router_for(&store);

    seed_ticket(&store, "Delegated elsewhere");
    ops::apply(
        &store,
        None,
        Op::BindExternal {
            id: TicketId("K-1".into()),
            external: Some(External::github_issue(42)),
        },
    )
    .unwrap();
    // The daemon's branch name lands on the column by hand-edit shape: no local branch of that name exists.
    store
        .mutate(None, |board, _| {
            board.tickets[0].column = claude_kanban::store::model::Column::Done {
                branch: Some("myrepo-issue0042".into()),
                completed_at: chrono::Utc::now(),
                discarded: false,
            };
            Ok::<_, claude_kanban::store::StoreError>(())
        })
        .unwrap();

    let html = body_text(router.oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(html.contains("Delegated elsewhere"), "{html}");
    assert!(!html.contains(">merged</span>") && !html.contains("+1 merged"), "{html}");
}

#[tokio::test]
async fn a_flagged_delegated_ticket_wears_the_minesweeper_warning() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "delegated and stuck");
    ops::apply(
        &store,
        None,
        Op::Claim {
            id: TicketId("K-1".into()),
            agent: "minesweeper".into(),
        },
    )
    .unwrap();
    let flagged = External {
        flag: Some("minesweeperFailed".into()),
        ..External::github_issue(42)
    };
    ops::apply(
        &store,
        None,
        Op::BindExternal {
            id: TicketId("K-1".into()),
            external: Some(flagged),
        },
    )
    .unwrap();

    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(html.contains("⚠ minesweeperFailed"), "the card wears the flag: {html}");
    let html = body_text(router.oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(html.contains("⚠ minesweeperFailed"), "and so does the detail pane: {html}");
}

#[tokio::test]
async fn a_done_ticket_outside_a_git_repo_renders_with_no_pr_button() {
    // The plain temp store is not a git repository — eligibility must answer false, never error the pane.
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Done, repo-less");
    to_done_with_branch(&store, "K-1", "k-1/work");

    let res = router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(!html.contains("Create PR"), "{html}");

    // And the POST refuses with a 422 toast rather than pushing from nowhere.
    let res = router.oneshot(post("/ui/ticket/K-1/create-pr", 3, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.headers()["hx-retarget"], "#toasts");
}

#[tokio::test]
async fn the_default_port_hunts_but_an_explicit_port_fails_loudly() {
    use claude_kanban::server::{Bound, bind_listener};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join(".kanban"));
    store.init().unwrap();

    // Another project holds the would-be default port.
    let stranger = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let taken = stranger.local_addr().unwrap().port();

    // No explicit choice and no serve.pid → hunt to a free port…
    let Bound::Listener(listener) = bind_listener(&store, None, taken).await.unwrap() else {
        panic!("without a live serve.pid the default must hunt, not report a running serve");
    };
    let port = listener.local_addr().unwrap().port();
    assert_ne!(port, taken);

    // …and the hunted port genuinely serves: a real socket, a real request.
    let (refresh, _) = tokio::sync::broadcast::channel(4);
    let app = Arc::new(App {
        store: store.clone(),
        assets_dir: None,
        allowed_hosts: vec![format!("127.0.0.1:{port}")],
        allowed_origins: vec![format!("http://127.0.0.1:{port}")],
        title: "test".into(),
        ui_owner: "tester".into(),
        refresh,
        shutdown: tokio_util::sync::CancellationToken::new(),
    });
    tokio::spawn(async move { axum::serve(listener, router(app)).await });
    let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    conn.write_all(format!("GET /ui/board HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    conn.read_to_string(&mut response).await.unwrap();
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the hunted port must answer /ui/board: {response}"
    );

    // An explicit port that is taken stays a loud failure, hinting at the live serve the pid file names.
    std::fs::write(
        store.dir().join("serve.pid"),
        format!(r#"{{"pid": {}, "port": {port}}}"#, std::process::id()),
    )
    .unwrap();
    let err = bind_listener(&store, Some(taken), taken).await.unwrap_err();
    assert!(format!("{err:#}").contains("already seems to be running"), "{err:#}");

    // The default port taken while *this* store's serve.pid names a live process → report it, don't duplicate.
    let Bound::AlreadyServed { pid, port: reported } = bind_listener(&store, None, taken).await.unwrap() else {
        panic!("a live serve.pid must be reported, not duplicated");
    };
    assert_eq!((pid, reported), (std::process::id(), port));

    // Even when the default port is free (port 0 always binds), a live serve.pid still prevents a duplicate server.
    let Bound::AlreadyServed { pid, port: reported } = bind_listener(&store, None, 0).await.unwrap() else {
        panic!("a live serve.pid must be reported even when the default port is free");
    };
    assert_eq!((pid, reported), (std::process::id(), port));

    // A dead pid is a stale file: hunt again instead of refusing to serve.
    std::fs::write(store.dir().join("serve.pid"), r#"{"pid": 4009999999, "port": 4747}"#).unwrap();
    assert!(matches!(bind_listener(&store, None, taken).await.unwrap(), Bound::Listener(_)));
}

#[tokio::test]
async fn the_settings_pane_round_trips_the_config_and_refuses_garbage() {
    let (_dir, router, store) = test_app();

    // GET shows what init seeded — main_branch pinned, poll_interval 60.
    let html = body_text(router.clone().oneshot(get("/ui/settings")).await.unwrap()).await;
    assert!(html.contains(r#"name="main_branch" value="main""#), "{html}");
    assert!(html.contains(r#"name="poll_interval" value="60""#), "{html}");
    assert!(html.contains("/ui/settings"), "{html}");

    // POST writes the whole file; the re-rendered pane confirms and carries the new values.
    let form = "main_branch=trunk&poll_interval=0&max_workers=3&idle_time=&worktree_root=%2Fdata%2Fwt&copy_to_worktrees=.env%0Acerts%2Flocal.pem&port=\
                &minesweeper=on&minesweeper_label=tryFix&minesweeper_flag_labels=minesweeperFailed%2C+broken\
                &models=opus%0Avenice%2Fzai-org-glm-5-2\
                &implement_model=venice%2Fdeepseek-v4-flash&refine_model=+venice%2Fz-ai-glm-5-3+";
    let res = router.clone().oneshot(post("/ui/settings", 1, form)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(html.contains("Saved") && html.contains(r#"value="trunk""#), "{html}");

    let config = claude_kanban::config::Config::load(store.dir()).unwrap();
    assert_eq!(config.main_branch.as_deref(), Some("trunk"));
    assert_eq!(config.poll_interval, Some(0), "0 is stored verbatim — it is the off switch");
    assert_eq!(config.max_workers(), 3);
    assert_eq!(config.idle_time(), 300, "cleared field falls back to the default");
    assert_eq!(config.copy_to_worktrees, vec![".env", "certs/local.pem"]);
    assert!(config.port.is_none(), "empty port stays 'nobody chose'");
    assert!(config.minesweeper(), "the checkbox posted 'on'");
    assert_eq!(config.minesweeper_label(), "tryFix");
    assert_eq!(
        config.minesweeper_flag_labels(),
        vec!["minesweeperFailed", "broken"],
        "comma-separated input splits"
    );
    assert_eq!(
        config.models,
        vec!["opus", "venice/zai-org-glm-5-2"],
        "newline-separated textarea splits"
    );
    assert_eq!(config.implement_model(), Some("venice/deepseek-v4-flash".to_owned()));
    assert_eq!(
        config.refine_model(),
        Some("venice/z-ai-glm-5-3".to_owned()),
        "surrounding whitespace is trimmed"
    );

    // A non-numeric number is a 422 toast and the file stays as-saved.
    let res = router.clone().oneshot(post("/ui/settings", 2, "max_workers=lots")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.headers()["hx-retarget"], "#toasts");
    assert_eq!(
        claude_kanban::config::Config::load(store.dir()).unwrap().max_workers(),
        3,
        "bad input must not clobber the file"
    );

    // A form without the checkbox (unchecked boxes post nothing) turns delegation back off — and the whole-file save
    // means an emptied models textarea clears the list back to the defaults.
    let res = router
        .clone()
        .oneshot(post("/ui/settings", 3, "minesweeper_label=autofix"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let config = claude_kanban::config::Config::load(store.dir()).unwrap();
    assert!(!config.minesweeper(), "unchecked box means off");
    assert!(config.models.is_empty(), "an omitted models field clears the list");
    assert_eq!(config.implement_model(), None, "an omitted role default clears it back to inherit");
    assert_eq!(config.refine_model(), None);

    // The guard covers settings like every mutation: no version header, no write.
    let req = Request::builder()
        .method("POST")
        .uri("/ui/settings")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_model_datalists_follow_the_configured_vocabulary() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "needs a model");

    // Unconfigured board: the Claude aliases, with the first as placeholder.
    let html = body_text(router.clone().oneshot(get("/")).await.unwrap()).await;
    assert!(html.contains(r#"<option value="sonnet">"#), "{html}");
    assert!(html.contains(r#"placeholder="opus""#), "{html}");

    // A configured list replaces them — create form and edit fragment alike, no restart.
    store
        .write_config(&claude_kanban::config::Config {
            models: vec!["venice/zai-org-glm-5-2".into()],
            ..Default::default()
        })
        .unwrap();
    let html = body_text(router.clone().oneshot(get("/")).await.unwrap()).await;
    assert!(
        html.contains(r#"<option value="venice/zai-org-glm-5-2">"#) && !html.contains(r#"<option value="sonnet">"#),
        "{html}"
    );
    assert!(html.contains(r#"placeholder="venice/zai-org-glm-5-2""#), "{html}");
    let html = body_text(router.oneshot(get("/ui/ticket/K-1/edit")).await.unwrap()).await;
    assert!(
        html.contains(r#"<option value="venice/zai-org-glm-5-2">"#) && !html.contains(r#"<option value="sonnet">"#),
        "{html}"
    );
}

#[tokio::test]
async fn the_header_carries_the_settings_gear() {
    let (_dir, router, _store) = test_app();
    let html = body_text(router.oneshot(get("/")).await.unwrap()).await;
    assert!(html.contains(r#"hx-get="/ui/settings""#), "{html}");
}

#[tokio::test]
async fn the_poller_lands_merged_review_tickets_and_stops_on_shutdown() {
    // A real repo whose review ticket's branch has already merged into main: the poller's startup sweep lands it, the
    // file watcher broadcasts the write (serve never signals its own writes in-process), and cancellation ends the task.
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
    git(repo, &["branch", "k-1/work"]).unwrap(); // at main's tip: already an ancestor, i.e. merged
    let store = Store::at(repo.join(".kanban"));
    store.init().unwrap();
    seed_ticket(&store, "waiting to land");
    to_review_with_branch(&store, "K-1", "k-1/work");

    let shutdown = tokio_util::sync::CancellationToken::new();
    let refresh = claude_kanban::server::sse::spawn_watcher(store.clone(), shutdown.clone()).unwrap();
    let mut rx = refresh.subscribe();
    let poller = claude_kanban::server::spawn_poller(store.clone(), shutdown.clone(), Some(std::time::Duration::from_millis(10)));

    let version = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
        .await
        .expect("the landing must reach the SSE channel")
        .unwrap();
    assert!(version > 0);
    let board = store.read_board().unwrap();
    assert!(
        matches!(
            board.tickets[0].column,
            claude_kanban::store::model::Column::Done { discarded: false, .. }
        ),
        "the poller's sweep lands the merged ticket"
    );

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(5), poller)
        .await
        .expect("cancellation must end the poller")
        .unwrap();
}

#[tokio::test]
async fn the_file_watcher_broadcasts_on_store_writes() {
    let (_dir, _router, store) = test_app();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let refresh = claude_kanban::server::sse::spawn_watcher(store.clone(), shutdown.clone()).unwrap();
    let mut rx = refresh.subscribe();

    seed_ticket(&store, "triggers an event");
    let version = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("watcher must notice the write")
        .unwrap();
    assert_eq!(version, 1);
    shutdown.cancel();
}

/// Seed a ticket carrying its own `auto_merge` answer.
fn seed_auto_merging(store: &Store, title: &str, auto_merge: bool) {
    ops::apply(
        store,
        None,
        Op::CreateTicket {
            title: title.into(),
            body: String::new(),
            epic: None,
            labels: vec![],
            depends_on: vec![],
            status: Status::Ready,
            model: None,
            effort: None,
            auto_merge,
        },
    )
    .unwrap();
}

#[tokio::test]
async fn the_auto_merge_filter_splits_the_board_both_ways() {
    let (_dir, router, store) = test_app();
    seed_auto_merging(&store, "Merges itself", true);
    seed_auto_merging(&store, "Waits for a user", false);

    let html = body_text(router.clone().oneshot(get("/ui/board?q=auto-merge:true")).await.unwrap()).await;
    assert!(html.contains("Merges itself"), "the flagged card must survive: {html}");
    assert!(!html.contains("Waits for a user"), "an unflagged card must go: {html}");

    let html = body_text(router.oneshot(get("/ui/board?q=auto-merge:false")).await.unwrap()).await;
    assert!(
        html.contains("Waits for a user"),
        "false selects the rest, rather than nothing: {html}"
    );
    assert!(!html.contains("Merges itself"), "and only the rest: {html}");
}

/// The filter reads the derived flag, so an epic's permission reaches the tickets filed under it.
#[tokio::test]
async fn auto_merge_true_finds_a_ticket_that_inherits_the_flag_from_its_epic() {
    let (_dir, router, store) = test_app();
    let created = ops::apply(
        &store,
        None,
        Op::CreateEpic {
            title: "Chores".into(),
            color: None,
            body: String::new(),
            status: Status::Ready,
            auto_merge: true,
        },
    )
    .unwrap();
    let epic = EpicId(created.created_ids[0].clone());
    let id = TicketId(seed_ticket(&store, "Inherits from its epic"));
    let patch = ops::TicketPatch {
        epic: Some(Some(epic)),
        ..ops::TicketPatch::default()
    };
    ops::apply(&store, None, Op::UpdateTicket { id: id.clone(), patch }).unwrap();
    seed_auto_merging(&store, "Filed under nothing", false);

    let html = body_text(router.oneshot(get("/ui/board?q=auto-merge:true")).await.unwrap()).await;
    assert!(
        html.contains("Inherits from its epic"),
        "the epic's flag must reach its ticket: {html}"
    );
    assert!(
        !store.read_board().unwrap().ticket(&id).unwrap().auto_merge,
        "though the ticket's own flag stays false"
    );
    assert!(
        !html.contains("Filed under nothing"),
        "a ticket under no epic keeps its own answer: {html}"
    );
}

// ---- in-app documentation viewer -------------------------------------------------------------------------------------

mod docs_ui {
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::{HOST, body_text, get, test_app};

    /// The three seed docs shipped under `docs/`. Kept as a shared expectation so a fourth file added later fails the
    /// TOC test loudly rather than being silently omitted.
    const SEED_TITLES: &[&str] = &["Getting started", "Workflow", "Search syntax"];

    #[tokio::test]
    async fn shell_renders_toc_with_every_seeded_entry() {
        let (_dir, router, _store) = test_app();
        let html = body_text(router.oneshot(get("/docs")).await.unwrap()).await;

        for title in SEED_TITLES {
            assert!(html.contains(title), "the TOC must list {title}: {html}");
        }
        // Alphabetically first is antigravity.md — its article is primed for glue.js to render.
        assert!(
            html.contains("Using the board with Antigravity (agy)"),
            "the TOC must list the Antigravity guide: {html}"
        );
        assert!(
            html.contains(r#"data-md-src="/raw/docs/antigravity.md""#),
            "the leading entry's article must be primed: {html}"
        );
        // The dialog closes via a form method="dialog" button, the same shape the diff modal uses.
        assert!(html.contains(r#"method="dialog""#), "the pane must offer a close button: {html}");
    }

    #[tokio::test]
    async fn page_returns_article_fragment_without_inlining_the_markdown() {
        let (_dir, router, _store) = test_app();
        let html = body_text(router.oneshot(get("/docs/page/getting-started.md")).await.unwrap()).await;

        assert!(html.contains(r#"data-md-src="/raw/docs/getting-started.md""#), "{html}");
        assert!(html.contains("prose"), "the article carries the prose class for typography: {html}");
        // The whole point of client-side rendering is that the server never emits the markdown text — a smoke check.
        assert!(
            !html.contains("# Getting started"),
            "the H1 belongs to the client-side render, not the fragment: {html}"
        );
    }

    #[tokio::test]
    async fn page_404s_on_missing_file() {
        let (_dir, router, _store) = test_app();
        let res = router.oneshot(get("/docs/page/does-not-exist.md")).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn page_rejects_path_traversal() {
        let (_dir, router, _store) = test_app();
        // Percent-encoded traversal.
        let res = router.clone().oneshot(get("/docs/page/..%2FCargo.toml")).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "traversal is a 404, not a read: {res:?}");
        // A nested key would evade `DocsEmbed::get` for a top-level file — the guard catches it.
        let res = router.oneshot(get("/docs/page/foo/bar")).await.unwrap();
        // Axum's matchit rejects the nested path against `/docs/page/{name}` (a single segment), so this may 404 at
        // the routing layer rather than the handler — either way, nothing is served.
        assert!(
            matches!(res.status(), StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED),
            "unexpected {}",
            res.status()
        );
    }

    #[tokio::test]
    async fn raw_serves_markdown_bytes() {
        let (_dir, router, _store) = test_app();
        let res = router.oneshot(get("/raw/docs/getting-started.md")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let ct = res.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap().to_owned();
        assert_eq!(ct, "text/plain; charset=utf-8");
        let body = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(
            body.starts_with("# Getting started"),
            "the raw endpoint returns markdown untouched: {body:.80}"
        );
    }

    #[tokio::test]
    async fn raw_404s_on_missing_or_traversal() {
        let (_dir, router, _store) = test_app();
        for path in ["/raw/docs/nope.md", "/raw/docs/..%2FCargo.toml"] {
            let res = router.clone().oneshot(get(path)).await.unwrap();
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path} must 404");
        }
    }

    #[tokio::test]
    async fn asset_serves_svg_from_docs_assets() {
        let (_dir, router, _store) = test_app();
        let res = router.oneshot(get("/docs/assets/logo.svg")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let ct = res.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap().to_owned();
        assert_eq!(ct, "image/svg+xml");
    }

    #[tokio::test]
    async fn asset_404s_on_traversal() {
        let (_dir, router, _store) = test_app();
        let res = router.oneshot(get("/docs/assets/..%2FCargo.toml")).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn docs_routes_require_the_host_header() {
        let (_dir, router, _store) = test_app();
        // Same middleware guards every route; one 403 is enough to prove docs isn't wired around it.
        let req = Request::builder()
            .uri("/docs")
            .header(header::HOST, "evil.example")
            .body(Body::empty())
            .unwrap();
        let res = router.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        // Silence the unused-constant warning that would fire for a module with no other reference to HOST.
        let _ = HOST;
    }
}

// ---- the review pane ----------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_review_pane_renders_for_a_review_ticket_and_not_otherwise() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Code complete");
    seed_ticket(&store, "Not started");
    to_review_with_branch(&store, "K-1", "k-1/done-ish");

    let res = router.clone().oneshot(get("/ui/ticket/K-1/review")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let pane = body_text(res).await;
    assert!(
        pane.contains("Request changes") && pane.contains("Accept") && pane.contains("Discard"),
        "{pane}"
    );
    assert!(pane.contains(r#"name="comment""#), "the verdicts share one comment box: {pane}");
    assert!(
        pane.contains("k-1/done-ish"),
        "the reviewer needs to know which branch they are judging: {pane}"
    );

    // The detail pane offers the tab only for a review ticket.
    let detail = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(
        detail.contains("/ui/ticket/K-1/review"),
        "a review ticket's pane links its verdict view: {detail}"
    );
    let todo = body_text(router.clone().oneshot(get("/ui/ticket/K-2")).await.unwrap()).await;
    assert!(
        !todo.contains("/ui/ticket/K-2/review"),
        "a todo ticket has nothing to review: {todo}"
    );

    // And a todo ticket's pane is refused outright rather than rendered empty.
    let res = router.oneshot(get("/ui/ticket/K-2/review")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// Both panes lead with what you came to press. A card's body, its dependency list and its progress log all grow
/// without bound, and the actions used to sit under all of it — so the longer a ticket had been worked, the further you
/// had to scroll to act on it. Accept loses its confirm in the same breath: it is permission for a work loop to land
/// the branch, withdrawable right up until the landing happens, so a dialog in front of the pane's headline verdict
/// bought a second click and nothing else. Discard, the one that cannot be taken back, keeps its.
#[tokio::test]
async fn the_panes_put_their_actions_above_the_reading_matter() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Long-running");
    to_review_with_branch(&store, "K-1", "k-1/long");
    ops::apply(
        &store,
        None,
        Op::AddNote {
            id: TicketId("K-1".into()),
            text: "a note from the worker".into(),
            author: None,
        },
    )
    .unwrap();

    let detail = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    let switch = detail.find("/ui/ticket/K-1/review").expect("the view switch");
    let actions = detail.find("/ui/ticket/K-1/edit").expect("the action row");
    let log = detail.find("a note from the worker").expect("the progress log");
    assert!(
        switch < actions && actions < log,
        "the detail pane's actions sit under the switch, above the log: {detail}"
    );

    let pane = body_text(router.oneshot(get("/ui/ticket/K-1/review")).await.unwrap()).await;
    let accept = pane.find("/ui/ticket/K-1/review/accept").expect("Accept");
    let discard = pane.find("/ui/ticket/K-1/discard").expect("Discard");
    assert!(
        accept < pane.find("k-1/long").expect("the branch"),
        "the verdicts lead the review pane: {pane}"
    );
    assert!(
        !pane[accept..discard].contains("hx-confirm"),
        "neither reversible verdict asks twice: {pane}"
    );
    assert!(pane[discard..].contains("hx-confirm"), "the irreversible one still does: {pane}");
}

/// A delegated ticket's verdict belongs on its issue: no tab, no pane, and the op behind the middle button refuses it.
#[tokio::test]
async fn an_external_review_ticket_gets_no_review_pane() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Delegated");
    to_review_with_branch(&store, "K-1", "k-1/elsewhere");
    ops::apply(
        &store,
        None,
        Op::BindExternal {
            id: TicketId("K-1".into()),
            external: Some(External::github_issue(4)),
        },
    )
    .unwrap();

    let detail = body_text(router.clone().oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    assert!(
        !detail.contains("/ui/ticket/K-1/review"),
        "no verdict tab on delegated work: {detail}"
    );

    let res = router.oneshot(get("/ui/ticket/K-1/review")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn request_changes_sends_the_card_back_to_doing_with_the_comment_as_a_note() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Needs another pass");
    to_review_with_branch(&store, "K-1", "k-1/again");

    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/review/changes", 4, "comment=the+naming+is+off"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let pane = body_text(res).await;
    assert!(
        pane.contains(">changes requested</span>"),
        "the pane badges the outstanding feedback: {pane}"
    );

    let board = store.read_board().unwrap();
    let t = board.ticket(&TicketId("K-1".into())).unwrap();
    assert_eq!(t.column.id(), ColumnId::Doing);
    assert!(t.changes_requested);
    assert_eq!(t.notes.last().unwrap().text, "changes requested: the naming is off");
    assert_eq!(
        t.notes.last().unwrap().author.as_deref(),
        Some("tester"),
        "the browser user owns the verdict"
    );

    // The card wears it too, so an unclaimed doing card waiting for rework reads differently from an unstarted one.
    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(html.contains(">changes requested</span>"), "{html}");

    // Blank feedback is refused — a send-back with no spec for the next round is useless.
    seed_ticket(&store, "Second");
    to_review_with_branch(&store, "K-2", "k-2/x");
    let version = store.read_board().unwrap().version;
    let res = router
        .oneshot(post("/ui/ticket/K-2/review/changes", version, "comment=+++"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// Accept is **permission to land**, not the landing. The card must stay in review, and — the assertion that inverted
/// when this design replaced the closes-it-immediately one — its dependents must stay blocked. Unblocking on a user's
/// word alone was the hazard the old Accept carried; now nothing unblocks until the code is provably in main.
#[tokio::test]
async fn accept_arms_the_landing_and_leaves_the_card_in_review() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Good enough");
    ops::apply(
        &store,
        None,
        Op::CreateTicket {
            title: "Waits on it".into(),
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
    to_review_with_branch(&store, "K-1", "k-1/good");

    let version = store.read_board().unwrap().version;
    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/review/accept", version, "comment=ship+it"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let pane = body_text(res).await;
    assert!(
        pane.contains("Accepted and waiting to land"),
        "the answer is the review pane, saying what it waits for: {pane}"
    );

    let board = store.read_board().unwrap();
    let t = board.ticket(&TicketId("K-1".into())).unwrap();
    assert_eq!(
        t.column.id(),
        ColumnId::Review,
        "accepting never moves the card — done still means landed"
    );
    assert!(t.accepted);
    assert!(!t.landing_blocked);
    // The comment is review, not progress: it rides on the verdict entry of the review log and stays out of the notes.
    let last = t.review.last().unwrap();
    assert!(
        matches!(&last.kind, ReviewKind::Verdict { verdict: Verdict::Accept, text } if text == "ship it"),
        "{:?}",
        t.review
    );
    assert_eq!(last.author, "tester");
    assert!(t.notes.iter().all(|n| n.text != "ship it"), "{:?}", t.notes);
    assert!(
        t.notes.iter().any(|n| n.text.contains("accepted by tester")),
        "the verdict itself is on the record: {:?}",
        t.notes
    );

    // The old hazard, gone: a dependent waits for the code to actually reach main, not for a reviewer's opinion.
    assert!(claude_kanban::store::derive::blocked(
        board.ticket(&TicketId("K-2".into())).unwrap(),
        &board
    ));

    // And the card now advertises itself for landing.
    let html = body_text(router.oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(html.contains("✓ accepted"), "{html}");
}

/// The work loop's whole view of an accepted ticket: `kanban_next` hands it over as `land`, the marker is an interlock,
/// and a blocked landing takes it back out of reach until a user acts.
#[tokio::test]
async fn an_accepted_ticket_is_offered_for_landing_until_it_is_taken_or_blocked() {
    let (_dir, _router, store) = test_app();
    seed_ticket(&store, "Cleared to land");
    to_review_with_branch(&store, "K-1", "k-1/land");
    let id = TicketId("K-1".into());

    let next = |store: &Store| {
        let (board, claims) = (store.read_board().unwrap(), store.read_claims().unwrap());
        claude_kanban::store::derive::next_ticket(&board, &claims).map(|t| t.id.clone())
    };
    assert_eq!(next(&store), None, "an unaccepted review ticket is nobody's to land");

    ops::apply(
        &store,
        None,
        Op::AcceptReview {
            id: id.clone(),
            by: "tester".into(),
            review: VerdictReview::default(),
        },
    )
    .unwrap();
    assert_eq!(next(&store), Some(id.clone()), "accepted: the loop's first duty");

    ops::apply(
        &store,
        None,
        Op::StartLanding {
            id: id.clone(),
            agent: "claude".into(),
        },
    )
    .unwrap();
    assert_eq!(next(&store), None, "in flight: a second loop is not handed the same branch");

    ops::apply(
        &store,
        None,
        Op::BlockLanding {
            id: id.clone(),
            reason: "conflicts in src/a.rs".into(),
        },
    )
    .unwrap();
    assert_eq!(next(&store), None, "blocked: retrying the same conflict forever helps nobody");
    let note = store.read_board().unwrap().ticket(&id).unwrap().notes.last().unwrap().text.clone();
    assert_eq!(
        note, "landing blocked: conflicts in src/a.rs",
        "the user is told exactly where to look"
    );

    // Only the user puts it back — and accepting again is that act.
    ops::apply(
        &store,
        None,
        Op::AcceptReview {
            id: id.clone(),
            by: "tester".into(),
            review: VerdictReview::default(),
        },
    )
    .unwrap();
    assert_eq!(next(&store), Some(id));
}

/// The two states the board has to make visible: a landing under way, and one that gave up.
#[tokio::test]
async fn the_board_shows_a_landing_in_flight_and_a_blocked_one() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Landing now");
    seed_ticket(&store, "Landing refused");
    to_review_with_branch(&store, "K-1", "k-1/now");
    to_review_with_branch(&store, "K-2", "k-2/refused");
    for id in ["K-1", "K-2"] {
        ops::apply(
            &store,
            None,
            Op::AcceptReview {
                id: TicketId(id.into()),
                by: "tester".into(),
                review: VerdictReview::default(),
            },
        )
        .unwrap();
    }
    ops::apply(
        &store,
        None,
        Op::StartLanding {
            id: TicketId("K-1".into()),
            agent: "claude".into(),
        },
    )
    .unwrap();
    ops::apply(
        &store,
        None,
        Op::BlockLanding {
            id: TicketId("K-2".into()),
            reason: "conflicts in Cargo.toml".into(),
        },
    )
    .unwrap();

    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(
        html.contains("claude is landing this"),
        "an in-flight landing is visible, not idle-looking: {html}"
    );
    assert!(
        !html.contains("claude is working on this"),
        "…but it is not ownership — a review ticket has no owner: {html}"
    );
    assert!(html.contains("⚠ landing blocked"), "{html}");
    assert!(html.contains("#ef4444"), "a blocked landing shades the card red: {html}");

    // The review pane leads with the danger and offers the retry wording.
    let pane = body_text(router.oneshot(get("/ui/ticket/K-2/review")).await.unwrap()).await;
    assert!(pane.contains("A landing attempt could not finish"), "{pane}");
    assert!(pane.contains("Accept again"), "the button says what pressing it now means: {pane}");
}

#[tokio::test]
async fn discard_folds_the_reviewers_comment_into_the_reason() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Superseded");
    to_review_with_branch(&store, "K-1", "k-1/gone");

    let version = store.read_board().unwrap().version;
    let res = router
        .oneshot(post("/ui/ticket/K-1/discard", version, "comment=replaced+by+K-9"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let board = store.read_board().unwrap();
    let note = board.ticket(&TicketId("K-1".into())).unwrap().notes.last().unwrap().text.clone();
    assert_eq!(note, "discarded from the board by tester: replaced by K-9");
}

/// Percent-encode a form value the way a browser would, so a JSON `inline` field survives the form body.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Inline diff comments arrive as a JSON field beside the comment box and become entries of their own on the review
/// log, ahead of the verdict that carried them. With the box empty they are also the `changes requested:` feedback —
/// the bullets glue.js used to write into the box are now composed server-side.
#[tokio::test]
async fn a_verdict_files_inline_comments_as_review_entries() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Needs a nudge");
    to_review_with_branch(&store, "K-1", "k-1/nudge");

    let inline = r#"[{"path":"src/a.rs","line":7,"text":"nit"},{"path":"src/a.rs","line":3,"side":"old","text":"why gone?"}]"#;
    let version = store.read_board().unwrap().version;
    let form = format!("comment=&inline={}", enc(inline));
    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/review/changes", version, &form))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let board = store.read_board().unwrap();
    let t = board.ticket(&TicketId("K-1".into())).unwrap();
    assert_eq!(t.column.id(), ColumnId::Doing);
    assert_eq!(
        t.notes.last().unwrap().text,
        "changes requested: - src/a.rs:7 — nit\n- src/a.rs:3 (old line) — why gone?"
    );
    let kinds: Vec<&ReviewKind> = t.review.iter().map(|e| &e.kind).collect();
    assert_eq!(kinds.len(), 3, "{:?}", t.review);
    assert!(matches!(kinds[0], ReviewKind::Inline { path, line: 7, text, .. } if path == "src/a.rs" && text == "nit"));
    assert!(matches!(kinds[1], ReviewKind::Inline { line: 3, .. }));
    assert!(matches!(
        kinds[2],
        ReviewKind::Verdict {
            verdict: Verdict::RequestChanges,
            ..
        }
    ));
    assert!(t.review.iter().all(|e| e.author == "tester"));

    // Malformed JSON in the field is a 422 toast, not a silent drop.
    let version = board.version;
    let res = router
        .oneshot(post(
            "/ui/ticket/K-1/review/accept",
            version,
            &format!("inline={}", enc("[not json")),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// Add to review files the box and the inline comments with no verdict; the log partial serves on its own for the
/// pane's live refresh; and the detail pane keeps showing the log after the card lands, apart from the progress notes.
#[tokio::test]
async fn add_to_review_appends_without_a_verdict_and_the_log_outlives_review() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Looked at");
    seed_ticket(&store, "Untouched");
    to_review_with_branch(&store, "K-1", "k-1/looked");

    // An agent's review is already there; the user's addition sits beside it rather than replacing it.
    ops::apply(
        &store,
        None,
        Op::AddReview {
            id: TicketId("K-1".into()),
            author: "auto-review".into(),
            entries: vec![ReviewKind::Comment {
                text: "auto-review — verdict: accept".into(),
            }],
        },
    )
    .unwrap();

    let version = store.read_board().unwrap().version;
    let form = format!(
        "comment=agreed%2C+one+nit&inline={}",
        enc(r#"[{"path":"src/b.rs","line":2,"text":"typo"}]"#)
    );
    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/review/comment", version, &form))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let pane = body_text(res).await;
    assert!(
        pane.contains("auto-review — verdict: accept") && pane.contains("agreed, one nit") && pane.contains("src/b.rs:2"),
        "{pane}"
    );
    assert!(
        pane.contains(r#"hx-get="/ui/ticket/K-1/review/log""#),
        "the pane's log refreshes itself live: {pane}"
    );

    let board = store.read_board().unwrap();
    let t = board.ticket(&TicketId("K-1".into())).unwrap();
    assert_eq!(t.review.len(), 3);
    assert_eq!(t.column.id(), ColumnId::Review, "no verdict was given");
    assert!(
        t.notes.iter().all(|n| !n.text.contains("agreed")),
        "review text stays out of the progress log: {:?}",
        t.notes
    );

    // An empty post has nothing to file.
    let res = router
        .clone()
        .oneshot(post("/ui/ticket/K-1/review/comment", board.version, "comment=+"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // The partial on its own, for any ticket — a card that just left review must not toast on every refresh.
    let log = body_text(router.clone().oneshot(get("/ui/ticket/K-1/review/log")).await.unwrap()).await;
    assert!(
        log.contains("typo") && !log.contains("Request changes"),
        "the log alone, not the pane: {log}"
    );
    let res = router.clone().oneshot(get("/ui/ticket/K-2/review/log")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "an empty log is an empty partial");
    let res = router.clone().oneshot(get("/ui/ticket/K-99/review/log")).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Landed: the detail pane still shows the review, under its own heading, above the progress notes.
    ops::apply(
        &store,
        None,
        Op::MoveTicket {
            id: TicketId("K-1".into()),
            to: ColumnId::Done,
            position: None,
            owner: None,
            branch: None,
        },
    )
    .unwrap();
    let detail = body_text(router.oneshot(get("/ui/ticket/K-1")).await.unwrap()).await;
    let review = detail.find("agreed, one nit").expect("the review survives landing");
    let progress = detail.find("Add a progress note").expect("the progress log");
    assert!(review < progress, "review above progress, not inside it: {detail}");
    assert!(
        !detail.contains("/ui/ticket/K-1/review/log"),
        "read-only there — no live refresh: {detail}"
    );
}

/// The detail pane's own Discard button posts an empty body and predates the comment box — it must keep working.
#[tokio::test]
async fn the_bodyless_discard_post_still_works() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Old-style discard");
    to_review_with_branch(&store, "K-1", "k-1/old");

    let version = store.read_board().unwrap().version;
    let res = router.oneshot(post("/ui/ticket/K-1/discard", version, "")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let board = store.read_board().unwrap();
    let note = board.ticket(&TicketId("K-1".into())).unwrap().notes.last().unwrap().text.clone();
    assert_eq!(note, "discarded from the board by tester", "no comment, no colon");
}

// ---- the archive column -------------------------------------------------------------------------------------------

/// An archive as `kanban-archive.sh` writes it: full ticket and epic objects, exactly the board's own shapes.
const ARCHIVE_JSON: &str = r##"{
  "tickets": [
    {"id": "K-90", "title": "Retired long ago", "status": "ready", "epic": "E-9", "labels": ["ux"],
     "column": {"id": "done", "branch": "k-90/retired", "completed_at": "2026-01-01T00:00:00Z"}},
    {"id": "K-91", "title": "Retired without an epic", "status": "ready",
     "column": {"id": "done", "completed_at": "2026-01-02T00:00:00Z", "discarded": true}}
  ],
  "epics": [{"id": "E-9", "title": "Old epic", "color": "#123456", "status": "ready"}]
}"##;

fn archive_column(html: &str) -> Option<&str> {
    let start = html.find("data-archive-column")?;
    Some(&html[start..html[start..].find("</section>").map_or(html.len(), |end| start + end)])
}

#[tokio::test]
async fn the_archive_column_is_absent_until_the_toggle_is_on() {
    let (_dir, router, store) = test_app();
    std::fs::write(store.archive_path(), ARCHIVE_JSON).unwrap();
    seed_ticket(&store, "Live work");

    let html = body_text(router.clone().oneshot(get("/ui/board")).await.unwrap()).await;
    assert!(archive_column(&html).is_none(), "no toggle, no column: {html}");
    assert!(html.contains(r#"data-archive="false""#), "{html}");
    assert!(
        !html.contains("Retired long ago"),
        "archived tickets must stay out of the board: {html}"
    );

    let page = body_text(router.oneshot(get("/")).await.unwrap()).await;
    assert!(
        page.contains(r#"id="archive-toggle" type="checkbox" name="archive""#),
        "the toolbar carries the toggle: {page}"
    );
    assert!(page.contains(r#"aria-label="🗄️""#), "{page}");
}

#[tokio::test]
async fn the_toggle_adds_an_empty_archive_column_when_there_is_no_archive_file() {
    let (_dir, router, store) = test_app();
    assert!(!store.archive_path().exists());
    let res = router.oneshot(get("/ui/board?archive=on")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "a missing archive is empty, never an error");
    let html = body_text(res).await;
    assert!(html.contains(r#"data-archive="true""#), "{html}");
    let column = archive_column(&html).expect("the column renders");
    assert!(
        column.contains(">Archive</h2>") && column.contains("Nothing archived yet"),
        "{column}"
    );
    assert!(!column.contains("<article"), "{column}");
}

#[tokio::test]
async fn the_archive_column_lists_the_archived_tickets_read_only() {
    let (_dir, router, store) = test_app();
    std::fs::write(store.archive_path(), ARCHIVE_JSON).unwrap();
    seed_ticket(&store, "Live work");

    let html = body_text(router.clone().oneshot(get("/ui/board?archive=on")).await.unwrap()).await;
    let column = archive_column(&html).expect("the column renders");
    assert!(
        column.contains("Retired long ago") && column.contains("Retired without an epic"),
        "{column}"
    );
    assert!(!column.contains("Live work"), "board tickets belong to their own columns: {column}");
    assert!(column.contains(r#"badge-sm" title="2 archived in all">2</span>"#), "{column}");
    assert!(
        column.contains("border-left-color: #123456"),
        "the archived epic paints its ticket's stripe: {column}"
    );
    assert!(
        column.contains("border-left-color: #9ca3af"),
        "no epic anywhere means the neutral stripe: {column}"
    );
    assert!(
        column.contains(">discarded</span>") && column.contains("⎇ k-90/retired"),
        "{column}"
    );
    assert!(
        !column.contains("hx-get") && !column.contains("ticket-list") && !column.contains("cursor-pointer"),
        "read-only: {column}"
    );
    assert!(
        html.contains(r#"data-draggable="true""#),
        "the archive is not a filter, so the board still drags"
    );

    // The live board is untouched: the fragment's version is the board's, and the store never sees the archive.
    assert!(html.contains(r#"data-version="1""#), "{html}");
    assert!(store.read_board().unwrap().ticket(&TicketId("K-90".into())).is_none());
}

#[tokio::test]
async fn the_search_box_narrows_the_archive_column_too() {
    let (_dir, router, store) = test_app();
    std::fs::write(store.archive_path(), ARCHIVE_JSON).unwrap();
    let html = body_text(router.clone().oneshot(get("/ui/board?archive=on&q=label:ux")).await.unwrap()).await;
    let column = archive_column(&html).expect("the column renders");
    assert!(
        column.contains("Retired long ago") && !column.contains("Retired without an epic"),
        "{column}"
    );
    assert!(
        column.contains(r#"title="2 archived in all">1</span>"#),
        "the badge counts what is shown: {column}"
    );

    let html = body_text(router.oneshot(get("/ui/board?archive=on&q=epic:none")).await.unwrap()).await;
    let column = archive_column(&html).expect("the column renders");
    assert!(
        !column.contains("Retired long ago") && column.contains("Retired without an epic"),
        "{column}"
    );
}

#[tokio::test]
async fn a_corrupt_archive_is_reported_not_swallowed() {
    let (_dir, router, store) = test_app();
    std::fs::write(store.archive_path(), "not json").unwrap();
    let res = router.oneshot(get("/ui/board?archive=on")).await.unwrap();
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let html = body_text(res).await;
    assert!(html.contains("archive.json"), "the toast names the file: {html}");
}

#[tokio::test]
async fn columns_stretch_so_each_list_fills_down_to_the_column_edge() {
    let (_dir, router, store) = test_app();
    seed_ticket(&store, "Only card");

    let html = body_text(router.oneshot(get("/ui/board")).await.unwrap()).await;
    let root = html
        .split(r#"id="board-root""#)
        .nth(1)
        .and_then(|s| s.split('>').next())
        .expect("board root renders");
    assert!(!root.contains("items-start"), "grid items must stretch: {root}");
    let lists = html.matches(r#"class="ticket-list "#).count();
    assert!(
        lists > 0 && html.matches("ticket-list flex flex-col gap-2 grow").count() == lists,
        "every list grows: {html}"
    );
}
