//! Input widgets: a text box, a dropdown and the clickable hints. Each remembers where
//! it was last drawn, so a click can be matched to it.

use std::ops::Range;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Margin, Position, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};

pub const FOCUSED: Style = Style::new().add_modifier(Modifier::REVERSED);

/// The character a key types. Windows reports AltGr as Ctrl+Alt.
pub fn typed(key: KeyEvent) -> Option<char> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char(c) if ctrl == alt => Some(c),
        _ => None,
    }
}

/// A row of `a · b · c` hints. A click on one with a key stands for pressing that key.
#[derive(Default)]
pub struct Hints(Vec<(Rect, KeyEvent)>);

impl Hints {
    pub fn draw<'a>(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        parts: impl IntoIterator<Item = (Span<'a>, Option<KeyEvent>)>,
    ) {
        self.0.clear();
        let mut spans: Vec<Span> = Vec::new();
        let mut x = area.x;
        for (span, key) in parts {
            if !spans.is_empty() {
                let gap = " · ".dim();
                x = x.saturating_add(gap.width() as u16);
                spans.push(gap);
            }
            let width = span.width() as u16;
            if let Some(key) = key {
                let hit = Rect::new(x, area.y, width, 1).intersection(area);
                if !hit.is_empty() {
                    self.0.push((hit, key));
                }
            }
            x = x.saturating_add(width);
            spans.push(span);
        }
        frame.render_widget(Line::from(spans), area);
    }

    /// The key of the hint at a screen position.
    pub fn at(&self, at: Position) -> Option<KeyEvent> {
        let hit = self.0.iter().find(|(area, _)| area.contains(at));
        hit.map(|(_, key)| *key)
    }
}

#[derive(Default)]
pub struct TextBox {
    chars: Vec<char>,
    /// Index into `chars`; may be one past the end.
    cursor: usize,
    multiline: bool,
    /// As last drawn, so up and down can follow wrapped rows.
    width: usize,
    /// Where it was last drawn, and the row at the top of that.
    area: Rect,
    first: usize,
}

impl TextBox {
    pub fn single(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        Self {
            cursor: chars.len(),
            chars,
            ..Self::default()
        }
    }

