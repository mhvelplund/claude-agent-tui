# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

A Rust TUI that monitors Claude Code sessions (status, summary, model, context, running work, CPU and memory) and opens, stops, removes, starts, peeks at or hands them off. `README.md` describes the keys, statuses and limits; keep it and `KEYS` in `src/popups.rs` (footer hint and help popup) in step with key or column changes.

## Commands

```sh
cargo run --release
cargo test
cargo test status_follows_precedence        # one test by name
cargo test open::                           # one module
cargo clippy --all-targets -- -D warnings
cargo fmt
```

On Windows a build fails with "Access is denied" while the dashboard from that profile is running. Ask the user to quit it; don't kill it.

## Architecture

Data flows one way: `main.rs` runs a thread that every 2s calls `agents::fetch` (CLI, job files and transcripts), passes the result through `agents::Tracker`, samples processes (`procs.rs`), and sends a `Snapshot` over a channel to the UI loop. `ui::App` holds the list, selection and open popup, draws them, and turns a key into an `Action` that `main.rs` carries out. Slow commands run on threads in `main::Work` and send a `Report` back. `open.rs` turns a selected session into a `claude` command; `main.rs` either hands over the terminal to it (`attach` / `--resume`) or captures its output into the footer (`stop` / `rm`).

Decisions are kept in pure functions so they can be tested without a terminal or a `claude` install: `agents::build` (takes JSON text and a job-file lookup), `procs::tree_usage`, `open::plan` / `open::manage` and the other argument builders there, `transcript::parse_tail` / `excerpt`, `handoff::Handoff::step`, and `App` drawn on ratatui's `TestBackend`. Tests build `Session`s by feeding JSON to `build`.

## Things that aren't obvious from the code

- `claude agents --json --all` is documented. `~/.claude/jobs/<id>/state.json` is not: every field read from it must stay optional, so a format change blanks columns instead of breaking the list.
- In that file, `fan[]` lists what is running now, including foreground commands and what subagents started, but can keep finished subagents. `inFlight.tasks` counts only the session's own tasks, monitors included, and omits foreground commands. `agents::running` combines them; check any change against a live agent, not just fixtures.
- Transcripts (`~/.claude/projects/*/<session>.jsonl`) are undocumented too, and reach many megabytes: the refresh reads only the tail, and only after a change. `transcript::window` lists context window sizes by model; extend it for new generations.
- `claude --bg --resume <id>` with any option starts a copy under a new id; without options it continues the session with its saved ones. Handoff relies on the copy, since a plan-mode session would stop at a permission prompt.
- No command renames a session. `claude -p --resume <session> "/rename x"` works only on a stopped one, so `rename.rs` types `/rename` into a running one over a hidden `claude attach`. It must see an empty prompt first: Enter would otherwise send the user's draft or answer a permission question. It reads the screen, so check it after Claude Code UI changes. A second attach disconnects the first.
- The quota comes from `claude -p "/usage"`, which makes no model request. The service behind it is rate limited, so `quota::due` spaces the checks and holds back after a failure.
- Testing from Git Bash: a `/rename` argument is rewritten to a file path unless `MSYS_NO_PATHCONV=1` is set.
- A background session may not edit a repository's shared checkout (`worktree.bgIsolation`), whatever its permission rules allow. The handoff copy therefore writes a draft in the temp folder, and the dashboard moves it.
- `claude rm` can delete the session's worktree. Never run it on a handoff copy that shares one.
- `claude -p` runs are listed as interactive sessions while they run. Peeks and quota checks are named `agents::HELPER_NAME` so `build` can drop them.
- AltGr arrives as Ctrl+Alt on Windows, and a paste as separate key presses: use `form::typed` for text, and keep handling all waiting input before a redraw.
- A click is turned into the key it stands for (`form::Hints` for the hint rows), and widgets keep their own hit areas from the last draw.
- Interactive sessions have no job file, and the CLI lists them only while they run. That is why `Tracker` remembers them for the life of the dashboard.
- The fire (`fire.rs`) is painted over the finished dashboard, before any popup, so popups stay flat black. It skips bold, colored and reversed cells, so give text that must stand out one of those styles; plain and dim text gets a tint. Sparks (`$`) also keep two cells away from any text.
- `ui::blacken` runs last in `App::draw` and turns `Color::Reset` into fixed grey on black, so buffers in tests never hold `Reset`. The fire needs `Reset` to recognize plain cells, so it must run before.
- `Status` variant order is the default row sort order.
- Terminal handoff order matters: disable mouse capture (`capture_input`) before raw mode (disabling capture restores a saved console mode), and drain queued input after the child exits.
- A new status, column or key needs checking in a real terminal too: opening, detaching and mouse input can't be driven from tests.

## Releasing

`README.md` has the steps. `.github/workflows/release.yml` never rebuilds a zip that is already attached to a release: winget manifests pin its SHA256. `wingetcreate update` copies the previous manifest in `microsoft/winget-pkgs`, so a change to the dependencies, command name or description has to be made there by hand. `packaging/winget/` holds only the first, hand-made submission.

## Design notes

`docs/superpowers/specs/2026-12-23-agent-dashboard-design.md` records the original decisions; later revisions are noted inside it.
