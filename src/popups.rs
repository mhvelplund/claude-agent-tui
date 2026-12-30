//! What opens over the table. An open popup gets every key first.

use std::path::{Path, PathBuf};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph},
};

use crate::{
    agents::Session,
    columns::Column,
    form::{Dropdown, FOCUSED, Hints, TextBox},
    open::Launch,
    picker::{Outcome, Picker},
    settings::{Order, Settings},
    ui::Action,
};

/// A key, its hint in the footer (if it has room there) with the key that a click on
/// the hint stands for, and what the help popup says.
pub const KEYS: [(&str, &str, Option<KeyCode>, &str); 13] = [
    ("↑ ↓ / j k / wheel", "", None, "Select a session."),
    (
        "Enter / click",
        "enter open",
        Some(KeyCode::Enter),
        "Open the session.",
    ),
    (
        "n",
        "n new",
        Some(KeyCode::Char('n')),
        "Pick a folder and start a new background agent there.",
    ),
    (
        "h",
        "h handoff",
        Some(KeyCode::Char('h')),
        "Save a document another agent can continue from, and stop this one.",
    ),
    (
        "p",
        "p peek",
        Some(KeyCode::Char('p')),
        "Have Haiku sum up the session and how far along it is.",
    ),
    (
        "r",
        "r rename",
        Some(KeyCode::Char('r')),
        "Rename a background session, or let it pick its own name.",
    ),
    (
        "s",
        "s stop",
        Some(KeyCode::Char('s')),
        "Stop the selected background session.",
    ),
    (
        "x / Del",
        "x remove",
        Some(KeyCode::Char('x')),
        "Remove the selected background session. Press twice within a second.",
    ),
    (
        ", / Ctrl+, / AltGr+,",
        ", settings",
        Some(KeyCode::Char(',')),
        "Choose which columns to show and how to sort.",
    ),
    ("c", "", None, "Turn the fire in the background on or off."),
    ("?", "? help", Some(KeyCode::Char('?')), "Show this list."),
    (
        "q / Esc / Ctrl+C",
        "q quit",
        Some(KeyCode::Char('q')),
        "Quit the dashboard; agents keep running.",
    ),
    (
        "Ctrl+Z",
        "",
        None,
        "Inside a background session: return to the dashboard.",
    ),
];

/// Ctrl+Enter, or Ctrl+J, which is what some terminals send for it.
pub fn submits(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT)
        && matches!(key.code, KeyCode::Enter | KeyCode::Char('j'))
}

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub enum Popup {
    Text(TextView),
    Settings(SettingsPage),
    /// Where to start a new agent.
    Folder(Picker),
    NewAgent(NewAgent),
    /// Where to save a session's handoff document.
    Handoff(Box<Session>, Picker),
    Rename(Box<Session>, TextBox, Hints),
}

/// What a popup wants after a key.
pub enum Reply {
    Stay,
    Close,
    Switch(Box<Popup>),
    /// Close and do this.
    Finish(Action),
    /// Do this and stay open.
    Do(Action),
}

impl Popup {
    pub fn help() -> Self {
        let width = KEYS.map(|(keys, ..)| keys.chars().count());
        let width = width.into_iter().max().unwrap_or(0);
        let lines = KEYS.map(|(keys, .., what)| format!("{keys:width$}  {what}"));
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
            Popup::Folder(picker) => folder_reply(picker.on_key(key)),
            Popup::Rename(session, name, _) => {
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
            Popup::Handoff(session, picker) => handoff_reply(session, picker.on_key(key)),
        }
    }

