# claude-agent-tui

A terminal dashboard for Claude Code sessions: status, summary, running shell commands, subagents and monitors, and CPU
and memory for each session's process tree. Open a session from the list; leaving it brings you back.

## Run

Needs `claude` on your `PATH`.

```sh
cargo build --release
cargo install --path .   # then: claude-agent-tui
```

## Keys

| Key                             | Action                                         |
|---------------------------------|------------------------------------------------|
| `↑` `↓` / `j` `k` / mouse wheel | select                                         |
| `Enter` / click                 | open the session                               |
| `s`                             | `claude stop` the selected background session  |
| `x` / `Del`                     | `claude rm` it, immediately and without asking |
| `q` / `Esc` / `Ctrl+C`          | quit the dashboard                             |

Inside a background session, `Ctrl+Z` detaches and returns to the dashboard. The agent keeps running. `←` on an empty
prompt and `/exit` also detach, but go to Claude's own agent view first; quit that to get back.

Background sessions open with `claude attach`. An interactive session that is running in another terminal can't be
opened. One that ends while the dashboard is open stays listed as stopped, and opens with `claude --resume`.

## Status

| Status            | Color  |
|-------------------|--------|
| waiting for input | yellow |
| working           | cyan   |
| idle              | white  |
| failed            | red    |
| done              | green  |
| stopped           | grey   |

## Where the data comes from

- The list and status: `claude agents --json --all`, every 2 seconds.
- `SHELLS` counts running shell commands, foreground or background, including ones started by subagents. `TASKS` counts
  running subagents and `MON` monitors. Very short commands can be missed, and a session that is only thinking shows 0.
- Summary and counts: `jobs/<id>/state.json` under `~/.claude` (or `CLAUDE_CONFIG_DIR`). This format is undocumented, so
  a Claude Code update could blank these columns.
- CPU (percent of the whole machine) and memory: the session's process and its descendants.

A `-` means the value isn't available: interactive sessions have no job file, and exited sessions have no process.

## Limits

- `claude` must resolve to an executable. On Windows an npm `claude.cmd` shim isn't found; the native installer's
  `claude.exe` is.
- Only tested on Windows with Claude Code 2.1.357.
