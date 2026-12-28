//! The record that orcxide keeps of a chat it drives over the Agent Client Protocol: the protocol has no file of its
//! own that could be read. One JSON object on each line.

use std::path::Path;

use serde_json::Value;

use super::tasks::Task;
use super::{Aside, Context, Plan, Reading, TaskStatus, each_line};

/// What has come of a text so far, in pieces.
#[derive(Default)]
struct Said {
    role: String,
    text: String,
    at: Option<i64>,
}

impl Said {
    fn tell(&mut self, reading: &mut Reading) {
        if !self.text.is_empty() {
            reading.at = self.at;
            if self.role == "thought" {
                reading.aside(Aside::Reasoning, &self.text);
            } else {
                reading.hear("assistant", &self.text);
            }
            self.text.clear();
        }
    }
}

pub(super) fn read(file: &Path, reading: &mut Reading) -> Option<()> {
    let mut said = Said::default();
    each_line(file, |record| {
        let text = |name| record.get(name).and_then(Value::as_str).unwrap_or_default();
        let at = record.get("at").and_then(Value::as_i64);
        if text("type") == "chunk" {
            if said.role != text("role") {
                said.tell(reading);
                text("role").clone_into(&mut said.role);
            }
            if said.text.is_empty() {
                said.at = at;
            }
            said.text.push_str(text("text"));
            return;
        }
        // What is only about the conversation does not end a text that is still coming.
        match text("type") {
            "model" => {
                reading.model = Some(text("id").to_owned());
                return;
            }
            "usage" => {
                let number = |name| record.get(name).and_then(Value::as_u64);
                if let (Some(used), Some(window @ 1..)) = (number("used"), number("size")) {
                    reading.context = Some(Context {
                        used,
                        window,
                        assumed: false,
                    });
                }
                return;
            }
            "plan" => {
                reading.kept.plan = plan(&record);
                return;
            }
            _ => {}
        }
        said.tell(reading);
        reading.at = at;
        match text("type") {
            "user" => reading.hear_typed(text("text")),
            "call" => {
                let input = record.get("input").unwrap_or(&Value::Null);
                reading.told_call(text("id"), text("name"), input);
            }
            "result" => {
                let failed = record.get("failed") == Some(&Value::Bool(true));
                reading.answered(text("id"), text("output"), failed);
            }
            "interrupted" => reading.aside(Aside::Interrupted, ""),
            "error" => reading.aside(Aside::Error, text("text")),
            _ => {}
        }
    })?;
    said.tell(reading);
    Some(())
}

fn plan(record: &Value) -> Plan {
    let entries = record.get("entries").and_then(Value::as_array);
    let tasks = entries.into_iter().flatten().filter_map(|entry| {
        let status = match entry.get("status").and_then(Value::as_str) {
            Some("completed") => TaskStatus::Completed,
            Some("in_progress") => TaskStatus::InProgress,
            _ => TaskStatus::Pending,
        };
        Some(Task::new(entry.get("content")?.as_str()?, status))
    });
    Plan {
        tasks: tasks.collect(),
        explanation: None,
    }
}

impl Reading {
    /// What the user wrote, whatever it starts with: nothing else puts words into this record.
    fn hear_typed(&mut self, text: &str) {
        if text.starts_with('<') {
            self.hear("user", &format!("\u{200b}{text}"));
        } else {
            self.hear("user", text);
        }
    }

    /// A call, or more of one that was told before.
    fn told_call(&mut self, id: &str, name: &str, input: &Value) {
        let known = self
            .messages
            .iter()
            .rposition(|m| m.call.as_ref().is_some_and(|call| call.id == id));
        self.detailed(Some(id), name, input);
        if let Some(at) = known
            && let Some(mut told) = self.messages.pop()
        {
            let old = &mut self.messages[at];
            if let (Some(call), Some(before)) = (&mut told.call, &old.call) {
                call.output.clone_from(&before.output);
                call.output_bytes = before.output_bytes;
                call.failed = before.failed;
            }
            told.at = old.at;
            *old = told;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Place;
    use super::super::{Aside, TaskStatus, chat_window};

    #[test]
    fn a_record_of_a_chat_is_read_with_its_pieces_joined() {
        let place = Place::new("journal");
        place.write(
            "j.jsonl",
            concat!(
                r#"{"type":"user","text":"<b> mend","at":5}"#,
                "\n",
                r#"{"type":"chunk","role":"thought","text":"Lo"}"#,
                "\n",
                r#"{"type":"chunk","role":"thought","text":"ok"}"#,
                "\n",
                r#"{"type":"call","id":"1","name":"Read","input":{}}"#,
                "\n",
                r#"{"type":"call","id":"1","name":"Bash","input":{"command":"ls"}}"#,
                "\n",
                r#"{"type":"result","id":"1","output":"a.rs","failed":false}"#,
                "\n",
                r#"{"type":"chunk","role":"assistant","text":"Do"}"#,
                "\n",
                r#"{"type":"usage","used":5,"size":10}"#,
                "\n",
                r#"{"type":"chunk","role":"assistant","text":"ne"}"#,
                "\n",
                r#"{"type":"plan","entries":[{"content":"Mend","status":"completed"}]}"#,
                "\n",
                r#"{"type":"interrupted"}"#,
                "\n",
                r#"{"type":"error","text":"no"}"#,
                "\n",
            ),
        );
        let shown = chat_window("acp", &place.path("j.jsonl"), 50);
        let texts: Vec<&str> = shown.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            texts,
            ["\u{200b}<b> mend", "Look", "Bash ls", "Done", "", "no"]
        );
        assert_eq!(shown.messages[0].at, Some(5));
        assert_eq!(shown.messages[1].aside, Some(Aside::Reasoning));
        let call = shown.messages[2].call.as_ref().expect("call");
        assert_eq!(call.output.as_deref(), Some("a.rs"));
        assert_eq!(shown.context.map(crate::Context::percentage), Some(50));
        assert_eq!(
            shown.plan.expect("plan").tasks[0].status,
            TaskStatus::Completed
        );
        assert_eq!(shown.messages[4].aside, Some(Aside::Interrupted));
    }
}
