//! What a session's transcript says about its model, effort and context.
//!
//! The format is undocumented: anything missing or unexpected leaves a blank.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde_json::Value;

/// Transcripts grow to many megabytes, but the latest reply is near the end.
const TAIL: u64 = 512 * 1024;

/// From the latest reply in the main conversation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Latest {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Tokens sent with the last request.
    pub context: Option<u64>,
}

struct Seen {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    latest: Latest,
}

/// Rereads a transcript only when it has changed.
pub struct Transcripts {
    projects: Option<PathBuf>,
    seen: HashMap<String, Seen>,
}

impl Transcripts {
    pub fn new(config: Option<PathBuf>) -> Self {
        Self {
            projects: config.map(|dir| dir.join("projects")),
            seen: HashMap::new(),
        }
    }

    pub fn latest(&mut self, session_id: &str) -> Option<Latest> {
        if !self.seen.contains_key(session_id) {
            let seen = Seen {
                path: find(self.projects.as_ref()?, session_id)?,
                len: 0,
                modified: None,
                latest: Latest::default(),
            };
            self.seen.insert(session_id.into(), seen);
        }
        let seen = self.seen.get_mut(session_id)?;
        let Ok(meta) = fs::metadata(&seen.path) else {
            // Moved or deleted: look for it again next time.
            return self.seen.remove(session_id).map(|seen| seen.latest);
        };
        let modified = meta.modified().ok();
        if (meta.len(), modified) != (seen.len, seen.modified)
            && let Some(text) = tail(&seen.path)
        {
            (seen.len, seen.modified) = (meta.len(), modified);
            if let Some(latest) = parse_tail(&text) {
                seen.latest = latest;
            }
        }
        Some(seen.latest.clone())
    }
}

/// Transcripts are filed by project folder; the newest wins if there are several.
pub fn find(projects: &Path, session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|project| project.path().join(&file))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok(), path)))
        .max()
        .map(|(_, path)| path)
}

/// The end of a file. The first line is usually cut short.
pub fn tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn parse_tail(text: &str) -> Option<Latest> {
    text.lines()
        .rev()
        // Cheap check first: most of the bytes are tool output.
        .filter(|line| line.contains("\"usage\""))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|entry| latest(&entry))
}

fn latest(entry: &Value) -> Option<Latest> {
    let message = &entry["message"];
    let model = message["model"].as_str();
    if entry["type"] != "assistant" || entry["isSidechain"] == true || model == Some("<synthetic>")
    {
        return None;
    }
    let usage = message["usage"].as_object()?;
    let tokens = |key: &str| usage.get(key).and_then(Value::as_u64);
    Some(Latest {
        model: model.map(String::from),
        effort: entry["effort"].as_str().map(String::from),
        context: tokens("input_tokens").map(|input| {
            input
                + tokens("cache_creation_input_tokens").unwrap_or(0)
                + tokens("cache_read_input_tokens").unwrap_or(0)
        }),
    })
}

/// Material for a peek: the first request, every plan and task list, and the latest
/// activity.
pub fn excerpt(text: &str) -> String {
    const PLANS: usize = 15_000;
    const RECENT: usize = 40_000;
    let mut first = None;
    let mut plans = Vec::new();
    let mut recent = Vec::new();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["isSidechain"] == true || entry["isMeta"] == true {
            continue;
        }
        let who = match entry["type"].as_str() {
            Some("user") => "USER",
            Some("assistant") => "AGENT",
            _ => continue,
        };
        let content = &entry["message"]["content"];
        if let Some(said) = content.as_str() {
            first.get_or_insert_with(|| cut(said, 4000));
            recent.push(format!("{who}: {}", cut(said, 3000)));
        }
        for block in content.as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") => {
                    let said = block["text"].as_str().unwrap_or_default();
                    if who == "USER" {
                        first.get_or_insert_with(|| cut(said, 4000));
                    }
                    recent.push(format!("{who}: {}", cut(said, 3000)));
                }
                Some("tool_use") => {
                    let tool = block["name"].as_str().unwrap_or_default();
                    let input = block["input"].to_string();
                    if matches!(
                        tool,
                        "ExitPlanMode" | "TodoWrite" | "TaskCreate" | "TaskUpdate"
                    ) {
                        plans.push(format!("{tool}: {}", cut(&input, 6000)));
                    }
                    recent.push(format!("TOOL {tool}: {}", cut(&input, 300)));
                }
                Some("tool_result") => {
                    let result = match &block["content"] {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    recent.push(format!("RESULT: {}", cut(&result, 300)));
                }
                _ => {}
            }
        }
    }
    format!(
        "FIRST REQUEST\n{}\n\nPLANS AND TASK LISTS, OLDEST FIRST\n{}\n\nLATEST ACTIVITY\n{}",
        first.unwrap_or_default(),
        last(&plans, PLANS),
        last(&recent, RECENT)
    )
}

