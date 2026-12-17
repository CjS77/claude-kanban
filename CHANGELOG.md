# Changelog

All notable changes to this project are recorded here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [3.14.1] - 2026-12-17

### Fixed

- **Antigravity sessions served the wrong board.** `agy` starts plugin MCP servers in the plugin's own directory, so the
  server anchored on the plugin checkout and served its `.kanban/` (a stale copy, for a local-path install) in every
  project. Without `--store`/`KANBAN_STORE`, `claude-kanban mcp` now takes the project from the client's MCP roots, else
  from its working directory unless that lies inside `PLUGIN_ROOT`/`CLAUDE_PLUGIN_ROOT`, else from the launching
  process's working directory; failing all three, board tools return an error instead of a board from the plugin
  directory. The startup log line names the store and its source (`flag`, `roots`, `cwd`, `parent-cwd`).

## [3.14.0] - 2026-12-16

### Added

- **Ticket IDs and workflow icons in epic lists.** Epic checklist rows on both the board card and the epic detail pane
  now show the ticket ID in monospace before the title and display workflow icons (`🔨` being worked on, `👀` in review)
  with hover tooltips ahead of `todo` spec-status icons, omitting the icon once a ticket is done. `ChecklistItem` in
  `board_view` also exposes the derived `column` field.

### Changed

- **Default worktree root moved to `.kanban/worktrees`.** Ticket worktrees now default to `.kanban/worktrees` instead of
  `/tmp/claude-kanban` unless overridden via `--dir`, `KANBAN_WORKTREE_DIR`, or `worktree_root` in `.kanban/config.json`.

### Fixed

- **MCP `server/discover` initialization for Antigravity.** Upgraded `rmcp` to `3.15.0` and updated
  `ServerHandler::get_info` to return `ServerConfig` so MCP `2026-07-28` `server/discover` probes succeed without
  closing stdio.
- **`/kanban-open` wait loop and duplicate board servers.** Fixed backgrounded `log=$(mktemp)` assignments in the
  Antigravity and OpenCode open commands (with `/dev/null` stdin, early-exit checks, and temp log cleanup), and checked
  for an existing live server before binding the default port so a running ephemeral-port server is reused.

## [3.13.0] - 2026-12-16

### Added

- **Native Google Antigravity (`agy`) plugin support.** The repository now ships `.antigravity-plugin/plugin.json`,
  `mcp_config.json` (launching `bin/kanban-mcp mcp --agent agy`), `model_decision`-scoped workflow rules in
  `rules/kanban.md`, a dedicated `agents/kanban-worker.md` subagent (with `mainAgent: false` across internal
  subagents), all eight slash commands as skills under `agy/skills/` (`/kanban-init`, `/kanban-open`, `/kanban-work`,
  `/kanban-review`, `/kanban-delegate`, `/kanban-ticket`, `/kanban-epic`, `/kanban-archive`), and an installation and
  usage guide in `docs/antigravity.md` (embedded in the in-app docs viewer).
- **Launcher support for read-only plugin roots.** `bin/kanban-mcp` and `bin/kanban-mcp.ps1` now honor `PLUGIN_ROOT`,
  fall back to `.antigravity-plugin/plugin.json` and root `plugin.json` for version detection, and stage the binary in
  `PLUGIN_DATA` or the user cache when the plugin root is read-only.

## [3.12.1] - 2026-11-24

### Fixed

- **Idle waits in `/kanban:work` and `/kanban:review`.** Loops no longer run a foreground `sleep`, which the harness
  blocks. A new **Waiting** section has them arm a background until-loop that ends when `board.json` or `config.json`
  changes or the wait runs out, then Yield. A board edit now wakes an idle loop early, and a loop at capacity Yields
  until a subagent finishes instead of re-polling.

## [3.12.0] - 2026-11-24

### Added

- **`kanban_update_epic`.** MCP can now edit an existing epic's title, body, colour and `auto_merge`. Omitted fields are
  left alone; `status` is not editable, and draft epics are refused, as with `kanban_update_ticket`.

## [3.11.0] - 2026-11-18

### Added

- **Status icons in epic lists.** Each ticket in an epic's card and detail view now shows an icon for its status
  before its title.

### Changed

- **`kanban_next` lists every eligible ticket.** The answer gains `tickets`: all workable tickets as
  `{ticket, action, branch, auto_merge}`, landings first, then rework, then todo, each in board order (`[]` when
  nothing is eligible). The first entry is still flattened onto `ticket`, `action`, `branch` and `auto_merge`, so
  single-worker loops are unchanged.