    /// A left click or a turn of the wheel. Clicks outside the popup do nothing.
    pub fn on_mouse(&mut self, mouse: MouseEvent, settings: &mut Settings) -> Reply {
        let wheel = match mouse.kind {
            MouseEventKind::ScrollUp => Some(KeyCode::Up),
            MouseEventKind::ScrollDown => Some(KeyCode::Down),
            MouseEventKind::Down(MouseButton::Left) => None,
            _ => return Reply::Stay,
        };
        let at = Position::new(mouse.column, mouse.row);
        if let Some(code) = wheel {
            match self {
                Popup::Text(view) => return view.on_key(press(code)),
                Popup::Folder(picker) | Popup::Handoff(_, picker) => {
                    picker.scroll(if code == KeyCode::Up { -1 } else { 1 });
                }
                Popup::Settings(page) if page.sort.is_open() || page.order.is_open() => {
                    return page.on_key(press(code), settings);
                }
                Popup::NewAgent(form) if form.model.is_open() || form.mode.is_open() => {
                    return form.on_key(press(code));
                }
                _ => {}
            }
            return Reply::Stay;
        }
        match self {
            Popup::Text(view) => match view.hints.at(at) {
                Some(key) => view.on_key(key),
                None => Reply::Stay,
            },
            Popup::Settings(page) => page.click(at, settings),
            Popup::NewAgent(form) => form.click(at),
            Popup::Folder(picker) => folder_reply(picker.click(at)),
            Popup::Handoff(session, picker) => handoff_reply(session, picker.click(at)),
            Popup::Rename(_, name, hints) => match hints.at(at) {
                Some(key) => self.on_key(key, settings),
                None => {
                    name.click(at);
                    Reply::Stay
                }
            },
        }
    }

    /// Text pasted as one piece; ignored where there's nothing to type in.
    pub fn paste(&mut self, text: &str) {
        match self {
            Popup::NewAgent(form) if form.focus == Focus::Prompt => form.prompt.insert(text),
            Popup::Rename(_, name, _) => name.insert(text),
            _ => {}
        }
    }

    /// Whether Tab and Ctrl+Enter are pasted text, if they came with other input.
    pub fn typing_prompt(&self) -> bool {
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
            Popup::Rename(session, name, hints) => {
                let title = format!(" Rename {} ", session.name);
                let area = open_box(frame, &title, 76, 5);
                let [text, _, foot] = Layout::vertical([Constraint::Length(1); 3]).areas(area);
                name.draw(frame, text, true);
                let own = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
                let parts = [
                    ("enter rename".dim(), Some(press(KeyCode::Enter))),
                    ("shift+enter or empty: pick its own".dim(), Some(own)),
                    ("esc cancel".dim(), Some(press(KeyCode::Esc))),
                ];
                hints.draw(frame, foot, parts);
            }
            Popup::Handoff(session, picker) => {
                let title = format!(" Save handoff from {} ", session.name);
                let area = open_box(frame, &title, 76, 20);
                picker.draw(frame, area);
            }
        }
    }
}

fn folder_reply(outcome: Outcome) -> Reply {
    match outcome {
        Outcome::Open => Reply::Stay,
        Outcome::Cancelled => Reply::Close,
        Outcome::Chosen(folder) => Reply::Switch(Box::new(Popup::NewAgent(NewAgent::new(folder)))),
    }
}

fn handoff_reply(session: &Session, outcome: Outcome) -> Reply {
    match outcome {
        Outcome::Open => Reply::Stay,
        Outcome::Cancelled => Reply::Close,
        Outcome::Chosen(path) => Reply::Finish(Action::Handoff(Box::new(session.clone()), path)),
    }
}

/// Clears a centered box and returns the space inside its border.
fn open_box(frame: &mut Frame, title: &str, width: u16, height: u16) -> Rect {
    let area = frame
        .area()
        .centered(Constraint::Max(width), Constraint::Max(height));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title);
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
    hints: Hints,
}