fn cut(text: &str, limit: usize) -> String {
    let mut short: String = text.chars().take(limit).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

/// The newest items that fit in about `limit` bytes, oldest first.
fn last(items: &[String], limit: usize) -> String {
    let mut size = 0;
    let fitting = items
        .iter()
        .rev()
        .take_while(|item| {
            size += item.len() + 1;
            size <= limit
        })
        .count();
    items[items.len() - fitting..].join("\n")
}

/// Context window size in tokens, from Anthropic's model overview (December 2026).
/// `None` for models it doesn't cover.
pub fn window(model: &str) -> Option<u64> {
    const LARGE: u64 = 1_000_000;
    const SMALL: u64 = 200_000;
    let name = &model[model.find("claude-")? + "claude-".len()..];
    let mut parts = name.split('-');
    let family = parts.next()?;
    if family.starts_with('3') {
        return Some(SMALL);
    }
    if !matches!(family, "opus" | "sonnet" | "haiku" | "fable" | "mythos") {
        return None;
    }
    let major: u32 = parts.next()?.parse().ok()?;
    // What follows may be a release date instead of a minor version.
    let minor = parts
        .next()
        .filter(|part| part.len() <= 2)
        .and_then(|part| part.parse().ok())
        .unwrap_or(0);
    match (major, minor) {
        (5, _) | (4, 6..=8) => Some(LARGE),
        (4, 0..=5) => Some(SMALL),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(model: &str, read: u64, extra: &str) -> String {
        format!(
            r#"{{"type":"assistant","isSidechain":false,"effort":"medium"{extra},"message":{{"model":"{model}",
            "usage":{{"input_tokens":2,"cache_creation_input_tokens":100,"cache_read_input_tokens":{read}}}}}}}"#
        )
        .replace('\n', "")
    }

    #[test]
    fn the_last_main_reply_wins() {
        let text = [
            r#"cut off","message":{"usage":{}}}"#.to_string(),
            reply("claude-opus-5-5", 1, ""),
            reply("claude-opus-5-6", 5000, ""),
            r#"{"type":"user","message":{"content":"\"usage\""}}"#.into(),
            reply("<synthetic>", 0, ""),
            reply("claude-haiku-5-5", 7, "")
                .replace(r#""isSidechain":false"#, r#""isSidechain":true"#),
        ]
        .join("\n");
        assert_eq!(
            parse_tail(&text),
            Some(Latest {
                model: Some("claude-opus-5-6".into()),
                effort: Some("medium".into()),
                context: Some(5102),
            })
        );
    }

    #[test]
    fn missing_fields_are_blank_not_fatal() {
        let text = r#"{"type":"assistant","message":{"usage":{}}}"#;
        assert_eq!(parse_tail(text), Some(Latest::default()));
        assert_eq!(parse_tail("nonsense \"usage\"\n{}"), None);
    }

    #[test]
    fn an_excerpt_keeps_the_request_and_the_plan_however_long_the_log() {
        let mut lines = vec![
            r#"{"type":"user","isMeta":true,"message":{"content":"noise"}}"#.to_string(),
            r#"{"type":"user","message":{"content":"Build a shed"}}"#.into(),
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"TodoWrite",
                "input":{"todos":["roof"]}}]}}"#
                .replace('\n', ""),
        ];
        for n in 0..5000 {
            lines.push(format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"step {n}."}}]}}}}"#
            ));
        }
        lines.push(r#"{"type":"user","isSidechain":true,"message":{"content":"aside"}}"#.into());
        let text = excerpt(&lines.join("\n"));
        for part in ["Build a shed", "roof", "step 4999."] {
            assert!(text.contains(part), "{part}");
        }
        for part in ["noise", "aside", "step 1."] {
            assert!(!text.contains(part), "{part}");
        }
        assert!(text.len() < 60_000);
    }

    #[test]
    fn window_depends_on_the_generation() {
        for model in ["claude-opus-5-6", "claude-fable-5", "claude-sonnet-4-6"] {
            assert_eq!(window(model), Some(1_000_000), "{model}");
        }
        for model in [
            "claude-haiku-4-5-20251001",
            "claude-sonnet-4-20250514",
            "claude-3-5-sonnet-20241022",
        ] {
            assert_eq!(window(model), Some(200_000), "{model}");
        }
        for model in ["qwen3.8-27b", "claude-opus-6-0", "claude-", "opus"] {
            assert_eq!(window(model), None, "{model}");
        }
    }

    #[test]
    fn changes_are_picked_up_and_kept_when_no_reply_is_in_reach() {
        let config = std::env::temp_dir().join(format!("cat-transcript-{}", std::process::id()));
        let project = config.join("projects").join("p");
        fs::create_dir_all(&project).unwrap();
        let file = project.join("s1.jsonl");
        let mut transcripts = Transcripts::new(Some(config.clone()));
        assert_eq!(transcripts.latest("s1"), None);

        fs::write(&file, reply("claude-opus-5-6", 0, "")).unwrap();
        assert_eq!(transcripts.latest("s1").unwrap().context, Some(102));
        fs::write(&file, reply("claude-opus-5-6", 1000, "")).unwrap();
        assert_eq!(transcripts.latest("s1").unwrap().context, Some(1102));
        fs::write(&file, "x".repeat(TAIL as usize + 10)).unwrap();
        assert_eq!(transcripts.latest("s1").unwrap().context, Some(1102));
        fs::remove_dir_all(config).unwrap();
    }
}
