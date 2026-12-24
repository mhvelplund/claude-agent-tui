//! What opens over the table. An open popup gets every key first.

use std::path::{Path, PathBuf};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};

use crate::{
    agents::Session,
    columns::Column,
    form::{Dropdown, FOCUSED, TextBox},
    open::Launch,
    picker::{Outcome, Picker},
    settings::{Order, Settings},
    ui::Action,
};

/// Keys, the hint in the footer (if it has room there) and what the help popup says.
pub const KEYS: [(&str, &str, &str); 13] = [
    ("↑ ↓ / j k / wheel", "", "Select a session."),
    ("Enter / click", "enter open", "Open the session."),
    (
        "n",
        "n new",
        "Pick a folder and start a new background agent there.",
    ),
    (
        "h",
        "h handoff",
        "Save a document another agent can continue from, and stop this one.",
    ),
    (
        "p",
        "p peek",
        "Have Haiku sum up the session and how far along it is.",
    ),
    (
        "r",
        "r rename",
        "Rename a background session, or let it pick its own name.",
    ),
    ("s", "s stop", "Stop the selected background session."),
    (
        "x / Del",
        "x remove",
        "Remove the selected background session, without asking first.",
    ),
    (
        ", / Ctrl+, / AltGr+,",
        ", settings",
        "Choose which columns to show and how to sort.",
    ),
    ("c", "", "Turn the fire in the background on or off."),
    ("?", "? help", "Show this list."),
    (
        "q / Esc / Ctrl+C",
        "q quit",
        "Quit the dashboard; agents keep running.",
    ),
    (
        "Ctrl+Z",
        "",
        "Inside a background session: return to the dashboard.",
    ),
];

pub enum Popup {
    Text(TextView),
    Settings(SettingsPage),
    /// Where to start a new agent.
    Folder(Picker),
    NewAgent(NewAgent),
    /// Where to save a session's handoff document.
    Handoff(Box<Session>, Picker),
    Rename(Box<Session>, TextBox),
}

/// What a popup wants after a key.
pub enum Reply {
    Stay,
    Close,
    Switch(Popup),
    /// Close and do this.
    Finish(Action),
    /// Do this and stay open.
    Do(Action),
}

impl Popup {
    pub fn help() -> Self {
        let width = KEYS.map(|(keys, ..)| keys.chars().count());
        let width = width.into_iter().max().unwrap_or(0);
        let lines = KEYS.map(|(keys, _, what)| format!("{keys:width$}  {what}"));
        Popup::Text(TextView::new("Keys", lines.join("\n")))
    }

    pub fn text(title: &str, body: String) -> Self {
        Popup::Text(TextView::new(title, body))
    }

    pub fn on_key(&mut self, key: KeyEvent, settings: &mut Settings) -> Reply {
        match self {
            Popup::Text(view) => view.on_key(key),
            Popup::Settings(page) => page.on_key(key, settings),
            Popup::NewAgent(form) => form.on_key(key),
            Popup::Folder(picker) => match picker.on_key(key) {
                Outcome::Open => Reply::Stay,
                Outcome::Cancelled => Reply::Close,
                Outcome::Chosen(folder) => Reply::Switch(Popup::NewAgent(NewAgent::new(folder))),
            },
            Popup::Rename(session, name) => {
                // Some terminals send Shift+Enter as Alt+Enter, and some as plain Enter;
                // there, an empty box does the same.
                let held = KeyModifiers::SHIFT | KeyModifiers::ALT;
                match key.code {
                    KeyCode::Esc => Reply::Close,
                    KeyCode::Enter => {
                        let name = name.text().trim().to_string();
                        let automatic = name.is_empty() || key.modifiers.intersects(held);
                        let name = (!automatic).then_some(name);
                        Reply::Finish(Action::Rename(session.clone(), name))
                    }
                    _ => {
                        name.on_key(key);
                        Reply::Stay
                    }
                }
            }
            Popup::Handoff(session, picker) => match picker.on_key(key) {
                Outcome::Open => Reply::Stay,
                Outcome::Cancelled => Reply::Close,
                Outcome::Chosen(path) => Reply::Finish(Action::Handoff(session.clone(), path)),
            },
        }
    }

