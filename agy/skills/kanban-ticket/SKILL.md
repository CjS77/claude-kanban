---
name: kanban-ticket
description: Fetch one ticket from the Kanban board by number so you read a single card instead of the whole board.json.
---

# /kanban-ticket — read one card, not the whole board

Prefer calling `kanban_ticket` on the `kanban_kanban` MCP server via `call_mcp_tool` (`ServerName: "kanban_kanban"`,
`ToolName: "kanban_ticket"`, `Arguments: {"ticket": "K-<num>"}`) — same data, no shell-out.

If the MCP server is unavailable, resolve `<plugin-root>` from the absolute path of this `SKILL.md` file
(`<skill-dir>/../../..`) and run via `run_command`:

```bash
"<plugin-root>/commands/scripts/kanban-ticket.sh" <ticket-num>
```

It prints the whole ticket object — id, title, status, body, labels, effort, notes, column — even from a worktree
(`48`, `K-48`, and `k-48` all mean `K-48`).

Exit codes: **1** id not on the board (say so; suggest a near miss), **2** no `.kanban/` (tell the user to run
`/kanban-init`), **3** no ticket number given.
