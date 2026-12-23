//! The table, the footer and the selection.

use std::collections::HashMap;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::Line,
    widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Wrap},
};

use crate::{
    agents::{Session, Status},
    procs::Usage,
};

#[derive(Default)]
pub struct App {
    pub sessions: Vec<Session>,
    pub usage: HashMap<u32, Usage>,
    pub message: Option<String>,
    table: TableState,
    /// Where the rows were last drawn, for mouse hit-testing.
    rows: Rect,
}

impl App {
    /// Replaces the list, keeping the same session selected.
    pub fn set_sessions(&mut self, sessions: Vec<Session>) {
        let kept = self
            .selected()
            .and_then(|old| sessions.iter().position(|s| s.session_id == old.session_id));
        let index = kept.unwrap_or_else(|| self.table.selected().unwrap_or(0));
        self.sessions = sessions;
        self.select(index);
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

        let header = Row::new([
            "STATUS", "NAME", "SUMMARY", "SHELLS", "TASKS", "MON", "CPU", "MEM",
        ])
        .style(Style::new().add_modifier(Modifier::BOLD));
        let rows = self.sessions.iter().map(|s| {
            let usage = s.pid.and_then(|pid| self.usage.get(&pid));
            let (label, color) = appearance(s.status);
            Row::new([
                Cell::from(label).style(Style::new().fg(color)),
                Cell::from(s.name.as_str()),
                Cell::from(s.summary.as_deref().unwrap_or("-")),
                Cell::from(or_dash(s.shells)),
                Cell::from(or_dash(s.tasks)),
                Cell::from(or_dash(s.monitors)),
                Cell::from(or_dash(usage.map(|u| format!("{:.1}%", u.cpu)))),
                Cell::from(or_dash(
                    usage.map(|u| format!("{} MB", u.mem / (1024 * 1024))),
                )),
            ])
        });
        let widths = [
            Constraint::Length(8),
            Constraint::Fill(1),
            Constraint::Fill(2),
            Constraint::Length(6),
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Length(6),
            Constraint::Length(8),
        ];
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
        let hint = match &self.message {
            Some(message) => Line::from(message.as_str()).yellow(),
            None => Line::from(
                "↑/↓ select · enter open · s stop · x/del remove · q quit · ctrl+z returns here",
            )
            .dim(),
        };
        let [detail_area, hint_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(footer_area);
        let details = Paragraph::new(details)
            .wrap(Wrap { trim: true })
            .block(Block::new().borders(Borders::TOP));
        frame.render_widget(details, detail_area);
        frame.render_widget(hint, hint_area);
    }
}

fn appearance(status: Status) -> (&'static str, Color) {
    match status {
        Status::Waiting => ("waiting", Color::Yellow),
        Status::Working => ("working", Color::Cyan),
        Status::Idle => ("idle", Color::White),
        Status::Failed => ("failed", Color::Red),
        Status::Done => ("done", Color::Green),
        Status::Stopped => ("stopped", Color::DarkGray),
    }
}

fn or_dash<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "-".into(), |v| v.to_string())
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, style::Color};

    use super::*;
    use crate::agents::build;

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
        app.set_sessions(list);
        app.usage.insert(
            7,
            Usage {
                cpu: 12.34,
                mem: 300 * 1024 * 1024,
            },
        );
        let (_, row) = line_of(&render(&mut app), "alpha");
        for part in ["done", "All green", " 4 ", " 2 ", " 1 ", "12.3%", "300 MB"] {
            assert!(row.contains(part), "{part:?} missing from {row:?}");
        }
    }

    #[test]
    fn unknown_values_show_a_dash() {
        let mut app = App::default();
        app.set_sessions(sessions(&[("alpha", "done")]));
        let (_, row) = line_of(&render(&mut app), "alpha");
        assert_eq!(
            row.split_whitespace().filter(|w| *w == "-").count(),
            6,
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
        app.set_sessions(sessions(&[("b", "done"), ("a", "done")]));
        assert_eq!(app.selected().unwrap().name, "b");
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
}
