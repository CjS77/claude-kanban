# Using the board with Antigravity (agy)

This repository is also a native Google Antigravity plugin (`.antigravity-plugin/plugin.json`, `mcp_config.json`,
`rules/kanban.md`, `agy/skills/`, and `agents/`), exposing the same board surface to the `agy` CLI, Antigravity App, and
Antigravity IDE:

- the `kanban` MCP server (`mcp_config.json`), launched through the same first-run launcher (`bin/kanban-mcp`) with
  `--agent agy` so claims, landings, notes, and auto-review comments are stamped `agy`;
- all eight slash commands as Antigravity skills: `/kanban-init`, `/kanban-open`, `/kanban-work`, `/kanban-review`,
  `/kanban-delegate`, `/kanban-ticket`, `/kanban-epic`, and `/kanban-archive`;
- the `kanban-worker` and `kanban-reviewer` custom subagents (plus the shared `kanban-effort-*` definitions, all marked
  `mainAgent: false` so they stay out of your primary `/agents` selector);
- the workflow contract (`rules/kanban.md`), scoped with `trigger: model_decision` so unrelated repositories without a
  `.kanban/` board pay no context overhead.

## Install

You need `git` and `agy` — nothing else on the five released platforms (Linux x86_64/aarch64, macOS Intel/Apple silicon,
Windows x86_64): on first run `bin/kanban-mcp` downloads the release binary matching the plugin version, verifies its
checksum, and installs it (falling back to `cargo build --release` when offline or on another platform).

### Option 1: Install directly from GitHub (recommended)

From your terminal:

```bash
agy plugin install https://github.com/CjS77/claude-kanban
```

Or inside an interactive `agy` session:

```text
/plugin install https://github.com/CjS77/claude-kanban
```

This installs the plugin globally into `~/.gemini/config/plugins/kanban/`.

### Option 2: Install from a local clone (or for plugin development)

```bash
git clone https://github.com/CjS77/claude-kanban ~/tools/claude-kanban
agy plugin install ~/tools/claude-kanban
```

Install from a clean clone, not from a working checkout you also use with a board: `agy plugin install <path>` copies the
whole directory, including the gitignored `.kanban/` and `target/`, into the plugin directory.

To share the plugin with a team at the **workspace** level without copying files into `~/.gemini/config/plugins/`,
register a local clone in your project's `.agents/plugins.json`:

```json
{
  "entries": [
    { "path": "~/tools/claude-kanban" }
  ]
}
```

Or copy/symlink the directory into `.agents/plugins/kanban` (workspace-only) or `~/.gemini/config/plugins/kanban`
(global).

### Verify the install

```bash
agy plugin list
agy plugin list --json
```

`kanban` should appear as `enabled` with **8 skills**, **7 agents**, **1 rule**, and **1 MCP server** (`kanban`).

If you are hacking on the plugin repository itself, validate the manifest and components with:

```bash
agy plugin validate .
```

(`agy plugin validate` prints two expected multi-tool warnings for Claude Code's `.mcp.json` and `commands/` directory —
Antigravity intentionally ignores those in favor of `mcp_config.json` and `agy/skills/`.)

### Windows note

Antigravity expands `${PLUGIN_ROOT}` only in `args`, `env`, and `cwd` (not `command`), so `mcp_config.json` invokes
`sh` with `${PLUGIN_ROOT}/bin/kanban-mcp`. On Linux, macOS, WSL, and Windows with Git's `sh` on `PATH` this works out
of the box. On native Windows PowerShell where `sh` is not on `PATH`, either add Git for Windows' `bin` folder to
`PATH` or register the Windows `.cmd` launcher in `~/.gemini/config/mcp_config.json`:

```json
{
  "mcpServers": {
    "kanban": {
      "command": "cmd",
      "args": ["/c", "C:\\Users\\<you>\\.gemini\\config\\plugins\\kanban\\bin\\kanban-mcp.cmd", "mcp", "--agent", "agy"]
    }
  }
}
```

## First run & commands

Start a new `agy` session in your project and run `/kanban-init` — it seeds `.kanban/board.json`, `.kanban/config.json`,
`.kanban/.gitignore`, and `.kanban/merge.sh`, then opens the board in your browser. Commit `.kanban/board.json`,
`.kanban/config.json`, and `.kanban/merge.sh`.

| `agy` command | Claude Code equivalent | Purpose |
| --- | --- | --- |
| `/kanban-init` | `/kanban:init` | Seed `.kanban/` and open the board in your browser |
| `/kanban-open [--port <n>]` | `/kanban:open` | Serve and open an existing board (reuses a running server) |
| `/kanban-work [id] [--one] [--push]` | `/kanban:work` | Run the work loop (opt-in only; `disable-model-invocation: true`) |
| `/kanban-review [id] [--one]` | `/kanban:review` | Run the code-review loop (opt-in only) |
| `/kanban-delegate <id> [--label …] [--agent …]` | `/kanban:delegate` | Mirror a ticket to a GitHub issue for an external daemon |
| `/kanban-ticket <num>` | `/kanban:ticket` | Fetch one ticket without reading the whole board |
| `/kanban-epic <num>` | `/kanban:epic` | Fetch one epic and its tickets |
| `/kanban-archive [<age>]` | `/kanban:archive` | Move old `done` tickets into `.kanban/archive.json` |