### Fixed

- **Drops on empty column space.** Board columns now stretch to the full height of the board, so a ticket dropped on
  the empty part of a column lands in it.

## [3.10.0] - 2026-11-02

### Added

- **Refused-PAT diagnostics for Create PR.** When GitHub refuses a personal access token during the dedupe lookup, the
  push or `gh pr create`, the toast now says so and names the fix in short, and the server log prints the full
  checklist: the permissions a fine-grained or classic PAT needs, that its repository access must cover the repo, and
  `gh repo set-default <owner>/<repo>` for a fork that gh would otherwise target upstream. A refusal is recognised when
  GitHub names the token type, or when `KANBAN_GH_TOKEN`, `GH_TOKEN` or `GITHUB_TOKEN` is set and the failure is a
  401/403-style rejection.

### Changed

- **Command prompts streamlined.** The `/kanban:*` command prompts are roughly half their former size; the
  load-bearing instructions — the work loop, parallel dispatch, model/effort resolution, the landing procedure, the
  review loop and the exit-code contracts — survive verbatim.
- **Ticket-worker and reviewer prompts tightened.** The `kanban-effort-*` agents now keep PRs small and on-spec, and
  defer out-of-scope work to new tickets; the reviewer brief adds an explicit no-scope-creep criterion and
  `request_changes` guidance.

## [3.9.0] - 2026-10-16

### Added

- **`KANBAN_GH_TOKEN` for PAT-only repos.** Create PR used to fail when the only credential was a GitHub personal
  access token: `gh` asked for `gh auth login` and the push had no credential to offer. With `KANBAN_GH_TOKEN` set in
  the environment `serve` runs in, every `gh` call (Create PR and the polls) gets the token as `GH_TOKEN`, and the push
  gets a one-shot credential helper that reads it from the environment, so the token never appears in an argument
  list. A missing-credential failure now names the variable.

### Changed

- **Reviewer agent instructions trimmed.** The `kanban-reviewer` agent now starts by reading the ticket through the
  `kanban_ticket` MCP tool, and the surrounding prose is shorter. The read-only rules are unchanged.

## [3.8.2] - 2026-09-10

### Fixed

- **Reviews are now harness-aware.** Review handling adapts to the harness driving the session so the review flow
  behaves correctly across the supported clients.

### Changed

- Cleaned up the instruction text.

## [3.8.1] - 2026-09-09

### Added

- **`kanban_version` MCP tool.** Reports the crate name, version and repository so a session can query which build it
  is talking to. The version already rides the `initialize` handshake's `serverInfo`; this exposes it as a callable
  tool.

### Fixed

- **The opencode MCP connection failed after the v3.8.0 bump.** The bump advanced `Cargo.toml` but not the plugin
  manifests, so the launcher stayed pinned to the v3.7.1 binary — which predates `--agent` and rejected opencode's
  `mcp --agent opencode` on startup. `plugin.json` and `marketplace.json` are synced so the launcher refreshes to the
  binary that accepts the flag. Claude Code was unaffected, as it passes no flag.
- **`request_changes` stamped the reviewer as the reworked ticket's owner.** `Column::Review` now keeps the builder's
  name, and a rework round returns the card to whoever built it, falling back to the reviewer only when no builder was
  recorded.
- **The archive toggle had gone missing.** Restored to the right of the documentation icon after being dropped in the
  v3.7 to v3.8 rebase. Its checkbox lives outside `#filters`, so the epic dropdown, search box and board load trigger
  include `#archive-toggle` explicitly.

## [3.8.0] - 2026-09-09

### Added

