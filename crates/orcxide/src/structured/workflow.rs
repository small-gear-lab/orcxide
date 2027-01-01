// The progress of a Workflow run follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/claude/child-work/claude-workflow-progress.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The phases and agents of a run of the Workflow tool of Claude Code, from the progress that it says of the task.
//! The field is not documented: every part of it is read with care.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most phases and agents that are kept of a run.
const MOST: usize = 200;
const TEXT: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Queued,
    Running,
    Done,
    Failed,
    /// Had not ended when its run did.
    Stopped,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    pub index: u64,
    pub label: String,
    pub phase: Option<u64>,
    pub state: State,
    /// The tool it uses now.
    pub tool: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workflow {
    /// The name that Claude Code has for the task.
    pub task: String,
    pub name: String,
    /// The titles of the phases, by their numbers.
    pub phases: Vec<(u64, String)>,
    pub agents: Vec<Agent>,
    /// How the run ended: `None` while it runs, then whether it failed.
    pub failed: Option<bool>,
}

fn short(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(TEXT).collect())
}

impl Workflow {
    /// Take a whole snapshot of `workflow_progress`; a frame without one leaves what stands.
    pub fn take(&mut self, progress: &Value) {
        let Some(entries) = progress.as_array() else {
            return;
        };
        let mut phases = std::collections::BTreeMap::<u64, String>::new();
        let mut agents = std::collections::BTreeMap::<u64, Agent>::new();
        for entry in entries {
            let Some(index) = entry["index"].as_u64() else {
                continue;
            };
            if entry["type"] == "workflow_phase" {
                let title = phases.entry(index).or_default();
                if title.is_empty() {
                    *title = short(&entry["title"]).unwrap_or_default();
                }
                continue;
            }
            let Some(label) = short(&entry["label"]) else {
                continue;
            };
            if entry["type"] != "workflow_agent" {
                continue;
            }
            // A title can arrive after the agents that first named the phase.
            let phase = entry["phaseIndex"].as_u64();
            if let Some(phase) = phase {
                let title = phases.entry(phase).or_default();
                if title.is_empty() {
                    *title = short(&entry["phaseTitle"]).unwrap_or_default();
                }
            }
            // An error outranks a missing start, and `start` without one is queued.
            let state = match entry["state"].as_str() {
                Some("done") => State::Done,
                Some("error") => State::Failed,
                Some("progress") => State::Running,
                Some("start") if !entry["startedAt"].is_null() => State::Running,
                _ => State::Queued,
            };
            let agent = Agent {
                index,
                label,
                phase,
                state,
                tool: (state == State::Running)
                    .then(|| short(&entry["lastToolName"]))
                    .flatten(),
                error: (state == State::Failed)
                    .then(|| short(&entry["error"]))
                    .flatten(),
            };
            agents.insert(index, agent);
        }
        if phases.is_empty() && agents.is_empty() {
            return;
        }
        self.phases = phases.into_iter().take(MOST).collect();
        self.agents = agents.into_values().take(MOST).collect();
    }

    /// The run ended: what had not ended was stopped.
    pub fn over(&mut self, failed: bool) {
        self.failed = Some(failed);
        for agent in &mut self.agents {
            if matches!(agent.state, State::Queued | State::Running) {
                agent.state = State::Stopped;
                agent.tool = None;
            }
        }
    }

    /// The agents of the phase `phase`, or of no listed phase.
    pub fn agents_of(&self, phase: Option<u64>) -> impl Iterator<Item = &Agent> {
        let listed = move |number| self.phases.iter().any(|(index, _)| *index == number);
        self.agents
            .iter()
            .filter(move |agent| agent.phase.filter(|number| listed(*number)) == phase)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_snapshot_of_a_run_is_read_and_its_end_stops_what_runs() {
        let mut run = Workflow::default();
        run.take(&json!([
            {"type": "workflow_agent", "index": 0, "label": "read", "phaseIndex": 1,
             "phaseTitle": "Look", "state": "done"},
            {"type": "workflow_agent", "index": 1, "label": "write", "phaseIndex": 1,
             "state": "progress", "lastToolName": "Bash"},
            {"type": "workflow_agent", "index": 2, "label": "check", "state": "start"},
            {"type": "workflow_phase", "index": 1, "title": "Look again"},
            {"type": "else", "index": 9, "label": "no"},
            "junk",
        ]));
        assert_eq!(run.phases, [(1, "Look".to_owned())]);
        let states: Vec<_> = run.agents.iter().map(|a| a.state).collect();
        assert_eq!(states, [State::Done, State::Running, State::Queued]);
        assert_eq!(run.agents_of(Some(1)).count(), 2);
        assert_eq!(run.agents_of(None).count(), 1);
        // A frame without a snapshot leaves what stands.
        run.take(&Value::Null);
        assert_eq!(run.agents.len(), 3);
        run.over(false);
        let states: Vec<_> = run.agents.iter().map(|a| a.state).collect();
        assert_eq!(states, [State::Done, State::Stopped, State::Stopped]);
    }
}
