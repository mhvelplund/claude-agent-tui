//! Having a session's work written up so another agent can continue it.
//!
//! The session is stopped for good. A copy of it, which has the whole conversation,
//! writes the document: resuming the session itself would keep its permission mode, and
//! in plan mode it would wait for approval instead of writing.
//!
//! The copy writes a draft in the temp folder, which is then moved to the chosen path.
//! It is a background session, and those may not edit a repository's shared checkout.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::SystemTime,
};

use crate::agents::{Session, Status};

/// Refreshes to wait for a copy to show up, or for the file once the copy is quiet.
const PATIENCE: u32 = 5;

pub struct Handoff {
    /// The original session's name.
    pub name: String,
    /// Where the user wants the document.
    pub path: PathBuf,
    /// Where the copy writes it.
    pub draft: PathBuf,
    requested: SystemTime,
    /// Job id of the copy, once started.
    pub copy: Option<String>,
    seen: bool,
    quiet: u32,
}

#[derive(Debug, PartialEq)]
pub enum Next {
    Wait,
    /// The document is there; the copy can go.
    Finish,
    /// Leave the copy as it is and tell the user why.
    GiveUp(&'static str),
}

impl Handoff {
    pub fn new(session: &Session, path: PathBuf) -> Self {
        Self {
            name: session.name.clone(),
            path,
            draft: draft_path(),
            requested: SystemTime::now(),
            copy: None,
            seen: false,
            quiet: 0,
        }
    }

    /// Whether the document was written since it was asked for.
    pub fn written(&self) -> bool {
        fs::metadata(&self.draft).is_ok_and(|meta| {
            meta.len() > 0 && meta.modified().is_ok_and(|at| at >= self.requested)
        })
    }

    /// Moves the draft to the chosen path. The draft stays if that fails.
    pub fn deliver(&self) -> io::Result<()> {
        // Not a rename: the two can be on different drives.
        fs::copy(&self.draft, &self.path)?;
        // The temp folder is cleared out sooner or later anyway.
        let _ = fs::remove_file(&self.draft);
        Ok(())
    }

    /// Call once per refresh.
    pub fn step(&mut self, sessions: &[Session], written: bool) -> Next {
        let Some(id) = &self.copy else {
            return Next::Wait;
        };
        let Some(copy) = sessions.iter().find(|s| s.id.as_ref() == Some(id)) else {
            if self.seen {
                return Next::GiveUp("its copy was removed");
            }
            return self.wait_a_little("its copy never appeared");
        };
        self.seen = true;
        match copy.status {
            Status::Working => {
                self.quiet = 0;
                Next::Wait
            }
            Status::Waiting if copy.waiting_for.is_some() || !written => {
                Next::GiveUp("its copy is waiting for you; open it to answer")
            }
            _ if written => Next::Finish,
            Status::Failed => Next::GiveUp("its copy failed"),
            Status::Stopped => Next::GiveUp("its copy was stopped"),
            _ => self.wait_a_little("its copy finished without writing the document"),
        }
    }

    fn wait_a_little(&mut self, why: &'static str) -> Next {
        self.quiet += 1;
        if self.quiet > PATIENCE {
            Next::GiveUp(why)
        } else {
            Next::Wait
        }
    }
}

fn temp_dir() -> PathBuf {
    let dir = env::temp_dir();
    // Permission rules need the real path; macOS reaches its temp folder by a link.
    if cfg!(unix) {
        fs::canonicalize(&dir).unwrap_or(dir)
    } else {
        dir
    }
}

fn draft_path() -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = format!("claude-agent-tui-handoff-{}-{count}.md", std::process::id());
    let path = temp_dir().join(name);
    // Left by an earlier dashboard that had the same process id.
    let _ = fs::remove_file(&path);
    path
}

pub fn prompt(path: &Path) -> String {
    format!(
        "Stop all other work now. You will not run again after this. Your only task \
         is to write a handoff document. Nobody takes over now: don't continue the work, and \
         don't start, message or schedule another agent. At some later time the user may give \
         the document to a new agent, which knows nothing about this conversation and gets \
         nothing else from you.\n\n\
         Write that document in Markdown to this exact path, replacing any file there:\n\
         {}\n\n\
         Begin the document with a short note that the work is paused, and that whoever reads \
         it should not start on it until the user asks them to.\n\n\
         Then cover, as far as they apply:\n\
         - the goal, in the user's terms, and any constraints or preferences they gave\n\
         - what is finished, and how it was checked\n\
         - what was in progress when you were stopped, and what is left, in order\n\
         - decisions made and why, and approaches that didn't work\n\
         - the state of the working folder: branch, uncommitted changes, key files\n\
         - commands to build, test or run, and anything still running or needing cleanup\n\
         - open questions for the user\n\n\
         Be specific: give paths, names and commands, and say when you are unsure. Leave out \
         passwords, keys and tokens; say where to find them instead. Rely on what you already \
         know, and don't change any other file. When the document is written, stop.",
        path.display()
    )
}

