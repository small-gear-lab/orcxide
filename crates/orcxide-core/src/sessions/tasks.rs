// The task lists of the agents follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/native-chat/input/task-lists/native-chat-task-list.ts
//   src/shared/native-chat/input/task-lists/native-chat-background-task-row.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The task list an agent keeps, and what it left running in the background.

use serde_json::Value;

use super::Reading;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    InProgress,
    Completed,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub content: String,
    pub status: TaskStatus,
    /// How it is said while it is worked on.
    pub active: Option<String>,
    /// The number Claude Code gave it.
    id: Option<String>,
}

impl Task {
    /// A task that nothing but its words and its state are known of.
    pub(super) fn new(content: &str, status: TaskStatus) -> Self {
        Self {
            content: content.to_owned(),
            status,
            active: None,
            id: None,
        }
    }
}

/// The task list as it was after a call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub tasks: Vec<Task>,
    pub explanation: Option<String>,
}

impl Plan {
    #[must_use]
    pub fn completed(&self) -> usize {
        let done = |task: &&Task| task.status == TaskStatus::Completed;
        self.tasks.iter().filter(done).count()
    }
}

impl Background {
    /// Whether this call started it.
    pub(super) fn started_by(&self, call: &str) -> bool {
        self.call == call
    }
}

/// Something the agent started and has not been told the end of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Background {
    /// The call that started it.
    call: String,
    /// What the agent calls it, once it answered.
    pub id: Option<String>,
    /// An agent, and not a command.
    pub agent: bool,
    pub label: String,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn status(said: Option<&str>) -> TaskStatus {
    match said {
        Some("in_progress" | "inProgress") => TaskStatus::InProgress,
        Some("completed" | "done") => TaskStatus::Completed,
        Some("skipped") => TaskStatus::Skipped,
        Some("failed") => TaskStatus::Failed,
        _ => TaskStatus::Pending,
    }
}

/// The list a call writes as a whole: `TodoWrite` of Claude Code, `update_plan` and `update_steps` of Codex.
fn written(name: &str, input: &Value) -> Option<Plan> {
    let (entries, label) = match name {
        "TodoWrite" => ("todos", "content"),
        "update_plan" => ("plan", "step"),
        "update_steps" => ("steps", "title"),
        _ => return None,
    };
    let entries = input.get(entries)?;
    let parsed: Value;
    let entries = if let Some(written) = entries.as_str() {
        parsed = serde_json::from_str(written).ok()?;
        parsed.as_array()?
    } else {
        entries.as_array()?
    };
    let tasks: Vec<Task> = entries
        .iter()
        .filter_map(|entry| {
            Some(Task {
                content: text(entry, label)?.to_owned(),
                status: status(text(entry, "status")),
                active: text(entry, "activeForm").map(str::to_owned),
                id: None,
            })
        })
        .collect();
    if tasks.is_empty() && !entries.is_empty() {
        return None;
    }
    Some(Plan {
        tasks,
        explanation: text(input, "explanation").map(str::to_owned),
    })
}

/// The list and the background work, as the records so far say.
#[derive(Debug, Default)]
pub(super) struct Kept {
    pub plan: Plan,
    /// The `TaskCreate` calls that have not answered with their number.
    created: Vec<(String, usize)>,
    pub background: Vec<Background>,
    /// The repeating prompts it scheduled and has not deleted.
    crons: usize,
    /// It watches something that will wake it.
    monitors: usize,
    /// It asked to be woken later, and nothing has been said to it since.
    pub wake: bool,
}

impl Kept {
    /// Whether something the agent set up is to start a turn by itself, which ending it would lose.
    pub(super) const fn scheduled(&self) -> bool {
        self.crons > 0 || self.monitors > 0 || self.wake
    }

    /// The list after this call, when it changes it.
    fn call(&mut self, id: &str, name: &str, input: &Value) -> Option<Plan> {
        if let Some(plan) = written(name, input) {
            self.plan = plan;
            self.created.clear();
            return Some(self.plan.clone());
        }
        match name {
            // A list of Claude Code that is changed one task at a time.
            "TaskCreate" => {
                self.created.push((id.to_owned(), self.plan.tasks.len()));
                self.plan.tasks.push(Task {
                    content: text(input, "subject")?.to_owned(),
                    status: TaskStatus::Pending,
                    active: text(input, "activeForm").map(str::to_owned),
                    id: None,
                });
                Some(self.plan.clone())
            }
            "TaskUpdate" => {
                let wanted = text(input, "taskId")?;
                let at = self
                    .plan
                    .tasks
                    .iter()
                    .position(|task| task.id.as_deref() == Some(wanted))?;
                if text(input, "status") == Some("deleted") {
                    self.plan.tasks.remove(at);
                } else {
                    let task = &mut self.plan.tasks[at];
                    if let Some(said) = text(input, "status") {
                        task.status = status(Some(said));
                    }
                    if let Some(subject) = text(input, "subject") {
                        subject.clone_into(&mut task.content);
                    }
                    if let Some(active) = text(input, "activeForm") {
                        task.active = Some(active.to_owned());
                    }
                }
                Some(self.plan.clone())
            }
            _ => {
                let agent = matches!(name, "Task" | "Agent");
                if input.get("run_in_background").and_then(Value::as_bool) == Some(true)
                    && (agent || name == "Bash")
                {
                    let label = text(input, "description").or_else(|| text(input, "command"));
                    self.background.push(Background {
                        call: id.to_owned(),
                        id: None,
                        agent,
                        label: label.unwrap_or_default().chars().take(120).collect(),
                    });
                }
                match name {
                    "CronCreate" => self.crons += 1,
                    "CronDelete" => self.crons = self.crons.saturating_sub(1),
                    "Monitor" => self.monitors += 1,
                    "ScheduleWakeup" => self.wake = true,
                    _ => {}
                }
                if name == "TaskStop" {
                    self.monitors = self.monitors.saturating_sub(1);
                }
                if matches!(name, "TaskStop" | "KillShell" | "KillBash") {
                    let stopped = text(input, "task_id").or_else(|| text(input, "shell_id"));
                    self.ended(stopped.unwrap_or_default());
                }
                None
            }
        }
    }