    pub fn multiline() -> Self {
        Self {
            multiline: true,
            ..Self::default()
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    /// Inserts pasted or typed text at the cursor.
    pub fn insert(&mut self, text: &str) {
        for c in text.replace("\r\n", "\n").replace('\r', "\n").chars() {
            match c {
                '\n' if !self.multiline => {}
                '\t' => self.insert("    "),
                _ if c.is_control() && c != '\n' => {}
                _ => {
                    self.chars.insert(self.cursor, c);
                    self.cursor += 1;
                }
            }
        }
    }

    /// Returns whether the key was used.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        if let Some(c) = typed(key) {
            self.insert(c.encode_utf8(&mut [0; 4]));
            return true;
        }
        match key.code {
            KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => {
                let start = self.here().1.start;
                self.chars.drain(start..self.cursor);
                self.cursor = start;
            }
            KeyCode::Enter if self.multiline => self.insert("\n"),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.chars.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < self.chars.len() => {
                self.chars.remove(self.cursor);
            }
            KeyCode::Backspace | KeyCode::Delete => {}
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.chars.len()),
            KeyCode::Home => self.cursor = self.here().1.start,
            KeyCode::End => self.cursor = self.row_end(self.here().0),
            KeyCode::Up if self.multiline => self.move_rows(-1),
            KeyCode::Down if self.multiline => self.move_rows(1),
            _ => return false,
        }
        true
    }

    /// The last cursor position on a row. A wrapped row's end belongs to the next one.
    fn row_end(&self, row: usize) -> usize {
        let rows = self.rows();
        match rows.get(row + 1) {
            Some(next) if next.start == rows[row].end => rows[row].end.saturating_sub(1),
            _ => rows[row].end,
        }
    }

    fn move_rows(&mut self, delta: isize) {
        let (row, range) = self.here();
        let column = self.cursor - range.start;
        let rows = self.rows();
        let target = row.saturating_add_signed(delta).min(rows.len() - 1);
        self.cursor = (rows[target].start + column).min(self.row_end(target));
    }

    /// The row holding the cursor.
    fn here(&self) -> (usize, Range<usize>) {
        self.rows()
            .into_iter()
            .enumerate()
            .rfind(|(_, row)| row.start <= self.cursor)
            .expect("the first row starts at 0")
    }

    /// Character ranges of the rows on screen, wrapped to the width; never empty.
    fn rows(&self) -> Vec<Range<usize>> {
        let limit = if self.width == 0 { 80 } else { self.width };
        let mut rows = Vec::new();
        let (mut start, mut width) = (0, 0);
        for (i, &c) in self.chars.iter().enumerate() {
            if c == '\n' {
                rows.push(start..i);
                (start, width) = (i + 1, 0);
                continue;
            }
            let wide = char_width(c);
            if width + wide > limit && i > start {
                rows.push(start..i);
                (start, width) = (i, 0);
            }
            width += wide;
        }
        rows.push(start..self.chars.len());
        rows
    }

    /// Puts the cursor where the box was clicked; false if the click missed it.
    pub fn click(&mut self, at: Position) -> bool {
        if !self.area.contains(at) {
            return false;
        }
        let rows = self.rows();
        let row = (self.first + usize::from(at.y - self.area.y)).min(rows.len() - 1);
        let column = usize::from(at.x - self.area.x);
        let end = self.row_end(row);
        self.cursor = rows[row].start;
        let mut width = 0;
        while self.cursor < end {
            width += char_width(self.chars[self.cursor]);
            if width > column {
                break;
            }
            self.cursor += 1;
        }
        true
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        self.area = area;
        if area.is_empty() {
            return;
        }
        // One column is kept free for the cursor after the last character.
        self.width = usize::from(area.width - 1).max(1);
        let (row, range) = self.here();
        // Scroll no further than it takes to show the cursor, so that text stays put
        // under a click.
        let height = usize::from(area.height);
        let first = self
            .first
            .min(self.rows().len().saturating_sub(height))
            .clamp((row + 1).saturating_sub(height), row);
        self.first = first;
        let lines: Vec<Line> = self
            .rows()
            .into_iter()
            .skip(first)
            .take(area.height.into())
            .map(|row| Line::from(self.chars[row].iter().collect::<String>()))
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
        if focused {
            let before: usize = self.chars[range.start..self.cursor]
                .iter()
                .map(|c| char_width(*c))
                .sum();
            frame.set_cursor_position(Position::new(
                area.x + before as u16,
                area.y + (row - first) as u16,
            ));
        }
    }
}

fn char_width(c: char) -> usize {
    Span::raw(c.to_string()).width()
}

pub struct Dropdown {
    options: Vec<&'static str>,
    pub selected: usize,
    /// The highlighted option while the list is open.
    open: Option<usize>,
    /// Where the field and the open list were last drawn.
    field: Rect,
    list: Rect,
    /// Options scrolled off the top of the list.
    skip: usize,
}

