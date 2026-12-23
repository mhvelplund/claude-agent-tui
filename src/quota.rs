//! How much of the 5-hour usage limit is spent, from Claude Code's `/usage`.
//!
//! In print mode that command answers without a model request, so asking costs nothing.
//! Its text isn't a documented format: if it changes, the display disappears.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use jiff::{Timestamp, tz::TimeZone};
use ratatui::style::Color;

use crate::{agents::HELPER_NAME, open};

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
/// Time between checks. The service behind `/usage` limits how often it can be asked.
const WORKING: i64 = MINUTE;
const IDLE: i64 = 5 * MINUTE;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quota {
    percent: u32,
    /// Milliseconds since the epoch. Unknown when nothing has been used yet.
    resets_at: Option<i64>,
}

impl Quota {
    /// `None` without a subscription, or if the answer can't be read.
    pub fn fetch(now: i64) -> Option<Self> {
        let args = [
            "-p",
            "--name",
            HELPER_NAME,
            "--no-session-persistence",
            "--safe-mode",
            "/usage",
        ]
        .map(String::from);
        Self::parse(
            &open::capture(&args, None, "").ok()?,
            now,
            TimeZone::system(),
        )
    }

    /// Reads `Current session: 29% used · 2h 28m of 5h · resets Dec 23, 8pm (Europe/Paris)`.
    fn parse(text: &str, now: i64, zone: TimeZone) -> Option<Self> {
        let line = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("Current session:"))?;
        let (percent, rest) = line.split_once('%')?;
        let resets_at = rest.split_once("resets ").and_then(|(_, at)| {
            let (at, named) = at.split_once(" (").unwrap_or((at, ""));
            let zone = TimeZone::get(named.trim_end_matches(')')).unwrap_or(zone);
            next(clock(at.split_whitespace().last()?)?, now, zone)
        });
        Some(Self {
            percent: percent.trim().parse().ok()?,
            resets_at,
        })
    }

    /// `None` once the limit has reset, since the old figure no longer holds.
    pub fn text(&self, now: i64, zone: TimeZone) -> Option<String> {
        let Some(at) = self.resets_at else {
            return Some(format!("⏳ {}%", self.percent));
        };
        if now >= at {
            return None;
        }
        let resets = Timestamp::from_millisecond(at).ok()?;
        Some(format!(
            "⏳ {}% ⏲️ {}",
            self.percent,
            resets.to_zoned_datetime(zone).strftime("%H:%M")
        ))
    }

    pub fn color(&self) -> Color {
        match self.percent {
            80.. => Color::Red,
            50.. => Color::Yellow,
            _ => Color::Magenta,
        }
    }
}