    fn answered(&mut self, call: &str, output: &str, failed: bool) {
        if let Some(at) = self.created.iter().position(|(id, _)| id == call) {
            let (_, task) = self.created.remove(at);
            let number = after(output, "Task #");
            if let Some(task) = self.plan.tasks.get_mut(task) {
                task.id = number;
            }
        }
        if let Some(at) = self.background.iter().position(|one| one.call == call) {
            let one = &mut self.background[at];
            let marker = if one.agent {
                "agentId: "
            } else {
                "running in background with ID: "
            };
            one.id = after(output, marker);
            // What did not start runs nothing.
            if failed || one.id.is_none() {
                self.background.remove(at);
            }
        }
    }

    fn ended(&mut self, id: &str) {
        self.background.retain(|one| one.id.as_deref() != Some(id));
    }

    /// Forget what a note of Claude Code says has ended.
    fn told(&mut self, note: &str) {
        for part in note.split("<task-id>").skip(1) {
            if let Some((id, _)) = part.split_once("</task-id>") {
                self.ended(id.trim());
            }
        }
    }
}

/// The word of letters, digits, `-` and `_` after the marker.
fn after(output: &str, marker: &str) -> Option<String> {
    let (_, rest) = output.split_once(marker)?;
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    (!word.is_empty()).then_some(word)
}

impl Reading {
    /// Keep what a call of a chat says of the tasks, and put the list it leaves on its message.
    pub(super) fn keep_call(&mut self, id: &str, name: &str, input: &Value) {
        if !self.chat {
            return;
        }
        let plan = self.kept.call(id, name, input);
        if let Some(call) = self.messages.last_mut().and_then(|m| m.call.as_mut()) {
            call.plan = plan.map(Box::new);
        }
    }

    pub(super) fn keep_answer(&mut self, id: &str, output: &str, failed: bool) {
        if self.chat {
            self.kept.answered(id, output, failed);
        }
    }

    /// Claude Code tells of the end of background work in records of several kinds.
    pub(super) fn keep_notes(&mut self, line: &Value) {
        if !self.chat || self.kept.background.is_empty() {
            return;
        }
        for place in ["/message/content", "/attachment/prompt", "/content"] {
            let Some(content) = line.pointer(place) else {
                continue;
            };
            let note = super::said(content);
            if note.contains("<task-notification>") {
                self.kept.told(&note);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat_window;
    use super::super::testing::Place;
    use super::TaskStatus;

    fn use_tool(id: &str, name: &str, input: &str) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}]}}}}"#
        )
    }

    fn result(id: &str, text: &str) -> String {
        format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":"{text}"}}]}}}}"#
        )
    }

    #[test]
    fn a_list_changed_one_task_at_a_time_is_kept() {
        let place = Place::new("tasks-claude");
        let lines = [
            use_tool(
                "1",
                "TaskCreate",
                r#"{"subject":"Cut","activeForm":"Cutting"}"#,
            ),
            result("1", "Task #1 created successfully: Cut"),
            use_tool("2", "TaskCreate", r#"{"subject":"Glue"}"#),
            result("2", "Task #2 created successfully: Glue"),
            use_tool("3", "TaskUpdate", r#"{"taskId":"1","status":"completed"}"#),
        ];
        place.write("t.jsonl", &(lines.join("\n") + "\n"));
        let shown = chat_window("claude", &place.path("t.jsonl"), 100);
        let plan = shown.plan.expect("a list");
        assert_eq!(plan.completed(), 1);
        assert_eq!(plan.tasks[1].status, TaskStatus::Pending);
        // Each call carries the list as it left it.
        let first = shown.messages[0]
            .call
            .as_ref()
            .and_then(|c| c.plan.as_ref());
        assert_eq!(first.map(|plan| plan.tasks.len()), Some(1));
    }

    #[test]
    fn what_runs_in_the_background_is_listed_until_it_ends() {
        let place = Place::new("background");
        let lines = [
            use_tool("1", "Bash", r#"{"command":"serve","run_in_background":true}"#),
            result("1", "Command running in background with ID: b1. Output"),
            use_tool("2", "Agent", r#"{"description":"Survey","run_in_background":true}"#),
            result("2", "Async agent launched. agentId: a2 (internal)"),
            r#"{"type":"user","message":{"content":"<task-notification><task-id>b1</task-id><status>completed</status></task-notification>"}}"#.to_owned(),
        ];
        place.write("t.jsonl", &(lines.join("\n") + "\n"));
        let shown = chat_window("claude", &place.path("t.jsonl"), 100);
        let running: Vec<_> = shown.background.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(running, ["Survey"]);
    }

    #[test]
    fn a_plan_of_codex_is_a_list() {
        let place = Place::new("tasks-codex");
        place.write(
            "t.jsonl",
            "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"call_id\":\"c\",\"name\":\"update_plan\",\"arguments\":\"{\\\"explanation\\\":\\\"Why\\\",\\\"plan\\\":[{\\\"step\\\":\\\"Sand\\\",\\\"status\\\":\\\"inProgress\\\"}]}\"}}\n",
        );
        let plan = chat_window("codex", &place.path("t.jsonl"), 100)
            .plan
            .expect("a list");
        assert_eq!(plan.tasks[0].status, TaskStatus::InProgress);
        assert_eq!(plan.explanation.as_deref(), Some("Why"));
    }
}
