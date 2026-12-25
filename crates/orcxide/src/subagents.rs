// Which subagents of an agent run is told by the events of its hooks, as in Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/agent-hook-listener/providers/claude/lifecycle/claude-subagent-roster.ts
//   src/shared/agent-hook-listener/providers/claude/lifecycle/claude-lifecycle-events.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The subagents of an agent, kept beside its status. Each event is a line of its own, added at the end, so that
//! hooks that run at once do not lose each other's.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// A longer id is not one of these agents'.
const LONGEST_ID: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    /// Its kind, as `Explore`; empty when the agent does not say.
    pub kind: String,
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

/// Keep what `event` of an agent whose hooks are those of Claude Code says of its subagents.
pub fn keep(status_file: &Path, event: &str, input: &str) -> io::Result<()> {
    let payload: Value = serde_json::from_str(input).unwrap_or_default();
    let id = word(&payload, "agent_id");
    let line = match event {
        "SubagentStart" if !id.is_empty() => format!("+\t{id}\t{}\n", word(&payload, "agent_type")),
        // A turn that failed ends a subagent without its own event.
        "SubagentStop" | "StopFailure" if !id.is_empty() => format!("-\t{id}\n"),
        // A new turn of the agent itself: what was stopped with `Escape` told no end.
        "UserPromptSubmit" if id.is_empty() => {
            return match fs::remove_file(roster_file(status_file)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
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
            found.push(Subagent {
                id: id.to_owned(),
                kind: fields.next().unwrap_or_default().to_owned(),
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
        let told = |event: &str, input: &str| keep(&file, event, input).expect("kept");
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
}
