// How a turn that ended is told from one that was finished is ported from Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/agent-hook-listener/providers/claude/lifecycle/claude-turn-boundary.ts
//   src/shared/agent-hook-listener/providers/antigravity/antigravity-event-rules.ts
//   src/shared/agent-hook-listener/providers/codex/codex-state.ts
//   src/shared/agent-hook-listener/providers/grok/grok-events.ts
//   src/shared/agent-hook-listener/providers/opencode-family/opencode-family-events.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How a turn ended, when the agent did not finish it, kept beside its status.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The turn failed; `rate_limit` is why, where the agent says it.
    Failure { rate_limit: bool },
    /// The user stopped it.
    Cancellation,
}

impl Outcome {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Failure { rate_limit: false } => "failed",
            Self::Failure { rate_limit: true } => "rate-limited",
            Self::Cancellation => "cancelled",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "failed" => Some(Self::Failure { rate_limit: false }),
            "rate-limited" => Some(Self::Failure { rate_limit: true }),
            "cancelled" => Some(Self::Cancellation),
            _ => None,
        }
    }

    /// What the `event` that ended a turn says of it; None where it says nothing.
    pub fn of_event(event: &str, payload: &Value) -> Option<Self> {
        // A helper's turn is not that of the agent.
        let helper = payload.get("agent_id").and_then(Value::as_str).is_some();
        let interrupted = payload.get("is_interrupt") == Some(&Value::Bool(true));
        // Antigravity says why it stopped.
        let why = ["terminationReason", "termination_reason"]
            .iter()
            .find_map(|field| payload.get(field).and_then(Value::as_str))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if helper {
            None
        } else if interrupted
            || matches!(event, "Interrupt" | "StopCancelled")
            || why == "user_canceled"
        {
            Some(Self::Cancellation)
        } else if why == "error" {
            Some(Self::Failure { rate_limit: false })
        } else if event == "StopFailure" {
            let rate_limit = payload.get("error").and_then(Value::as_str) == Some("rate_limit");
            Some(Self::Failure { rate_limit })
        } else {
            None
        }
    }
}

fn file_of(status: &Path) -> PathBuf {
    status.with_extension("outcome")
}

/// Keep how the turn of the status file ended.
pub fn keep(status: &Path, outcome: Outcome) -> io::Result<()> {
    fs::write(file_of(status), outcome.word())
}

/// Another turn began: what was said of the last one is gone.
pub fn forget(status: &Path) -> io::Result<()> {
    match fs::remove_file(file_of(status)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub fn read(status: &Path) -> Option<Outcome> {
    Outcome::parse(fs::read_to_string(file_of(status)).ok()?.trim())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Outcome;

    #[test]
    fn the_event_that_ends_a_turn_says_how_it_ended() {
        let of = Outcome::of_event;
        assert_eq!(of("Stop", &json!({})), None);
        assert_eq!(
            of("Stop", &json!({"is_interrupt": true})),
            Some(Outcome::Cancellation)
        );
        assert_eq!(of("Interrupt", &json!({})), Some(Outcome::Cancellation));
        assert_eq!(of("StopCancelled", &json!({})), Some(Outcome::Cancellation));
        assert_eq!(
            of("StopFailure", &json!({"error": "rate_limit"})),
            Some(Outcome::Failure { rate_limit: true })
        );
        assert_eq!(
            of("StopFailure", &json!({"error": "billing_error"})),
            Some(Outcome::Failure { rate_limit: false })
        );
        assert_eq!(
            of("Stop", &json!({"terminationReason": "USER_CANCELED"})),
            Some(Outcome::Cancellation)
        );
        // That of a subagent ends no turn of the agent.
        assert_eq!(of("StopFailure", &json!({"agent_id": "a"})), None);
        for outcome in [
            Outcome::Cancellation,
            Outcome::Failure { rate_limit: true },
            Outcome::Failure { rate_limit: false },
        ] {
            assert_eq!(Outcome::parse(outcome.word()), Some(outcome));
        }
    }
}