- **The launching harness names the board actor.** The MCP server no longer hard-codes `claude` as the owner and
  author when a tool leaves `agent` unset. That fallback is now a launch-time value: `mcp --agent` defaults to
  `claude` (Claude Code's `.mcp.json` passes no flag), while the opencode plugin launches with `--agent opencode`, so
  an opencode session's claims and notes read as `opencode` rather than `claude`. A per-call `agent` still overrides
  it, so `/kanban:delegate` keeps naming the daemon.

### Changed

- **The identity rule in the workflow instructions is now harness-neutral** — stamp your own agent name, and pass one
  only to act as someone else — rather than naming a specific harness; `opencode/kanban-rules.md` carries the synced
  copy.
- **The reviewer skill no longer runs tests or builds the project.**

## [3.7.1] - 2026-09-08

### Changed

- **Agent instructions now rule out self-referential commentary.** The work and review commands, the five
  `kanban-effort-*` agents and the `kanban-reviewer` agent all carry the same rule: write comments, notes, specs and
  review entries for a reader who never saw the previous version. Explaining code by naming what it replaced points at
  something that stops existing the moment the change lands. Two cases get called out where the reference is
  guaranteed to dangle: a refined body replaces the stub's text outright, and a `request_changes` written against
  deleted code becomes a rework spec aimed at nothing. A still-live constraint — a migration path, a compatibility
  shim, a format in the wild — remains fair to name.

### Fixed

- **`kanban_review` pointed the reviewer at the wrong log when refusing.** With `auto_review` off, the refusal told
  the caller to record its assessment with `kanban_note` — the worker's progress log — contradicting the server
  instructions, both review commands and the reviewer agent, which all say findings go to `kanban_review_comment`.

## [3.7.0] - 2026-09-08

### Added

- **A `review` log on every ticket.** Reviews now have a home of their own, apart from the worker's progress notes:
  an append-only array of entries — free-form comments, comments anchored to a diff line (`{path, line, side, text}`),
  and the verdicts pressed. Nothing rewrites it: a `/kanban:review` loop's findings sit beside a human's own comments,
  and a second round sits beside the first. The review pane shows the log live under the comment box, so an agent's
  review arrives while you type without disturbing the box; the detail pane shows it read-only after the card lands.
- **`kanban_review_comment` tool.** How a review loop writes its findings, prose and `inline` anchors alike. Always
  allowed — `auto_review` gates only the verdict (`kanban_review`), never the review.
- **Add to review** button on the review pane: file the comment box and any pending inline comments without giving a
  verdict.
- **Archive column.** A 🗄️ toggle in the toolbar adds a fifth column after done listing every ticket `kanban:archive`
  has moved into `.kanban/archive.json`, read fresh on each render so it follows the file. The cards are the done
  rendering made inert — nothing to open, nothing to drag — and the search box and epic dropdown narrow them like the
  rest of the board. Display only: the archive is never joined into the board or shown to the MCP tools. The toggle is
  remembered across reloads; a missing archive is an empty column, not an error.
- **`kanban_ticket` and `kanban_epic` MCP tools.** The typed equivalents of the `kanban:ticket` and `kanban:epic`
  skill commands, for harnesses (notably opencode) that call the MCP server directly instead of running the shell
  skills — a single ticket, or an epic plus its tickets, instead of wading through the whole board.

### Changed

- **Inline diff comments are entries, not text.** They are listed under the comment box instead of being written into
  it, and travel with the next press — a verdict or Add to review — as structured entries. With the box empty, Request
  changes composes the `changes requested:` note from them, as the box used to.
- **Verdict comments go on the review log**, with the verdict, rather than into the progress notes. The
  `changes requested:` rework note is unchanged.
- `/kanban:review` records findings with `kanban_review_comment` instead of `kanban_note`, and recognises an
  already-reviewed card by an `auto-review` entry after the newest verdict rather than by a note marker.

## [3.6.0] - 2026-09-08

### Added

- **`/kanban:review` command.** A second loop, sibling to `/kanban:work`, that watches the review column. When a
  ticket lands there it launches a read-only reviewer subagent to check the branch's diff against the ticket's spec,
  writes the findings onto the card as a note, and recommends a verdict. A new `auto_review` board setting decides
  whether the loop may press that verdict: `off` (the default) leaves the verdict to the human's browser button, while
  `on` lets the loop apply it via the new `kanban_review` tool — `accept` (clears the branch to land),
  `request_changes` (back to doing carrying the review as the rework spec), or `discard`. Works on both harnesses; the
  orchestrator stays the single board-writer.
- **`kanban:archive` archives epics too.** An epic is archived alongside its tickets once it is done — it has tickets
  and every one is in done. A done epic is held back while any ticket still on the board names it, so the board never
  ends up with a dangling `ticket.epic`; a later run takes it once its last ticket is gone. `archive.json` grows an
  append-only `epics` array with the same never-remove/overwrite/duplicate guarantee as its tickets.

## [3.5.0] - 2026-09-08

### Added

- **`kanban:archive` command.** Moves old done tickets off the board, keeping the done column focused on recent work
  rather than the full landed history.
- **`kanban:ticket` and `kanban:epic` read commands.** Read a single ticket or epic from the board directly, without
  having to open the browser view.

## [3.4.0] - 2026-08-31

### Added

- **Role-default models: `implement_model` and `refine_model`.** Two new keys in `.kanban/config.json` (and in the
  settings pane, under Models) naming the model that works a ticket carrying none of its own — the first for
  implementing and reworking, the second for refining a stub. The per-ticket `model` dial answers "this card deserves
  something different"; these answer "code on this board is written by one model and specs by another", which is a
  property of the work rather than of any one card. A ticket's own `model` always wins, `effort` is unaffected, and
  landing is never delegated. Absent means inherit, so a board that sets neither behaves exactly as before.

  No new agents on either harness: a role default substitutes into the existing dispatch table, so Claude Code passes
  it as the Agent tool's per-call `model` and opencode routes it through the same `kanban-model-*` agents the
  per-ticket path already uses. The opencode plugin unions both keys into its dispatchable set, so a role default gets
  its pinned agents without also having to be listed in `models` — that list is the vocabulary a *ticket* draws on,
  while these are the board's own fallback. A role default the harness cannot switch to (no `provider/` prefix on
  opencode) is named as unaddressable in the dispatch table rather than dropped.

  Refinement gains a dispatch path it never had: sequential-loop refinement was the one place `model` was never
  consulted at all, and a `refine_model` now sends a stub's research to a subagent under the parallel loop's existing
  refine contract, with the orchestrator still making the `kanban_refine` call. The cost, stated plainly: with an
  `implement_model` set, every ticket is worked by a subagent, because a session cannot change its own model mid-run.

