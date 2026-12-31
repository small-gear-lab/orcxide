// The sub-agents of a chat follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/native-chat/transcript/subagents/native-chat-subagent-items.ts
//   src/shared/native-chat/transcript/subagents/native-chat-subagent-summary.ts
// The list of them in the session history follows commit 7873f6ff7:
//   src/renderer/src/components/right-sidebar/ai-vault/session-list/AiVaultSessionSubagents.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the sub-agents of a conversation do, read from the transcripts Claude Code keeps beside it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{
    Message, Reading, chat_window, document, each_line, entries, reading_of_side, written,
};

/// How many of the last messages of a sub-agent are kept.
const STEPS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentState {
    Working,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    /// What kind of agent it is, as Claude Code names it.
    pub kind: String,
    pub description: String,
    pub state: SubagentState,
    /// What it was told, did and answered.
    pub steps: Vec<Message>,
    /// When its transcript began and was written last, in seconds since 1970.
    pub began: Option<i64>,
    pub ended: Option<i64>,
    /// What its context held at its last answer, with that answer: the figure Claude Code gives of a sub-agent.
    pub tokens: Option<u64>,
}

impl Subagent {
    /// How many tools it called.
    #[must_use]
    pub fn calls(&self) -> usize {
        self.steps.iter().filter(|step| step.tool).count()
    }
}

/// The directory of the transcripts of the sub-agents of the conversation in `file`.
fn beside(file: &Path) -> PathBuf {
    file.with_extension("").join("subagents")
}

/// When the conversation or one of its sub-agents was written last.
#[must_use]
pub fn chat_modified(file: &Path) -> Option<SystemTime> {
    let of = |file: &Path| file.metadata().and_then(|m| m.modified()).ok();
    // A row of a database changes with its database and the log beside it.
    if let Some((database, _)) = super::databases::split(file) {
        let mut log = database.as_os_str().to_owned();
        log.push("-wal");
        return of(database).max(of(Path::new(&log)));
    }
    let main = of(file)?;
    // The summary of a session of Grok does not change with each message.
    let history = file
        .file_name()
        .is_some_and(|name| name == "summary.json")
        .then(|| file.with_file_name("chat_history.jsonl"));
    let side = entries(&beside(file));
    let side = side.iter().chain(&history).filter_map(|f| of(f)).max();
    Some(side.map_or(main, |side| side.max(main)))
}

/// Whether a sub-agent of the conversation in `file` wrote a transcript.
pub(super) fn wrote(file: &Path) -> bool {
    entries(&beside(file))
        .iter()
        .any(|f| f.extension().is_some_and(|e| e == "jsonl"))
}

/// A sub-agent as the session history lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedSubagent {
    pub kind: String,
    pub title: String,
    /// Absent where the call that started it is no longer among the last messages.
    pub state: Option<SubagentState>,
    /// How many messages it and whoever told it said.
    pub messages: usize,
    /// Its transcript.
    pub file: PathBuf,
}

/// The sub-agents of the Claude Code conversation in `file`.
#[must_use]
pub fn listed_subagents(file: &Path) -> Vec<ListedSubagent> {
    let metas: Vec<PathBuf> = entries(&beside(file))
        .into_iter()
        .filter(|f| f.to_string_lossy().ends_with(".meta.json"))
        .collect();
    if metas.is_empty() {
        return Vec::new();
    }
    let shown = chat_window("claude", file, usize::MAX / 4);
    let states: Vec<(&str, SubagentState)> = shown
        .messages
        .iter()
        .filter_map(|m| m.call.as_ref())
        .filter_map(|call| Some((call.id.as_str(), call.subagent.as_ref()?.state)))
        .collect();
    metas
        .into_iter()
        .filter_map(|meta| {
            let agent = meta.file_name()?.to_str()?.strip_suffix(".meta.json")?;
            let about = document(&meta)?;
            let text = |key| about.get(key).and_then(serde_json::Value::as_str);
            let used = text("toolUseId");
            let transcript = meta.with_file_name(format!("{agent}.jsonl"));
            let steps = reading_of_side(&transcript, STEPS)?.messages;
            Some(ListedSubagent {
                kind: text("agentType").unwrap_or_default().to_owned(),
                title: text("description").unwrap_or(agent).to_owned(),
                state: states
                    .iter()
                    .find(|(id, _)| used == Some(*id))
                    .map(|(_, state)| *state),
                messages: steps.iter().filter(|step| step.said()).count(),
                file: transcript,
            })
        })
        .collect()
}

