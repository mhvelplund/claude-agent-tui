//! The session list: `claude agents --json --all` merged with per-job state files.

use std::{
    collections::HashMap,
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// Declared in display order: rows are sorted by this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Waiting,
    Working,
    Idle,
    Failed,
    Done,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub session_id: String,
    /// Short job id; background sessions only.
    pub id: Option<String>,
    pub name: String,
    pub cwd: String,
    pub interactive: bool,
    pub pid: Option<u32>,
    pub status: Status,
    pub waiting_for: Option<String>,
    pub summary: Option<String>,
    pub shells: Option<u32>,
    pub tasks: Option<u32>,
    pub monitors: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAgent {
    session_id: String,
    id: Option<String>,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    kind: String,
    name: Option<String>,
    status: Option<String>,
    state: Option<String>,
    waiting_for: Option<String>,
    pid: Option<u32>,
}

#[derive(Deserialize)]
struct JobState {
    detail: Option<String>,
    #[serde(default, rename = "inFlight")]
    in_flight: InFlight,
    #[serde(default)]
    fan: Vec<FanItem>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct InFlight {
    tasks: u32,
    drainable_monitors: u32,
}

#[derive(Deserialize)]
struct FanItem {
    #[serde(default)]
    kind: String,
}

/// Builds sessions from the CLI's JSON. `job_state` returns the text of a job's `state.json`.
pub fn build(
    agents_json: &str,
    job_state: impl Fn(&str) -> Option<String>,
) -> Result<Vec<Session>> {
    let raw: Vec<RawAgent> =
        serde_json::from_str(agents_json).context("unexpected `claude agents` output")?;
    Ok(raw
        .into_iter()
        .map(|agent| {
            let job = agent
                .id
                .as_deref()
                .and_then(&job_state)
                .and_then(|text| serde_json::from_str(&text).ok());
            session(agent, job)
        })
        .collect())
}

fn session(agent: RawAgent, job: Option<JobState>) -> Session {
    let status = status_of(agent.status.as_deref(), agent.state.as_deref());
    // Counts in a job file can be left over from a process that has exited.
    let counts = job.as_ref().map(|job| match agent.pid {
        Some(_) => running(job),
        None => Running {
            shells: 0,
            tasks: 0,
            monitors: 0,
        },
    });
    let name = agent
        .name
        .unwrap_or_else(|| agent.session_id.chars().take(8).collect());
    Session {
        session_id: agent.session_id,
        id: agent.id,
        name,
        cwd: agent.cwd,
        interactive: agent.kind == "interactive",
        pid: agent.pid,
        status,
        waiting_for: agent.waiting_for,
        summary: job.and_then(|job| job.detail),
        shells: counts.as_ref().map(|c| c.shells),
        tasks: counts.as_ref().map(|c| c.tasks),
        monitors: counts.as_ref().map(|c| c.monitors),
    }
}

struct Running {
    shells: u32,
    tasks: u32,
    monitors: u32,
}

/// `fan` lists what is running now, including foreground commands and what subagents
/// started, but can keep finished subagents. `inFlight.tasks` counts the session's own
/// unfinished tasks, monitors included, so it caps the subagents.
fn running(job: &JobState) -> Running {
    let count =
        |wanted: fn(&str) -> bool| job.fan.iter().filter(|f| wanted(&f.kind)).count() as u32;
    let monitors = count(|k| k == "monitor").max(job.in_flight.drainable_monitors);
    let others = count(|k| !matches!(k, "shell" | "monitor" | "pr"));
    Running {
        shells: count(|k| k == "shell"),
        tasks: others.min(job.in_flight.tasks.saturating_sub(monitors)),
        monitors,
    }
}

fn status_of(status: Option<&str>, state: Option<&str>) -> Status {
    match (status, state) {
        (Some("waiting"), _) | (_, Some("blocked")) => Status::Waiting,
        (Some("busy"), _) | (_, Some("working")) => Status::Working,
        (_, Some("failed")) => Status::Failed,
        (_, Some("stopped")) => Status::Stopped,
        (_, Some("done")) => Status::Done,
        _ => Status::Idle,
    }
}

/// Asks the CLI for the current list and reads each job's state file.
pub fn fetch() -> Result<Vec<Session>> {
    let output = Command::new("claude")
        .args(["agents", "--json", "--all"])
        .stdin(Stdio::null())
        .output()
        .context("could not run claude")?;
    if !output.status.success() {
        bail!(
            "claude agents: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let jobs = config_dir().map(|dir| dir.join("jobs"));
    build(&String::from_utf8_lossy(&output.stdout), |id| {
        fs::read_to_string(jobs.as_ref()?.join(id).join("state.json")).ok()
    })
}

fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("CLAUDE_CONFIG_DIR") {
        return Some(dir.into());
    }
    env::home_dir().map(|home| home.join(".claude"))
}

/// Remembers interactive sessions, which the CLI drops as soon as they end.
#[derive(Default)]
pub struct Tracker {
    interactive: HashMap<String, Session>,
}

impl Tracker {
    /// Adds ended interactive sessions back as stopped, and sorts.
    pub fn update(&mut self, mut current: Vec<Session>) -> Vec<Session> {
        for s in current.iter().filter(|s| s.interactive) {
            self.interactive.insert(s.session_id.clone(), s.clone());
        }
        let ended: Vec<Session> = self
            .interactive
            .values()
            .filter(|old| current.iter().all(|s| s.session_id != old.session_id))
            .map(|old| Session {
                pid: None,
                status: Status::Stopped,
                waiting_for: None,
                ..old.clone()
            })
            .collect();
        current.extend(ended);
        current.sort_by(|a, b| {
            (a.status, &a.name, &a.session_id).cmp(&(b.status, &b.name, &b.session_id))
        });
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(agent: &str) -> Session {
        build(&format!("[{agent}]"), |_| None).unwrap().remove(0)
    }

    fn status(fields: &str) -> Status {
        one(&format!(
            r#"{{"cwd":"/p","kind":"background","sessionId":"s",{fields}}}"#
        ))
        .status
    }

    #[test]
    fn status_follows_precedence() {
        assert_eq!(
            status(r#""status":"waiting","state":"working""#),
            Status::Waiting
        );
        assert_eq!(status(r#""state":"blocked""#), Status::Waiting);
        assert_eq!(status(r#""status":"busy","state":"done""#), Status::Working);
        assert_eq!(status(r#""state":"working""#), Status::Working);
        assert_eq!(status(r#""state":"failed""#), Status::Failed);
        assert_eq!(status(r#""state":"stopped""#), Status::Stopped);
        assert_eq!(status(r#""status":"idle","state":"done""#), Status::Done);
        assert_eq!(status(r#""status":"idle""#), Status::Idle);
    }

    const BACKGROUND: &str = r#"{"pid":10,"id":"ab12","cwd":"/p","kind":"background",
        "sessionId":"s1","name":"build","status":"busy","state":"working"}"#;

    fn counts(job: &str) -> (Option<u32>, Option<u32>, Option<u32>) {
        let s = build(&format!("[{BACKGROUND}]"), |_| Some(job.into()))
            .unwrap()
            .remove(0);
        (s.shells, s.tasks, s.monitors)
    }

    /// The shape seen from a session running a shell, a monitor and a subagent that
    /// had started a shell of its own.
    #[test]
    fn job_file_supplies_summary_and_counts() {
        let job = r#"{"detail":"Running tests","inFlight":{"tasks":3,"drainableMonitors":0,
            "kinds":["local_bash","monitor","local_agent"]},
            "fan":[{"kind":"shell"},{"kind":"monitor"},{"kind":"agent"},{"kind":"shell"},
            {"kind":"pr"}],"extra":1}"#;
        let s = build(&format!("[{BACKGROUND}]"), |id| {
            (id == "ab12").then(|| job.into())
        })
        .unwrap()
        .remove(0);
        assert_eq!(s.name, "build");
        assert_eq!(s.pid, Some(10));
        assert_eq!(s.summary.as_deref(), Some("Running tests"));
        assert!(!s.interactive);
        assert_eq!(counts(job), (Some(2), Some(1), Some(1)));
    }

    #[test]
    fn foreground_commands_count_as_shells() {
        let job = r#"{"inFlight":{"tasks":0},"fan":[{"kind":"shell"}]}"#;
        assert_eq!(counts(job), (Some(1), Some(0), Some(0)));
    }

    #[test]
    fn finished_subagents_left_in_the_list_are_not_counted() {
        let job = r#"{"inFlight":{"tasks":0},"fan":[{"kind":"agent"}]}"#;
        assert_eq!(counts(job), (Some(0), Some(0), Some(0)));
    }

    #[test]
    fn exited_process_has_nothing_running() {
        let agent =
            r#"{"id":"ab12","cwd":"/p","kind":"background","sessionId":"s1","state":"done"}"#;
        let job = r#"{"detail":"Finished","fan":[{"kind":"shell"},{"kind":"monitor"}],"inFlight":{"tasks":2}}"#;
        let s = build(&format!("[{agent}]"), |_| Some(job.into()))
            .unwrap()
            .remove(0);
        assert_eq!((s.shells, s.tasks, s.monitors), (Some(0), Some(0), Some(0)));
        assert_eq!(s.summary.as_deref(), Some("Finished"));
    }

    #[test]
    fn missing_or_broken_job_file_leaves_blanks() {
        for job in [None, Some("{not json".to_string())] {
            let s = build(&format!("[{BACKGROUND}]"), |_| job.clone())
                .unwrap()
                .remove(0);
            assert_eq!(
                (s.summary, s.shells, s.tasks, s.monitors),
                (None, None, None, None)
            );
        }
    }

    #[test]
    fn unnamed_session_is_named_after_its_id() {
        let s = one(r#"{"cwd":"/p","kind":"interactive","sessionId":"f2acdb40-21cd"}"#);
        assert_eq!(s.name, "f2acdb40");
        assert!(s.interactive);
    }

    #[test]
    fn bad_cli_output_is_an_error() {
        assert!(build("oops", |_| None).is_err());
    }

    fn session(id: &str, interactive: bool, status: Status) -> Session {
        Session {
            session_id: id.into(),
            id: None,
            name: id.into(),
            cwd: "/p".into(),
            interactive,
            pid: Some(1),
            status,
            waiting_for: None,
            summary: None,
            shells: None,
            tasks: None,
            monitors: None,
        }
    }

    #[test]
    fn ended_interactive_sessions_stay_as_stopped() {
        let mut tracker = Tracker::default();
        tracker.update(vec![
            session("i", true, Status::Working),
            session("b", false, Status::Done),
        ]);
        let after = tracker.update(vec![]);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].session_id, "i");
        assert_eq!(after[0].status, Status::Stopped);
        assert_eq!(after[0].pid, None);
    }

    #[test]
    fn rows_sort_by_status_then_name() {
        let out = Tracker::default().update(vec![
            session("c", false, Status::Done),
            session("b", false, Status::Waiting),
            session("a", false, Status::Done),
        ]);
        let names: Vec<_> = out.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["b", "a", "c"]);
    }
}
