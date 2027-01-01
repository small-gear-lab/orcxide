// The goal of a conversation follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/shared/agent-session/thread-goals/agent-session-thread-goal.ts
//   src/shared/agent-session/thread-goals/agent-session-goal-check-display.ts
//   src/main/codex/structured/journal/codex-goal-journal-rows.ts
//   src/main/claude/structured/journal/claude-thread-goal.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The goal that a structured chat pursues: Codex keeps one for its thread, and Claude Code reports its own `/goal`.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::trf;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Goal {
    pub objective: String,
    /// `active`, `paused`, `blocked`, `usageLimited`, `budgetLimited` or `complete`, as Codex names them.
    pub status: String,
    /// The time spent on it, as it was said when `at` was.
    pub seconds: u64,
    /// When that was, in seconds since 1970.
    pub at: u64,
    /// The checks of Claude Code that did not find it met, and what the last one said.
    pub checks: u32,
    pub last_check: Option<String>,
    /// Only the agent's own `/goal` changes it: it can be cleared, and not paused.
    pub own: bool,
}

/// What the buttons of the goal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Clear,
    Pause,
    Resume,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl Goal {
    /// The goal of a notification or an answer of Codex.
    pub fn of_codex(goal: &Value) -> Option<Self> {
        let status = goal["status"].as_str()?;
        Some(Self {
            objective: goal["objective"].as_str()?.to_owned(),
            status: status.to_owned(),
            seconds: goal["timeUsedSeconds"].as_u64().unwrap_or_default(),
            at: now(),
            ..Self::default()
        })
    }

    /// The time spent on it: it grows only while a turn of an active goal runs.
    pub fn elapsed(&self, now: u64, turn_since: Option<u64>) -> u64 {
        match turn_since {
            Some(since) if self.status == "active" => {
                self.seconds + now.saturating_sub(since.max(self.at))
            }
            _ => self.seconds,
        }
    }

    /// `1h 2m`, `3m 4s` or `5s`.
    pub fn time(seconds: u64) -> String {
        let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
        if hours > 0 {
            format!("{hours}h {minutes}m")
        } else if minutes > 0 {
            format!("{minutes}m {}s", seconds % 60)
        } else {
            format!("{seconds}s")
        }
    }

    /// What the change of Codex is said as in the conversation.
    pub fn said(&self) -> String {
        let words = match &*self.status {
            "active" => "Goal set: {}",
            "paused" => "Goal paused: {}",
            "blocked" => "Goal blocked: {}",
            "complete" => "Goal complete: {}",
            "usageLimited" => "Goal stopped — usage limit: {}",
            "budgetLimited" => "Goal stopped — token budget spent: {}",
            _ => "Goal updated: {}",
        };
        trf(words, &[&self.objective])
    }
}

/// What a reply that Claude Code made itself says of its goal.
#[derive(Debug, PartialEq, Eq)]
pub enum Report<'a> {
    Set(&'a str),
    Cleared,
}

pub fn claude_report(text: &str) -> Option<Report<'_>> {
    let text = text.trim();
    if let Some(objective) = text.strip_prefix("Goal set: ") {
        let objective = objective.trim();
        return (!objective.is_empty()).then_some(Report::Set(objective));
    }
    if text.starts_with("Goal cleared") || text.starts_with("No goal set") {
        return Some(Report::Cleared);
    }
    // `Goal active: ship it (2 turns)`.
    let (objective, count) = text.strip_prefix("Goal active: ")?.rsplit_once(" (")?;
    let count = count.strip_suffix(')')?;
    let turns = count
        .strip_suffix(" turns")
        .or_else(|| count.strip_suffix(" turn"));
    (count == "not yet evaluated" || turns.is_some_and(|n| n.parse::<u64>().is_ok()))
        .then_some(Report::Set(objective))
}

/// Why the check of the goal `objective` by its stop hook did not let the turn end.
pub fn claude_check<'a>(text: &'a str, objective: &str) -> Option<&'a str> {
    let head = "Stop hook feedback:\n[";
    let rest = text.strip_prefix(head)?;
    let shortened: String = objective.chars().take(500).collect();
    let rest = rest.strip_prefix(objective).or_else(|| {
        let rest = rest.strip_prefix(shortened.as_str())?;
        rest.split_once(" chars]").map(|(_, rest)| rest)
    })?;
    let reason = rest.strip_prefix("]: ")?.trim();
    // Another stop hook's feedback came along: this is not the check of the goal alone.
    let mixed = reason
        .split('\n')
        .skip(1)
        .any(|line| line.starts_with('[') && line.contains("]: "));
    (!reason.is_empty() && !mixed).then_some(reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_the_agents_say_of_a_goal_is_read() {
        let goal = Goal::of_codex(&json!({
            "objective": "ship it", "status": "active", "timeUsedSeconds": 65,
        }))
        .expect("a goal");
        assert_eq!(goal.said(), "Goal set: ship it");
        assert_eq!(goal.elapsed(goal.at + 5, Some(goal.at)), 70);
        assert_eq!(goal.elapsed(goal.at + 5, None), 65);
        assert_eq!(Goal::time(3725), "1h 2m");
        assert_eq!(Goal::time(65), "1m 5s");
        assert_eq!(claude_report("Goal set: a b "), Some(Report::Set("a b")));
        assert_eq!(claude_report("Goal cleared: x"), Some(Report::Cleared));
        assert_eq!(
            claude_report("Goal active: a (b) (2 turns)"),
            Some(Report::Set("a (b)"))
        );
        assert_eq!(claude_report("Done."), None);
        assert_eq!(
            claude_check("Stop hook feedback:\n[a b]: not yet", "a b"),
            Some("not yet")
        );
        assert_eq!(claude_check("Stop hook feedback:\n[other]: x", "a b"), None);
    }
}