impl TextView {
    fn new(title: &str, body: String) -> Self {
        Self {
            title: format!(" {title} "),
            body,
            scroll: 0,
            hints: Hints::default(),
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
        let mut parts = vec![("esc close".dim(), Some(press(KeyCode::Esc)))];
        if scrolls {
            parts.insert(0, ("↑/↓ scroll".dim(), None));
        }
        let [_, foot] = Layout::horizontal([Constraint::Length(1), Constraint::Min(0)]).areas(foot);
        self.hints.draw(frame, foot, parts);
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
    /// Where the checkboxes were last drawn, and how many are scrolled off.
    boxes: Rect,
    skip: usize,
    hints: Hints,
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
            boxes: Rect::ZERO,
            skip: 0,
            hints: Hints::default(),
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
            return self.apply(settings);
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

    /// Takes over what the dropdowns now show.
    fn apply(&self, settings: &mut Settings) -> Reply {
        let sort = Column::ALL[self.sort.selected];
        let order = [Order::Ascending, Order::Descending][self.order.selected];
        if (sort, order) == (settings.sort, settings.order) {
            return Reply::Stay;
        }
        (settings.sort, settings.order) = (sort, order);
        Reply::Do(Action::SaveSettings)
    }

    fn click(&mut self, at: Position, settings: &mut Settings) -> Reply {
        self.note = None;
        // An open list covers the rest, so it goes first.
        let order_first = self.order.is_open();
        let mut dropdowns = [(SORT, &mut self.sort), (ORDER, &mut self.order)];
        if order_first {
            dropdowns.reverse();
        }
        let hit = dropdowns
            .into_iter()
            .find_map(|(index, dropdown)| dropdown.click(at).then_some(index));
        if let Some(index) = hit {
            self.focus = index;
            return self.apply(settings);
        }
        if let Some(key) = self.hints.at(at) {
            return self.on_key(key, settings);
        }
        let index = self.skip + usize::from(at.y.saturating_sub(self.boxes.y));
        if self.boxes.contains(at) && index < SORT {
            self.focus = index;
            return self.on_key(press(KeyCode::Char(' ')), settings);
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
        (self.boxes, self.skip) = (boxes, skip);
        let fields = [
            (sort, "Sort by", SORT, &mut self.sort),
            (order, "Order", ORDER, &mut self.order),
        ]
        .map(|(line, label, index, dropdown)| {
            let [name, field] =
                Layout::horizontal([Constraint::Length(9), Constraint::Min(1)]).areas(line);
            frame.render_widget(label, name);
            dropdown.draw(frame, field, self.focus == index);
            (dropdown, field)
        });
        match self.note {
            Some(note) => self.hints.draw(frame, foot, [(note.yellow(), None)]),
            None => {
                let parts = [
                    ("↑/↓ move".dim(), None),
                    ("space change".dim(), Some(press(KeyCode::Char(' ')))),
                    ("esc close".dim(), Some(press(KeyCode::Esc))),
                ];
                self.hints.draw(frame, foot, parts);
            }
        }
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
    /// Where the Start button was last drawn.
    button: Rect,
    hints: Hints,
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
            button: Rect::ZERO,
            hints: Hints::default(),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Reply {
        self.note = None;
        // Before the prompt, where any Enter is a new line.
        if self.focus == Focus::Prompt && submits(key) {
            return self.start();
        }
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
            KeyCode::Enter | KeyCode::Char(' ') if start => return self.start(),
            _ => {}
        }
        Reply::Stay
    }

    fn start(&mut self) -> Reply {
        let prompt = self.prompt.text().trim().to_string();
        if prompt.is_empty() {
            self.note = Some("Type a prompt first.");
            self.focus = Focus::Prompt;
            return Reply::Stay;
        }
        Reply::Finish(Action::Launch(Launch {
            folder: self.folder.clone(),
            model: MODELS[self.model.selected],
            mode: MODES[self.mode.selected],
            prompt,
        }))
    }

    fn click(&mut self, at: Position) -> Reply {
        self.note = None;
        // An open list covers the rest, so it goes first.
        let mode_first = self.mode.is_open();
        let mut dropdowns = [
            (Focus::Model, &mut self.model),
            (Focus::Mode, &mut self.mode),
        ];
        if mode_first {
            dropdowns.reverse();
        }
        for (focus, dropdown) in dropdowns {
            if dropdown.click(at) {
                self.focus = focus;
                return Reply::Stay;
            }
        }
        match self.hints.at(at) {
            // Starts from any field, unlike the key.
            Some(key) if submits(key) => return self.start(),
            Some(key) => return self.on_key(key),
            None => {}
        }
        if self.button.contains(at) {
            self.focus = Focus::Start;
            return self.start();
        }
        if self.prompt.click(at) {
            self.focus = Focus::Prompt;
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
        let button = Span::styled("[ Start ]", style);
        self.button = Rect {
            width: (button.width() as u16).min(start.width),
            ..start
        };
        frame.render_widget(button, start);
        match self.note {
            Some(note) => self.hints.draw(frame, foot, [(note.yellow(), None)]),
            None => {
                let submit = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
                let parts = [
                    ("tab next field".dim(), Some(press(KeyCode::Tab))),
                    ("ctrl+enter start".dim(), Some(submit)),
                    ("enter new line or press".dim(), Some(press(KeyCode::Enter))),
                    ("esc cancel".dim(), Some(press(KeyCode::Esc))),
                ];
                self.hints.draw(frame, foot, parts);
            }
        }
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
    Popup::Rename(Box::new(session.clone()), name, Hints::default())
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