    /// Text pasted as one piece; ignored where there's nothing to type in.
    pub fn paste(&mut self, text: &str) {
        match self {
            Popup::NewAgent(form) if form.focus == Focus::Prompt => form.prompt.insert(text),
            Popup::Rename(_, name) => name.insert(text),
            _ => {}
        }
    }

    /// Whether Tab should be typed rather than move on, if it came with other input.
    pub fn takes_tabs(&self) -> bool {
        matches!(self, Popup::NewAgent(form) if form.focus == Focus::Prompt)
    }

    pub fn draw(&mut self, frame: &mut Frame, settings: &Settings) {
        match self {
            Popup::Text(view) => view.draw(frame),
            Popup::Settings(page) => page.draw(frame, settings),
            Popup::NewAgent(form) => form.draw(frame),
            Popup::Folder(picker) => {
                let area = open_box(frame, " Start folder for the new agent ", 76, 20);
                picker.draw(frame, area);
            }
            Popup::Rename(session, name) => {
                let title = format!(" Rename {} ", session.name);
                let area = open_box(frame, &title, 76, 5);
                let [text, _, foot] = Layout::vertical([Constraint::Length(1); 3]).areas(area);
                name.draw(frame, text, true);
                let hint = "enter rename · shift+enter or empty: pick its own · esc cancel";
                frame.render_widget(Line::from(hint).dim(), foot);
            }
            Popup::Handoff(session, picker) => {
                let title = format!(" Save handoff from {} ", session.name);
                let area = open_box(frame, &title, 76, 20);
                picker.draw(frame, area);
            }
        }
    }
}

/// Clears a centered box and returns the space inside its border.
fn open_box(frame: &mut Frame, title: &str, width: u16, height: u16) -> Rect {
    let area = frame
        .area()
        .centered(Constraint::Max(width), Constraint::Max(height));
    let block = Block::bordered().title(title);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    inner
}

/// Text to read, scrolled if it's long.
pub struct TextView {
    title: String,
    body: String,
    scroll: usize,
}

impl TextView {
    fn new(title: &str, body: String) -> Self {
        Self {
            title: format!(" {title} "),
            body,
            scroll: 0,
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Reply {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll += 1,
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::PageDown => self.scroll += 10,
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | '?') => return Reply::Close,
            _ => {}
        }
        Reply::Stay
    }

    fn draw(&mut self, frame: &mut Frame) {
        const WIDTH: u16 = 96;
        let text_width = WIDTH.min(frame.area().width).saturating_sub(4);
        let lines = wrap(&self.body, text_width.into());
        let area = open_box(frame, &self.title, WIDTH, lines.len() as u16 + 3);
        let [body, foot] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.scroll = self
            .scroll
            .min(lines.len().saturating_sub(body.height.into()));
        let scrolls = lines.len() > body.height.into();
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(self.scroll)
            .map(|line| Line::from(format!(" {line}")))
            .collect();
        frame.render_widget(Paragraph::new(shown), body);
        let hint = if scrolls {
            " ↑/↓ scroll · esc close"
        } else {
            " esc close"
        };
        frame.render_widget(Line::from(hint).dim(), foot);
    }
}

/// Breaks lines between words, or inside a word that is too long by itself.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut current = String::new();
        for word in line.split_inclusive(' ') {
            let fits = Span::raw(format!("{current}{}", word.trim_end())).width() <= width;
            if !fits && !current.trim().is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            for c in word.chars() {
                if c != ' ' && Span::raw(format!("{current}{c}")).width() > width {
                    lines.push(std::mem::take(&mut current));
                }
                current.push(c);
            }
        }
        lines.push(current);
    }
    for line in &mut lines {
        line.truncate(line.trim_end().len());
    }
    lines
}

