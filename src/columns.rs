//! What each table column shows.

use ratatui::{
    layout::Constraint,
    style::{Color, Style},
    widgets::Cell,
};

use crate::{
    agents::{Session, Status},
    procs::Usage,
    transcript,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Status,
    Name,
    Summary,
    Model,
    Effort,
    Context,
    Runtime,
    Shells,
    Tasks,
    Monitors,
    Cpu,
    Memory,
}

impl Column {
    /// In display order.
    pub const ALL: [Column; 12] = [
        Column::Status,
        Column::Name,
        Column::Summary,
        Column::Model,
        Column::Effort,
        Column::Context,
        Column::Runtime,
        Column::Shells,
        Column::Tasks,
        Column::Monitors,
        Column::Cpu,
        Column::Memory,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Column::Status => "STATUS",
            Column::Name => "NAME",
            Column::Summary => "SUMMARY",
            Column::Model => "MODEL",
            Column::Effort => "EFFORT",
            Column::Context => "CTX",
            Column::Runtime => "RUNTIME",
            Column::Shells => "SHELLS",
            Column::Tasks => "TASKS",
            Column::Monitors => "MON",
            Column::Cpu => "CPU",
            Column::Memory => "MEM",
        }
    }

    pub fn width(self) -> Constraint {
        match self {
            Column::Name => Constraint::Fill(1),
            Column::Summary => Constraint::Fill(2),
            Column::Model => Constraint::Length(10),
            Column::Monitors => Constraint::Length(3),
            Column::Context => Constraint::Length(4),
            Column::Tasks => Constraint::Length(5),
            Column::Effort | Column::Shells | Column::Cpu => Constraint::Length(6),
            Column::Status | Column::Runtime | Column::Memory => Constraint::Length(8),
        }
    }

    /// `now` is in milliseconds since the epoch.
    pub fn cell(self, s: &Session, usage: Option<&Usage>, now: i64) -> Cell<'static> {
        let text = match self {
            Column::Status => {
                let (label, color) = appearance(s.status);
                return Cell::from(label).style(Style::new().fg(color));
            }
            Column::Name => Some(s.name.clone()),
            Column::Summary => s.summary.clone(),
            Column::Model => s.model.as_deref().map(short_model),
            Column::Effort => s.effort.clone(),
            Column::Context => s.context.map(|tokens| match window_of(s) {
                Some(window) => format!("{}%", tokens * 100 / window),
                None => format!("{}k", tokens / 1000),
            }),
            Column::Runtime => s.runtime(now).map(duration),
            Column::Shells => s.shells.map(|n| n.to_string()),
            Column::Tasks => s.tasks.map(|n| n.to_string()),
            Column::Monitors => s.monitors.map(|n| n.to_string()),
            Column::Cpu => usage.map(|u| format!("{:.1}%", u.cpu)),
            Column::Memory => usage.map(|u| format!("{} MB", u.mem / (1024 * 1024))),
        };
        Cell::from(text.unwrap_or_else(|| "-".into()))
    }
}

fn window_of(s: &Session) -> Option<u64> {
    s.model.as_deref().and_then(transcript::window)
}

/// `claude-haiku-4-5-20251001` is shown as `haiku-4-5`.
fn short_model(model: &str) -> String {
    let name = model.strip_prefix("claude-").unwrap_or(model);
    match name.rsplit_once('-') {
        Some((rest, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => name,
    }
    .into()
}

/// Minutes and seconds, or hours and minutes from an hour up.
fn duration(ms: i64) -> String {
    let seconds = ms / 1000;
    let minutes = seconds / 60;
    if minutes < 60 {
        format!("{minutes}m {:02}s", seconds % 60)
    } else {
        format!("{}h {:02}m", minutes / 60, minutes % 60)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_switches_to_hours_after_sixty_minutes() {
        assert_eq!(duration(0), "0m 00s");
        assert_eq!(duration(252_999), "4m 12s");
        assert_eq!(duration((59 * 60 + 59) * 1000), "59m 59s");
        assert_eq!(duration(3_600_000), "1h 00m");
        assert_eq!(duration(51 * 3_600_000 + 180_000), "51h 03m");
    }

    #[test]
    fn model_names_lose_what_does_not_tell_them_apart() {
        assert_eq!(short_model("claude-opus-5-6"), "opus-5-6");
        assert_eq!(short_model("claude-haiku-4-5-20251001"), "haiku-4-5");
        assert_eq!(short_model("sonnet"), "sonnet");
    }
}