### Fixed

- **opencode: ticket work ran in the main checkout instead of the worktree.** The opencode work command told the agent
  to `cd` into its worktree and stay there — wording inherited from Claude Code, whose Bash tool keeps its working
  directory between calls. opencode's does not, so the next command was back in the project root: edits landed in the
  worktree (they carry absolute paths) while `git commit` and the test run went to the main checkout. The branch ended
  up with no commits, the tests reported green about code that was never touched, and the only symptom was
  `kanban_move to=review` refusing over a dirty worktree at the very end — after the whole ticket had been worked.

  Every ticket-lifetime command in `opencode/command/work.md` is now rooted at the worktree path explicitly
  (`cd <path> && …`, or `git -C <path> …`), including the test run, the commits, and `gh pr create`, which infers its
  head branch from the working directory and would otherwise have opened a PR for the main checkout's branch. The
  subagent also proves the worktree branch before writing anything. A manifest test pins the wording so it cannot
  regress, and `docs/opencode.md` records it as a harness difference. `commands/work.md` is unchanged: its `cd`-once
  wording is correct for Claude Code.

## [3.3.0] - 2026-08-15

### Added

- **Inline comments in the diff.** Click any line number in the diff pane and write a note against that line. The
  comments collect per ticket and drain into the Review pane's comment box as `path:line — text` bullets, so whichever
  verdict you press carries them: a Request changes note now tells the agent *where* to look, not just what to fix.
  Deleted lines are quoted by their old-file number and say so, since they have no counterpart in the new file to
  point at.

  There is deliberately no server side to this. No new routes, no new ops, no stored review state: the diff stays
  stateless, the ticket note remains the record, and `changes requested:` is already the rework spec `kanban_next`
  hands the agent — the line references only tell it where to read. Once drained the bullets are ordinary text in the
  box, so they can be reworded or deleted before the verdict goes out, and nothing reaches the agent unseen. Coming
  back to a line already commented on replaces its bullet rather than stacking a second one under the same reference,
  so the box never carries two contradictory remarks about one line. The Review pane also grew its own **View diff**
  button, since that is where the flow starts and where the comments land.

### Changed

- The ticket card leads with its actions. Both panes put their button row directly under the Details/Review switch
  instead of at the foot: a card's body, dependency list and progress log all grow without bound, so the longer a
  ticket had been worked, the further you had to scroll to press the one thing you opened it for. The status switch
  (draft/stub/review/ready) stays at the foot — it settles what the ticket *is*, which is a decision you make after
  reading it. The Details/Review switch itself is now the size of an action button and three times as wide, since it
  swaps the entire pane and had been reading as one more small control among many.
- **Accept no longer asks twice.** It is permission for a work loop to land the branch, and that permission can be
  withdrawn right up until the landing happens, so a confirm dialog in front of the review pane's headline verdict
  bought a second click and nothing else. Discard — the verdict that cannot be taken back — keeps its confirm, and
  Request changes never had one.

## [3.2.0] - 2026-08-10

### Added

