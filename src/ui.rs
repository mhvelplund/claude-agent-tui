//! The table, the footer and the selection.

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    time::Duration,
};

use jiff::tz::TimeZone;
use ratatui::{
    Frame,
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::Line,
    widgets::{Block, Borders, Paragraph, Row, Table, TableState, Wrap},
};

use crate::{
    agents::Session,
    columns,
    fire::Fire,
    form::{Hints, typed},
    open::{self, Launch},
    popups::{self, KEYS, Popup, Reply, SettingsPage},
    procs::Usage,
    quota::Quota,
    settings::Settings,
};

const BLACK: Color = Color::Indexed(16);
const TEXT: Color = Color::Indexed(252);
/// How long after the first press a second one still removes, in milliseconds.
const ARMED_FOR: i64 = 1000;

#[derive(Default)]
pub struct App {
    pub sessions: Vec<Session>,
    pub usage: HashMap<u32, Usage>,
    pub settings: Settings,
    pub message: Option<String>,
    /// Shown in place of the key hints while something is going on.
    pub progress: Option<String>,
    pub quota: Option<Quota>,
    /// Selected as soon as a session with this job id is listed.
    pub select_id: Option<String>,
    popup: Option<Popup>,
    /// Results that arrived while another popup was open.
    waiting: VecDeque<Popup>,
    /// Milliseconds since the epoch, for running times.
    pub now: i64,
    /// Whether the terminal can show the fire.
    pub true_color: bool,
    fire: Fire,
    table: TableState,
    /// Where the rows were last drawn, for mouse hit-testing.
    rows: Rect,
    /// The clickable hints in the footer.
    hints: Hints,
    /// The session that a second press removes, and when the first one was.
    armed: Option<(String, i64)>,
}

/// What a key asks the main loop to do.
#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    Quit,
    Open,
    /// Run `claude stop` or `claude rm` on the selected session.
    Manage(&'static str),
    Launch(Launch),
    Handoff(Box<Session>, PathBuf),
    Peek(Box<Session>),
    /// Without a name, the session picks its own.
    Rename(Box<Session>, Option<String>),
    SaveSettings,
}

