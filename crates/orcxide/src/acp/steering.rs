// How words that are sent during a turn join it, agent by agent, follows Orca (https://github.com/stablyai/orca),
// commit 520eb2c0f4:
//   src/main/acp/acp-dialects/acp-steering-dialect.ts
//   src/main/acp/acp-dialects/{antigravity,codebuddy,copilot,hermes,omp,opencode}-dialect.ts
//   src/main/acp/turns/acp-pending-steers.ts
//   src/shared/agent-session/requests/acp-command-text.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Steering: giving an agent over the protocol words while it works.

use serde_json::Value;

/// How an agent takes words during a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Steering {
    /// It does not: they wait for the end of the turn.
    #[default]
    None,
    /// The request `_session/steering`, which it says it has.
    Extension,
    /// `CodeBuddy`'s own `session/steer`, which only asking finds.
    Session,
    /// The command `/steer` of Hermes, when it lists it.
    Command,
    /// A second prompt while one runs, as Antigravity takes it.
    Prompt,
}

/// What became of words that were given to steer with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Injected,
    /// The agent wants them as a prompt of their own, after the turn.
    TurnEnd,
    /// The agent refused them: the turn is cancelled and they go as the next one.
    Refused,
    /// They may or may not have arrived.
    Unknown,
}

/// The agent whose steering fails as a wait, since a cancel would stop its subagents.
fn waits(agent: &str) -> bool {
    matches!(agent, "opencode" | "opencode2" | "kilo" | "mimo-code")
}

/// What the answer to `initialize` says.
pub fn announced(agent: &str, result: &Value) -> Steering {
    if agent == "antigravity" {
        return Steering::Prompt;
    }
    let takes = waits(agent) || matches!(agent, "copilot" | "omp");
    let says = result.pointer("/_meta/steering/supported") == Some(&Value::Bool(true));
    if takes && says {
        Steering::Extension
    } else {
        Steering::None
    }
}

/// Whether `text` can only wait: a command that the agent would take as plain words, or could not be steered with.
pub fn only_as_prompt(steering: Steering, agent: &str, text: &str, pictures: bool) -> bool {
    match steering {
        Steering::Extension => waits(agent) && text.starts_with('/'),
        Steering::Command => pictures || text.starts_with('/') || text.is_empty(),
        _ => false,
    }
}

/// What the reply to a steering request says; `Err` is the agent's own refusal.
pub fn outcome(steering: Steering, agent: &str, reply: Result<&Value, &Value>) -> Outcome {
    let outcome = match (steering, reply) {
        (Steering::Extension, Ok(result)) => match result.get("outcome").and_then(Value::as_str) {
            Some("injected") => Outcome::Injected,
            Some("promptRequired") => Outcome::TurnEnd,
            Some("failed") => Outcome::Refused,
            _ => Outcome::Unknown,
        },
        (Steering::Session, Ok(result)) => match result.get("steered").and_then(Value::as_bool) {
            Some(true) => Outcome::Injected,
            Some(false) => Outcome::TurnEnd,
            None => Outcome::Unknown,
        },
        (Steering::Command, Ok(result)) => {
            if result.get("stopReason").and_then(Value::as_str) == Some("end_turn") {
                Outcome::Injected
            } else {
                Outcome::Unknown
            }
        }
        // It refuses slash commands, and anything while it compacts, though its turn runs on.
        (Steering::Session, Err(_)) => Outcome::TurnEnd,
        (_, Err(_)) => Outcome::Refused,
        (Steering::None | Steering::Prompt, Ok(_)) => Outcome::Unknown,
    };
    match outcome {
        Outcome::Refused if waits(agent) => Outcome::TurnEnd,
        other => other,
    }
}

/// What Hermes writes into the running turn when it takes a `/steer`, which is not words of the agent.
pub fn receipt(text: &str) -> String {
    let text = text.trim_end();
    let preview: String = text.chars().take(80).collect();
    let cut = if preview.len() < text.len() {
        "..."
    } else {
        ""
    };
    format!("⏩ Steer queued for the active turn: {preview}{cut}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Outcome, Steering, announced, outcome, receipt};

    #[test]
    fn steering_is_read_as_each_agent_says_it() {
        let says = json!({"_meta": {"steering": {"supported": true}}});
        assert_eq!(announced("copilot", &says), Steering::Extension);
        assert_eq!(announced("copilot", &json!({})), Steering::None);
        assert_eq!(announced("goose", &says), Steering::None);
        let failed = json!({"outcome": "failed"});
        let of = |agent| outcome(Steering::Extension, agent, Ok(&failed));
        assert_eq!(of("omp"), Outcome::Refused);
        assert_eq!(of("opencode"), Outcome::TurnEnd);
        let long = "a".repeat(81);
        assert!(receipt(&long).ends_with(&format!("{}...", "a".repeat(80))));
        assert!(receipt("go on \n").ends_with(": go on"));
    }
}