- **Accept clears the work to land.** The Review pane's Accept button no longer closes a card on the reviewer's word:
  it marks the ticket `accepted` and leaves it in `review`, and `kanban_next` then surfaces it to `/kanban:work` as a
  new `action: "land"` — ranked **first**, ahead of rework and any new work — which rebases the branch onto the main
  branch and fast-forwards main into it. The card reaches `done` the only way any card does, with the landing sweep
  proving the code arrived. This removes the feature's sharpest edge: accepting used to unblock dependents onto code
  that was nowhere near main, and now nothing unblocks until the code is provably there.

  The rebase stays out of the binary deliberately. `src/land.rs` asks git questions and moves no refs; resolving a
  conflict is judgement work over the code, and there is no agent behind a browser click. Handing it to the work loop
  puts the job where somebody can read the diff — and makes it the *same* procedure `auto_merge` already used, now
  documented once as *Landing a branch* with two ways in: permission granted ahead of time, or given after the fact.

  When a landing cannot finish, the agent aborts the rebase and calls a new `kanban_block_landing`: the ticket stays
  in `review` wearing `landing_blocked` — a red card with a `⚠` badge — and the newest note names what git refused and
  which paths collided. A blocked ticket is no longer offered for landing, so no loop retries the same conflict; only
  a human puts it back, by resolving it and pressing **Accept again**, which clears the flag and re-arms the landing.
  Both flags are additive and serde-default to false, so existing boards read unchanged and the schema stays at 2.

  An in-flight landing is visible and interlocked. `kanban_start_landing` takes a marker that renders as a quiet
  "⟳ … is landing this" and refuses when the ticket is not cleared to land, is flagged, or another worker holds it —
  so two parallel loops cannot rebase the same branch onto a moving main. It lives in the claims sidecar under a new
  `ClaimKind` rather than on the ticket: it is machine-local live state, it must never put an owner on a review ticket,
  and ops can write that file transactionally with the board, which is what lets the marker retire with the landing
  itself. A marker whose agent died is ignored after 15 minutes, so a crash costs one stalled card rather than a stuck
  one, and the board says "stalled, it will be retried" instead of hiding it.
- A **Review** pane on the ticket card, reached by a Details/Review switch on any non-external review ticket: the
  branch, the worktree still on disk (badged when it holds uncommitted changes), the landing sweep's own verdict, the
  progress log, a comment box, and the three verdicts — **Accept**, **Request changes**, **Discard**. An *On accept*
  line says what the click will hand to the work loop, read from the same gate the loop's own eligibility check applies
  (a new `land::explain`), so the button is never a surprise; an accepted ticket then says it is waiting to land.
  Discard grows the shared comment box, folding it into the reason, while its existing bodyless POST keeps
  working. Server-rendered htmx throughout — no new JavaScript, and no classes outside the committed Tailwind build.
  Cards and detail panes badge `changes requested`, and a `changes-requested:` search key filters on it.
- Review rounds: a human reviewing a ticket can send it back instead of only accepting or discarding it. The card
  returns to the top of `doing` carrying a new `changes_requested` flag, with its feedback as the newest
  `changes requested:` note and its branch and worktree untouched, and `kanban_next` surfaces it as a new
  `action: "rework"` — ranked **above** todo work, because somebody is waiting on near-finished code whose worktree
  already exists. The flag clears on reaching `review`, landing or discarding, but deliberately survives a release:
  feedback does not stop existing because a worker handed the ticket back. Claiming is relaxed for exactly that state
  (the card is owned by the reviewer and worked by nobody), and external tickets are refused throughout — a delegated
  ticket's review feedback belongs on its issue, which is what keeps minesweeper's tickets out of the rework queue by
  construction. `changes_requested` is additive and serde-defaults to false, so existing boards read unchanged and the
  schema stays at 2.

### Changed

- `.kanban/merge.sh` is **deprecated**, though still shipped and still working. Pressing Accept and letting the work
  loop land the branch does the same thing with an agent that can resolve a conflict, and flags the card when it
  cannot. The script is kept for the case that flow doesn't cover: landing a branch with no loop running, or from a
  session that only speaks MCP — Accept alone never moves main.

- A ticket's worktree is kept through `review` instead of being removed at close-out, and is retired when the ticket
  reaches `done` — landed, or discarded. Review is now something you can review *from*: the code is on disk to read,
  and reworking a card re-attaches to the same checkout rather than rebuilding one. Retirement is best-effort and can
  never fail a landing; a worktree holding uncommitted changes is kept, with a `kanban` note on the card naming the
  path. The cost, accepted deliberately: worktrees live for the whole review period rather than seconds.