impl App {
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Action::Quit;
        }
        self.message = None;
        let confirms = self.armed();
        self.armed = None;
        if let Some(popup) = &mut self.popup {
            let reply = popup.on_key(key, &mut self.settings);
            return self.apply(reply);
        }
        match key.code {
            // With any modifier: terminals differ in how they report Ctrl and AltGr.
            KeyCode::Char(',') => {
                self.popup = Some(Popup::Settings(SettingsPage::new(&self.settings)))
            }
            KeyCode::Esc => return Action::Quit,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::Enter => return Action::Open,
            KeyCode::Delete => return self.remove(confirms),
            _ => match typed(key) {
                Some('q') => return Action::Quit,
                Some('k') => self.move_by(-1),
                Some('j') => self.move_by(1),
                Some('s') => return Action::Manage("stop"),
                Some('x') => return self.remove(confirms),
                Some('c') if self.true_color => {
                    self.settings.fire = !self.settings.fire;
                    return Action::SaveSettings;
                }
                Some('c') => {
                    self.message = Some("The fire needs a terminal with 24-bit True Color.".into());
                }
                Some('?') => self.popup = Some(Popup::help()),
                Some('n') => self.popup = Some(popups::new_agent(self.selected())),
                Some('h') => match self.selected() {
                    Some(s) if s.id.is_some() && !s.interactive => {
                        self.popup = Some(popups::handoff(s));
                    }
                    Some(_) => {
                        self.message = Some("Only background sessions can be handed off.".into());
                    }
                    None => {}
                },
                Some('r') => match self.selected() {
                    Some(s) if s.id.is_some() && !s.interactive => {
                        self.popup = Some(popups::rename(s));
                    }
                    Some(_) => {
                        self.message = Some("Only background sessions can be renamed.".into());
                    }
                    None => {}
                },
                Some('p') => {
                    if let Some(s) = self.selected() {
                        return Action::Peek(Box::new(s.clone()));
                    }
                }
                _ => {}
            },
        }
        Action::None
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Action {
        if let Some(popup) = &mut self.popup {
            let reply = popup.on_mouse(mouse, &mut self.settings);
            return self.apply(reply);
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let at = Position::new(mouse.column, mouse.row);
                if let Some(key) = self.hints.at(at) {
                    return self.on_key(key);
                }
                (self.message, self.armed) = (None, None);
                if self.select_at(mouse.column, mouse.row) {
                    return Action::Open;
                }
            }
            MouseEventKind::ScrollUp => {
                self.armed = None;
                self.move_by(-1);
            }
            MouseEventKind::ScrollDown => {
                self.armed = None;
                self.move_by(1);
            }
            _ => {}
        }
        Action::None
    }

    /// Carries out what a popup asked for.
    fn apply(&mut self, reply: Reply) -> Action {
        let action = match reply {
            Reply::Stay => Action::None,
            Reply::Do(action) => action,
            Reply::Switch(next) => {
                self.popup = Some(*next);
                Action::None
            }
            Reply::Close => {
                self.popup = self.waiting.pop_front();
                Action::None
            }
            Reply::Finish(action) => {
                self.popup = self.waiting.pop_front();
                action
            }
        };
        if action == Action::SaveSettings {
            let sessions = std::mem::take(&mut self.sessions);
            let selected = self.table.selected().and_then(|at| sessions.get(at));
            let selected = selected.map(|s| s.session_id.clone());
            self.sort(sessions, selected);
        }
        action
    }

    /// Whether the selected session is armed for removal.
    fn armed(&self) -> bool {
        self.armed.as_ref().is_some_and(|(id, at)| {
            self.now - at <= ARMED_FOR && self.selected().is_some_and(|s| s.session_id == *id)
        })
    }

    /// Arms on the first press and removes on the second.
    fn remove(&mut self, confirms: bool) -> Action {
        let Some(session) = self.selected() else {
            return Action::None;
        };
        // One that can't be removed says why at once.
        let refused = matches!(open::manage(session, "rm"), open::Plan::Refuse(_));
        if confirms || refused {
            return Action::Manage("rm");
        }
        self.armed = Some((session.session_id.clone(), self.now));
        Action::None
    }

    fn burning(&self) -> bool {
        self.true_color && self.settings.fire
    }

    /// How long to wait for input before drawing again.
    pub fn patience(&self, now: i64) -> Duration {
        let idle = Duration::from_millis(200);
        if self.burning() {
            idle.min(self.fire.due_in(now))
        } else {
            idle
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(popup) = &mut self.popup {
            popup.paste(text);
        }
    }

    pub fn typing_prompt(&self) -> bool {
        self.popup.as_ref().is_some_and(Popup::typing_prompt)
    }

    /// Shows text now, or once the open popup closes.
    pub fn show(&mut self, title: &str, body: String) {
        let popup = Popup::text(title, body);
        if self.popup.is_some() {
            self.waiting.push_back(popup);
        } else {
            self.popup = Some(popup);
        }
    }

    /// Replaces the list, sorts it and keeps the same session selected.
    pub fn set_sessions(&mut self, sessions: Vec<Session>) {
        let started = self
            .select_id
            .as_ref()
            .and_then(|id| sessions.iter().find(|s| s.id.as_ref() == Some(id)))
            .map(|s| s.session_id.clone());
        if started.is_some() {
            self.select_id = None;
        }
        let selected = started.or_else(|| self.selected().map(|s| s.session_id.clone()));
        self.sort(sessions, selected);
    }

    fn sort(&mut self, mut sessions: Vec<Session>, selected: Option<String>) {
        let Settings { sort, order, .. } = self.settings;
        sessions.sort_by_cached_key(|s| (s.name.clone(), s.session_id.clone()));
        let mut keyed: Vec<_> = sessions
            .into_iter()
            .map(|s| (sort.sort_key(&s, self.usage_of(&s), self.now), s))
            .collect();
        keyed.sort_by(|(a, _), (b, _)| columns::compare(a, b, order));
        self.sessions = keyed.into_iter().map(|(_, s)| s).collect();
        let kept = selected.and_then(|id| self.sessions.iter().position(|s| s.session_id == id));
        self.select(kept.unwrap_or_else(|| self.table.selected().unwrap_or(0)));
    }

    fn usage_of(&self, session: &Session) -> Option<&Usage> {
        self.usage.get(&session.pid?)
    }

    pub fn selected(&self) -> Option<&Session> {
        self.sessions.get(self.table.selected()?)
    }

    pub fn move_by(&mut self, delta: isize) {
        let index = self.table.selected().unwrap_or(0);
        self.select(index.saturating_add_signed(delta));
    }

    fn select(&mut self, index: usize) {
        let last = self.sessions.len().checked_sub(1);
        self.table.select(last.map(|last| index.min(last)));
    }

    /// Selects the row at a screen position; false if there's none there.
    pub fn select_at(&mut self, column: u16, row: u16) -> bool {
        if !self.rows.contains(Position::new(column, row)) {
            return false;
        }
        let index = self.table.offset() + usize::from(row - self.rows.y);
        let hit = index < self.sessions.len();
        if hit {
            self.select(index);
        }
        hit
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [table_area, footer_area] =
            Layout::vertical([Constraint::Min(2), Constraint::Length(5)]).areas(frame.area());
        // The first line of the table is its header.
        self.rows = Rect {
            y: table_area.y + 1,
            height: table_area.height.saturating_sub(1),
            ..table_area
        };

        let columns = self.settings.visible();
        let header = Row::new(columns.iter().map(|c| c.title()))
            .style(Style::new().add_modifier(Modifier::BOLD));
        let rows = self.sessions.iter().map(|s| {
            let usage = self.usage_of(s);
            Row::new(columns.iter().map(|column| column.cell(s, usage, self.now)))
        });
        let widths = columns.iter().map(|c| c.width());
        let table = Table::new(rows, widths)
            .header(header)
            .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        frame.render_stateful_widget(table, table_area, &mut self.table);

        let mut details = Vec::new();
        if let Some(s) = self.selected() {
            let waiting = s
                .waiting_for
                .as_deref()
                .map(|w| format!("  (waiting: {w})"));
            details.push(Line::from(format!(
                "{}{}",
                s.cwd,
                waiting.unwrap_or_default()
            )));
            details.push(Line::from(s.summary.as_deref().unwrap_or("")));
        }

        let [detail_area, hint_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(footer_area);
        let details = Paragraph::new(details)
            .wrap(Wrap { trim: true })
            .block(Block::new().borders(Borders::TOP));
        frame.render_widget(details, detail_area);
        let quota = self.quota.and_then(|quota| {
            let text = quota.text(self.now, TimeZone::system())?;
            Some(Line::styled(text, quota.color()))
        });
        // A spare column at the edge: terminals disagree on how wide the clock is.
        let width = quota.as_ref().map_or(0, |line| line.width() as u16 + 1);
        let [hint_area, _, quota_area] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(width.min(1)),
            Constraint::Length(width),
        ])
        .areas(hint_area);
        self.draw_hints(frame, hint_area);
        if let Some(quota) = quota {
            frame.render_widget(quota, quota_area);
        }
        if self.burning() {
            self.fire.advance(frame.area(), self.now);
            self.fire.paint(frame.buffer_mut());
        }
        // After the fire, so popups cover it.
        if let Some(popup) = &mut self.popup {
            popup.draw(frame, &self.settings);
        }
        blacken(frame.buffer_mut());
    }

    /// The key hints, or what is going on in their place. While a removal is armed
    /// they stay, so that the second click has something to land on.
    fn draw_hints(&mut self, frame: &mut Frame, area: Rect) {
        let armed = self.armed();
        let message = self.message.as_ref().or(self.progress.as_ref());
        let parts: Vec<_> = match message {
            Some(message) if !armed => vec![(message.as_str().yellow(), None)],
            _ => KEYS
                .iter()
                .filter(|(_, hint, ..)| !hint.is_empty())
                .map(|&(_, hint, code, _)| {
                    let span = if armed && code == Some(KeyCode::Char('x')) {
                        "x again to remove".yellow()
                    } else {
                        hint.dim()
                    };
                    let key = code.map(|code| KeyEvent::new(code, KeyModifiers::NONE));
                    (span, key)
                })
                .collect(),
        };
        self.hints.draw(frame, area, parts);
    }
}

