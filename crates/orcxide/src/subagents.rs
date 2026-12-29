// Which subagents of an agent run is told by the events of its hooks, as in Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/agent-hook-listener/providers/claude/lifecycle/claude-subagent-roster.ts
//   src/shared/agent-hook-listener/providers/claude/lifecycle/claude-lifecycle-events.ts
// and, at commit ac959917b, their names:
//   src/shared/agent-hook-listener/providers/claude/lifecycle/claude-subagent-label.ts
//   src/shared/agent-hook-listener/providers/claude/transcripts/claude-subagent-transcript-path.ts
//   src/shared/agent-hook-listener/providers/codex/codex-subagent-identity.ts
//   src/shared/agent-hook-listener/providers/codex/codex-agent-path.ts
//   src/shared/agent-status/presentation/agent-child-row-name.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The subagents of an agent, kept beside its status. Each event is a line of its own, added at the end, so that
//! hooks that run at once do not lose each other's.

pub mod others;

use std::fs;
use std::io::{self, BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::i18n::tr;

/// A longer id is not one of these agents'.
const LONGEST_ID: usize = 64;

/// The longest name of one that is read, and the most of a file that is read for it.
const LONGEST_NAME: usize = 200;
const MOST_READ: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    /// Its kind, as `Explore`; empty when the agent does not say.
    pub kind: String,
    /// What it was named or launched to do; empty when that is not told.
    pub label: String,
}

impl Subagent {
    /// What its row says, as Orca names a child: its label or its kind, and without a label the end of its id too.
    pub fn name(&self) -> String {
        if !self.label.is_empty() {
            return self.label.clone();
        }
        let kind = usable(&self.kind).unwrap_or_else(|| tr("Subagent").to_owned());
        let tail = self.id.rsplit('-').next().unwrap_or_default();
        let skipped = tail.chars().count().saturating_sub(12);
        format!("{kind} {}", tail.chars().skip(skipped).collect::<String>())
    }
}

/// A name as one bounded line; none when it names nothing.
fn usable(text: &str) -> Option<String> {
    let line: String = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let placeholder = ["unknown", "untitled", "task", "subagent"];
    let lower = line.to_lowercase();
    (!line.is_empty() && !placeholder.contains(&lower.as_str()))
        .then(|| line.chars().take(LONGEST_NAME).collect())
}

/// Where the name of a subagent is read later: what Claude Code notes beside the transcript of the session once the
/// hook returns, or the transcript of a subagent of Codex.
fn source(agent: &str, payload: &Value, id: &str) -> String {
    let path = payload.get("transcript_path").and_then(Value::as_str);
    let Some(path) = path.filter(|p| p.starts_with('/') && !p.chars().any(char::is_control)) else {
        return String::new();
    };
    let Some(session) = path.strip_suffix(".jsonl") else {
        return String::new();
    };
    // The id becomes the name of a file, which must not reach outside the folder of the session.
    let plain = id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    match agent {
        "codex" => path.to_owned(),
        _ if plain => format!("{session}/subagents/agent-{id}.meta.json"),
        _ => String::new(),
    }
}

/// The name Claude Code gives a teammate is in its id, `a<name>-<16 hex>`.
fn named_in(id: &str) -> Option<&str> {
    let (name, tail) = id.strip_prefix('a')?.rsplit_once('-')?;
    let hex = tail.len() == 16 && tail.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (hex && !name.is_empty()).then_some(name)
}

fn label(id: &str, source: &str) -> Option<String> {
    // Pi says the name with the start.
    if let Some(said) = source.strip_prefix('=') {
        return usable(said);
    }
    if let Some(named) = named_in(id).and_then(usable) {
        return Some(named);
    }
    let file = fs::File::open(source).ok()?;
    let mut read = io::BufReader::new(file.take(MOST_READ));
    let mut text = String::new();
    let field = |value: &Value, name: &str| value.get(name)?.as_str().and_then(usable);
    if source.ends_with(".meta.json") {
        read.read_to_string(&mut text).ok()?;
        let noted: Value = serde_json::from_str(&text).ok()?;
        return field(&noted, "name").or_else(|| field(&noted, "description"));
    }
    read.read_line(&mut text).ok()?;
    let head: Value = serde_json::from_str(&text).ok()?;
    let payload = head.get("payload")?;
    if head.get("type")?.as_str()? != "session_meta" || payload.get("id")?.as_str()? != id {
        return None;
    }
    let spawn = payload.pointer("/source/subagent/thread_spawn");
    let either = |name| {
        spawn
            .and_then(|s| field(s, name))
            .or_else(|| field(payload, name))
    };
    // The path below the root agent keeps the parents, so that two with one name stay apart.
    let path = either("agent_path").and_then(|path| {
        let mut parts: Vec<&str> = path
            .split('/')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.first() == Some(&"root") {
            parts.remove(0);
        }
        usable(&parts.join("/"))
    });
    path.or_else(|| either("agent_nickname"))
}

fn roster_file(status_file: &Path) -> PathBuf {
    status_file.with_extension("subagents")
}

fn word<'a>(payload: &'a Value, field: &str) -> &'a str {
    let text = payload
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default();
    if text.len() > LONGEST_ID || text.chars().any(char::is_control) {
        return "";
    }
    text
}

fn is_pi(agent: &str) -> bool {
    matches!(agent, "pi" | "omp" | "prime-agent")
}

/// A subagent that is not told of by a hook begins.
pub fn started(status_file: &Path, id: &str, label: &str) -> io::Result<()> {
    let payload = serde_json::json!({ "agent_id": id, "description": label });
    keep(status_file, "pi", "SubagentStart", &payload.to_string())
}

