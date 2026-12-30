// What a chat shows between the messages follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/native-chat/transcript-decoding/transcript-line-decoders-claude.ts
//   src/main/native-chat/transcript-decoding/transcript-line-decoders-codex.ts
// and what is said of a hook from, at commit 16eda7de0:
//   src/main/claude/structured/journal/claude-informational-row.ts
//   src/main/claude/structured/journal/claude-stop-hook-feedback.ts
//   src/shared/agent-session/journal/agent-session-hook-outcome.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is in a conversation beside what was said and the calls of tools: the reasoning of the agent and what happened
//! to the conversation.

use serde_json::Value;

use super::{Reading, said};

/// What a message of a chat is, when it is neither said nor a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Aside {
    /// What the agent thought, in its text.
    Reasoning,
    /// The history was summarized here.
    Compaction,
    Interrupted,
    /// The agent could not get an answer; the text says why.
    Error,
    /// Something is amiss that the agent gets over, such as a request that it retries.
    Warning,
    /// The conversation was cleared: what stands above is no longer known to the agent.
    ContextCleared,
    /// A hook of the user sent the agent back to work; the text is what it said.
    Hook,
}

/// What a hook said when it sent the agent back to work, of the words that Claude Code puts in as the user's for that;
/// `None` for any other words.
fn stop_hook_feedback(said: &str) -> Option<String> {
    let reason = said.strip_prefix("Stop hook feedback:\n")?;
    let lines: Vec<&str> = reason.lines().map(without_command).collect();
    Some(lines.join("\n").trim().to_owned()).filter(|reason| !reason.is_empty())
}

/// A line without the `[command]: ` that a hook which ended with 2 is told with.
fn without_command(line: &str) -> &str {
    let after = line
        .strip_prefix('[')
        .and_then(|line| line.split_once("]: "));
    after
        .filter(|(command, _)| !command.is_empty() && !command.contains(']'))
        .map_or(line, |(_, after)| after)
}

/// The line for a warning that Claude Code tells beside the conversation (a `system` record of the subtype
/// `informational`): what a hook blocked or stopped, else the warning itself.
#[must_use]
pub fn claude_warning(record: &Value) -> Option<String> {
    let field = |name| record.get(name).and_then(Value::as_str);
    if field("level") != Some("warning") {
        return None;
    }
    let told = field("content")?.trim();
    let halts = record.get("prevent_continuation") == Some(&Value::Bool(true));
    let outcome = halts.then(|| hook_outcome(record, told)).flatten();
    outcome
        .or_else(|| Some(told.to_owned()))
        .filter(|line| !line.is_empty())
}

fn hook_outcome(record: &Value, told: &str) -> Option<String> {
    const BLOCKED: &str = "Blocked by hook";
    const STOPPED: &str = "Hook stopped";
    let outcome = record.get("prompt_submit_outcome");
    let field = |name| outcome?.get(name).and_then(Value::as_str);
    let listed = match field("kind") {
        Some("blocked_by_hook" | "dropped_by_hook" | "not_passed_on") => Some(BLOCKED),
        Some("stopped_by_hook") => Some(STOPPED),
        _ => None,
    };
    let (header, reason) = if let Some(header) = listed {
        (header, field("reason").unwrap_or_default())
    } else {
        // Older versions say it in a sentence, with a copy of the prompt after it.
        let told = told.split("\nOriginal prompt:").next().unwrap_or(told);
        let first = told.split_once(' ');
        let blocked = first.and_then(|(_, rest)| rest.strip_prefix("operation blocked by hook:"));
        let stopped = told
            .strip_prefix("Operation stopped by hook")
            .map(|rest| rest.strip_prefix(':').unwrap_or(rest));
        let (header, reason) = blocked
            .map(|reason| (BLOCKED, reason))
            .or_else(|| stopped.map(|reason| (STOPPED, reason)))?;
        (header, without_command(reason.trim_start()))
    };
    let reason = reason.trim();
    Some(if reason.is_empty() {
        format!("{header}.")
    } else {
        format!("{header}: {reason}")
    })
}

