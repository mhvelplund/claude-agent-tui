//! The session list: `claude agents --json --all` merged with per-job state files.

use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

use crate::transcript::{Latest, Transcripts};

/// Marks the dashboard's own short-lived `claude -p` runs, which are not worth a row.
pub const HELPER_NAME: &str = "claude-agent-tui-helper";

/// Declared in sort order.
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
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Tokens in the context window.
    pub context: Option<u64>,
    /// Milliseconds since the epoch, like `ended`.
    pub started: Option<i64>,
    /// When a finished session last changed.
    pub ended: Option<i64>,
}

impl Session {
    pub fn finished(&self) -> bool {
        matches!(self.status, Status::Done | Status::Stopped | Status::Failed)
    }

    /// Milliseconds from start to end, or to `now` if it hasn't finished.
    pub fn runtime(&self, now: i64) -> Option<i64> {
        let end = if self.finished() { self.ended? } else { now };
        Some((end - self.started?).max(0))
    }

    fn apply(&mut self, latest: Latest) {
        self.model = latest.model.or(self.model.take());
        self.effort = latest.effort.or(self.effort.take());
        self.context = latest.context;
    }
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
    #[serde(default, deserialize_with = "lenient")]
    started_at: Option<i64>,
}

#[derive(Deserialize)]
struct JobState {
    detail: Option<String>,
    #[serde(default, rename = "inFlight")]
    in_flight: InFlight,
    #[serde(default)]
    fan: Vec<FanItem>,
    #[serde(default, rename = "createdAt", deserialize_with = "lenient")]
    created_at: Option<Timestamp>,
    #[serde(default, rename = "updatedAt", deserialize_with = "lenient")]
    updated_at: Option<Timestamp>,
    #[serde(default, rename = "respawnFlags", deserialize_with = "lenient")]
    respawn_flags: Option<Vec<String>>,
}

impl JobState {
    /// The value after `flag` among the options the session was started with.
    fn flag(&self, flag: &str) -> Option<String> {
        let flags = self.respawn_flags.as_ref()?;
        let at = flags.iter().position(|f| f == flag)?;
        flags.get(at + 1).cloned()
    }
}

/// Reads a value of an unexpected type as missing, so it can't spoil the rest.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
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
    let background: HashSet<String> = raw
        .iter()
        .filter(|agent| agent.id.is_some())
        .map(|agent| agent.session_id.clone())
        .collect();
    Ok(raw
        .into_iter()
        .filter(|agent| agent.name.as_deref() != Some(HELPER_NAME))
        // Renaming a stopped background session briefly runs it a second time.
        .filter(|agent| agent.id.is_some() || !background.contains(&agent.session_id))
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
    let millis = |at: fn(&JobState) -> Option<Timestamp>| {
        job.as_ref().and_then(at).map(Timestamp::as_millisecond)
    };
    Session {
        // The CLI's start time moves when a session is resumed.
        started: millis(|job| job.created_at).or(agent.started_at),
        ended: millis(|job| job.updated_at),
        model: job.as_ref().and_then(|job| job.flag("--model")),
        effort: job.as_ref().and_then(|job| job.flag("--effort")),
        context: None,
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

/// Asks the CLI for the current list and reads each session's files.
pub fn fetch(transcripts: &mut Transcripts) -> Result<Vec<Session>> {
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
    let mut sessions = build(&String::from_utf8_lossy(&output.stdout), |id| {
        fs::read_to_string(jobs.as_ref()?.join(id).join("state.json")).ok()
    })?;
    for session in &mut sessions {
        if let Some(latest) = transcripts.latest(&session.session_id) {
            session.apply(latest);
        }
    }
    Ok(sessions)
}

pub fn config_dir() -> Option<PathBuf> {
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
    /// Adds ended interactive sessions back as stopped.
    pub fn update(&mut self, mut current: Vec<Session>, now: i64) -> Vec<Session> {
        for s in current.iter().filter(|s| s.interactive) {
            self.interactive.insert(s.session_id.clone(), s.clone());
        }
        for old in self.interactive.values_mut() {
            if current.iter().any(|s| s.session_id == old.session_id) {
                continue;
            }
            old.pid = None;
            old.status = Status::Stopped;
            old.waiting_for = None;
            old.ended.get_or_insert(now);
            current.push(old.clone());
        }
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
    fn job_file_supplies_times_and_starting_options() {
        let job = r#"{"createdAt":"1970-01-01T00:00:01Z","updatedAt":"1970-01-01T00:00:05.5Z",
            "respawnFlags":["--permission-mode","plan","--model","opus"]}"#;
        let with = |job: &str, agent: &str| {
            build(&format!("[{agent}]"), |_| Some(job.into()))
                .unwrap()
                .remove(0)
        };
        let working = with(job, BACKGROUND);
        assert_eq!(working.model.as_deref(), Some("opus"));
        assert_eq!(working.effort, None);
        assert_eq!(working.runtime(9000), Some(8000));
        let done = BACKGROUND
            .replace("busy", "idle")
            .replace("working", "done");
        assert_eq!(with(job, &done).runtime(9000), Some(4500));

        let odd = r#"{"detail":"Fine","createdAt":7,"updatedAt":"soon","respawnFlags":"x"}"#;
        let s = with(odd, &done.replace("{", r#"{"startedAt":2000,"#));
        assert_eq!(s.summary.as_deref(), Some("Fine"));
        assert_eq!(
            (s.started, s.ended, s.model.as_ref()),
            (Some(2000), None, None)
        );
        assert_eq!(s.runtime(9000), None, "finished, but no one knows when");
    }

    #[test]
    fn a_transcript_overrides_starting_options_only_where_it_knows() {
        let mut s = session("a", false, Status::Working);
        s.model = Some("opus".into());
        s.effort = Some("high".into());
        s.apply(Latest {
            model: Some("claude-opus-5-6".into()),
            effort: None,
            context: Some(9),
        });
        assert_eq!(s.model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!((s.effort.as_deref(), s.context), (Some("high"), Some(9)));
    }

    #[test]
    fn the_dashboards_own_runs_are_not_listed() {
        let peek = format!(r#"[{{"kind":"interactive","sessionId":"s","name":"{HELPER_NAME}"}}]"#);
        assert!(build(&peek, |_| None).unwrap().is_empty());
    }

    #[test]
    fn a_background_session_is_listed_once() {
        let twice = format!(r#"[{BACKGROUND},{{"kind":"interactive","sessionId":"s1"}}]"#);
        let list = build(&twice, |_| None).unwrap();
        assert_eq!(list.len(), 1);
        assert!(!list[0].interactive);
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
            model: None,
            effort: None,
            context: None,
            started: Some(1000),
            ended: None,
        }
    }

    #[test]
    fn ended_interactive_sessions_stay_as_stopped() {
        let mut tracker = Tracker::default();
        tracker.update(
            vec![
                session("i", true, Status::Working),
                session("b", false, Status::Done),
            ],
            5000,
        );
        tracker.update(vec![], 7000);
        let after = tracker.update(vec![], 9000);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].session_id, "i");
        assert_eq!(after[0].status, Status::Stopped);
        assert_eq!(after[0].pid, None);
        assert_eq!(
            after[0].runtime(9000),
            Some(6000),
            "frozen when first missed"
        );
    }
}
