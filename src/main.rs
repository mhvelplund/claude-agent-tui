//! A terminal dashboard for Claude Code sessions.

mod agents;
mod columns;
mod open;
mod procs;
mod transcript;
mod ui;

use std::{
    collections::HashMap,
    io::stdout,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

use anyhow::Result;
use jiff::Timestamp;
use ratatui::{
    DefaultTerminal,
    crossterm::{
        event::{
            self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind,
            KeyModifiers, MouseButton, MouseEventKind,
        },
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
};

use crate::{agents::Session, procs::Usage, transcript::Transcripts, ui::App};

const REFRESH: Duration = Duration::from_secs(2);

struct Snapshot {
    /// `Err` keeps the last good list on screen.
    sessions: Result<Vec<Session>, String>,
    usage: HashMap<u32, Usage>,
}

fn main() -> Result<()> {
    // Ctrl+C is a key press here. While `claude` has the terminal it is a signal
    // sent to both of us, and only `claude` should act on it.
    ctrlc::set_handler(|| {})?;
    let snapshots = refresh()?;

    let mut terminal = ratatui::init();
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture);
        restore(info);
    }));
    let result = execute!(stdout(), EnableMouseCapture)
        .map_err(Into::into)
        .and_then(|()| run(&mut terminal, &snapshots));
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// Collects snapshots on a background thread, so input never waits for `claude`.
fn refresh() -> Result<Receiver<Snapshot>> {
    let mut sampler = procs::Sampler::new()?;
    let mut tracker = agents::Tracker::default();
    let mut transcripts = Transcripts::new(agents::config_dir());
    // CPU use needs earlier samples to compare against.
    sampler.sample();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        loop {
            let sessions = agents::fetch(&mut transcripts)
                .map(|list| tracker.update(list, now()))
                .map_err(|e| format!("{e:#}"));
            let procs = sampler.sample();
            let usage = sessions
                .iter()
                .flatten()
                .filter_map(|s| s.pid)
                .filter_map(|pid| Some((pid, procs::tree_usage(&procs, pid)?)))
                .collect();
            if sender.send(Snapshot { sessions, usage }).is_err() {
                break;
            }
            thread::sleep(REFRESH);
        }
    });
    Ok(receiver)
}

/// Milliseconds since the epoch.
fn now() -> i64 {
    Timestamp::now().as_millisecond()
}

fn run(terminal: &mut DefaultTerminal, snapshots: &Receiver<Snapshot>) -> Result<()> {
    let mut app = App::default();
    app.message = Some("Loading…".into());
    // A refresh error is cleared by the next good one; other messages by input.
    let mut stale = true;
    loop {
        for snapshot in snapshots.try_iter() {
            app.usage = snapshot.usage;
            match snapshot.sessions {
                Ok(sessions) => {
                    app.set_sessions(sessions);
                    if stale {
                        app.message = None;
                        stale = false;
                    }
                }
                Err(error) => {
                    app.message = Some(error);
                    stale = true;
                }
            }
        }
        app.now = now();
        terminal.draw(|frame| app.draw(frame))?;
        if !event::poll(Duration::from_millis(200))? {
            continue;
        }
        let open = match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                app.message = None;
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(());
                    }
                    KeyCode::Up | KeyCode::Char('k') => app.move_by(-1),
                    KeyCode::Down | KeyCode::Char('j') => app.move_by(1),
                    KeyCode::Char('s') => manage_selected(&mut app, "stop"),
                    KeyCode::Delete | KeyCode::Char('x') => manage_selected(&mut app, "rm"),
                    _ => {}
                }
                key.code == KeyCode::Enter
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    app.message = None;
                    app.select_at(mouse.column, mouse.row)
                }
                MouseEventKind::ScrollUp => {
                    app.move_by(-1);
                    false
                }
                MouseEventKind::ScrollDown => {
                    app.move_by(1);
                    false
                }
                _ => false,
            },
            _ => false,
        };
        if open {
            open_selected(terminal, &mut app)?;
        }
    }
}

/// Stops or removes the selected session. The next refresh shows the result.
fn manage_selected(app: &mut App, verb: &str) {
    let Some(session) = app.selected() else {
        return;
    };
    app.message = Some(match open::manage(session, verb) {
        open::Plan::Refuse(why) => why.into(),
        // The working directory is irrelevant here and may be gone by now.
        open::Plan::Run { args, .. } => open::capture(&args).unwrap_or_else(|error| error),
    });
}

/// Gives the terminal to `claude` until it exits.
fn open_selected(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let Some(session) = app.selected() else {
        return Ok(());
    };
    let (args, cwd) = match open::plan(session) {
        open::Plan::Run { args, cwd } => (args, cwd),
        open::Plan::Refuse(why) => {
            app.message = Some(why.into());
            return Ok(());
        }
    };

    // Mouse capture goes first: disabling it restores the console mode it saved.
    execute!(stdout(), DisableMouseCapture, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    terminal.show_cursor()?;

    let outcome = open::run(&args, &cwd);

    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen, EnableMouseCapture)?;
    terminal.clear()?;
    // Drop input typed or clicked for the child, so it can't reopen a session.
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }

    app.message = match outcome {
        Ok(status) if status.success() => None,
        Ok(status) => Some(format!("claude {} exited with {status}", args.join(" "))),
        Err(error) => Some(format!("could not run claude: {error}")),
    };
    Ok(())
}
