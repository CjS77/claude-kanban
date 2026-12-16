---
name: kanban-epic
description: Fetch one epic and all its tickets from the Kanban board by number so you read a slice instead of the whole board.json.
---

# /kanban-epic — read one epic and its tickets, not the whole board

Sibling to `/kanban-ticket`. Prefer calling `kanban_epic` on the `kanban_kanban` MCP server via `call_mcp_tool`
(`ServerName: "kanban_kanban"`, `ToolName: "kanban_epic"`, `Arguments: {"epic": "EP-<num>"}`) — same data, no shell-out.

If the MCP server is unavailable, resolve `<plugin-root>` from the absolute path of this `SKILL.md` file
(`<skill-dir>/../../..`) and run via `run_command`:

```bash
"<plugin-root>/commands/scripts/kanban-epic.sh" <epic>
```

It prints the `epic` (id, title, body, status, colour) and its `tickets` array — each a full ticket — even from a
worktree (`3`, `EP-3`, and `ep-3` all mean `EP-3`). An epic with no tickets prints `tickets: []`; that's a real, empty
epic.

Exit codes: **1** id not on the board (say so), **2** no `.kanban/` (tell the user to run `/kanban-init`), **3** no epic
number given.