- The close-out is `kanban_move to=review` and nothing else — agents no longer call `kanban_worktree_finish`, and the
  dirty-worktree refusal that tool performed moves onto the move itself (MCP only; a human dragging the card in the
  browser stays the override, as with discard). `kanban_worktree_finish` is unchanged and remains the *deliberate*
  removal: the human's CLI, abandoning a checkout early, and the first step of any merge.
- `merge.sh` removes a clean ticket worktree instead of refusing to run. It refused whenever the branch was checked
  out in a linked worktree, which now describes every review ticket; it stops only when that worktree is dirty.

### Fixed

- The diff view's file list stays in place while the diff scrolls. The modal was one scroll box, so a long diff carried
  the "sticky" TOC off the top with it; the two panes now scroll independently inside a fixed-height frame, and a click
  on a file entry moves the diff pane alone rather than every scrollable ancestor.

## [3.1.0] - 2026-08-08

### Added

- Configurable model vocabulary: a `"models"` list in `.kanban/config.json` (editable from the ⚙ settings pane)
  replaces the default Claude aliases (`opus`/`sonnet`/`haiku`/`fable`) everywhere they surface — the web UI's model
  datalists and placeholders, and the `kanban_board` MCP response, which now returns the effective list as `models`
  so board-driving agents suggest ids their harness can actually run. Empty or absent keeps the defaults. Under
  opencode the list also unlocks per-ticket model dispatch: for every `provider/model` entry the plugin injects six
  model-pinned `kanban-model-<slug>` subagents (base + one per effort level) and substitutes the model → agent table
  into `/kanban:work` via a new `{{KANBAN_MODELS}}` placeholder, so a ticket's `model` field is honoured instead of
  only noted as a deviation. Entries without a provider prefix, and models not in the list, keep the old
  note-the-deviation behaviour; the list is read at session start, so edits need an opencode restart.

## [3.0.0] - 2026-08-08

### Added

