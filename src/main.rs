//! A terminal dashboard for Claude Code sessions.

mod agents;
mod columns;
mod fire;
mod form;
mod handoff;
mod open;
mod picker;
mod popups;
mod procs;
mod quota;
mod rename;
mod settings;
mod transcript;
mod ui;

use std::{
    collections::HashMap,
    fs,
    io::stdout,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use anyhow::Result;
use jiff::Timestamp;
use ratatui::{
    DefaultTerminal,
    crossterm::{
        event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind},
        execute, style,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
};

use crate::{
    agents::{Session, Status},
    handoff::{Handoff, Next},
    open::Launch,
    procs::Usage,
    quota::Quota,
    settings::Settings,
    transcript::Transcripts,
    ui::{Action, App},
};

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
        let _ = capture_input(false);
        restore(info);
    }));
    let result = capture_input(true)
        .map_err(Into::into)
        .and_then(|()| run(&mut terminal, &snapshots));
    let _ = capture_input(false);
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
    app.settings = Settings::load();
    app.true_color = true_color();
    let mut work = Work::new();
    work.watch_quota();
    let mut input = Input::default();
    app.message = Some("Loading…".into());
    // A refresh error is cleared by the next good one; other messages by input.
    let mut stale = true;
    loop {
        app.now = now();
        let mut refreshed = false;
        for snapshot in snapshots.try_iter() {
            app.usage = snapshot.usage;
            match snapshot.sessions {
                Ok(sessions) => {
                    app.set_sessions(sessions);
                    refreshed = true;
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
        if refreshed {
            work.follow(&mut app);
            let working = app.sessions.iter().any(|s| s.status == Status::Working);
            work.working.store(working, Ordering::Relaxed);
        }
        work.receive(&mut app);
        terminal.draw(|frame| app.draw(frame))?;
        let action = input.act(&mut app)?;
        match action {
            Action::None => {}
            Action::Quit => return Ok(()),
            Action::Open => open_selected(terminal, &mut app)?,
            Action::Manage(verb) => manage_selected(&mut app, verb),
            Action::SaveSettings => {
                if let Err(error) = app.settings.save() {
                    app.message = Some(format!("Settings not saved: {error:#}"));
                }
            }
            Action::Launch(launch) => work.launch(launch),
            Action::Handoff(session, path) => work.hand_off(*session, path),
            Action::Peek(session) => work.peek(*session),
            Action::Rename(session, name) => work.rename(*session, name),
        }
    }
}

#[derive(Default)]
struct Input {
    /// Read while looking ahead.
    next: Option<Event>,
}

impl Input {
    /// Waits briefly for input, then handles all there is up to the first action. A
    /// redraw per event would make long pastes crawl.
    fn act(&mut self, app: &mut App) -> Result<Action> {
        let mut patience = app.patience(now());
        while let Some(event) = self.read(patience)? {
            patience = Duration::ZERO;
            // The second press of a removal is timed from the first.
            app.now = now();
            let action = match event {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    let tab = key.code == KeyCode::Tab;
                    if (tab || popups::submits(key)) && app.typing_prompt() && self.more_typed()? {
                        app.paste(if tab { "\t" } else { "\n" });
                        continue;
                    }
                    app.on_key(key)
                }
                Event::Paste(text) => {
                    app.paste(&text);
                    Action::None
                }
                Event::Mouse(mouse) => app.on_mouse(mouse),
                _ => Action::None,
            };
            if action != Action::None {
                return Ok(action);
            }
        }
        Ok(Action::None)
    }

    fn read(&mut self, patience: Duration) -> Result<Option<Event>> {
        if let Some(event) = self.next.take() {
            return Ok(Some(event));
        }
        Ok(if event::poll(patience)? {
            Some(event::read()?)
        } else {
            None
        })
    }

    /// Windows sends a paste as key presses. A tab or Ctrl+Enter (some consoles' pasted
    /// line feed) with another press right behind it is pasted text, not a command. Its own release doesn't count: some
    /// terminals send that at the same moment.
    fn more_typed(&mut self) -> Result<bool> {
        while let Some(event) = self.read(Duration::ZERO)? {
            if !matches!(&event, Event::Key(key) if key.kind == KeyEventKind::Release) {
                self.next = Some(event);
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What a finished command means for the dashboard.
enum Report {
    Launched(Result<String, String>),
    /// The copy that writes a handoff document, by the document's path.
    Copied(PathBuf, Result<String, String>),
    HandedOff(String),
    Peeked(String, Result<String, String>),
    /// The old name, and what the session said.
    Renamed(String, Result<String, String>),
    Quota(Quota),
}

/// Commands too slow to wait for. Each runs on its own thread and reports back.
struct Work {
    sender: Sender<Report>,
    reports: Receiver<Report>,
    handoffs: Vec<Handoff>,
    peeking: Option<String>,
    launching: usize,
    finishing: usize,
    renaming: Vec<String>,
    /// Whether any session is working; decides how often the quota is checked.
    working: Arc<AtomicBool>,
}

impl Work {
    fn new() -> Self {
        let (sender, reports) = mpsc::channel();
        Self {
            sender,
            reports,
            handoffs: Vec::new(),
            peeking: None,
            launching: 0,
            finishing: 0,
            renaming: Vec::new(),
            working: Arc::default(),
        }
    }

    fn start(&self, job: impl FnOnce() -> Report + Send + 'static) {
        let sender = self.sender.clone();
        thread::spawn(move || {
            // No one is listening once the dashboard has quit.
            let _ = sender.send(job());
        });
    }

    fn watch_quota(&self) {
        let sender = self.sender.clone();
        let working = self.working.clone();
        thread::spawn(move || {
            quota::watch(now, &working, |quota| {
                sender.send(Report::Quota(quota)).is_ok()
            });
        });
    }

    fn launch(&mut self, launch: Launch) {
        self.launching += 1;
        self.start(move || {
            Report::Launched(open::capture(&launch.args(), Some(&launch.folder), ""))
        });
    }

    fn peek(&mut self, session: Session) {
        // One at a time.
        if self.peeking.is_some() {
            return;
        }
        self.peeking = Some(session.name.clone());
        self.start(move || {
            let summary = agents::config_dir()
                .and_then(|dir| transcript::find(&dir.join("projects"), &session.session_id))
                .ok_or_else(|| "That session has no transcript to read yet.".to_string())
                .and_then(|path| {
                    fs::read(&path).map_err(|e| format!("could not read the transcript: {e}"))
                })
                .and_then(|bytes| {
                    let excerpt = transcript::excerpt(&String::from_utf8_lossy(&bytes));
                    open::capture(&open::peek(), None, &excerpt)
                });
            Report::Peeked(session.name, summary)
        });
    }

    fn rename(&mut self, session: Session, name: Option<String>) {
        if self.renaming.contains(&session.name) {
            return;
        }
        self.renaming.push(session.name.clone());
        self.start(move || {
            let result = rename::rename(&session, name.as_deref());
            Report::Renamed(session.name, result)
        });
    }

    fn hand_off(&mut self, session: Session, path: PathBuf) {
        let handoff = Handoff::new(&session, path.clone());
        let draft = handoff.draft.clone();
        self.handoffs.push(handoff);
        self.start(move || {
            let copy = || {
                if session.pid.is_some()
                    && let open::Plan::Run { args, .. } = open::manage(&session, "stop")
                {
                    open::capture(&args, None, "")?;
                }
                let args = open::copy_for_handoff(&session, &draft);
                let said = open::capture(&args, Some(Path::new(&session.cwd)), "")?;
                open::started_id(&said)
                    .map(String::from)
                    .ok_or_else(|| format!("unexpected reply: {}", open::one_line(&said)))
            };
            let copied = copy();
            Report::Copied(path, copied)
        });
    }

    /// Moves handoffs along after a refresh.
    fn follow(&mut self, app: &mut App) {
        for mut handoff in std::mem::take(&mut self.handoffs) {
            let written = handoff.written();
            match handoff.step(&app.sessions, written) {
                Next::Wait => self.handoffs.push(handoff),
                Next::GiveUp(why) => {
                    let mut message = format!("Handoff of {} stopped: {why}.", handoff.name);
                    if written {
                        let draft = handoff.draft.display();
                        message.push_str(&format!(" What it wrote is in {draft}."));
                    }
                    app.message = Some(message);
                }
                Next::Finish => self.finish(handoff, &app.sessions),
            }
        }
    }

    /// Stops the copy, and removes it where that can't take a worktree with it.
    fn finish(&mut self, handoff: Handoff, sessions: &[Session]) {
        self.finishing += 1;
        let copy = sessions.iter().find(|s| s.id == handoff.copy).cloned();
        self.start(move || {
            let delivered = handoff.deliver();
            let mut problem = String::new();
            if let Some(copy) = copy {
                let mut verbs = Vec::new();
                if copy.pid.is_some() {
                    verbs.push("stop");
                }
                if !handoff::in_worktree(Path::new(&copy.cwd)) {
                    verbs.push("rm");
                }
                for verb in verbs {
                    if let open::Plan::Run { args, .. } = open::manage(&copy, verb)
                        && let Err(error) = open::capture(&args, None, "")
                    {
                        problem = format!(" Its copy is still there: {error}");
                        break;
                    }
                }
            }
            let path = handoff.path.display();
            let outcome = match delivered {
                Ok(()) => format!("Handoff written to {path}."),
                Err(error) => {
                    let draft = handoff.draft.display();
                    format!("Could not save the handoff to {path}: {error}. It is in {draft}.")
                }
            };
            Report::HandedOff(format!("{outcome}{problem}"))
        });
    }

    fn receive(&mut self, app: &mut App) {
        for report in self.reports.try_iter().collect::<Vec<_>>() {
            match report {
                Report::Launched(result) => {
                    self.launching -= 1;
                    app.message = Some(match result {
                        Ok(said) => {
                            app.select_id = open::started_id(&said).map(String::from);
                            "Agent started.".into()
                        }
                        Err(error) => error,
                    });
                }
                Report::Copied(path, Ok(id)) => {
                    let waiting = |h: &&mut Handoff| h.copy.is_none() && h.path == path;
                    if let Some(handoff) = self.handoffs.iter_mut().find(waiting) {
                        handoff.copy = Some(id);
                    }
                }
                Report::Copied(path, Err(error)) => {
                    self.handoffs.retain(|h| h.copy.is_some() || h.path != path);
                    app.message = Some(format!("Handoff failed: {error}"));
                }
                Report::HandedOff(message) => {
                    self.finishing -= 1;
                    app.message = Some(message);
                }
                Report::Renamed(old, result) => {
                    self.renaming.retain(|name| *name != old);
                    app.message = Some(match result {
                        Ok(said) => said,
                        Err(error) => format!("Could not rename {old}: {error}"),
                    });
                }
                Report::Quota(quota) => app.quota = Some(quota),
                Report::Peeked(name, result) => {
                    self.peeking = None;
                    match result {
                        Ok(summary) => app.show(&format!("Peek at {name}"), summary),
                        Err(error) => app.message = Some(format!("Peek failed: {error}")),
                    }
                }
            }
        }
        app.progress = self.progress();
    }

    fn progress(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.launching > 0 {
            parts.push("Starting agent…".into());
        }
        if let Some(name) = &self.peeking {
            parts.push(format!("Peeking at {name}…"));
        }
        for name in &self.renaming {
            parts.push(format!("Renaming {name}…"));
        }
        for handoff in &self.handoffs {
            let stage = match handoff.copy {
                None => "stopping it",
                Some(_) => "a copy is writing the document",
            };
            parts.push(format!("Handing off {}: {stage}…", handoff.name));
        }
        if self.finishing > 0 {
            parts.push("Document written; stopping the copy…".into());
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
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
        open::Plan::Run { args, .. } => {
            open::capture(&args, None, "").map_or_else(|e| e, |said| open::one_line(&said))
        }
    });
}

/// Whether the terminal shows 24-bit colors. Under `NO_COLOR` crossterm sends none.
fn true_color() -> bool {
    let unwanted = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    style::available_color_count() == u16::MAX && !unwanted
}

/// Mouse events and, where pastes come as one event, those too.
fn capture_input(on: bool) -> std::io::Result<()> {
    if on {
        execute!(stdout(), EnableMouseCapture)?;
        #[cfg(unix)]
        execute!(stdout(), event::EnableBracketedPaste)?;
    } else {
        #[cfg(unix)]
        execute!(stdout(), event::DisableBracketedPaste)?;
        execute!(stdout(), DisableMouseCapture)?;
    }
    Ok(())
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
    capture_input(false)?;
    execute!(stdout(), LeaveAlternateScreen)?;
    disable_raw_mode()?;
    terminal.show_cursor()?;

    let outcome = open::run(&args, &cwd);

    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    capture_input(true)?;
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
