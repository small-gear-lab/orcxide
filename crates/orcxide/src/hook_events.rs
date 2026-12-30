// Which event of which agent means what is ported from Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/agent-hook-listener/providers/*/*-events.ts
//   src/shared/agent-status/lifecycle/agent-question-answered-intent.ts
// Where an agent names its conversation is ported from commit f1b336028:
//   src/shared/agent-session/lifecycle/agent-session-resume.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the hook of an agent means for its status.

use serde_json::Value;

/// A tool with which an agent asks the user, under the names the agents give it.
fn asks(tool: &str) -> bool {
    let name: String = tool
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(name.as_str(), "askuserquestion" | "requestuserinput")
}

/// The first of these fields that is a text.
fn text<'a>(payload: &'a Value, fields: &[&str]) -> &'a str {
    fields
        .iter()
        .find_map(|field| payload.get(field).and_then(Value::as_str))
        .unwrap_or_default()
}

const WORKING: &str = "working";
const WAITING: &str = "waiting";
const DONE: &str = "done";
/// A session that started or was cleared: the agent is there, and nothing of it is news.
const IDLE: &str = "running";

/// What `agent` gives its hooks to name its conversation: the id to resume it by.
pub fn conversation<'a>(agent: &str, payload: &'a Value) -> Option<&'a str> {
    let fields: &[&str] = match agent {
        "claude" | "openclaude" | "codex" | "codebuddy" | "qoder" | "qoder-cn" | "qwen-code"
        | "gemini" | "droid" | "kimi" | "muse" | "zcode" | "hermes" | "kiro" | "dsh" | "omp" => {
            &["session_id"]
        }
        "grok" => &["sessionId", "session_id"],
        "devin" | "jcode" | "copilot" => &["session_id", "sessionId"],
        "antigravity" => &["conversationId", "conversation_id"],
        "cursor" => &["conversation_id"],
        "opencode" | "opencode2" | "mimo-code" => &["sessionID"],
        // These resume by the file of the conversation.
        "pi" | "prime-agent" => &["session_file"],
        _ => return None,
    };
    let id = text(payload, fields).trim();
    let fine = !id.is_empty()
        && id.len() <= 512
        && !id.starts_with('-')
        && !id.chars().any(char::is_control);
    fine.then_some(id)
}

/// The status that `event` of `agent` tells, if it tells one.
pub fn state(agent: &str, event: &str, payload: &Value) -> Option<&'static str> {
    match agent {
        // The plugins of these say the status themselves.
        "opencode" | "opencode2" | "mimo-code" => [WORKING, WAITING, DONE]
            .into_iter()
            .find(|state| *state == event),
        "gemini" => match event {
            "BeforeAgent" | "BeforeTool" | "AfterTool" => Some(WORKING),
            "AfterAgent" => Some(DONE),
            _ => None,
        },
        "antigravity" => antigravity(event, payload),
        "cursor" => match event {
            "beforeSubmitPrompt"
            | "preToolUse"
            | "postToolUse"
            | "postToolUseFailure"
            | "beforeShellExecution"
            | "beforeMCPExecution" => Some(WORKING),
            "stop" | "sessionEnd" => Some(DONE),
            _ => None,
        },
        "jcode" => match event {
            "pre_tool" if text(payload, &["tool_name"]) == "request_permission" => Some(WAITING),
            "turn_start" | "pre_tool" | "post_tool" => Some(WORKING),
            "turn_end" | "session_end" => Some(DONE),
            "session_start" => Some(IDLE),
            _ => None,
        },
        "hermes" => match event {
            "pre_llm_call" | "pre_tool_call" | "post_tool_call" | "post_approval_response" => {
                Some(WORKING)
            }
            "pre_approval_request" => Some(WAITING),
            "post_llm_call" | "on_session_end" | "on_session_finalize" => Some(DONE),
            "on_session_start" | "on_session_reset" => Some(IDLE),
            _ => None,
        },
        // Its two engines name their events differently.
        "kiro" => match event {
            "userPromptSubmit" | "preToolUse" | "postToolUse" | "UserPromptSubmit"
            | "PreToolUse" | "PostToolUse" => Some(WORKING),
            "stop" | "Stop" | "SessionEnd" => Some(DONE),
            "agentSpawn" | "SessionStart" => Some(IDLE),
            _ => None,
        },
        "amp" => match event {
            "agent.start" | "tool.result" => Some(WORKING),
            "agent.end" => Some(DONE),
            "session.start" => Some(IDLE),
            _ => None,
        },
        "pi" | "omp" | "prime-agent" => match event {
            "tool_call" if text(payload, &["tool_name"]) == "ask" => Some(WAITING),
            "before_agent_start"
            | "agent_start"
            | "tool_call"
            | "tool_execution_end"
            | "tool_approval_resolved" => Some(WORKING),
            "tool_approval_requested" | "ui_prompt_start" => Some(WAITING),
            "agent_end" => Some(DONE),
            "session_start" => Some(IDLE),
            _ => None,
        },
        _ => like_claude(agent, event, payload),
    }
}

/// Whether what is asked is approved without the user: Antigravity reports its `ask_permission` and then allows it by
/// itself when it was started to skip permissions, which `approves` says.
// As `antigravity-auto-approved-permission.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
pub fn approved_by_itself(agent: &str, payload: &Value, approves: bool) -> bool {
    let call = payload.get("toolCall").unwrap_or(payload);
    approves
        && agent == "antigravity"
        && text(call, &["name", "tool_name", "toolName"]) == "ask_permission"
}

