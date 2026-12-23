# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

A Rust TUI that monitors Claude Code sessions (status, summary, running work, CPU and memory) and opens, stops or removes them. `README.md` describes the keys, statuses and limits; keep it and the footer hint in `src/ui.rs` in step with key or column changes.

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

Data flows one way: `main.rs` runs a thread that every 2s calls `agents::fetch` (CLI plus job files), passes the result through `agents::Tracker`, samples processes (`procs.rs`), and sends a `Snapshot` over a channel to the UI loop. `ui::App` holds the list and selection and draws it. `open.rs` turns a selected session into a `claude` command; `main.rs` either hands over the terminal to it (`attach` / `--resume`) or captures its output into the footer (`stop` / `rm`).

Decisions are kept in pure functions so they can be tested without a terminal or a `claude` install: `agents::build` (takes JSON text and a job-file lookup), `procs::tree_usage`, `open::plan` / `open::manage`, and `App` drawn on ratatui's `TestBackend`. Tests build `Session`s by feeding JSON to `build`.

## Things that aren't obvious from the code

- `claude agents --json --all` is documented. `~/.claude/jobs/<id>/state.json` is not: every field read from it must stay optional, so a format change blanks columns instead of breaking the list.
- In that file, `fan[]` lists what is running now, including foreground commands and what subagents started, but can keep finished subagents. `inFlight.tasks` counts only the session's own tasks, monitors included, and omits foreground commands. `agents::running` combines them; check any change against a live agent, not just fixtures.
- Interactive sessions have no job file, and the CLI lists them only while they run. That is why `Tracker` remembers them for the life of the dashboard.
- `Status` variant order is the row sort order.
- Terminal handoff order matters: disable mouse capture before raw mode (disabling capture restores a saved console mode), and drain queued input after the child exits.
- A new status, column or key needs checking in a real terminal too: opening, detaching and mouse input can't be driven from tests.

## Design notes

`docs/superpowers/specs/2026-12-23-agent-dashboard-design.md` records the original decisions; later revisions are noted inside it.