/// A checkbox per column, then the two sort dropdowns.
pub struct SettingsPage {
    focus: usize,
    sort: Dropdown,
    order: Dropdown,
    note: Option<&'static str>,
}

const SORT: usize = Column::ALL.len();
const ORDER: usize = SORT + 1;

impl SettingsPage {
    pub fn new(settings: &Settings) -> Self {
        let sort = Column::ALL.iter().position(|c| *c == settings.sort);
        Self {
            focus: 0,
            sort: Dropdown::new(Column::ALL.map(Column::title).into(), sort.unwrap_or(0)),
            order: Dropdown::new(
                vec!["ascending", "descending"],
                usize::from(settings.order == Order::Descending),
            ),
            note: None,
        }
    }

    fn on_key(&mut self, key: KeyEvent, settings: &mut Settings) -> Reply {
        self.note = None;
        let used = match self.focus {
            SORT => self.sort.on_key(key),
            ORDER => self.order.on_key(key),
            _ => false,
        };
        if used {
            let sort = Column::ALL[self.sort.selected];
            let order = [Order::Ascending, Order::Descending][self.order.selected];
            if (sort, order) == (settings.sort, settings.order) {
                return Reply::Stay;
            }
            (settings.sort, settings.order) = (sort, order);
            return Reply::Do(Action::SaveSettings);
        }
        match key.code {
            KeyCode::Up | KeyCode::BackTab => self.focus = self.focus.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => self.focus = (self.focus + 1).min(ORDER),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if settings.toggle(Column::ALL[self.focus]) {
                    return Reply::Do(Action::SaveSettings);
                }
                self.note = Some("At least one column has to stay.");
            }
            KeyCode::Esc | KeyCode::Char('q' | ',') => return Reply::Close,
            _ => {}
        }
        Reply::Stay
    }

    fn draw(&mut self, frame: &mut Frame, settings: &Settings) {
        let area = open_box(frame, " Settings ", 46, ORDER as u16 + 6);
        let [boxes, _, sort, order, foot] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let lines = Column::ALL.iter().enumerate().map(|(i, column)| {
            let mark = if settings.shows(*column) { 'x' } else { ' ' };
            let style = if i == self.focus {
                FOCUSED
            } else {
                Style::new()
            };
            Line::styled(format!("[{mark}] {}", column.title()), style)
        });
        // Keep the focused box in view on a short screen.
        let skip = (self.focus.min(SORT - 1) + 1).saturating_sub(boxes.height.into());
        frame.render_widget(Paragraph::new(lines.skip(skip).collect::<Vec<_>>()), boxes);
        let fields = [
            (sort, "Sort by", SORT, &self.sort),
            (order, "Order", ORDER, &self.order),
        ]
        .map(|(line, label, index, dropdown)| {
            let [name, field] =
                Layout::horizontal([Constraint::Length(9), Constraint::Min(1)]).areas(line);
            frame.render_widget(label, name);
            dropdown.draw(frame, field, self.focus == index);
            (dropdown, field)
        });
        let hint = match self.note {
            Some(note) => Line::from(note).yellow(),
            None => Line::from("↑/↓ move · space change · esc close").dim(),
        };
        frame.render_widget(hint, foot);
        for (dropdown, field) in fields {
            dropdown.draw_list(frame, field);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Prompt,
    Model,
    Mode,
    Start,
}

/// Aliases for the latest model of each kind.
const MODELS: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
const MODES: [&str; 2] = ["plan", "auto"];

/// The first prompt, model and permission mode of a new agent.
pub struct NewAgent {
    folder: PathBuf,
    prompt: TextBox,
    model: Dropdown,
    mode: Dropdown,
    focus: Focus,
    note: Option<&'static str>,
}

impl NewAgent {
    fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            prompt: TextBox::multiline(),
            model: Dropdown::new(MODELS.into(), 2),
            mode: Dropdown::new(MODES.into(), 0),
            focus: Focus::Prompt,
            note: None,
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Reply {
        self.note = None;
        let used = match self.focus {
            Focus::Prompt => self.prompt.on_key(key),
            Focus::Model => self.model.on_key(key),
            Focus::Mode => self.mode.on_key(key),
            Focus::Start => false,
        };
        if used {
            return Reply::Stay;
        }
        let start = self.focus == Focus::Start;
        match key.code {
            KeyCode::Esc => return Reply::Close,
            KeyCode::Tab | KeyCode::Down => {
                self.focus = match self.focus {
                    Focus::Prompt => Focus::Model,
                    Focus::Model => Focus::Mode,
                    Focus::Mode => Focus::Start,
                    Focus::Start if key.code == KeyCode::Tab => Focus::Prompt,
                    Focus::Start => Focus::Start,
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = match self.focus {
                    Focus::Prompt => Focus::Start,
                    Focus::Model => Focus::Prompt,
                    Focus::Mode => Focus::Model,
                    Focus::Start => Focus::Mode,
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if start => {
                let prompt = self.prompt.text().trim().to_string();
                if prompt.is_empty() {
                    self.note = Some("Type a prompt first.");
                    self.focus = Focus::Prompt;
                } else {
                    return Reply::Finish(Action::Launch(Launch {
                        folder: self.folder.clone(),
                        model: MODELS[self.model.selected],
                        mode: MODES[self.mode.selected],
                        prompt,
                    }));
                }
            }
            _ => {}
        }
        Reply::Stay
    }

    fn draw(&mut self, frame: &mut Frame) {
        let area = open_box(frame, " New agent ", 84, 19);
        let [folder, label, prompt, _, model, mode, start, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(format!("Folder: {}", self.folder.display()), folder);
        frame.render_widget("Prompt:", label);
        let [bar, text] =
            Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(prompt);
        let bars = vec![Line::from("│").dim(); bar.height.into()];
        frame.render_widget(Paragraph::new(bars), bar);
        self.prompt.draw(frame, text, self.focus == Focus::Prompt);
        let [model, mode] = [("Model:", model), ("Mode:", mode)].map(|(label, line)| {
            let [name, field] =
                Layout::horizontal([Constraint::Length(6), Constraint::Min(1)]).areas(line);
            frame.render_widget(label, name);
            field
        });
        self.model.draw(frame, model, self.focus == Focus::Model);
        self.mode.draw(frame, mode, self.focus == Focus::Mode);
        let style = if self.focus == Focus::Start {
            FOCUSED
        } else {
            Style::new()
        };
        frame.render_widget(Span::styled("[ Start ]", style), start);
        let hint = match self.note {
            Some(note) => Line::from(note).yellow(),
            None => Line::from("tab next field · enter new line or press · esc cancel").dim(),
        };
        frame.render_widget(hint, foot);
        self.model.draw_list(frame, model);
        self.mode.draw_list(frame, mode);
    }
}

/// The folder picker for a new agent, starting at the selected session's folder.
pub fn new_agent(selected: Option<&Session>) -> Popup {
    let start = match selected {
        Some(session) => PathBuf::from(&session.cwd),
        None => std::env::current_dir().unwrap_or_default(),
    };
    Popup::Folder(Picker::folder(&start))
}

pub fn rename(session: &Session) -> Popup {
    let name = TextBox::single(&session.name);
    Popup::Rename(Box::new(session.clone()), name)
}

pub fn handoff(session: &Session) -> Popup {
    Popup::Handoff(
        Box::new(session.clone()),
        Picker::save(Path::new(&session.cwd), "HANDOFF.md"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_between_words_and_splits_long_ones() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh\n\nx", 3), ["abc", "def", "gh", "", "x"]);
    }
}