- opencode support: `opencode/index.js` — a dependency-free plugin for [opencode](https://opencode.ai) that injects
  the `kanban` MCP server (through the existing launcher, `.cmd` on Windows), the four `/kanban:*` commands (from
  templates in `opencode/command/`, launcher path substituted at load), the five `kanban-effort-*` subagents (sharing
  the `agents/*.md` prompts, effort carried as a `reasoningEffort` model option, `max` saturating at `xhigh`), and the
  workflow rules (`opencode/kanban-rules.md`, injected as an instructions file only where a `.kanban/` board exists,
  since opencode never surfaces MCP server instructions — tests/manifests.rs pins it to `mcp::INSTRUCTIONS`). Install
  is one `"plugin"` line in opencode config; the walkthrough and harness differences (server-name tool prefix,
  per-ticket `model` not honourable per call, `serve` detached via `nohup`) are in `docs/opencode.md`, which also
  ships in the in-app 📖 docs.

## [2.7.0] - 2026-08-06

### Added

- In-app documentation: a 📖 button in the board header opens a two-pane modal — a file-based table of contents on the
  left, rendered markdown on the right. The `docs/` tree is baked into the binary with `rust-embed`, so the server stays
  self-contained, and rendering reuses the `data-md-src` → `marked`/`DOMPurify` pipeline that already draws ticket and
  epic bodies. Four read-only routes (`/docs`, `/docs/page/{name}`, `/raw/docs/{name}`, `/docs/assets/{*path}`), each
  rejecting path traversal. Seeded with getting-started, workflow and search pages (#5).
- README: how to reach a board served on a remote machine.

## [2.6.0] - 2026-08-05

### Added

- Minesweeper delegation (`"minesweeper": true` in `.kanban/config.json`, off by default): a ready ticket entering
  doing is mirrored by the binary to a GitHub issue wearing `"minesweeper_label"` (default `autofix`) for an external
  minesweeper daemon — kanban writes no code. The serve poller batch-queries every delegated issue per tick
  (GraphQL `closedByPullRequestsReferences`, one call): the daemon's PR moves the card to review with the PR recorded,
  flag labels (`"minesweeper_flag_labels"`, default `minesweeperFailed`/`possiblyDangerous`) and closed-without-a-PR
  issues flag the card in place with a note, and a refine split is mirrored as claimed child tickets the parent
  depends on. A refined parent lands by a new rule 6: every mirrored child done-and-kept **and** the parent issue
  closed by a human.
- `Op::Delegate` and `Op::MirrorSubIssues` in the write funnel; `External` grows optional `closed`/`flag`/`sub_issues`
  observations (additive, no schema bump). `kanban_board` reports `minesweeper` so `/kanban:work` knows to hand off
  instead of implementing; cards and the detail pane wear a `⚠ minesweeper` badge while flagged.
- Cargo feature `minesweeper` (default-on) — `--no-default-features` compiles the whole delegation egress out for
  installs that want the binary's network surface limited to the Create PR click and the landing poll.
- Settings pane: the delegation toggle, eligibility label, and flag labels.
- A **Hand to minesweeper** checkbox on the New-ticket and Edit modals: sets the ticket `ready` and immediately
  mirrors, claims, and binds it for the daemon — its own per-ticket opt-in, working with or without the project
  toggle. The edit form offers it only for unbound todo tickets. A failed handoff releases the claim back to todo
  with a note explaining why.

### Fixed

- `.claude-plugin/plugin.json` and `marketplace.json` versions had fallen behind Cargo.toml (2.3.0 vs 2.5.0), failing
  the manifests test.

## [2.5.0] - 2026-07-29

### Added

- A local, GitHub-style diff viewer for review-column tickets. A View diff button computes the branch's own changes
  against main (three-dot range), the `unidiff` crate parses them, and an Askama template renders file/hunk/line tables
  in a theme-aware GitHub palette, with highlight.js colouring the code (and the ticket markdown code blocks) in the
  browser. Purely local — no push, no remote — unlike Create PR. Adds `GET /ui/ticket/{id}/diff` behind a `can_diff`
  gate on the detail pane.
- A file table of contents and collapsible files in the diff modal. A sticky left-hand TOC lists every changed file with
  anchor links to each file's section, and each file is a `<details>` whose header collapses its hunks. Both are pure
  HTML/CSS, no new JavaScript; the modal keeps its width and the code rows their size.
- `kanban:init` seeds `.kanban/merge.sh` (the manual land helper) alongside board.json, config.json and .gitignore,
  embedding the repo's canonical merge.sh via `include_str!` so the shipped copy never drifts. It is written executable
  and committed rather than gitignored, and a hand-edited copy survives re-init (seed-if-absent).

## [2.4.0] - 2026-07-28

### Added

- Squash-landing detection by content containment: `git::contained_in` asks whether main already holds everything a
  branch adds, so a GitHub squash-merge (which collapses N commits into one with a fresh patch-id) now lands instead of
  parking forever in review. It declines an empty branch, so a no-op branch never manufactures a landing.
- `kanban_next` explains a stalled board instead of going quiet: an empty answer now carries `waiting.todo` and
  `waiting.review` with the reasons work is held back, capped by an explicit `not_shown`, so an idle board and a stuck
  one no longer read alike.

### Fixed

- The branch tip is observed the moment a ticket enters review, via `observe_entering_review` on both the MCP close-out
  and the browser drop. Previously the observations sidecar only held what a sweep happened to see, so the last ticket
  of a `/kanban:work` run could enter review unobserved and, once rebased and its branch deleted, disarm every landing
  proof at once — parking the card and blocking its dependents.

## [2.3.0] - 2026-07-21

### Added

- `auto_merge` flag on tickets and epics. The stored flag is the ticket's (or epic's) own say; the effective value is
  derived at read time, so an epic's grant is never written onto its tickets and clearing it takes the permission back
  from all of them at once. Both fields default to false and skip serialization when false, so a board written before
  them is unchanged bytes and the schema stays at 2.
- `auto-merge:true` and `auto-merge:false` search filters, with `automerge:` and `auto_merge:` as aliases. They match on
  the derived value, so a ticket inheriting the flag from its epic is selected.
- Auto-merge toggle in the board UI: a dedicated button per ticket and per epic, each with its own confirm, rather than
  a checkbox on the edit form — that form has one blanket Save, so the dialog would fire on every unrelated edit. Cards
  and both detail panes wear a warning badge when the effective flag is on, reading "auto-merge (epic)" when the grant
  is the epic's alone.
- `/kanban:work` rebases and lands auto-merge tickets into main at close-out, without a human seeing the merge. The
  rebase uses `--autostash`, since the move to review leaves the tracked `board.json` dirty.

## [2.2.0] - 2026-07-20

### Added

- Monotonic id counters: a deleted ticket never frees its number for reuse.

### Changed

- Deleting an epic now cascades to its tickets.

## [2.1.0] - 2026-07-20

### Added

- `kanban_update_ticket`, so MCP can rewire dependencies after creation.
- Per-ticket `model` and `effort`, honoured by `/kanban:work`.
- `epic:none` and `epic:null` filters, for tickets with no epic.

## [2.0.1] - 2026-07-18

### Fixed

- The launcher requests the checksum file name the releases actually publish (#1).

## [2.0.0] - 2026-07-18

The review-column release: done means landed, and dependencies unblock only then.

### Added

- A review column between doing and done, carrying PR bindings, a branch-gone flag and a Discard button. Landing
  detection runs as an offline ancestry sweep plus a `gh` PR poll — once at startup, then on every tick of `serve`.
- A search grammar for the filter bar, reachable from a magnifier in the header with a popup documenting the keys.
- A settings pane: `.kanban/config.json` is editable from the board.
- Merge detection anchored to a configured main branch, with `init` seeding a full config.

### Changed

- `kanban_board` omits done tickets by default, returning a summary of their ids instead.
- The v1-to-v2 board upgrade persists at startup instead of being re-derived on each read.
- The merged badge, its filter and the column hint are withdrawn; the review column subsumes them.

### Fixed

- The search box gets a real width.
- The `windows-msvc` release target resolves from the sh launcher under git-bash.

## [1.2.0] - 2026-07-17

### Changed

- Plugin version bump only; no functional changes.

## [1.1.1] - 2026-07-17

### Added

- `/kanban:init` and `/kanban:open`, which get a user to a board in one step. `init` seeds `config.json`, and `serve`
  opens the existing board rather than starting a second server.
- A header badge showing the plugin version and linking the repo.

## [1.1.0] - 2026-07-17

First tagged release, covering the plugin's initial publication.

### Added

- Installable-plugin packaging: `marketplace.json`, a first-run build, and a launcher that downloads the pinned release
  binary, with `cargo build` as the fallback. A tag push cross-builds binaries onto a GitHub Release.
- A `kanban-mcp.cmd` shim so the prebuilt binary runs on Windows.
- A Create PR button on eligible done tickets, and a purple badge on merged ones behind a filter toggle.
- `max_workers` config driving a parallel `/kanban:work` loop, and `idle_time` for how long the loop sleeps when the
  board is dry.
- Claimable stubs for refinement: pink in doing, back to todo as review.
- `serve` auto-selects a free port, so projects coexist.
- `RUST_LOG`-driven diagnostics across the codebase, plus console diagnostics for SSE, requests, refreshes and toasts.

### Fixed

- The status and note actions return their pane-refresh responses the right way round.
- The create-ticket epic dropdown stays in sync with the board.
- Markdown panes that arrive as top-level swap elements render.

[3.4.0]: https://github.com/CjS77/claude-kanban/compare/v3.3.0...v3.4.0
[3.3.0]: https://github.com/CjS77/claude-kanban/compare/v3.2.0...v3.3.0
[3.2.0]: https://github.com/CjS77/claude-kanban/compare/v3.1.0...v3.2.0
[3.1.0]: https://github.com/CjS77/claude-kanban/compare/v3.0.0...v3.1.0
[3.0.0]: https://github.com/CjS77/claude-kanban/compare/v2.7.0...v3.0.0
[2.7.0]: https://github.com/CjS77/claude-kanban/compare/v2.6.0...v2.7.0
[2.6.0]: https://github.com/CjS77/claude-kanban/compare/v2.5.0...v2.6.0
[2.5.0]: https://github.com/CjS77/claude-kanban/compare/v2.4.0...v2.5.0
[2.4.0]: https://github.com/CjS77/claude-kanban/compare/v2.3.0...v2.4.0
[2.3.0]: https://github.com/CjS77/claude-kanban/compare/v2.2.0...v2.3.0
[2.2.0]: https://github.com/CjS77/claude-kanban/compare/v2.1.0...v2.2.0
[2.1.0]: https://github.com/CjS77/claude-kanban/compare/v2.0.1...v2.1.0
[2.0.1]: https://github.com/CjS77/claude-kanban/compare/v2.0.0...v2.0.1
[2.0.0]: https://github.com/CjS77/claude-kanban/compare/v1.2.0...v2.0.0
[1.2.0]: https://github.com/CjS77/claude-kanban/compare/v1.1.1...v1.2.0
[1.1.1]: https://github.com/CjS77/claude-kanban/compare/v1.1.0...v1.1.1
[1.1.0]: https://github.com/CjS77/claude-kanban/releases/tag/v1.1.0
