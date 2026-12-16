---
name: kanban-open
description: Serve this project's Kanban board and open it in a browser. Reuses a server that is already running instead of starting a second.
---

# /kanban-open — put the board on screen

Start this project's board UI and open it in the user's browser, reusing an already-running server if one is up.

Resolve `<plugin-root>` from the absolute path of this `SKILL.md` file: it is three directories up
(`<skill-dir>/../../..`), so the launcher is `<plugin-root>/bin/kanban-mcp`.

1. **Run the launcher, never the bare binary** (`claude-kanban` isn't on `PATH` and may not exist yet on a fresh
   install). Add `--port <n>` after `serve` only when the user explicitly asked for a port — without it, `serve` tries
   4747 and picks a free port if another project holds it.

2. **Detach `serve` from the command session** via `run_command` (with `WaitMsBeforeAsync: 10000`) so it doesn't block
   and outlives the `agy` session:

   ```bash
   log="$(mktemp)"
   nohup "<plugin-root>/bin/kanban-mcp" serve </dev/null >"$log" 2>&1 &
   pid=$!
   for _ in $(seq 1 30); do
     grep -q "http://127.0.0.1" "$log" && break
     kill -0 "$pid" 2>/dev/null || break
     sleep 1
   done
   cat "$log"
   rm -f "$log"
   ```

   (Append `--port <n>` after `serve` if requested.) Do not re-run `serve` while a startup is already in flight — each
   invocation opens the browser. The 30-second wait covers a first run where the launcher downloads or builds the binary.
   Expect one of two lines:
   - `Serving the board on http://127.0.0.1:<port>/  (ctrl-c to stop)` — you started it.
   - `This board is already being served on http://127.0.0.1:<port>/ (pid N) — not starting a duplicate.` — one was
     already up; nothing is wrong, and the browser still opens.

   If neither appeared, the log output says why — e.g. a first-run `cargo build` still compiling (tell the user it is
   building and to re-run `/kanban-open` in a minute or two) or the no-board error below. `.kanban/serve.pid` records
   the live `pid` and `port` once running.

3. **Report the URL** either way and note that the server keeps running in the background until stopped (pid recorded in
   `.kanban/serve.pid`). If stderr says `no board at … — run 'claude-kanban init' first`, tell the user to run
   `/kanban-init` — don't run `init` yourself unless asked.