impl Dropdown {
    pub fn new(options: Vec<&'static str>, selected: usize) -> Self {
        Self {
            options,
            selected,
            open: None,
            field: Rect::ZERO,
            list: Rect::ZERO,
            skip: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Returns whether the click was used. An open list uses every click: on an option
    /// it chooses, anywhere else it closes.
    pub fn click(&mut self, at: Position) -> bool {
        if self.open.is_some() {
            let inner = self.list.inner(Margin::new(1, 1));
            if inner.contains(at) {
                self.selected = self.skip + usize::from(at.y - inner.y);
            }
            self.open = None;
            return true;
        }
        let hit = self.field.contains(at);
        if hit {
            self.open = Some(self.selected);
        }
        hit
    }

    /// Returns whether the key was used. An open list uses every key.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        let choose = matches!(key.code, KeyCode::Enter | KeyCode::Char(' '));
        let Some(at) = self.open else {
            if choose {
                self.open = Some(self.selected);
            }
            return choose;
        };
        match key.code {
            KeyCode::Up => self.open = Some(at.saturating_sub(1)),
            KeyCode::Down => self.open = Some((at + 1).min(self.options.len() - 1)),
            KeyCode::Esc => self.open = None,
            _ if choose => {
                self.selected = at;
                self.open = None;
            }
            _ => {}
        }
        true
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let style = if focused { FOCUSED } else { Style::new() };
        let text = Span::styled(format!(" {} ▾ ", self.options[self.selected]), style);
        let width = (text.width() as u16).min(area.width);
        self.field = Rect { width, ..area };
        frame.render_widget(text, area);
    }

    /// Draw this last: the open list covers what is around the field at `area`.
    pub fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        self.list = Rect::ZERO;
        let Some(at) = self.open else {
            return;
        };
        let screen = frame.area();
        let width = self.options.iter().map(|o| o.len()).max().unwrap_or(0) as u16 + 4;
        let height = (self.options.len() as u16 + 2).min(screen.height);
        let list = Rect {
            x: area.x,
            // Below the field if it fits, otherwise as low as it can go.
            y: (area.y + 1).min(screen.height - height),
            width,
            height,
        }
        .intersection(screen);
        let lines = self.options.iter().enumerate().map(|(i, option)| {
            let style = if i == at { FOCUSED } else { Style::new() };
            Line::styled(format!(" {option} "), style)
        });
        let skip = (at + 3).saturating_sub(height.into());
        (self.list, self.skip) = (list, skip);
        frame.render_widget(Clear, list);
        frame.render_widget(
            Paragraph::new(lines.skip(skip).collect::<Vec<_>>()).block(Block::bordered()),
            list,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn multi(text: &str) -> TextBox {
        let mut text_box = TextBox::multiline();
        text_box.insert(text);
        text_box
    }

    #[test]
    fn altgr_types_but_ctrl_and_alt_alone_do_not() {
        let mut text = TextBox::single("");
        let at = |modifiers| KeyEvent::new(KeyCode::Char('@'), modifiers);
        assert!(text.on_key(at(KeyModifiers::CONTROL | KeyModifiers::ALT)));
        assert!(!text.on_key(at(KeyModifiers::CONTROL)));
        assert!(!text.on_key(at(KeyModifiers::ALT)));
        assert!(text.on_key(KeyEvent::new(KeyCode::Char('Æ'), KeyModifiers::SHIFT)));
        assert_eq!(text.text(), "@Æ");
    }

    #[test]
    fn edits_at_the_cursor() {
        let mut text = TextBox::single("abc");
        for code in [KeyCode::Left, KeyCode::Backspace, KeyCode::Char('x')] {
            text.on_key(press(code));
        }
        assert_eq!(text.text(), "axc");
        text.on_key(press(KeyCode::Home));
        text.on_key(press(KeyCode::Delete));
        text.on_key(press(KeyCode::Backspace));
        assert_eq!(text.text(), "xc");
        assert!(!text.on_key(press(KeyCode::Enter)), "left to the form");
    }

    #[test]
    fn pasted_text_keeps_its_lines() {
        assert_eq!(multi("a\r\nb\tc\u{1b}").text(), "a\nb    c");
        let mut single = TextBox::single("");
        single.insert("a\nb");
        assert_eq!(single.text(), "ab");
    }

    #[test]
    fn up_and_down_follow_wrapped_rows() {
        let mut text = multi("abcdefgh\nxy");
        text.width = 4;
        assert_eq!(text.rows(), [0..4, 4..8, 9..11]);
        text.on_key(press(KeyCode::Up));
        assert_eq!(text.cursor, 6);
        text.on_key(press(KeyCode::Up));
        assert_eq!(text.cursor, 2);
        text.on_key(press(KeyCode::End));
        assert_eq!(text.cursor, 3, "stays on the wrapped row");
        text.on_key(press(KeyCode::Down));
        text.on_key(press(KeyCode::Down));
        assert_eq!(text.cursor, 11);
    }

    #[test]
    fn dropdown_changes_only_when_a_choice_is_made() {
        let mut mode = Dropdown::new(vec!["plan", "auto"], 0);
        assert!(!mode.on_key(press(KeyCode::Down)), "closed: moves focus");
        for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Esc] {
            assert!(mode.on_key(press(code)));
        }
        assert_eq!((mode.selected, mode.open), (0, None));
        for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Down, KeyCode::Enter] {
            mode.on_key(press(code));
        }
        assert_eq!((mode.selected, mode.open), (1, None));
    }
}