/// Whether a folder is in a linked git worktree. Removing a session can delete its
/// worktree, which may hold unfinished work.
pub fn in_worktree(folder: &Path) -> bool {
    folder
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|git| git.exists())
        .is_some_and(|git| git.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::build;

    fn copy(fields: &str) -> Vec<Session> {
        let json = format!(r#"[{{"kind":"background","sessionId":"c","id":"c1",{fields}}}]"#);
        build(&json, |_| None).unwrap()
    }

    fn started() -> Handoff {
        let mut handoff = Handoff::new(&copy(r#""name":"n""#)[0], "/none/x.md".into());
        handoff.copy = Some("c1".into());
        handoff
    }

    #[test]
    fn waits_while_the_copy_starts_and_works() {
        let mut handoff = started();
        handoff.copy = None;
        for _ in 0..20 {
            assert_eq!(handoff.step(&[], false), Next::Wait);
        }
        handoff.copy = Some("c1".into());
        assert_eq!(handoff.step(&[], false), Next::Wait);
        let working = copy(r#""state":"working""#);
        for _ in 0..20 {
            assert_eq!(handoff.step(&working, true), Next::Wait, "may not be done");
        }
    }

    #[test]
    fn finishes_once_written_and_no_longer_working() {
        for state in ["done", "stopped", "failed", "blocked"] {
            let list = copy(&format!(r#""state":"{state}""#));
            assert_eq!(started().step(&list, true), Next::Finish, "{state}");
        }
    }

    #[test]
    fn a_question_is_left_for_the_user() {
        let asks = copy(r#""status":"waiting","waitingFor":"permission prompt""#);
        for written in [true, false] {
            assert!(matches!(started().step(&asks, written), Next::GiveUp(_)));
        }
    }

    #[test]
    fn gives_up_without_a_document() {
        for state in ["stopped", "failed"] {
            let list = copy(&format!(r#""state":"{state}""#));
            assert!(matches!(started().step(&list, false), Next::GiveUp(_)));
        }
        let mut handoff = started();
        let done = copy(r#""state":"done""#);
        for _ in 0..PATIENCE {
            assert_eq!(handoff.step(&done, false), Next::Wait);
        }
        assert!(matches!(handoff.step(&done, false), Next::GiveUp(_)));
    }

    #[test]
    fn gives_up_when_the_copy_disappears() {
        let mut handoff = started();
        handoff.step(&copy(r#""state":"working""#), false);
        assert!(matches!(handoff.step(&[], false), Next::GiveUp(_)));

        let mut never_seen = started();
        for _ in 0..PATIENCE {
            assert_eq!(never_seen.step(&[], false), Next::Wait);
        }
        assert!(matches!(never_seen.step(&[], false), Next::GiveUp(_)));
    }

    #[test]
    fn the_copy_writes_outside_the_session_folder() {
        let session = copy(r#""name":"n","cwd":"/repo""#).remove(0);
        let first = Handoff::new(&session, "/repo/HANDOFF.md".into());
        let second = Handoff::new(&session, "/repo/HANDOFF.md".into());
        assert!(first.draft.starts_with(temp_dir()), "{:?}", first.draft);
        assert_ne!(first.draft, second.draft);
    }

    #[test]
    fn delivering_moves_the_draft_to_the_chosen_path() {
        let chosen = temp_dir().join(format!("cat-chosen-{}", std::process::id()));
        fs::write(&chosen, "old").unwrap();
        let handoff = Handoff::new(&copy(r#""name":"n""#)[0], chosen.clone());
        assert!(handoff.deliver().is_err(), "no draft yet");
        assert_eq!(fs::read_to_string(&chosen).unwrap(), "old");
        fs::write(&handoff.draft, "new").unwrap();
        handoff.deliver().unwrap();
        assert_eq!(fs::read_to_string(&chosen).unwrap(), "new");
        assert!(!handoff.draft.exists());
        fs::remove_file(chosen).unwrap();
    }

    #[test]
    fn only_a_new_document_counts() {
        let path = std::env::temp_dir().join(format!("cat-handoff-{}", std::process::id()));
        fs::write(&path, "old").unwrap();
        let mut handoff = started();
        handoff.draft = path.clone();
        handoff.requested = SystemTime::now() + std::time::Duration::from_secs(60);
        assert!(!handoff.written());
        handoff.requested = SystemTime::UNIX_EPOCH;
        assert!(handoff.written());
        fs::remove_file(path).unwrap();
        assert!(!handoff.written());
    }

    #[test]
    fn nobody_is_told_to_take_over_now() {
        let prompt = prompt(Path::new("/tmp/x.md"));
        for part in [
            "/tmp/x.md",
            "don't start, message or schedule another agent",
            "should not start on it until the user asks",
        ] {
            assert!(prompt.contains(part), "{part}");
        }
    }

    #[test]
    fn worktrees_have_a_git_file_instead_of_a_folder() {
        let root = std::env::temp_dir().join(format!("cat-worktree-{}", std::process::id()));
        let inner = root.join("a").join("b");
        fs::create_dir_all(&inner).unwrap();
        fs::write(root.join("a").join(".git"), "gitdir: x").unwrap();
        assert!(in_worktree(&inner));
        fs::remove_file(root.join("a").join(".git")).unwrap();
        fs::create_dir(root.join("a").join(".git")).unwrap();
        assert!(!in_worktree(&inner));
        fs::remove_dir_all(root).unwrap();
    }
}
