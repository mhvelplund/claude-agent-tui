//! Renaming a background session with its own `/rename` command.
//!
//! A stopped session takes the command through `claude -p`. A running one refuses that,
//! so the command is typed into it on a hidden terminal, as if the user had attached.

use std::{
    io::{Read, Write},
    num::NonZero,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use crate::{agents::Session, open};

const ROWS: NonZero<u16> = NonZero::new(40).unwrap();
/// Wide enough that the longest name Claude accepts (200) stays on one row.
const COLUMNS: NonZero<u16> = NonZero::new(240).unwrap();
const DONE: &str = "Session renamed to";

/// Without a name, the session picks its own. Returns what to tell the user.
pub fn rename(session: &Session, name: Option<&str>) -> Result<String, String> {
    let command = command(name);
    if session.pid.is_some() {
        let id = session
            .id
            .as_deref()
            .ok_or("it is not a background session")?;
        return type_into(id, &command);
    }
    let args = ["-p", "--resume", &session.session_id, &command].map(String::from);
    let said = open::capture(&args, Some(session.cwd.as_ref()), "")?;
    if said.contains(DONE) {
        Ok(open::one_line(&said))
    } else {
        Err(open::one_line(&said))
    }
}

fn command(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("/rename {name}"),
        None => "/rename".into(),
    }
}

fn type_into(id: &str, command: &str) -> Result<String, String> {
    let failed = |error: &dyn std::fmt::Display| format!("could not attach: {error}");
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: ROWS.get(),
            cols: COLUMNS.get(),
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| failed(&e))?;
    let mut attach = CommandBuilder::new("claude");
    attach.args(["attach", id]);
    let mut child = pair.slave.spawn_command(attach).map_err(|e| failed(&e))?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader().map_err(|e| failed(&e))?;
    let writer = pair.master.take_writer().map_err(|e| failed(&e))?;

    let mut screen = Screen {
        parser: vt100::Parser::new(ROWS, COLUMNS, 0),
        output: read_in_background(reader),
        writer,
    };
    let result = screen.enter(command);
    // This only closes our view of the session; it keeps running.
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn read_in_background(mut reader: Box<dyn Read + Send>) -> Receiver<Vec<u8>> {
    let (sender, output) = mpsc::channel();
    thread::spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(n @ 1..) = reader.read(&mut buffer) {
            if sender.send(buffer[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    output
}

struct Screen {
    parser: vt100::Parser,
    output: Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
}

impl Screen {
    fn enter(&mut self, command: &str) -> Result<String, String> {
        // Anything else at the prompt is a draft or a question, and Enter would send or
        // answer it.
        if !self.wait(10, |screen| prompt(screen).as_deref() == Some("")) {
            return Err("it isn't at an empty prompt. Open it and use /rename there.".into());
        }
        // An earlier rename may still be on screen.
        let before = self.parser.screen().contents().matches(DONE).count();
        self.send(command)?;
        if !self.wait(5, |screen| prompt(screen).as_deref() == Some(command)) {
            return Err("it didn't take the command. Open it and check its prompt.".into());
        }
        self.send("\r")?;
        let renamed = |screen: &vt100::Screen| screen.contents().matches(DONE).count() > before;
        if !self.wait(40, renamed) {
            return Err("it didn't confirm the new name.".into());
        }
        let text = self.parser.screen().contents();
        let at = text.rfind(DONE).unwrap_or(0);
        Ok(text[at..].lines().next().unwrap_or(DONE).trim().into())
    }

    fn send(&mut self, keys: &str) -> Result<(), String> {
        self.writer
            .write_all(keys.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|error| format!("could not type into it: {error}"))
    }

    /// Follows the screen until it looks right twice in a row, in case it was half drawn.
    fn wait(&mut self, seconds: u64, ready: impl Fn(&vt100::Screen) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let mut looked_right = false;
        while Instant::now() < deadline {
            match self.output.recv_timeout(Duration::from_millis(300)) {
                Ok(mut bytes) => {
                    bytes.extend(self.output.try_iter().flatten());
                    // Windows' hidden terminal waits until it is told the cursor position.
                    if bytes.windows(4).any(|w| w == b"\x1b[6n") {
                        let _ = self.send("\x1b[1;1R");
                    }
                    self.parser.process(&bytes);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return ready(self.parser.screen()),
            }
            let looks_right = ready(self.parser.screen());
            if looks_right && looked_right {
                return true;
            }
            looked_right = looks_right;
        }
        false
    }
}

/// What is typed at the prompt: the text after the last `❯`. Dim text is a suggestion,
/// not input. A menu also marks its choice with `❯`, and so doesn't look empty.
fn prompt(screen: &vt100::Screen) -> Option<String> {
    let (rows, columns) = screen.size();
    let row = (0..rows.get()).rev().find(|row| {
        (0..4).any(|c| {
            screen
                .cell(*row, c)
                .is_some_and(|cell| cell.contents() == "❯")
        })
    })?;
    let text: String = (0..columns.get())
        .filter_map(|column| screen.cell(row, column))
        .skip_while(|cell| cell.contents() != "❯")
        .skip(1)
        .filter(|cell| !cell.is_wide_continuation())
        .map(|cell| match cell.contents() {
            "" => " ",
            _ if cell.dim() => " ",
            text => text,
        })
        .collect();
    Some(text.replace('\u{a0}', " ").trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt_of(output: &str) -> Option<String> {
        let mut parser = vt100::Parser::new(ROWS, COLUMNS, 0);
        parser.process(output.replace('\n', "\r\n").as_bytes());
        prompt(parser.screen())
    }

    #[test]
    fn only_a_clear_prompt_counts_as_empty() {
        let chat = "❯ earlier message\n● reply\n────\n";
        let at = |line: &str| prompt_of(&format!("{chat}{line}\n────\n  auto mode on"));
        assert_eq!(at("❯ ").as_deref(), Some(""));
        assert_eq!(
            at("❯\u{a0}\x1b[2mcommit the changes\x1b[0m").as_deref(),
            Some("")
        );
        assert_eq!(at("❯ half a thou").as_deref(), Some("half a thou"));
        assert_eq!(at("Allow?\n ❯ 1. Yes\n   2. No").as_deref(), Some("1. Yes"));
        assert_eq!(
            at("❯ /rename Æble 日本").as_deref(),
            Some("/rename Æble 日本")
        );
        assert_eq!(prompt_of("Loading"), None);
    }

    #[test]
    fn no_name_lets_the_session_choose() {
        assert_eq!(command(Some("a b")), "/rename a b");
        assert_eq!(command(None), "/rename");
    }
}