## Differences from Claude Code

The board files (`.kanban/`), browser UI, worktrees, and landing proofs are identical across Claude Code, opencode, and
Antigravity — sessions from all three can share the same board. What differs is harness plumbing:

- **Slash commands use hyphens, not colons.** Antigravity requires lowercase `kebab-case` skill names, so `/kanban:work`
  becomes `/kanban-work`, `/kanban:init` becomes `/kanban-init`, and so on. Opt-in loops and destructive actions
  (`/kanban-work`, `/kanban-review`, `/kanban-delegate`, `/kanban-archive`) set `disable-model-invocation: true` so the
  agent never triggers them spontaneously.
- **MCP server namespacing and lazy loading.** Antigravity namespaces plugin MCP servers as `<plugin-name>_<server-key>`,
  so the `kanban` server appears as `kanban_kanban` (`call_mcp_tool` with `ServerName: "kanban_kanban"`, tools
  `kanban_board`, `kanban_next`, `kanban_claim`, etc.). Tools are lazy-loaded by default, keeping context usage minimal
  in projects without a board.
- **Per-ticket `model` and role defaults map to Antigravity subagent tiers.** Antigravity's `invoke_subagent` accepts
  four model tiers: `pro`, `flash`, `flash_lite`, and `inherit`. Set `.kanban/config.json` to those tiers (or recognized
  family aliases `neon`/`carbon` → `pro`, `hydrogen` → `flash`):

  ```json
  {
    "models": ["pro", "flash", "flash_lite"],
    "implement_model": "flash",
    "refine_model": "pro"
  }
  ```

  Any model outside those tiers (such as Claude aliases `opus`/`sonnet` or opencode `provider/model` ids) runs on
  `inherit`, and the loop posts a `kanban_note` on the card recording requested vs. actual — never silently ignored.
- **Per-ticket `effort` has no subagent override in `agy`.** `invoke_subagent` does not expose a per-subagent thinking
  effort parameter; subagents inherit the session's effort level, and `/kanban-work` always posts a `kanban_note` when a
  card's `effort` could not be applied. When exact model and effort matter for a specific ticket, launch a session with
  `agy`'s CLI flags (or switch with `/model` and `/effort <level>` inside the TUI) and run `/kanban-work <ticket-id>`
  to work just that one ticket:

  ```bash
  agy --model gemini-4-neon --effort xhigh
  # then inside the session:
  /kanban-work K-42
  ```

- **The MCP server finds your project without its working directory.** `agy` starts plugin MCP servers in the plugin's
  own directory and passes no workspace variable, so `claude-kanban mcp` locates the board in this order: `--store` /
  `KANBAN_STORE`; the client's MCP roots; its working directory, unless that is inside `PLUGIN_ROOT`; the working
  directory of the `agy` process that launched it (Linux and macOS). If none names a project, the board tools return an
  error rather than serving a board from the plugin directory. Start `agy` inside the project, or set `KANBAN_STORE` to
  the project's `.kanban` directory. The server's startup log line names the store and where it came from.
- **No working directory survives between shell calls.** Like opencode, `agy`'s `run_command` runs each command in a new
  shell. `/kanban-work` and `kanban-worker` therefore root every command at the worktree path (`cd <path> && …`,
  `git -C <path> …`) and use absolute paths for file reads and edits.
- **Idling uses `schedule`, not a shell sleep loop.** When the board runs dry (or while topping up in parallel mode),
  `/kanban-work` and `/kanban-review` schedule a reactive timer via `agy`'s `schedule` tool (`TimerCondition: "any"`)
  and end their turn so returning subagents or user messages wake them immediately.
- **`serve` detaches via `nohup`.** `/kanban-open` detaches `bin/kanban-mcp serve` with `nohup … &` so the board server
  keeps running after your `agy` session exits. Stop it later using the pid in `.kanban/serve.pid`.
- **Rules load on demand.** `rules/kanban.md` uses `trigger: model_decision`, so installing the plugin globally does not
  bloat conversations in repositories that do not have a `.kanban/` board.

## Update, disable, or uninstall

```bash
# Re-install to update to the latest version (bin/kanban-mcp refreshes the binary automatically)
agy plugin install https://github.com/CjS77/claude-kanban

# Temporarily disable or re-enable without removing files
agy plugin disable kanban
agy plugin enable kanban

# Uninstall completely
agy plugin uninstall kanban
```

Your `.kanban/` files belong to your repositories and are untouched by uninstalling the plugin.
