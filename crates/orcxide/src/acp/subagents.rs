// What the agents that speak the protocol say of their subagents is read as Orca (https://github.com/stablyai/orca),
// commit 9e2ada721b08, reads it:
//   src/main/acp/acp-dialects/{droid,grok}-subagents.ts
//   src/main/acp/acp-dialects/{antigravity,hermes,opencode}-child-sessions.ts
//   src/main/acp/acp-dialects/{grok,hermes,opencode}-dialect.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The subagents of a chat over the protocol: which begin and which end.

use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Started { id: String, label: String },
    Ended { id: String },
}

/// What is said of subagents only to a client that says it takes it.
pub fn capabilities(agent: &str, capabilities: &mut Value) {
    match agent {
        "hermes" => capabilities["subagents"] = json!({}),
        "opencode" | "opencode2" => {
            capabilities["_meta"] = json!({"opencode/child-session-updates": true});
        }
        _ => {}
    }
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value
        .get(field)
        .and_then(Value::as_str)
        .map_or("", str::trim)
}

/// A change by the state an agent names; one that rests or only tells of its progress is as it was.
fn change(id: &str, state: &str, label: &str) -> Option<Change> {
    if id.is_empty() {
        return None;
    }
    let id = id.to_owned();
    match state {
        "working" | "created" | "running" | "pending" => Some(Change::Started {
            id,
            label: label.to_owned(),
        }),
        "completed" | "success" | "failed" | "error" | "stopped" | "cancelled" | "killed"
        | "interrupted" | "aborted" | "unverifiable" => Some(Change::Ended { id }),
        _ => None,
    }
}

/// What a notification says that is not a `session/update` of the conversation.
pub fn of_message(method: &str, params: &Value) -> Option<Change> {
    match method.strip_prefix('_').unwrap_or(method) {
        "hermes/session/child_update"
        | "antigravity/session/child_update"
        | "opencode/session/child_update" => {
            if text(params, "type") != "status" {
                return None;
            }
            let state = match text(params, "state") {
                "" => text(params, "status"),
                state => state,
            };
            let label = match text(params, "label") {
                "" => text(params, "title"),
                label => label,
            };
            change(text(params, "childSessionId"), state, label)
        }
        "x.ai/session_notification" | "x.ai/session/update" => {
            of_grok(params.get("update").unwrap_or(&Value::Null))
        }
        _ => None,
    }
}

/// What Grok says of a subagent, also as an update of the conversation.
pub fn of_grok(update: &Value) -> Option<Change> {
    let id = text(update, "subagent_id");
    match text(update, "sessionUpdate") {
        "subagent_spawned" => {
            let label = match text(update, "description") {
                "" => text(update, "subagent_type"),
                said => said,
            };
            change(id, "working", label)
        }
        "subagent_finished" => change(id, text(update, "status"), ""),
        _ => None,
    }
}

/// What a tool call of Droid says: each `Task` is a subagent.
pub fn of_droid_tool(update: &Value, name: &str, input: &Value) -> Option<Change> {
    if name != "Task" {
        return None;
    }
    let id = text(update, "toolCallId");
    let label = match text(input, "description") {
        "" => text(input, "subagent_type"),
        said => said,
    };
    match text(update, "status") {
        "failed" => change(id, "failed", ""),
        // Only an end that says what came of it is the end of the subagent.
        "completed" => update
            .pointer("/rawOutput/text")
            .and_then(|_| change(id, "completed", "")),
        "pending"
            if update
                .pointer("/_meta/subagent_session_info")
                .is_none_or(|info| !info.is_object()) =>
        {
            None
        }
        _ => change(id, "working", label),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Change, of_droid_tool, of_message};

    #[test]
    fn subagents_are_heard_as_each_agent_says_them() {
        let started = |id: &str, label: &str| {
            Some(Change::Started {
                id: id.to_owned(),
                label: label.to_owned(),
            })
        };
        let ended = |id: &str| Some(Change::Ended { id: id.to_owned() });
        let child =
            json!({"type": "status", "childSessionId": "c", "status": "running", "title": "Look"});
        assert_eq!(
            of_message("_opencode/session/child_update", &child),
            started("c", "Look")
        );
        let child = json!({"type": "status", "childSessionId": "c", "state": "completed"});
        assert_eq!(
            of_message("hermes/session/child_update", &child),
            ended("c")
        );
        let spawned = json!({"update": {
            "sessionUpdate": "subagent_spawned", "subagent_id": "g", "subagent_type": "explore"
        }});
        assert_eq!(
            of_message("_x.ai/session_notification", &spawned),
            started("g", "explore")
        );
        let task = json!({"toolCallId": "t", "status": "in_progress"});
        let input = json!({"description": "Read"});
        assert_eq!(of_droid_tool(&task, "Task", &input), started("t", "Read"));
        let task = json!({"toolCallId": "t", "status": "completed", "rawOutput": {"text": "ok"}});
        assert_eq!(of_droid_tool(&task, "Task", &input), ended("t"));
        assert_eq!(of_droid_tool(&task, "Read", &input), None);
    }
}
