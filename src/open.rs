//! Opening a session in `claude`.

use std::process::{Command, ExitStatus, Stdio};

use crate::agents::Session;

#[derive(Debug, PartialEq)]
pub enum Plan {
    Run { args: Vec<String>, cwd: String },
    Refuse(&'static str),
}

pub fn plan(session: &Session) -> Plan {
    let args = match (&session.id, session.interactive) {
        // `attach` also restarts a background session whose process has exited.
        (Some(id), false) => ["attach", id.as_str()],
        (_, true) if session.pid.is_some() => {
            return Plan::Refuse("That session is open in another terminal.");
        }
        _ => ["--resume", session.session_id.as_str()],
    };
    Plan::Run {
        args: args.map(String::from).to_vec(),
        cwd: session.cwd.clone(),
    }
}

/// Runs `claude` on this terminal and waits for it to exit.
pub fn run(args: &[String], cwd: &str) -> std::io::Result<ExitStatus> {
    Command::new("claude").args(args).current_dir(cwd).status()
}

/// `claude stop` or `claude rm`; both only know background sessions.
pub fn manage(session: &Session, verb: &str) -> Plan {
    match &session.id {
        Some(id) if !session.interactive => Plan::Run {
            args: vec![verb.into(), id.clone()],
            cwd: session.cwd.clone(),
        },
        _ => Plan::Refuse("Only background sessions can be stopped or removed."),
    }
}

/// Runs `claude` without giving it the terminal; returns what it said.
pub fn capture(args: &[String]) -> Result<String, String> {
    let output = Command::new("claude")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run claude: {error}"))?;
    let stream = if output.status.success() {
        &output.stdout
    } else {
        &output.stderr
    };
    let said = String::from_utf8_lossy(stream)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if output.status.success() {
        Ok(said)
    } else {
        Err(format!("claude {} failed: {said}", args.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::build;

    fn planned(fields: &str) -> Plan {
        let json = format!(r#"[{{"cwd":"/p","sessionId":"full-id",{fields}}}]"#);
        plan(&build(&json, |_| None).unwrap()[0])
    }

    fn run(args: [&str; 2]) -> Plan {
        Plan::Run {
            args: args.map(String::from).to_vec(),
            cwd: "/p".into(),
        }
    }

    #[test]
    fn background_sessions_attach_by_job_id() {
        assert_eq!(
            planned(r#""kind":"background","id":"ab12","pid":3"#),
            run(["attach", "ab12"])
        );
        assert_eq!(
            planned(r#""kind":"background","id":"ab12""#),
            run(["attach", "ab12"])
        );
    }

    #[test]
    fn live_interactive_sessions_are_refused() {
        assert!(matches!(
            planned(r#""kind":"interactive","pid":3"#),
            Plan::Refuse(_)
        ));
    }

    #[test]
    fn stop_and_rm_act_on_the_job_id() {
        let json = r#"[{"cwd":"/p","sessionId":"full-id","kind":"background","id":"ab12"}]"#;
        let session = &build(json, |_| None).unwrap()[0];
        for verb in ["stop", "rm"] {
            assert_eq!(manage(session, verb), run([verb, "ab12"]));
        }
    }

    #[test]
    fn interactive_sessions_cannot_be_stopped_or_removed() {
        let json = r#"[{"cwd":"/p","sessionId":"full-id","kind":"interactive","pid":3}]"#;
        let session = &build(json, |_| None).unwrap()[0];
        assert!(matches!(manage(session, "rm"), Plan::Refuse(_)));
    }

    #[test]
    fn ended_interactive_sessions_resume() {
        assert_eq!(
            planned(r#""kind":"interactive""#),
            run(["--resume", "full-id"])
        );
    }
}
