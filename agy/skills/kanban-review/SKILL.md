---
name: kanban-review
description: Watch the Kanban review column, launch a read-only reviewer subagent for each ticket, post findings to the review log, and press a verdict only when the board's auto_review allows.
disable-model-invocation: true
---

# /kanban-review — the review loop

You review this project's board; `/kanban-work` moves work forward, you judge what lands in **review**. Starting this
skill is your authorisation to review — you never press a verdict outside a loop the user started.

> **MCP server:** Call every `kanban_*` tool below on the `kanban_kanban` MCP server via `call_mcp_tool`
> (`ServerName: "kanban_kanban"`, `ToolName: "kanban_*"`). Read the tool's schema file under
> `<appDataDir>/mcp/kanban_kanban/<tool>.json` on first use.

Arguments the user may pass after `/kanban-review`:
- A ticket id (e.g. `K-7`): review exactly that ticket (must be in `review`), then stop.
- `--one`: review one ticket then stop.

Your first `kanban_board` read carries the decisions, already resolved from config:
- **`auto_review`** — `true`: you may press the verdict (`kanban_review`). `false` (the default): you review and comment
  the same but **do not decide** — the card stays in review wearing your recommendation. Read it; never assume it.
- **`max_workers`** / **`idle_time`** — reuse exactly as `/kanban-work` does.

You are the orchestrator and the **only board-writer**: reviewer subagents read code and hand back findings; you write
the review and (when allowed) the verdict. Never `kanban_claim` a review ticket (that's the rework path) or
`kanban_move` a review card.

## The loop

Repeat until the user stops you (a ticket id or `--one` ends it):

1. **Poll** — `kanban_board` with `column="review"` (note the `version`). Candidates exclude: **external** (review
   belongs on the delegate's issue), **`accepted: true`** (cleared to land; `/kanban-work` lands it),
   **`landing_blocked`**, and **already reviewed this round** — a `review` entry whose author begins with `auto-review`
   after the newest `kind: "verdict"` entry (with `auto_review` off this is how you skip unchanged cards).
2. **Dispatch a reviewer per candidate** — launch `invoke_subagent`:
   - `TypeName: "kanban-reviewer"`
   - `Workspace: "inherit"`
   - `Model: "inherit"`
   - `Role`: e.g. `"Kanban Reviewer K-42"`
   - `Prompt`: ticket **id**, its full **body** as the spec, the **branch**, and the **worktree path** if the board
     shows one. Launch independent reviewers in parallel in a single turn, up to `max_workers`. End your turn to wait
     reactively for results; do not poll.
3. **Record the findings** — when a reviewer returns, re-read `kanban_board` for a fresh version, then call
   `kanban_review_comment` (leave `agent` unset — it stamps `auto-review (agy)` itself); never `kanban_note`, which is
   the worker's log. Pass line-anchored items as `inline` (`{path, line, side, text}`, `side: "old"` for an old-line
   ref) and prose as `text`, opening with **`auto-review — verdict: <accept|request changes|discard>`**. Entries append;
   nothing is overwritten.
4. **The verdict** — then, and only then:
   - `auto_review` **on** → apply it with `kanban_review`. For `request_changes`/`discard`, pass the rationale as
     `comment` (for request-changes it becomes the rework spec). `accept` clears the branch to land (the card stays in
     review; `/kanban-work` lands it). All three take the card out of your next poll's candidates.
   - `auto_review` **off** → stop here. The card stays in review; your review **is** the deliverable. Don't call
     `kanban_review` — it refuses, and that's the point: the verdict is the user's. Say which cards wait on their button.
   - Reviewer returned **no verdict** (couldn't read the code) → note it plainly, leave the card alone; never guess.
5. **Idle and re-poll** — no candidate remaining (and no reviewers in flight): report briefly and call `schedule` with
   `DurationSeconds: idle_time`, `TimerCondition: "any"`, and `Prompt: "Idle timer elapsed — re-poll review column"`
   (never use a shell `sleep` command), then end your turn to wait reactively. When woken, poll again. Running dry
   doesn't end the loop; only the user does. In the parallel case, wait for reviewer wakeups and top up to `max_workers`
   as reviews finish.

## Rules

- **The verdict is the board's to grant, not yours to take.** `auto_review` off → never press one. Even on, reserve
  `discard` for genuinely dead work (a discarded ticket never unblocks dependents) and always say why.
- **You are the single board-writer.** Only you call `kanban_review_comment`/`kanban_review`; never let a subagent write
  to the board.
- **Every mutation needs `expected_version`** from your latest read; on conflict, re-read and retry.
- **This complements `/kanban-work`.** Your `accept` surfaces to a work loop as `land`; `request_changes` as `rework`.
- **Review the current code, not what it replaced.** Referring to an earlier *review* round is fine — the log is
  append-only — but never explain code by what it was.
- Summarise at the end: tickets reviewed, the verdict each got (or the recommendation left when `auto_review` is off),
  and anything a reviewer couldn't judge.