/// Fetches for as long as `found` returns true. `working` says whether any session is
/// spending quota right now.
pub fn watch(now: impl Fn() -> i64, working: &AtomicBool, mut found: impl FnMut(Quota) -> bool) {
    loop {
        let quota = Quota::fetch(now());
        if quota.is_some_and(|quota| !found(quota)) {
            return;
        }
        let asked = now();
        while !due(quota, asked, now(), working.load(Ordering::Relaxed)) {
            thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Whether to ask again. After a failure, which may mean asking too often, this holds
/// back even while sessions work; the last figure stays on screen.
fn due(last: Option<Quota>, asked: i64, now: i64, working: bool) -> bool {
    let wait = if working && last.is_some() {
        WORKING
    } else {
        IDLE
    };
    // A little after a reset, so the new period has surely begun.
    let reset = last
        .and_then(|quota| quota.resets_at)
        .is_some_and(|at| now >= at + 10_000);
    now - asked >= wait || reset
}

/// Hour and minute of `8pm`, `8:30pm` or `20:30`.
fn clock(text: &str) -> Option<(i8, i8)> {
    let text = text.to_lowercase();
    let (time, half) = match (text.strip_suffix("am"), text.strip_suffix("pm")) {
        (Some(time), _) => (time, Some(0)),
        (_, Some(time)) => (time, Some(12)),
        _ => (text.as_str(), None),
    };
    let (hour, minute) = time.split_once(':').unwrap_or((time, "0"));
    let hour: i8 = hour.parse().ok()?;
    let hour = match half {
        Some(half) => hour % 12 + half,
        None => hour,
    };
    Some((hour, minute.parse().ok()?))
}

/// The next time a clock shows this. A 5-hour limit can't reset later than that, so
/// anything further off is a reset that has just happened.
fn next((hour, minute): (i8, i8), now: i64, zone: TimeZone) -> Option<i64> {
    let today = Timestamp::from_millisecond(now)
        .ok()?
        .to_zoned_datetime(zone.clone())
        .date();
    [today, today.tomorrow().ok()?]
        .into_iter()
        .filter(|_| (0..24).contains(&hour) && (0..60).contains(&minute))
        .filter_map(|day| {
            let at = day.at(hour, minute, 0, 0).to_zoned_datetime(zone.clone());
            Some(at.ok()?.timestamp().as_millisecond())
        })
        .find(|at| *at > now)
        .filter(|at| at - now <= 5 * HOUR + MINUTE)
}

#[cfg(test)]
pub fn sample(percent: u32, resets_at: i64) -> Quota {
    Quota {
        percent,
        resets_at: Some(resets_at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(session: &str, now: i64) -> Option<Quota> {
        let text = format!(
            "You are currently using your subscription\n\n{session}\n\
             Current week (all models): 15% used · day 2 of 7 · resets Dec 29, 4pm (UTC)\n"
        );
        Quota::parse(&text, now, TimeZone::UTC)
    }

    #[test]
    fn reads_the_session_line() {
        let line = "Current session: 29% used · 2h 28m of 5h · resets Dec 23, 8pm (UTC)";
        assert_eq!(parse(line, 18 * HOUR), Some(sample(29, 20 * HOUR)));
        // 8pm in Copenhagen is 19:00 UTC in winter.
        let there = line.replace("UTC", "Europe/Copenhagen");
        assert_eq!(parse(&there, 18 * HOUR), Some(sample(29, 19 * HOUR)));
        let past_midnight = line.replace("8pm", "1:30am");
        assert_eq!(
            parse(&past_midnight, 23 * HOUR),
            Some(sample(29, 25 * HOUR + HOUR / 2))
        );
    }

    #[test]
    fn copes_with_a_missing_reset_time_and_other_text() {
        let fresh = parse("Current session: 0% used", 0).unwrap();
        assert_eq!(fresh.text(0, TimeZone::UTC).as_deref(), Some("⏳ 0%"));
        let just_reset = "Current session: 9% used · resets Dec 23, 8pm (UTC)";
        assert_eq!(parse(just_reset, 20 * HOUR + 5).unwrap().resets_at, None);
        for odd in ["", "Current session: lots", "Current session: x% used"] {
            assert_eq!(parse(odd, 0), None, "{odd}");
        }
    }

    #[test]
    fn reads_clock_times() {
        for (text, time) in [
            ("8pm", (20, 0)),
            ("12am", (0, 0)),
            ("12:05pm", (12, 5)),
            ("20:30", (20, 30)),
        ] {
            assert_eq!(clock(text), Some(time), "{text}");
        }
        assert_eq!(clock("soon"), None);
    }

    #[test]
    fn shows_use_and_reset_time_until_the_reset() {
        let quota = sample(26, 20 * HOUR);
        let text = |now| quota.text(now, TimeZone::UTC);
        assert_eq!(text(0).as_deref(), Some("⏳ 26% ⏲️ 20:00"));
        assert_eq!(text(20 * HOUR), None);
    }

    #[test]
    fn checks_every_minute_while_sessions_work() {
        let quota = Some(sample(26, 20 * HOUR));
        assert!(!due(quota, 0, MINUTE - 1, true));
        assert!(due(quota, 0, MINUTE, true));
        assert!(!due(quota, 0, 5 * MINUTE - 1, false));
        assert!(due(quota, 0, 5 * MINUTE, false));
    }

    #[test]
    fn holds_back_after_a_failure() {
        assert!(!due(None, 0, 5 * MINUTE - 1, true));
        assert!(due(None, 0, 5 * MINUTE, true));
    }

    #[test]
    fn checks_right_after_a_reset() {
        let (quota, asked) = (Some(sample(26, 20 * HOUR)), 20 * HOUR - 1000);
        assert!(!due(quota, asked, 20 * HOUR, false));
        assert!(due(quota, asked, 20 * HOUR + 10_000, false));
    }
}