/// What a reasoning record of Codex tells: its text, or else its summary.
pub(super) fn codex_reasoning(payload: &Value) -> String {
    if let Some(text) = payload.get("text").and_then(Value::as_str) {
        return text.trim().to_owned();
    }
    let parts = payload.get("summary").and_then(Value::as_array);
    parts
        .into_iter()
        .flatten()
        .filter_map(|part| part.as_str().or_else(|| part.get("text")?.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

impl Reading {
    pub(super) fn claude_thoughts(&mut self, content: &Value) {
        for part in content.as_array().into_iter().flatten() {
            if part.get("type").and_then(Value::as_str) == Some("thinking")
                && let Some(thought) = part.get("thinking").and_then(Value::as_str)
                && !thought.trim().is_empty()
            {
                self.aside(Aside::Reasoning, thought);
            }
        }
    }

    /// Take a record of Claude Code that a chat shows as something else than a message; false when it is none.
    pub(super) fn claude_aside(&mut self, line: &Value) -> bool {
        let field = |name| line.get(name).and_then(Value::as_str);
        let flag = |name| line.get(name).and_then(Value::as_bool) == Some(true);
        if flag("isSidechain") {
            return false;
        }
        if field("type") == Some("system") && field("subtype") == Some("compact_boundary") {
            self.aside(Aside::Compaction, "");
            return true;
        }
        // The summary that stands for what was compacted is for the agent.
        if flag("isCompactSummary") {
            return true;
        }
        let Some(content) = line.pointer("/message/content") else {
            return false;
        };
        if field("type") == Some("user")
            && flag("isMeta")
            && let Some(reason) = stop_hook_feedback(&said(content))
        {
            self.aside(Aside::Hook, &reason);
            return true;
        }
        if field("type") == Some("assistant") && flag("isApiErrorMessage") {
            self.aside(Aside::Error, &said(content));
            return true;
        }
        let interrupted = field("type") == Some("user")
            && said(content)
                .trim_start()
                .starts_with("[Request interrupted by user");
        if interrupted {
            self.aside(Aside::Interrupted, "");
        }
        interrupted
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Place;
    use super::super::{chat_window, conversation};
    use super::Aside;

    fn kinds(agent: &str, name: &str, lines: &[&str]) -> Vec<(Option<Aside>, String)> {
        let place = Place::new(name);
        place.write("t.jsonl", &(lines.join("\n") + "\n"));
        let file = place.path("t.jsonl");
        // What is not said is not told to others than a chat.
        assert!(conversation(agent, &file).iter().all(|m| m.aside.is_none()));
        let shown = chat_window(agent, &file, 100).messages;
        shown.into_iter().map(|m| (m.aside, m.text)).collect()
    }

    #[test]
    fn a_hook_is_told_by_what_it_said() {
        let shown = kinds(
            "claude",
            "asides-hook",
            &[
                r#"{"type":"user","isMeta":true,"message":{"content":[{"type":"text","text":"Stop hook feedback:\n[/r/check.sh]: Show evidence."}]}}"#,
            ],
        );
        assert_eq!(shown, [(Some(Aside::Hook), "Show evidence.".to_owned())]);

        // Frames of Orca's captures: the reason of the outcome, and the sentence of an older version.
        let blocked = "UserPromptSubmit operation blocked by hook:\n[/r/block.sh]: Deploys are frozen\n\n\nOriginal prompt: hi";
        let mut record = serde_json::json!({
            "type": "system", "subtype": "informational", "level": "warning", "content": blocked,
            "prevent_continuation": true,
            "prompt_submit_outcome": {"kind": "blocked_by_hook", "reason": "Deploys are frozen"},
        });
        let warned = |record: &serde_json::Value| super::claude_warning(record);
        let expected = Some("Blocked by hook: Deploys are frozen".to_owned());
        assert_eq!(warned(&record), expected);
        record["prompt_submit_outcome"] = serde_json::Value::Null;
        assert_eq!(warned(&record), expected);
        record["content"] = "Operation stopped by hook".into();
        assert_eq!(warned(&record), Some("Hook stopped.".to_owned()));
        record["level"] = "info".into();
        assert_eq!(warned(&record), None);
    }

    #[test]
    fn a_chat_of_claude_code_shows_the_reasoning_and_the_events() {
        let shown = kinds(
            "claude",
            "asides-claude",
            &[
                r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Weigh it"},{"type":"thinking","thinking":" "},{"type":"text","text":"Done"}]}}"#,
                r#"{"type":"system","subtype":"compact_boundary"}"#,
                r#"{"type":"user","isCompactSummary":true,"message":{"content":"This session is being continued"}}"#,
                r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
                r#"{"type":"assistant","isApiErrorMessage":true,"message":{"content":[{"type":"text","text":"API Error: 500"}]}}"#,
            ],
        );
        assert_eq!(
            shown,
            [
                (Some(Aside::Reasoning), "Weigh it".to_owned()),
                (None, "Done".to_owned()),
                (Some(Aside::Compaction), String::new()),
                (Some(Aside::Interrupted), String::new()),
                (Some(Aside::Error), "API Error: 500".to_owned()),
            ]
        );
    }

    #[test]
    fn a_chat_of_codex_shows_the_reasoning_and_the_events() {
        let shown = kinds(
            "codex",
            "asides-codex",
            &[
                r#"{"type":"response_item","payload":{"type":"reasoning","summary":[{"type":"summary_text","text":"Plan it"}]}}"#,
                r#"{"type":"response_item","payload":{"type":"reasoning","summary":[],"encrypted_content":"x"}}"#,
                r#"{"type":"event_msg","payload":{"type":"context_compacted"}}"#,
                r#"{"type":"event_msg","payload":{"type":"turn_aborted"}}"#,
            ],
        );
        assert_eq!(
            shown,
            [
                (Some(Aside::Reasoning), "Plan it".to_owned()),
                (Some(Aside::Compaction), String::new()),
                (Some(Aside::Interrupted), String::new()),
            ]
        );
    }
}