/// Replaces the terminal's default colors with light grey on black, whatever its theme.
/// These two are in the fixed part of the 256-color palette, which themes leave alone.
fn blacken(buffer: &mut Buffer) {
    for cell in &mut buffer.content {
        if cell.fg == Color::Reset {
            cell.fg = TEXT;
        }
        if cell.bg == Color::Reset {
            cell.bg = BLACK;
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        agents::{Status, build},
        columns::Column,
        quota,
        settings::Order,
    };
    use ratatui::buffer::Cell;

    fn sessions(specs: &[(&str, &str)]) -> Vec<Session> {
        let agents: Vec<String> = specs
            .iter()
            .map(|(name, state)| {
                format!(
                    r#"{{"cwd":"/work/{name}","kind":"background","sessionId":"{name}",
                        "name":"{name}","state":"{state}","pid":7}}"#
                )
            })
            .collect();
        build(&format!("[{}]", agents.join(",")), |_| None).unwrap()
    }

    fn render(app: &mut App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn lines(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    fn line_of(buffer: &Buffer, text: &str) -> (u16, String) {
        let (y, line) = lines(buffer)
            .into_iter()
            .enumerate()
            .find(|(_, l)| l.contains(text))
            .unwrap_or_else(|| panic!("{text:?} not on screen"));
        (y as u16, line)
    }

    #[test]
    fn row_shows_status_name_counts_and_usage() {
        let mut app = App::default();
        let mut list = sessions(&[("alpha", "done")]);
        list[0].summary = Some("All green".into());
        list[0].shells = Some(4);
        list[0].tasks = Some(2);
        list[0].monitors = Some(1);
        list[0].model = Some("claude-opus-5-6".into());
        list[0].effort = Some("xhigh".into());
        list[0].context = Some(325_000);
        list[0].started = Some(1000);
        list[0].ended = Some(253_000);
        app.set_sessions(list);
        app.usage.insert(
            7,
            Usage {
                cpu: 12.34,
                mem: 300 * 1024 * 1024,
            },
        );
        let (_, row) = line_of(&render(&mut app), "alpha");
        for part in [
            "done",
            "All green",
            " 4 ",
            " 2 ",
            " 1 ",
            "12.3%",
            "300 MB",
            "opus-5-6",
            "xhigh",
            "33%",
            "4m 12s",
        ] {
            assert!(row.contains(part), "{part:?} missing from {row:?}");
        }
    }

    #[test]
    fn context_of_an_unknown_model_is_shown_in_tokens() {
        let mut app = App::default();
        let mut list = sessions(&[("alpha", "done")]);
        list[0].model = Some("qwen3".into());
        list[0].context = Some(331_000);
        app.set_sessions(list);
        line_of(&render(&mut app), "331k");
    }

    #[test]
    fn unknown_values_show_a_dash() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("alpha", "done")]));
        let (_, row) = line_of(&render(&mut app), "alpha");
        assert_eq!(
            row.split_whitespace().filter(|w| *w == "-").count(),
            10,
            "{row:?}"
        );
    }

    #[test]
    fn status_label_is_colored() {
        let colors = [
            (Status::Idle, "idle", Color::White),
            (Status::Waiting, "waiting", Color::Yellow),
            (Status::Done, "done", Color::Green),
            (Status::Stopped, "stopped", Color::DarkGray),
            (Status::Working, "working", Color::Cyan),
            (Status::Failed, "failed", Color::Red),
        ];
        for (status, label, color) in colors {
            let mut app = App::default();
            let mut list = sessions(&[("alpha", "done")]);
            list[0].status = status;
            app.set_sessions(list);
            let buffer = render(&mut app);
            let (y, line) = line_of(&buffer, "alpha");
            let x = line[..line.find(label).unwrap()].chars().count() as u16;
            assert_eq!(buffer[(x, y)].fg, color, "{label}");
        }
    }

    #[test]
    fn footer_shows_directory_and_message() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("alpha", "done")]));
        app.message = Some("That went wrong".into());
        let buffer = render(&mut app);
        line_of(&buffer, "/work/alpha");
        line_of(&buffer, "That went wrong");
    }

    #[test]
    fn selection_follows_the_session_when_rows_reorder() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("a", "done"), ("b", "done")]));
        app.move_by(1);
        app.set_sessions(sessions(&[("a", "done"), ("b", "blocked")]));
        assert_eq!(names(&app), ["b", "a"]);
        assert_eq!(app.selected().unwrap().name, "b");
    }

    fn names(app: &App) -> Vec<&str> {
        app.sessions.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn rows_sort_by_status_then_name_by_default() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("c", "done"), ("b", "blocked"), ("a", "done")]));
        assert_eq!(names(&app), ["b", "a", "c"]);
    }

    #[test]
    fn missing_values_sort_last_in_both_directions() {
        let mut list = sessions(&[("a", "done"), ("b", "done"), ("c", "done"), ("d", "done")]);
        list[1].context = Some(10_000);
        list[2].context = Some(90_000);
        let mut app = App::default();
        app.settings.sort = Column::Context;
        app.set_sessions(list.clone());
        assert_eq!(names(&app), ["b", "c", "a", "d"]);
        app.settings.order = Order::Descending;
        app.set_sessions(list);
        assert_eq!(names(&app), ["c", "b", "a", "d"]);
    }

    #[test]
    fn effort_sorts_by_level_not_alphabet() {
        let mut list = sessions(&[("a", "done"), ("b", "done"), ("c", "done")]);
        for (s, effort) in list.iter_mut().zip(["max", "low", "high"]) {
            s.effort = Some(effort.into());
        }
        let mut app = App::default();
        app.settings.sort = Column::Effort;
        app.set_sessions(list);
        assert_eq!(names(&app), ["b", "c", "a"]);
    }

    #[test]
    fn hidden_columns_are_not_drawn() {
        let mut app = App::default();
        app.settings.toggle(Column::Summary);
        let (_, header) = line_of(&render(&mut app), "STATUS");
        assert!(
            !header.contains("SUMMARY") && header.contains("MODEL"),
            "{header:?}"
        );
    }

    #[test]
    fn movement_stops_at_the_ends_and_survives_shrinking() {
        let mut app = App::default();
        assert!(app.selected().is_none());
        app.move_by(1);
        app.set_sessions(sessions(&[("a", "done"), ("b", "done")]));
        app.move_by(9);
        assert_eq!(app.selected().unwrap().name, "b");
        app.set_sessions(sessions(&[("a", "done")]));
        assert_eq!(app.selected().unwrap().name, "a");
        app.move_by(-9);
        assert_eq!(app.selected().unwrap().name, "a");
    }

    #[test]
    fn clicking_a_row_selects_it() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("alpha", "done"), ("bravo", "done")]));
        let (y, _) = line_of(&render(&mut app), "bravo");
        assert!(app.select_at(5, y));
        assert_eq!(app.selected().unwrap().name, "bravo");
        assert!(!app.select_at(5, 0), "header");
        assert!(!app.select_at(5, y + 1), "blank space");
    }

    #[test]
    fn clicks_account_for_scrolling() {
        let mut app = App::default();
        let names: Vec<String> = (10..40).map(|n| format!("job{n}")).collect();
        app.set_sessions(sessions(
            &names
                .iter()
                .map(|n| (n.as_str(), "done"))
                .collect::<Vec<_>>(),
        ));
        app.move_by(29);
        let (y, _) = line_of(&render(&mut app), "job38");
        assert!(app.select_at(5, y));
        assert_eq!(app.selected().unwrap().name, "job38");
    }

    fn press(app: &mut App, codes: &[KeyCode]) -> Action {
        codes
            .iter()
            .map(|code| app.on_key(KeyEvent::new(*code, KeyModifiers::NONE)))
            .last()
            .unwrap()
    }

    fn type_in(app: &mut App, text: &str) {
        press(app, &text.chars().map(KeyCode::Char).collect::<Vec<_>>());
    }

    /// One background session `alpha` in a folder that exists.
    fn alpha() -> App {
        let mut app = App::default();
        let mut list = sessions(&[("alpha", "done")]);
        list[0].id = Some("ab12".into());
        list[0].cwd = std::env::temp_dir().display().to_string();
        app.set_sessions(list);
        app
    }

    #[test]
    fn keys_map_to_actions() {
        let mut app = alpha();
        for (code, action) in [
            (KeyCode::Enter, Action::Open),
            (KeyCode::Char('s'), Action::Manage("stop")),
            (KeyCode::Char('q'), Action::Quit),
            (KeyCode::Esc, Action::Quit),
        ] {
            assert_eq!(press(&mut app, &[code]), action);
        }
        assert!(matches!(
            press(&mut app, &[KeyCode::Char('p')]),
            Action::Peek(s) if s.name == "alpha"
        ));
    }

    #[test]
    fn escape_closes_a_popup_and_keys_do_not_reach_the_table() {
        for key in ['?', ',', 'n', 'h', 'r'] {
            let mut app = alpha();
            press(&mut app, &[KeyCode::Char(key)]);
            assert!(app.popup.is_some(), "{key}");
            render(&mut app);
            assert_eq!(press(&mut app, &[KeyCode::Char('x')]), Action::None);
            assert_eq!(press(&mut app, &[KeyCode::Esc]), Action::None);
            assert!(app.popup.is_none(), "{key}");
        }
    }

    #[test]
    fn popups_fit_any_screen() {
        for key in ['?', ',', 'n', 'h', 'r'] {
            for (width, height) in [(1, 1), (10, 3), (30, 8), (200, 60)] {
                let mut app = alpha();
                app.true_color = true;
                press(&mut app, &[KeyCode::Char(key)]);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| app.draw(f)).unwrap();
                // The prompt form, or an open dropdown.
                let more = if key == ',' {
                    vec![KeyCode::Down; 12]
                } else {
                    vec![]
                };
                for code in more.into_iter().chain([KeyCode::Enter]) {
                    press(&mut app, &[code]);
                }
                terminal.draw(|f| app.draw(f)).unwrap();
            }
        }
    }

    #[test]
    fn comma_opens_settings_with_ctrl_altgr_or_nothing() {
        for modifiers in [
            KeyModifiers::NONE,
            KeyModifiers::CONTROL,
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            KeyModifiers::ALT,
        ] {
            let mut app = alpha();
            app.on_key(KeyEvent::new(KeyCode::Char(','), modifiers));
            assert!(
                matches!(app.popup, Some(Popup::Settings(_))),
                "{modifiers:?}"
            );
        }
    }

    #[test]
    fn c_turns_the_fire_on_and_off() {
        let mut app = alpha();
        app.true_color = true;
        assert!(app.burning());
        assert_eq!(press(&mut app, &[KeyCode::Char('c')]), Action::SaveSettings);
        assert!(!app.burning());
        assert_eq!(app.patience(0), Duration::from_millis(200));
        assert_eq!(press(&mut app, &[KeyCode::Char('c')]), Action::SaveSettings);
        assert!(app.burning());
        // In a text box it is a letter.
        press(&mut app, &[KeyCode::Char('r'), KeyCode::Char('c')]);
        assert!(app.burning());
    }

    #[test]
    fn without_true_color_there_is_no_fire() {
        let mut app = alpha();
        assert_eq!(press(&mut app, &[KeyCode::Char('c')]), Action::None);
        assert!(app.settings.fire, "the setting is kept");
        assert!(app.message.as_ref().unwrap().contains("True Color"));
        let buffer = render(&mut app);
        assert!(
            buffer
                .content
                .iter()
                .all(|c| !matches!(c.bg, Color::Rgb(..)))
        );
    }

    #[test]
    fn the_background_is_black_whatever_the_theme() {
        for (true_color, key) in [
            (false, None),
            (true, None),
            (false, Some('?')),
            (true, Some('?')),
        ] {
            let mut app = alpha();
            app.true_color = true_color;
            if let Some(key) = key {
                press(&mut app, &[KeyCode::Char(key)]);
            }
            let buffer = render(&mut app);
            let themed = |c: &Cell| c.fg == Color::Reset || c.bg == Color::Reset;
            assert!(!buffer.content.iter().any(themed));
            assert_eq!(buffer[(99, 3)].bg, BLACK);
        }
    }

    #[test]
    fn popups_cover_the_fire() {
        for key in ['?', ',', 'n', 'r'] {
            let mut app = alpha();
            app.true_color = true;
            let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
            for i in 0..100 {
                app.now = i * 100;
                terminal.draw(|f| app.draw(f)).unwrap();
            }
            press(&mut app, &[KeyCode::Char(key)]);
            terminal.draw(|f| app.draw(f)).unwrap();
            let buffer = terminal.backend().buffer();
            let at = |corner: &str| {
                let found = buffer.content.iter().position(|c| c.symbol() == corner);
                buffer.pos_of(found.unwrap())
            };
            let ((left, top), (right, bottom)) = (at("┌"), at("┘"));
            for y in top..=bottom {
                for x in left..=right {
                    assert_eq!(buffer[(x, y)].bg, BLACK, "{key} at {x}, {y}");
                }
            }
            assert!(
                buffer
                    .content
                    .iter()
                    .any(|c| matches!(c.bg, Color::Rgb(..)))
            );
        }
    }

    #[test]
    fn fire_leaves_the_text_alone() {
        for keys in ["", "?", ",", "n", "r"] {
            let mut app = alpha();
            for key in keys.chars() {
                press(&mut app, &[KeyCode::Char(key)]);
            }
            let plain = lines(&render(&mut app));
            app.true_color = true;
            for i in 0..50 {
                app.now = i * 100;
                render(&mut app);
            }
            let buffer = render(&mut app);
            assert!(
                buffer
                    .content
                    .iter()
                    .any(|c| matches!(c.bg, Color::Rgb(..)))
            );
            let burning = lines(&buffer);
            let burning: Vec<_> = burning
                .iter()
                .map(|l| l.replace(['▀', '▄', '$'], " "))
                .collect();
            assert_eq!(burning, plain, "{keys}");
        }
    }

    #[test]
    fn help_and_footer_name_every_key() {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char('?')]);
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let screen = lines(terminal.backend().buffer()).join("\n");
        for (_, hint, _, description) in KEYS {
            assert!(screen.contains(description), "{description}");
            assert!(screen.contains(hint), "{hint}");
        }
    }

    #[test]
    fn settings_hide_columns_and_sort_at_once() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("a", "done"), ("b", "done")]));
        press(
            &mut app,
            &[KeyCode::Char(','), KeyCode::Down, KeyCode::Down],
        );
        assert_eq!(press(&mut app, &[KeyCode::Char(' ')]), Action::SaveSettings);
        assert!(!app.settings.shows(Column::Summary));
        // On to "Sort by": pick NAME, then "Order": descending.
        press(&mut app, &[KeyCode::Down; 10]);
        press(&mut app, &[KeyCode::Enter, KeyCode::Down]);
        assert_eq!(press(&mut app, &[KeyCode::Enter]), Action::SaveSettings);
        press(&mut app, &[KeyCode::Down, KeyCode::Enter, KeyCode::Down]);
        assert_eq!(press(&mut app, &[KeyCode::Enter]), Action::SaveSettings);
        assert_eq!(app.settings.sort, Column::Name);
        assert_eq!(names(&app), ["b", "a"]);
        assert_eq!(app.selected().unwrap().name, "a", "still selected");
    }

    #[test]
    fn new_agent_defaults_to_sonnet_in_plan_mode_and_needs_a_prompt() {
        let mut app = alpha();
        let folder = PathBuf::from(&app.sessions[0].cwd);
        press(&mut app, &[KeyCode::Char('n'), KeyCode::Enter]);
        assert!(app.typing_prompt());
        let start = [KeyCode::Tab, KeyCode::Tab, KeyCode::Tab, KeyCode::Enter];
        assert_eq!(press(&mut app, &start), Action::None);
        line_of(&render(&mut app), "Type a prompt first.");
        type_in(&mut app, "quit?");
        press(&mut app, &[KeyCode::Enter]);
        app.paste("two");
        assert_eq!(
            press(&mut app, &start),
            Action::Launch(Launch {
                folder,
                model: "sonnet",
                mode: "plan",
                prompt: "quit?\ntwo".into(),
            })
        );
        assert!(app.popup.is_none());
    }

    #[test]
    fn new_agent_can_start_in_auto_mode() {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char('n'), KeyCode::Enter]);
        type_in(&mut app, "go");
        let pick_auto = [
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Enter,
            KeyCode::Down,
            KeyCode::Enter,
        ];
        press(&mut app, &pick_auto);
        assert!(matches!(
            press(&mut app, &[KeyCode::Tab, KeyCode::Enter]),
            Action::Launch(Launch { mode: "auto", .. })
        ));
    }

    #[test]
    fn new_agent_can_use_another_model() {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char('n'), KeyCode::Enter]);
        type_in(&mut app, "go");
        line_of(&render(&mut app), "Model: sonnet");
        let pick_opus = [KeyCode::Tab, KeyCode::Enter, KeyCode::Up, KeyCode::Enter];
        press(&mut app, &pick_opus);
        assert!(matches!(
            press(&mut app, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]),
            Action::Launch(Launch { model: "opus", .. })
        ));
    }

    #[test]
    fn a_started_agent_is_selected_when_it_appears() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("a", "done")]));
        app.select_id = Some("ab12".into());
        app.set_sessions(sessions(&[("a", "done")]));
        assert_eq!(app.selected().unwrap().name, "a");
        let mut list = sessions(&[("a", "done"), ("z", "done")]);
        list[1].id = Some("ab12".into());
        app.set_sessions(list);
        assert_eq!(app.selected().unwrap().name, "z");
        assert!(app.select_id.is_none());
    }

    #[test]
    fn handoff_is_for_background_sessions() {
        let mut app = alpha();
        let folder = PathBuf::from(&app.sessions[0].cwd);
        let name = format!("cat-new-{}.md", std::process::id());
        press(&mut app, &[KeyCode::Char('h')]);
        press(&mut app, &[KeyCode::Backspace; 10]);
        type_in(&mut app, &name);
        assert!(matches!(
            press(&mut app, &[KeyCode::Enter]),
            Action::Handoff(s, path) if s.name == "alpha" && path == folder.join(&name)
        ));
        app.sessions[0].interactive = true;
        press(&mut app, &[KeyCode::Char('h')]);
        assert!(app.popup.is_none() && app.message.is_some());
    }

    #[test]
    fn rename_starts_from_the_current_name() {
        let mut app = alpha();
        let renamed_to = |action| match action {
            Action::Rename(session, name) if session.name == "alpha" => name,
            other => panic!("{other:?}"),
        };
        press(&mut app, &[KeyCode::Char('r')]);
        type_in(&mut app, " two");
        assert_eq!(
            renamed_to(press(&mut app, &[KeyCode::Enter])).as_deref(),
            Some("alpha two")
        );
        assert!(app.popup.is_none());

        for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
            press(&mut app, &[KeyCode::Char('r')]);
            let action = app.on_key(KeyEvent::new(KeyCode::Enter, modifiers));
            assert_eq!(renamed_to(action), None, "{modifiers:?}");
        }
        press(&mut app, &[KeyCode::Char('r')]);
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(
            renamed_to(press(&mut app, &[KeyCode::Enter])),
            None,
            "empty"
        );
    }

    #[test]
    fn quota_sits_in_the_bottom_right_corner() {
        let mut app = alpha();
        app.quota = Some(quota::sample(81, 72_000_000));
        let buffer = render(&mut app);
        let (y, line) = line_of(&buffer, "81%");
        assert_eq!(y, buffer.area.height - 1);
        assert!(line.trim_end().chars().count() > 90, "{line:?}");
        app.now = 72_000_000;
        assert!(
            !lines(&render(&mut app)).join("").contains("81%"),
            "has reset"
        );
    }

    #[test]
    fn a_result_waits_for_the_open_popup() {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char('?')]);
        app.show("Peek", "All is well".into());
        assert!(!lines(&render(&mut app)).join("").contains("All is well"));
        press(&mut app, &[KeyCode::Esc]);
        line_of(&render(&mut app), "All is well");
    }

    #[test]
    fn long_text_scrolls_to_its_end_and_no_further() {
        let mut app = alpha();
        let body: Vec<String> = (0..50).map(|n| format!("line {n}.")).collect();
        app.show("Peek", body.join("\n"));
        render(&mut app);
        press(&mut app, &[KeyCode::PageDown; 9]);
        line_of(&render(&mut app), "line 49.");
        press(&mut app, &[KeyCode::Up]);
        assert!(!lines(&render(&mut app)).join("").contains("line 49."));
    }

    /// Big enough for every popup and the whole footer.
    fn screen(app: &mut App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// The column and row where `text` starts on the screen.
    fn find(app: &mut App, text: &str) -> (u16, u16) {
        let (y, line) = line_of(&screen(app), text);
        let x = line[..line.find(text).unwrap()].chars().count() as u16;
        (x, y)
    }

    fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> Action {
        app.on_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    fn click_at(app: &mut App, at: (u16, u16)) -> Action {
        mouse(app, MouseEventKind::Down(MouseButton::Left), at)
    }

    fn click(app: &mut App, text: &str) -> Action {
        let at = find(app, text);
        click_at(app, at)
    }

    fn shows(app: &mut App, text: &str) -> bool {
        lines(&screen(app)).join("\n").contains(text)
    }

    fn new_agent_form() -> App {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char('n'), KeyCode::Enter]);
        app
    }

    #[test]
    fn ctrl_enter_starts_the_agent_from_the_prompt() {
        // Terminals without enhanced keyboard reporting send Ctrl+J.
        for code in [KeyCode::Enter, KeyCode::Char('j')] {
            let mut app = new_agent_form();
            let ctrl = KeyEvent::new(code, KeyModifiers::CONTROL);
            assert_eq!(app.on_key(ctrl), Action::None);
            assert!(shows(&mut app, "Type a prompt first."));
            type_in(&mut app, "go");
            assert!(matches!(
                app.on_key(ctrl),
                Action::Launch(Launch { prompt, .. }) if prompt == "go"
            ));
            assert!(app.popup.is_none());
        }
    }

    #[test]
    fn removing_takes_two_presses_within_a_second() {
        for (first, second) in [
            (KeyCode::Char('x'), KeyCode::Char('x')),
            (KeyCode::Delete, KeyCode::Char('x')),
        ] {
            let mut app = alpha();
            assert_eq!(press(&mut app, &[first]), Action::None);
            assert!(shows(&mut app, "x again to remove"));
            app.now += 1000;
            assert_eq!(press(&mut app, &[second]), Action::Manage("rm"));
            assert!(shows(&mut app, "x remove"), "disarmed");
        }
    }

    #[test]
    fn an_armed_remove_expires_and_is_disarmed_by_anything_else() {
        let x = [KeyCode::Char('x')];
        let mut app = alpha();
        press(&mut app, &x);
        app.now += 1001;
        assert!(!shows(&mut app, "x again to remove"));
        assert_eq!(press(&mut app, &x), Action::None, "armed afresh");
        press(&mut app, &[KeyCode::Down]);
        assert_eq!(press(&mut app, &x), Action::None, "another key");
        mouse(&mut app, MouseEventKind::ScrollDown, (0, 0));
        assert_eq!(press(&mut app, &x), Action::None, "the wheel");
        click_at(&mut app, (0, 0));
        assert_eq!(press(&mut app, &x), Action::None, "a click elsewhere");
        let mut list = sessions(&[("bravo", "done")]);
        list[0].id = Some("cd34".into());
        app.set_sessions(list);
        assert!(!shows(&mut app, "x again to remove"));
        assert_eq!(press(&mut app, &x), Action::None, "another session");
    }

    #[test]
    fn a_session_that_cannot_be_removed_is_refused_at_once() {
        let mut app = alpha();
        app.sessions[0].interactive = true;
        assert_eq!(press(&mut app, &[KeyCode::Char('x')]), Action::Manage("rm"));
    }

    #[test]
    fn footer_hints_can_be_clicked() {
        let mut app = alpha();
        assert_eq!(click(&mut app, "enter open"), Action::Open);
        assert_eq!(click(&mut app, "s stop"), Action::Manage("stop"));
        assert_eq!(click(&mut app, "q quit"), Action::Quit);
        assert!(matches!(click(&mut app, "p peek"), Action::Peek(_)));
        for hint in ["n new", "h handoff", "r rename", ", settings", "? help"] {
            let mut app = alpha();
            assert_eq!(click(&mut app, hint), Action::None);
            assert!(app.popup.is_some(), "{hint}");
        }
        let (x, y) = find(&mut app, "s stop");
        assert_eq!(click_at(&mut app, (x - 2, y)), Action::None, "between");
    }

    #[test]
    fn remove_is_confirmed_by_clicking_again_even_with_a_message_up() {
        let mut app = alpha();
        assert_eq!(click(&mut app, "x remove"), Action::None);
        app.message = Some("Something happened".into());
        assert_eq!(click(&mut app, "x again to remove"), Action::Manage("rm"));
    }

    #[test]
    fn the_start_button_can_be_clicked() {
        let mut app = new_agent_form();
        type_in(&mut app, "go");
        assert!(matches!(click(&mut app, "[ Start ]"), Action::Launch(_)));
        assert!(app.popup.is_none());
    }

    #[test]
    fn clicking_in_a_wrapped_scrolled_prompt_puts_the_cursor_there() {
        let mut app = new_agent_form();
        let rows: Vec<String> = (0..30).map(|n| format!("row{n}.")).collect();
        app.paste(&rows.join("\n"));
        let (x, y) = find(&mut app, "row29.");
        click_at(&mut app, (x + 3, y - 1));
        type_in(&mut app, "X");
        assert!(shows(&mut app, "rowX28."));
        // Past the end of a line.
        click(&mut app, "row29.");
        let (x, y) = find(&mut app, "row29.");
        click_at(&mut app, (x + 40, y));
        type_in(&mut app, "!");
        assert!(shows(&mut app, "row29.!"));
    }

    #[test]
    fn dropdowns_open_choose_and_close_by_mouse() {
        let mut app = new_agent_form();
        type_in(&mut app, "go");
        click(&mut app, "sonnet");
        click(&mut app, "opus");
        assert!(shows(&mut app, "Model: opus"));
        click(&mut app, "plan");
        assert!(shows(&mut app, "auto"));
        // Elsewhere only closes the list, even over the button.
        click_at(&mut app, (0, 0));
        assert!(!shows(&mut app, "auto"));
        click(&mut app, "plan");
        let at = find(&mut app, "auto");
        mouse(&mut app, MouseEventKind::ScrollDown, at);
        click(&mut app, "auto");
        assert!(matches!(
            click(&mut app, "ctrl+enter start"),
            Action::Launch(Launch {
                model: "opus",
                mode: "auto",
                ..
            })
        ));
    }

    #[test]
    fn settings_can_be_clicked() {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char(',')]);
        assert_eq!(click(&mut app, "[x] SUMMARY"), Action::SaveSettings);
        assert!(!app.settings.shows(Column::Summary));
        click(&mut app, "ascending");
        assert_eq!(click(&mut app, "descending"), Action::SaveSettings);
        assert_eq!(app.settings.order, Order::Descending);
        assert_eq!(click(&mut app, "esc close"), Action::None);
        assert!(app.popup.is_none());
    }

    #[test]
    fn popup_hints_can_be_clicked() {
        let mut app = alpha();
        press(&mut app, &[KeyCode::Char('?')]);
        click(&mut app, "esc close");
        assert!(app.popup.is_none());
        press(&mut app, &[KeyCode::Char('r')]);
        assert!(matches!(
            click(&mut app, "enter rename"),
            Action::Rename(_, Some(_))
        ));
        press(&mut app, &[KeyCode::Char('r')]);
        assert!(matches!(
            click(&mut app, "shift+enter"),
            Action::Rename(_, None)
        ));
        press(&mut app, &[KeyCode::Char('n')]);
        click(&mut app, "esc cancel");
        assert!(app.popup.is_none());
    }

    #[test]
    fn folders_and_files_can_be_clicked() {
        let root = std::env::temp_dir().join(format!("cat-click-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("inner")).unwrap();
        for n in 10..40 {
            std::fs::write(root.join(format!("file{n}.md")), "x").unwrap();
        }
        let mut app = alpha();
        app.sessions[0].cwd = root.display().to_string();

        press(&mut app, &[KeyCode::Char('n')]);
        click(&mut app, "inner/");
        click(&mut app, "[ use this folder ]");
        assert!(shows(&mut app, "New agent"));
        assert!(shows(&mut app, "inner"));
        press(&mut app, &[KeyCode::Esc]);

        press(&mut app, &[KeyCode::Char('h')]);
        screen(&mut app);
        for _ in 0..40 {
            mouse(&mut app, MouseEventKind::ScrollDown, (60, 10));
            screen(&mut app);
        }
        // The list is scrolled to its end.
        click(&mut app, "file39.md");
        assert_eq!(click(&mut app, "enter save"), Action::None);
        // The overwrite question is the button that answers it.
        assert!(matches!(
            click(&mut app, "That file exists."),
            Action::Handoff(_, path) if path == root.join("file39.md")
        ));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_table_behind_a_popup_ignores_clicks() {
        let mut app = alpha();
        let (row, _) = line_of(&screen(&mut app), "alpha");
        assert_eq!(click_at(&mut app, (5, row)), Action::Open);
        press(&mut app, &[KeyCode::Char('?')]);
        assert_eq!(click_at(&mut app, (5, row)), Action::None);
        assert!(app.popup.is_some());
    }
}
