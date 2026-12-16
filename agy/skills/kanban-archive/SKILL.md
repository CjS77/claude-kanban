---
name: kanban-archive
description: Move long-since-completed Kanban tickets out of board.json into an append-only .kanban/archive.json to keep the live board small.
disable-model-invocation: true
---

# /kanban-archive — retire old done tickets off the live board

The optional argument is how old "old" is: `{n}d`, `{n}m`, or `{n}y` (days, months, years); **defaults to `30d`**.

Resolve `<plugin-root>` from the absolute path of this `SKILL.md` file (`<skill-dir>/../../..`) and run via
`run_command`:

```bash
"<plugin-root>/commands/scripts/kanban-archive.sh" [age]
```

Guarantees: **only landed work moves** (only `done` tickets have an age); **done epics move with their tickets** while
no remaining ticket names them; **dependencies stay intact** (held back while a remaining ticket depends on them, so a
run leaving a few old tickets behind is normal); **append-only**; and the **version is bumped** with atomic writes, so
the live board reloads smaller. The 🗄️ toggle shows the archive as a read-only fifth column.

It prints how many tickets moved (ids/titles), or `nothing … to archive`. Exit codes: **2** no `.kanban/` (run
`/kanban-init`), **3** bad age, **4** `date` couldn't compute the cutoff.
