//! How much of the 5-hour usage limit is spent.
//!
//! Claude Code only tells its status line. This reads the file a status line script can
//! leave at `cache/rate-limit-5h.json`; without one, nothing is shown.

use std::fs;

use jiff::{Timestamp, tz::TimeZone};
use ratatui::style::Color;
use serde::Deserialize;

use crate::agents;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    used_percentage: f64,
    /// Milliseconds since the epoch.
    resets_at: i64,
}

impl Quota {
    pub fn read() -> Option<Self> {
        let path = agents::config_dir()?
            .join("cache")
            .join("rate-limit-5h.json");
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
    }

    /// `None` once the limit has reset, since the old figure no longer holds.
    pub fn text(&self, now: i64, zone: TimeZone) -> Option<String> {
        if now >= self.resets_at {
            return None;
        }
        let resets = Timestamp::from_millisecond(self.resets_at).ok()?;
        Some(format!(
            "⏳ {}% ⏲️ {}",
            self.used_percentage.trunc(),
            resets.to_zoned_datetime(zone).strftime("%H:%M")
        ))
    }

    pub fn color(&self) -> Color {
        match self.used_percentage {
            80.0.. => Color::Red,
            50.0.. => Color::Yellow,
            _ => Color::Magenta,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_use_and_reset_time_until_the_reset() {
        let json = r#"{"usedPercentage":26.7,"resetsAt":72000000,"capturedAt":1}"#;
        let quota: Quota = serde_json::from_str(json).unwrap();
        let text = |now| quota.text(now, TimeZone::UTC);
        assert_eq!(text(0).as_deref(), Some("⏳ 26% ⏲️ 20:00"));
        assert_eq!(text(72_000_000), None);
    }
}
