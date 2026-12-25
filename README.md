# claude-agent-tui

A terminal dashboard for Claude Code sessions: status, summary, model, effort, context use, running time, running shell
commands, subagents and monitors, and CPU and memory for each session's process tree. Open a session from the list;
leaving it brings you back. You can also start agents, peek at them and have them write a handoff document.

<p>
  <a href="docs/img/tui1.png" target="_blank"><img src="docs/img/tui1.png" alt="Session list" width="45%" align="left"></a>
  <a href="docs/img/tui2.png" target="_blank"><img src="docs/img/tui2.png" alt="Peek popup with a session's progress" width="45%" align="right"></a>
  <br clear="all"><br>
  <a href="docs/img/tui3.png" target="_blank"><img src="docs/img/tui3.png" alt="New agent form" width="45%" align="left"></a>
  <a href="docs/img/tui4.png" target="_blank"><img src="docs/img/tui4.png" alt="Settings popup with columns and sorting" width="45%" align="right"></a>
  <br clear="all">
</p>

## Install

On Windows x64, once Microsoft has accepted the package into winget:

```powershell
winget install mhvelplund.claude-agent-tui
```

Until then, or without winget, unzip the download from the
[latest release](https://github.com/mhvelplund/claude-agent-tui/releases/latest) and put `claude-agent-tui.exe` on your
`PATH`. That needs the Microsoft Visual C++ runtime, which winget installs for you.

## Run

Needs `claude` on your `PATH`.

```sh
cargo build --release
cargo install --path .   # then: claude-agent-tui
```

## Keys

| Key                             | Action                                                   |
|---------------------------------|----------------------------------------------------------|
| `↑` `↓` / `j` `k` / mouse wheel | select                                                   |
| `Enter` / click                 | open the session                                         |
| `n`                             | start a new background agent                             |
| `h`                             | write a handoff document and stop the background session |
| `p`                             | peek: a summary and progress estimate                    |
| `r`                             | rename the background session                             |
| `s`                             | `claude stop` the selected background session            |
| `x` / `Del`, twice              | `claude rm` it                                           |
| `,` / `Ctrl+,` / `AltGr+,`      | settings: columns and sorting                            |
| `c`                             | turn the fire in the background on or off                |
| `?`                             | show the keys                                            |
| `q` / `Esc` / `Ctrl+C`          | quit the dashboard                                       |

Removing takes a second press within a second; until then the footer says `x again to remove`.

The mouse works too: the hints at the bottom of the screen and of popups can be clicked, as can `[ Start ]`, the
dropdowns, the checkboxes and the entries in the folder and file lists. A click in a text box moves the cursor there.
Clicks outside a popup do nothing.

The text fields (prompt, new name, file name) edit as in bash: `Ctrl+W` removes the word before the cursor, `Ctrl+U`
and `Ctrl+K` the line before and after it, and `Ctrl+Y` puts back what was removed. VS Code's terminal keeps `Ctrl+K`
for itself unless `terminal.integrated.allowChords` is off.

In a popup, `Esc` closes it. Windows Terminal and VS Code open their own settings with `Ctrl+,`, so use `,` or `AltGr+,`
there.

Inside a background session, `Ctrl+Z` detaches and returns to the dashboard. The agent keeps running. `←` on an empty
prompt and `/exit` also detach, but go to Claude's own agent view first; quit that to get back.

Background sessions open with `claude attach`. An interactive session that is running in another terminal can't be
opened. One that ends while the dashboard is open stays listed as stopped, and opens with `claude --resume`.

## New agent

`n` asks for a folder, then a prompt, a model (`fable`, `opus`, `sonnet` by default, or `haiku`) and a mode: `plan` (the
default) or `auto`. `Ctrl+Enter` starts the agent
from the prompt, `Enter` adds a line to it, and `Tab` moves on to the model, the mode and `[ Start ]`. Some terminals
can't tell `Ctrl+Enter` from `Enter`; there, use `[ Start ]`. The effort
is your Claude Code default. Claude refuses folders you haven't trusted yet; run `claude` there once first.

VS Code's terminal is one of them. To make `Ctrl+Enter` work there, add this to its `keybindings.json`
("Preferences: Open Keyboard Shortcuts (JSON)"):

```json
{
  "key": "ctrl+enter",
  "command": "workbench.action.terminal.sendSequence",
  "args": { "text": "\n" },
  "when": "terminalFocus"
}
```

## Handoff

`h` asks where to save the document, then stops the session for good. A temporary copy of the session, with the whole
conversation and the same model, writes what another agent needs to continue, and is then removed. The copy edits files
without asking (`acceptEdits`), is told to touch only the document, and shows as an extra row, `Writing handoff: …`,
while it works. It writes in the system temp folder, since a background session may not edit a repository's checkout;
the dashboard then moves the document to the path you chose.

- No agent takes over the work. The document waits until you give it to one, and says so at the top.
- If the copy asks something or fails, it is left in the list for you to open.
- If you quit the dashboard before it is done, the copy finishes the document but stays in the list.
- In a git worktree the copy is only stopped, because removing a session can delete its worktree.

## Peek

`p` has Haiku read the session's first request, plans, task lists and latest activity, and sum up where it is. The
percentage is Haiku's estimate from the agent's own plan; the agent isn't asked, so it isn't disturbed. Nothing is
saved, but each peek uses a little of your plan's usage.

## Rename

`r` opens a box with the current name. `Enter` sets it. `Shift+Enter`, or `Enter` on an empty box, has the session pick
its own name, like `/rename` without a name. `Ctrl+U` clears the text before the cursor. Some terminals can't tell `Shift+Enter` from
`Enter` unless they are set up for it; Claude Code's `/terminal-setup` does that for VS Code.

A running session is renamed by briefly attaching to it in a hidden terminal and typing `/rename`. That is refused if
its prompt holds a draft or a question. If you have the session open in another terminal, that one is disconnected; the
session keeps running.

## Settings

`,` picks the visible columns, the column to sort by (it can be hidden) and the order. Missing values sort last.
Settings are saved in `claude-agent-tui/settings.json` in your user config folder (`%APPDATA%` on Windows, `~/.config`
on Linux, `~/Library/Application Support` on macOS).

The file also remembers whether the fire is on.

## Fire

A dim fire burns in the lower two thirds of the screen, behind plain text and in empty space. `c` turns it off or on. It
needs a terminal with 24-bit True Color, and is off if `NO_COLOR` is set.

The dashboard's background is always black, with or without the fire and whatever the terminal's theme, and popups
cover the fire. Only the terminal's own margin around the text keeps the theme's color.

Now and then a `$` rises from the flames and fades out: money burning.

The flames are half-block characters, so they end up in text you copy off the screen. While the fire is on, the screen is
redrawn ten times a second rather than five; over a slow SSH connection, turn it off.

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
- `MODEL`, `EFFORT` and `CTX`: the latest reply in the session's transcript, `projects/*/<session>.jsonl` under
  `~/.claude`. `CTX` is the share of the model's context window in use, from a built-in list of window sizes; for models
  not on the list it is the number of tokens. This format is undocumented too.
- `RUNTIME`: time since the session was created, including time spent waiting. It stops when the session is done,
  stopped or failed.
- The bottom right corner shows how much of your 5-hour usage limit is spent and when it resets, from
  `claude -p "/usage"`. Asking uses none of your quota. It is checked every minute while any session is working, and
  every 5 minutes otherwise or after a failed check. It only shows with a Claude subscription.
- Summary and counts: `jobs/<id>/state.json` under `~/.claude` (or `CLAUDE_CONFIG_DIR`). This format is undocumented, so
  a Claude Code update could blank these columns.
- CPU (percent of the whole machine) and memory: the session's process and its descendants.

A `-` means the value isn't available: interactive sessions have no job file, and exited sessions have no process.

## Limits

- With every column on, names and summaries are cut short below about 130 characters. Hide some in the settings.
- `claude` must resolve to an executable. On Windows an npm `claude.cmd` shim isn't found; the native installer's
  `claude.exe` is.
- Only tested on Windows with Claude Code 2.1.357.

## Releasing

1. Set the new version in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and merge that to `main`.
2. Publish a GitHub release with the tag `v<version>`.

The [release workflow](.github/workflows/release.yml) then tests and builds, attaches the zip and its checksum to the
release, and opens a pull request against `microsoft/winget-pkgs`. The release is public without a download until it
finishes. Re-running a failed run is safe: a zip that is already attached is reused, and no second pull request is
opened.

- winget submission needs the `WINGET_TOKEN` secret, a classic personal access token with the `public_repo` scope, and
  an earlier version already accepted into winget.
- A pre-release gets the zip but is not submitted to winget.
- To run the workflow for an existing release, for instance once the first version is accepted into winget, or after
  turning a pre-release into a full release, use **Actions → release → Run workflow** and give the tag. GitHub only
  offers to re-run a failed run for 30 days.

## License

[MIT](LICENSE)
