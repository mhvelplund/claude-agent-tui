# Rust TUI dashboard for Claude agents

## Context
You want one terminal screen that shows what every Claude session is doing (summary, status, running sub-tasks and monitors, CPU and memory) and opens any of them, returning to the dashboard when you exit. `claude-agent-tui/` was empty when I looked. cargo 1.100.1 and Claude Code 2.1.357 are installed.

## Approaches considered
1. **Read `~/.claude` files only.** Fastest, but the whole list depends on undocumented formats.
2. **`claude agents --json --all` only.** Documented, about 0.2s per call, but has no summary or task counts.
3. **Both (chosen, my call).** The CLI gives the list and status; job files add detail. If the file format changes, only the extra columns go blank.

## Your decisions
- Show both background and interactive sessions.
- Background agents open with `claude attach <id>`; ended interactive sessions with `claude --resume <sessionId>`.

## Data
| Column | Source |
|---|---|
| name, cwd, pid, kind, `status`, `state` | `claude agents --json --all` |
| summary | `~/.claude/jobs/<id>/state.json` → `detail` |
| sub-tasks, monitors | same file → `inFlight` (`tasks`, `drainableMonitors`) and `fan[]` (by `kind`) |
| CPU, memory | `sysinfo`: the session's `pid` plus all its descendants |

Interactive sessions have no job file, so summary and counts show `-`. `~/.claude` honors `CLAUDE_CONFIG_DIR`.

**Counting rule (corrected against a live agent during the build).** Monitors = `fan[]` entries of kind `monitor` (or `drainableMonitors` if larger). Sub-tasks = `inFlight.tasks` minus monitors. `inFlight.tasks` includes monitors; `fan[]` also lists subagents' own shells and foreground commands, so it isn't counted directly.

**Revised after first use.** Three columns: `SHELLS` = `fan[]` entries of kind `shell`; `TASKS` = other non-monitor, non-`pr` entries, capped at `inFlight.tasks` minus monitors (finished subagents can stay listed); `MON` as above. This replaces the sub-task rule above.

## Status
First match wins:

| Condition | Label | Color |
|---|---|---|
| `status=waiting` or `state=blocked` | waiting | yellow (show `waitingFor`) |
| `status=busy` or `state=working` | working | cyan |
| `state=failed` | failed | red |
| `state=stopped` | stopped | grey |
| `state=done` | done | green |
| otherwise | idle | white |

`working` and `failed` aren't in your list; both exist in Claude Code, so I added colors for them.

## Behavior
- Table: status, name, summary, sub-tasks, monitors, CPU, mem. A footer shows the selected row's cwd, full summary and key help.
- Sorted waiting, working, idle, failed, done, stopped. Selection follows the session ID across refreshes.
- ↑/↓ or j/k to move, Enter or a single click to open, mouse wheel to scroll, q to quit.
- Refresh every 2s on a background thread so input never stalls. CPU is a percentage of the whole machine.
- **Open:** background → `claude attach <id>` (also restarts a stopped one). Live interactive → footer message "open in another terminal". Ended interactive → `claude --resume <sessionId>` in its cwd.
- `claude agents` lists only *active* interactive sessions. So the dashboard keeps ones it has seen end during this run, marked stopped, and those can be resumed. Older ones don't appear.
- **Handoff:** leave the alternate screen, disable raw mode and mouse capture, run `claude` with inherited stdio, then restore, redraw and drain queued input. Ignore Ctrl+C in the dashboard while the child runs.
- Detach with ← on an empty prompt or `/exit`; the agent keeps running.
- Errors (CLI fails, bad JSON, attach exits non-zero) show in the footer; the last good list stays on screen.

## Files
`git init`, `cargo init`, then `cargo add ratatui crossterm sysinfo serde serde_json anyhow ctrlc`.

- `src/main.rs`: event loop, refresh thread, terminal setup and restore (including on panic)
- `src/agents.rs`: run the CLI, read job files, merge, derive status, remember ended sessions
- `src/procs.rs`: process-tree CPU and memory (skip children older than their parent, which guards against PID reuse)
- `src/open.rs`: pick the command for a session and run the handoff
- `src/ui.rs`: table, footer, row hit-testing for clicks
- `docs/superpowers/specs/2026-12-23-agent-dashboard-design.md`: a copy of this design
- `README.md`: install, keys, limits

## Build order (test first for the pure logic)
1. Parsing and status mapping in `agents.rs`, with fixtures modeled on real `agents --json` and `state.json` output (no personal content).
2. Process-tree aggregation and open-command selection.
3. Table and footer, tested with ratatui's `TestBackend`.
4. Event loop, mouse, handoff.

I'll build it inline, with no subagents.

## Verification
- `cargo test`, `cargo clippy -- -D warnings`.
- `cargo run`: compare rows and statuses with `claude agents`, and CPU/mem with Task Manager.
- Start a throwaway `claude --bg --model haiku` agent that launches a subagent, a background shell and a monitor. Check the counts against its `state.json`, and that it turns yellow when it asks a question. This uses a small amount of your plan's usage. Remove it afterwards with `claude rm`.
- Attach, detach and check the dashboard redraws cleanly, with keys and mouse still working. You'd run this step in your real terminal, since I can't drive an interactive console from here.

## Revision: columns, settings, new agent, handoff and peek (0.2.0)
**Your decisions**
- `h` is handoff and `?` is help.
- `RUNTIME` is age since creation, frozen when finished. `CTX` is a percentage, or tokens if the window size is unknown.
- After starting an agent the dashboard stays open with it selected. New agents default to plan mode.
- A handed-off session never runs again; the document has to be enough for another agent to continue.
- A peek includes how much of the planned work is done.

**My calls**
- Handoff is written by a temporary copy. Continuing the session itself keeps its saved mode, and in plan mode it waits at a permission prompt. `--add-dir` refuses untrusted folders, so the copy gets a rule for the one file instead.
- Peek estimates progress from the transcript. The CLI can't question a running agent without interrupting it.
- Both pickers are drawn in the terminal rather than native, so they work over SSH.
- `,` is bound as well as `Ctrl+,`, which Windows Terminal and VS Code keep for themselves.
- Hidden columns are saved rather than visible ones, so new columns start out visible.
- The mouse is ignored while a popup is open.
- `r` renames: Enter sets the name, Shift+Enter lets the session pick (your decision). An empty box does the same, for terminals that can't report Shift+Enter (my call).
- The 5-hour quota, bottom right, comes from `claude -p "/usage"`. A first version read a file written by your own status line script, which other people don't have.

## Revision: handoff draft and model choice
- The handoff copy writes in the temp folder and the dashboard moves the file. A background session may not edit a repository's shared checkout, and turning that guard off would let the copy edit the whole checkout.
- New agents take a model from a dropdown, `sonnet` unless changed.
- Nobody picks up a handoff by itself (your decision). The prompt and the document say so, and the copy that writes it is named `Writing handoff: …`.
