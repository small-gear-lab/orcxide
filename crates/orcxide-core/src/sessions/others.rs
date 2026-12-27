//! The histories of Gemini, GitHub Copilot, Droid, Pi and `CodeBuddy`.
//!
//! What their records mean is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/gemini/session-scanner-gemini-parsers.ts,
//! src/main/ai-vault/scanners/copilot/session-scanner-copilot-parser.ts,
//! src/main/ai-vault/parsing/copilot-subagent-records.ts,
//! src/main/ai-vault/scanners/droid/session-scanner-droid-parser.ts,
//! src/main/ai-vault/scanners/droid/droid-message-visibility.ts,
//! src/main/ai-vault/scanners/session-scanner-graph-parsers.ts,
//! src/main/ai-vault/scanners/codebuddy/session-scanner-codebuddy-parser.ts and
//! src/shared/agent-launch/startup/agent-resume-argv.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::graphs;

use super::{Reading, said};

/// The words that continue the session `id` of `agent`.
#[must_use]
pub fn resume_arguments(agent: &str, id: &str) -> Vec<String> {
    let after = |words: &[&str]| {
        let words = words.iter().chain([&id]);
        words.map(|&word| word.to_owned()).collect()
    };
    match agent.split(':').next() {
        Some("codex" | "muse") => after(&["resume"]),
        Some("copilot") => vec![format!("--resume={id}")],
        Some("pi" | "kimi" | "opencode" | "opencode2") => after(&["--session"]),
        Some("cline") => after(&["--id"]),
        Some("kiro") => after(&["--resume-id"]),
        Some("rovo") => after(&["--restore"]),
        // The id says which profile holds the session.
        Some("hermes") => id.rsplit_once('@').map_or_else(
            || after(&["--resume"]),
            |(id, profile)| ["-p", profile, "--resume", id].map(str::to_owned).to_vec(),
        ),
        Some("antigravity") => after(&["--conversation"]),
        Some("dsh") => after(&["--backend=dsh", "--resume"]),
        Some("omp") => graphs::omp_profile(id).map_or_else(
            || after(&["--resume"]),
            |profile| after(&["--profile", profile, "--resume"]),
        ),
        _ => after(&["--resume"]),
    }
}

/// Make the arguments an agent is started with into those that take up the session `id`.
pub fn add_resume_arguments(arguments: &mut Vec<String>, agent: &str, id: &str) {
    // `DeepSeek` Harness is started on the directory, which a resumed session brings itself.
    if agent.split(':').next() == Some("dsh") {
        arguments.retain(|argument| argument != ".");
    }
    arguments.extend(resume_arguments(agent, id));
}

/// The conversations of Gemini: `<project>/chats/*.json` and `*.jsonl`, with their times.
pub(super) fn gemini_chats(root: &Path, found: &mut Vec<(u64, PathBuf)>) {
    let entries = |directory: &Path| fs::read_dir(directory).into_iter().flatten().flatten();
    for project in entries(root) {
        for chat in entries(&project.path().join("chats")) {
            let path = chat.path();
            if !path
                .extension()
                .is_some_and(|e| e == "json" || e == "jsonl")
            {
                continue;
            }
            let modified = chat
                .metadata()
                .ok()
                .filter(fs::Metadata::is_file)
                .and_then(|m| m.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
            if let Some(modified) = modified {
                found.push((modified.as_secs(), path));
            }
        }
    }
}

impl Reading {
    /// Keep the model a record names.
    pub(super) fn note_model(&mut self, named: Option<&Value>) {
        if let Some(model) = named.and_then(Value::as_str).filter(|m| !m.is_empty()) {
            self.model = Some(model.to_owned());
        }
    }

    /// One line of a `.jsonl` chat, or one message of a `.json` one.
    pub(super) fn gemini(&mut self, line: &Value) {
        if let Some(id) = line.get("sessionId").and_then(Value::as_str) {
            self.id = Some(id.to_owned());
        }
        for message in line
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            self.gemini(message);
        }
        let Some(role) = line.get("type").and_then(Value::as_str) else {
            return;
        };
        let content = line.get("content").unwrap_or(&Value::Null);
        let text = said(content);
        // A message is written again under its id while its tools run.
        if let Some(id) = line.get("id").and_then(Value::as_str) {
            let repeat = self
                .last
                .as_ref()
                .is_some_and(|(last, heard)| last == id && *heard);
            self.last = Some((id.to_owned(), repeat || !text.trim().is_empty()));
            if repeat {
                return;
            }
        }
        match role {
            // It opens a session with what it knows, naming the directory.
            "user" if text.starts_with("<session_context>") => {
                self.directory = self.directory.take().or_else(|| workspace(&text));
            }
            "user" => self.hear("user", &text),
            "gemini" => {
                self.note_model(line.get("model"));
                self.hear("assistant", &text);
            }
            _ => {}
        }
    }

    pub(super) fn copilot(&mut self, line: &Value) {
        let Some(data) = line.get("data") else {
            return;
        };
        // What the agents it starts say is not part of this conversation.
        if line.get("agentId").is_some_and(Value::is_string)
            || data.get("parentToolCallId").is_some_and(Value::is_string)
        {
            return;
        }
        let field = |name| data.get(name).and_then(Value::as_str);
        match line.get("type").and_then(Value::as_str) {
            Some("session.start") => {
                if let Some(id) = field("sessionId") {
                    self.id = Some(id.to_owned());
                }
                let context = data.get("context");
                self.directory = ["cwd", "gitRoot"]
                    .iter()
                    .find_map(|name| context?.get(name)?.as_str())
                    .map(PathBuf::from);
            }
            Some("user.message") => {
                let from_agent = field("source").is_some_and(|s| s.starts_with("agent-"));
                let text = field("content").or_else(|| {
                    // With a source and no content, it is a turn that Copilot made up.
                    field("source")
                        .is_none()
                        .then(|| field("transformedContent"))?
                });
                if let (false, Some(text)) = (from_agent, text) {
                    self.hear("user", text);
                }
            }
            Some("session.model_change") => self.note_model(data.get("newModel")),
            Some("session.shutdown") => self.note_model(data.get("currentModel")),
            Some("assistant.message") => {
                if let Some(text) = field("content") {
                    self.hear("assistant", text);
                }
            }
            _ => {}
        }
    }
}