impl Reading {
    /// Give each call that started a sub-agent what that one does, and theirs to those that started their own.
    pub(super) fn add_subagents(&mut self, file: &Path) {
        let mut started = HashMap::new();
        for meta in entries(&beside(file)) {
            let Some(name) = meta.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(agent) = name.strip_suffix(".meta.json") else {
                continue;
            };
            let Some(about) = document(&meta) else {
                continue;
            };
            let Some(used) = about.get("toolUseId").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let transcript = meta.with_file_name(format!("{agent}.jsonl"));
            started.insert(used.to_owned(), (transcript, about));
        }
        let background = &self.kept.background;
        let running = |call: &str| background.iter().any(|b| b.started_by(call));
        attach(&mut self.messages, &mut started, &running);
    }
}

#[derive(Debug, Default)]
struct Figures {
    began: Option<i64>,
    ended: Option<i64>,
    tokens: Option<u64>,
}

fn figures(transcript: &Path) -> Figures {
    let mut figures = Figures::default();
    let _ = each_line(transcript, |record| {
        if let Some(at) = written(&record) {
            figures.began.get_or_insert(at);
            figures.ended = Some(at);
        }
        let usage = record.pointer("/message/usage");
        if let Some(usage) = usage.filter(|usage| usage.is_object()) {
            let of = |key| usage.get(key).and_then(serde_json::Value::as_u64);
            let held = [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "output_tokens",
            ];
            figures.tokens = Some(held.into_iter().filter_map(of).sum());
        }
    });
    figures
}

/// Give the calls among `messages` the sub-agents they `started`, each of which is given once.
fn attach(
    messages: &mut [Message],
    started: &mut HashMap<String, (PathBuf, serde_json::Value)>,
    running: &dyn Fn(&str) -> bool,
) {
    for call in messages.iter_mut().filter_map(|m| m.call.as_mut()) {
        let Some((transcript, about)) = started.remove(&call.id) else {
            continue;
        };
        let state = if call.failed {
            SubagentState::Failed
        } else if call.output.is_none() || running(&call.id) {
            SubagentState::Working
        } else {
            SubagentState::Completed
        };
        let mut steps = reading_of_side(&transcript, STEPS)
            .unwrap_or_default()
            .messages;
        // Of the whole transcript: only the last steps are kept.
        let figures = figures(&transcript);
        steps.drain(..steps.len().saturating_sub(STEPS));
        attach(&mut steps, started, running);
        let text = |key| about.get(key).and_then(serde_json::Value::as_str);
        call.subagent = Some(Box::new(Subagent {
            kind: text("agentType").unwrap_or_default().to_owned(),
            description: text("description").unwrap_or_default().to_owned(),
            state,
            steps,
            began: figures.began,
            ended: figures.ended,
            tokens: figures.tokens,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_window;
    use super::super::testing::Place;
    use super::SubagentState;

    #[test]
    fn a_call_of_an_agent_holds_what_its_sub_agent_did() {
        let place = Place::new("subagents");
        place.write(
            "s.jsonl",
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Agent\",\"input\":{\"description\":\"Survey\"}}]}}\n",
        );
        place.write(
            "s/subagents/agent-a.meta.json",
            r#"{"toolUseId":"t1","agentType":"Explore","description":"Survey"}"#,
        );
        place.write(
            "s/subagents/agent-a.jsonl",
            concat!(
                r#"{"type":"user","isSidechain":true,"timestamp":"2026-12-30T10:00:00Z","message":{"content":"Look around"}}"#,
                "\n",
                r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-12-30T10:01:05Z","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":1000,"output_tokens":5},"content":[{"type":"tool_use","id":"u1","name":"Bash","input":{"command":"ls"}}]}}"#,
                "\n",
            ),
        );
        let shown = chat_window("claude", &place.path("s.jsonl"), 10);
        let call = shown.messages[0].call.as_ref().expect("call");
        let agent = call.subagent.as_ref().expect("sub-agent");
        assert_eq!((agent.kind.as_str(), agent.calls()), ("Explore", 1));
        assert_eq!(agent.state, SubagentState::Working);
        assert_eq!(agent.steps[0].text, "Look around");
        assert_eq!(
            agent.ended.zip(agent.began).map(|(end, start)| end - start),
            Some(65)
        );
        assert_eq!(agent.tokens, Some(1015));
    }
}