fn antigravity(event: &str, payload: &Value) -> Option<&'static str> {
    match event {
        "PreToolUse" => {
            let call = payload.get("toolCall").unwrap_or(payload);
            let tool = text(call, &["name", "tool_name", "toolName"]);
            let asks = matches!(tool, "ask_question" | "ask_permission");
            Some(if asks { WAITING } else { WORKING })
        }
        "PreInvocation" | "PostInvocation" | "PostToolUse" => Some(WORKING),
        "Stop" => {
            let busy = ["fullyIdle", "fully_idle"]
                .iter()
                .any(|field| payload.get(field) == Some(&Value::Bool(false)));
            Some(if busy { WORKING } else { DONE })
        }
        _ => None,
    }
}

/// The rest tell what Claude Code tells, under its names, or nearly.
fn like_claude(agent: &str, event: &str, payload: &Value) -> Option<&'static str> {
    let tool = text(payload, &["tool_name", "toolName"]);
    match (agent, event) {
        // CodeBuddy sends it also before it allows by itself; a real question comes as a notification.
        ("codebuddy", "PermissionRequest") => None,
        ("droid", "Notification") => droid_notification(payload),
        ("copilot", "ErrorOccurred") => {
            let recovers = payload.get("recoverable") == Some(&Value::Bool(true));
            Some(if recovers { WORKING } else { DONE })
        }
        (_, "PreToolUse") => Some(if asks(tool) { WAITING } else { WORKING }),
        (_, "PermissionRequest") => Some(if agent != "copilot" || asks(tool) {
            WAITING
        } else {
            WORKING
        }),
        (_, "SessionStart") => Some(IDLE),
        (_, "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" | "PostCompaction") => {
            Some(WORKING)
        }
        (_, "Stop" | "StopFailure" | "StopCancelled" | "SessionEnd" | "Interrupt") => Some(DONE),
        (_, "Notification") => match text(payload, &["notification_type", "notificationType"]) {
            "permission_prompt" | "elicitation_dialog" => Some(WAITING),
            "idle_prompt" => Some(DONE),
            _ => None,
        },
        _ => None,
    }
}

/// Droid says in words what its notification is about.
fn droid_notification(payload: &Value) -> Option<&'static str> {
    let message = text(payload, &["message"]).to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if has(&["permission", "approve", "approval"]) {
        Some(WAITING)
    } else {
        has(&["waiting for your input", "waiting for input"]).then_some(DONE)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::state;

    #[test]
    fn each_agent_is_understood_in_its_own_words() {
        let none = json!({});
        for (agent, event, told) in [
            ("claude", "UserPromptSubmit", "working"),
            ("codex", "PermissionRequest", "waiting"),
            ("gemini", "BeforeAgent", "working"),
            ("gemini", "AfterAgent", "done"),
            ("cursor", "beforeShellExecution", "working"),
            ("cursor", "stop", "done"),
            ("copilot", "Stop", "done"),
            ("droid", "SubagentStart", ""),
            ("jcode", "turn_end", "done"),
            ("hermes", "pre_approval_request", "waiting"),
            ("kiro", "userPromptSubmit", "working"),
            ("kiro", "Stop", "done"),
            ("amp", "agent.end", "done"),
            ("pi", "agent_start", "working"),
            ("omp", "tool_approval_requested", "waiting"),
            ("qwen-code", "StopFailure", "done"),
            ("devin", "PostCompaction", "working"),
            ("kimi", "Interrupt", "done"),
            ("zcode", "SessionStart", "running"),
            ("opencode", "waiting", "waiting"),
            ("opencode", "Stop", ""),
        ] {
            assert_eq!(
                state(agent, event, &none).unwrap_or_default(),
                told,
                "{agent} {event}"
            );
        }
    }

    #[test]
    fn what_comes_with_an_event_can_change_what_it_means() {
        let asks = json!({"tool_name": "AskUserQuestion"});
        assert_eq!(state("kimi", "PreToolUse", &asks), Some("waiting"));
        assert_eq!(state("kimi", "PreToolUse", &json!({})), Some("working"));
        let asks = json!({"toolCall": {"name": "ask_question"}});
        assert_eq!(state("antigravity", "PreToolUse", &asks), Some("waiting"));
        let busy = json!({"fullyIdle": false});
        assert_eq!(state("antigravity", "Stop", &busy), Some("working"));
        let prompt = json!({"notification_type": "permission_prompt"});
        assert_eq!(state("grok", "Notification", &prompt), Some("waiting"));
        assert_eq!(state("codebuddy", "PermissionRequest", &prompt), None);
        let idle = json!({"message": "Droid is waiting for your input"});
        assert_eq!(state("droid", "Notification", &idle), Some("done"));
    }
    #[test]
    fn a_permission_that_antigravity_grants_itself_is_not_asked_of_the_user() {
        let asks = serde_json::json!({"toolCall": {"name": "ask_permission"}});
        let question = serde_json::json!({"toolCall": {"name": "ask_question"}});
        assert!(super::approved_by_itself("antigravity", &asks, true));
        assert!(!super::approved_by_itself("antigravity", &asks, false));
        assert!(!super::approved_by_itself("antigravity", &question, true));
    }
}