impl Reading {
    pub(super) fn droid(&mut self, line: &Value) {
        let field = |name| line.get(name).and_then(Value::as_str);
        let kind = field("type");
        if kind == Some("session_start") {
            self.id = field("id").map(str::to_owned).or_else(|| self.id.take());
            self.named = field("title").filter(|t| !t.is_empty()).map(str::to_owned);
            self.directory = field("cwd").map(PathBuf::from);
            return;
        }
        if let Some(id) = field("session_id").or_else(|| field("sessionId")) {
            self.id = Some(id.to_owned());
        }
        let message = line.get("message");
        let of_message = |name| message.and_then(|m| m.get(name));
        // Notices of hooks and what is put into the context are not turns of the conversation.
        let hidden = matches!(
            of_message("visibility").and_then(Value::as_str),
            Some("user_only" | "llm_only")
        );
        if kind != Some("message") || hidden {
            return;
        }
        let role = field("role").or_else(|| of_message("role")?.as_str());
        if let Some(role @ ("user" | "assistant")) = role {
            let text = field("text").map_or_else(
                || said(of_message("content").unwrap_or(&Value::Null)),
                str::to_owned,
            );
            self.hear(role, &text);
        }
    }
}

impl Reading {
    pub(super) fn pi(&mut self, line: &Value) {
        let field = |name| line.get(name).and_then(Value::as_str);
        match field("type") {
            Some("session") => self.directory = field("cwd").map(PathBuf::from),
            // An empty name takes it back.
            Some("session_info") => {
                self.named = field("name").filter(|n| !n.is_empty()).map(str::to_owned);
            }
            Some("message") => {
                let message = line.get("message");
                let role = message.and_then(|m| m.get("role")?.as_str());
                if let (Some(role @ ("user" | "assistant")), Some(content)) =
                    (role, message.and_then(|m| m.get("content")))
                {
                    self.note_model(message.and_then(|m| m.get("model")));
                    self.hear(role, &said(content));
                }
            }
            _ => {}
        }
    }
}

impl Reading {
    pub(super) fn codebuddy(&mut self, line: &Value) {
        let field = |name| line.get(name).and_then(Value::as_str);
        if let Some(id) = field("sessionId").filter(|id| !id.trim().is_empty()) {
            self.id = Some(id.trim().to_owned());
        }
        if let Some(directory) = field("cwd") {
            self.directory = Some(PathBuf::from(directory));
        }
        match field("type") {
            Some("summary") => self.named = field("summary").map(str::to_owned),
            Some("ai-title") => self.named = field("aiTitle").map(str::to_owned),
            Some("message") => {
                // Some turns are put in by the program and were never typed.
                let put_in = line
                    .pointer("/providerData/skipRun")
                    .and_then(Value::as_bool)
                    == Some(true);
                if let (Some(role @ ("user" | "assistant")), Some(content), false) =
                    (field("role"), line.get("content"), put_in)
                {
                    self.hear(role, &said(content));
                }
            }
            _ => {}
        }
    }
}

/// The first directory under "Workspace Directories" of the context that Gemini starts with.
fn workspace(context: &str) -> Option<PathBuf> {
    context
        .lines()
        .skip_while(|line| !line.contains("**Workspace Directories:**"))
        .skip(1)
        .map(str::trim)
        .find(|line| !line.is_empty())
        .and_then(|line| line.strip_prefix("- "))
        .map(PathBuf::from)
}