/// And ends.
pub fn ended(status_file: &Path, id: &str) -> io::Result<()> {
    let payload = serde_json::json!({ "agent_id": id });
    keep(status_file, "pi", "SubagentStop", &payload.to_string())
}

/// Forget every subagent: the session that had them is over.
pub fn forget(status_file: &Path) -> io::Result<()> {
    match fs::remove_file(roster_file(status_file)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Keep what `event` of Claude Code, or of an agent whose hooks are like its, says of its subagents.
pub fn keep(status_file: &Path, agent: &str, event: &str, input: &str) -> io::Result<()> {
    let payload: Value = serde_json::from_str(input).unwrap_or_default();
    let id = word(&payload, "agent_id");
    let line = match event {
        // Pi and its kind say the name themselves, and end their subagents with their session.
        "SubagentStart" if !id.is_empty() && is_pi(agent) => format!(
            "+\t{id}\t{}\t={}\n",
            word(&payload, "agent_type"),
            payload["description"]
                .as_str()
                .and_then(usable)
                .unwrap_or_default()
        ),
        "session_start" if is_pi(agent) => return forget(status_file),
        "SubagentStart" if !id.is_empty() => format!(
            "+\t{id}\t{}\t{}\n",
            word(&payload, "agent_type"),
            source(agent, &payload, id)
        ),
        // A turn that failed ends a subagent without its own event.
        "SubagentStop" | "StopFailure" if !id.is_empty() => format!("-\t{id}\n"),
        // A new turn of the agent itself: what was stopped with `Escape` told no end.
        "UserPromptSubmit" if id.is_empty() => {
            return forget(status_file);
        }
        _ => return Ok(()),
    };
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(roster_file(status_file))?
        .write_all(line.as_bytes())
}

/// The subagents that run, in the order they began; none once the agent has ended.
pub fn running(status_file: &Path) -> Vec<Subagent> {
    if fs::read_to_string(status_file).is_ok_and(|told| told.starts_with("exited")) {
        return Vec::new();
    }
    let mut found: Vec<Subagent> = Vec::new();
    for line in fs::read_to_string(roster_file(status_file))
        .unwrap_or_default()
        .lines()
    {
        let mut fields = line.split('\t');
        let (Some(change), Some(id)) = (fields.next(), fields.next()) else {
            continue;
        };
        found.retain(|one| one.id != id);
        if change == "+" {
            let kind = fields.next().unwrap_or_default().to_owned();
            found.push(Subagent {
                id: id.to_owned(),
                kind,
                label: label(id, fields.next().unwrap_or_default()).unwrap_or_default(),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{keep, running};

    #[test]
    fn subagents_run_from_their_start_to_their_stop() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-subagents-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("directory");
        let file = directory.join("status");
        let started = |id: &str| format!(r#"{{"agent_id":"{id}","agent_type":"Explore"}}"#);
        let told = |event: &str, input: &str| keep(&file, "claude", event, input).expect("kept");
        let ids = || running(&file).into_iter().map(|s| s.id).collect::<Vec<_>>();
        told("SubagentStart", &started("a1"));
        told("SubagentStart", &started("a2"));
        told("SubagentStart", "{}");
        assert_eq!(ids(), ["a1", "a2"]);
        assert_eq!(running(&file)[0].kind, "Explore");
        told("SubagentStop", &started("a1"));
        // A prompt that a subagent is given ends nothing.
        told("UserPromptSubmit", &started("a2"));
        assert_eq!(ids(), ["a2"]);
        std::fs::write(&file, "exited 0").expect("status");
        assert_eq!(ids(), [] as [String; 0]);
        std::fs::write(&file, "working").expect("status");
        told("UserPromptSubmit", "{}");
        assert_eq!(ids(), [] as [String; 0]);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_subagent_is_named_by_what_claude_and_codex_note_of_it() {
        let directory = std::env::temp_dir().join(format!("orcxide-named-{}", std::process::id()));
        std::fs::create_dir_all(directory.join("session/subagents")).expect("directory");
        let file = directory.join("status");
        let at = |name: &str| directory.join(name).display().to_string();
        let start = |agent: &str, id: &str, transcript: &str| {
            let input = serde_json::json!({
                "agent_id": id, "agent_type": "Explore", "transcript_path": transcript
            });
            keep(&file, agent, "SubagentStart", &input.to_string()).expect("kept");
        };
        start("claude", "a1b2", &at("session.jsonl"));
        start("claude", "areview-0123456789abcdef", &at("session.jsonl"));
        let names = || {
            running(&file)
                .iter()
                .map(super::Subagent::name)
                .collect::<Vec<_>>()
        };
        // Claude writes the note only after the hook returned.
        assert_eq!(names(), ["Explore a1b2", "review"]);
        std::fs::write(
            directory.join("session/subagents/agent-a1b2.meta.json"),
            r#"{"description":"Find the\nparser"}"#,
        )
        .expect("meta");
        assert_eq!(names(), ["Find the parser", "review"]);

        std::fs::write(
            directory.join("child.jsonl"),
            r#"{"type":"session_meta","payload":{"id":"c1","source":{"subagent":{"thread_spawn":{"agent_path":"/root/audit/tests"}}}}}"#,
        )
        .expect("rollout");
        start("codex", "c1", &at("child.jsonl"));
        assert_eq!(names()[2], "audit/tests");
        let _ = std::fs::remove_dir_all(directory);
    }
}
