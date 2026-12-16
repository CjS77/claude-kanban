---
name: kanban-init
description: Create this project's Kanban board and config, then open it in a browser. Safe to re-run — an existing board is opened, never overwritten.
---

# /kanban-init — set this project up with a board

Seed `.kanban/` in this project and open the board in the user's browser. Safe to re-run on a project that already has a
board.

Resolve `<plugin-root>` from the absolute path of this `SKILL.md` file: it is three directories up
(`<skill-dir>/../../..`), so the launcher is `<plugin-root>/bin/kanban-mcp`.

1. **Seed the store** (foreground via `run_command`):

   ```bash
   "<plugin-root>/bin/kanban-mcp" init
   ```

   Use the launcher, never a bare `claude-kanban` — the binary isn't on `PATH` and may not exist yet on a fresh install.

2. **Read the result.** Success prints `Initialised an empty board at …`: it created `.kanban/board.json`,
   `.kanban/config.json`, a store-local `.gitignore`, and `.kanban/merge.sh` (manual land helper); config is fully
   defined, with `port` set to `null` so `serve` can hunt. **`already exists` on stderr is not a failure** — say so and
   carry on. Any other non-zero exit is a real failure: report stderr and stop.

3. **Open the board** — follow `/kanban-open` (read `../kanban-open/SKILL.md`): detach `serve` with `nohup … &` so it
   does not wedge the session and outlives `agy`.

4. **Tell the user to commit** `.kanban/board.json`, `.kanban/config.json`, and `.kanban/merge.sh`. `merge.sh` is a
   deprecated fallback for landing a branch by hand (`.kanban/merge.sh <branch>`) when no loop runs; normally they press
   **Accept** instead. The ⚙ gear in the board header edits config later; the rest of `.kanban/` is machine-local and
   already gitignored.
