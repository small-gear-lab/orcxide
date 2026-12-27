// What the records of these agents mean to a chat is ported from Orca (https://github.com/stablyai/orca),
// commit 7873f6ff7468:
//   src/main/native-chat/transcript-decoding/transcript-line-decoders-grok.ts
//   src/main/native-chat/transcript-decoding/transcript-line-decoders-muse.ts
//   src/main/native-chat/transcript-decoding/transcript-line-decoders-omp.ts
//   src/main/native-chat/transcript-history/opencode/transcript-opencode-part-blocks.ts
//   src/main/native-chat/transcript-history/opencode/transcript-opencode2-sqlite.ts
//   src/shared/native-chat/native-chat-agent-support.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a chat shows of the conversations of Grok, Muse, OMP and `OpenCode`: what was said, the reasoning, the calls
//! of tools with what came of them, and what happened in between. The history of past sessions reads only what was
//! said; see the other modules.

use std::path::Path;

use serde_json::{Value, json};

use super::{Aside, Reading, each_line, said};

/// The agent whose way of keeping a conversation `agent` has, when a chat can show it.
#[must_use]
pub fn chat_transcript(agent: &str) -> Option<&'static str> {
    Some(match agent.split(':').next()? {
        "claude" | "openclaude" => "claude",
        "codex" => "codex",
        "grok" => "grok",
        "muse" => "muse",
        "omp" => "omp",
        "opencode" | "opencode2" | "zcode" => "opencode",
        _ => return None,
    })
}

/// Read `file` for a chat of `agent`, when the history of past sessions does not read all of it.
pub(super) fn read(agent: &str, file: &Path, reading: &mut Reading) -> Option<()> {
    match agent {
        "grok" => {
            // The sessions of its own are named by their summary, which the history lists.
            let history = if file.extension().is_some_and(|e| e == "json") {
                file.with_file_name("chat_history.jsonl")
            } else {
                file.to_owned()
            };
            each_line(&history, |line| {
                reading.at = time(line.get("timestamp"));
                reading.grok_line(&line);
            })
        }
        "muse" => each_line(file, |line| reading.muse_line(&line)),
        "omp" => each_line(file, |line| {
            reading.at = time(line.get("timestamp"));
            reading.omp_line(&line);
        }),
        _ => None,
    }
}

/// A time as RFC 3339, or in seconds, milliseconds or microseconds.
fn time(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(text) = value.as_str() {
        return Some(text.parse::<jiff::Timestamp>().ok()?.as_second());
    }
    let number = value.as_i64()?;
    Some(match number {
        100_000_000_000_000.. => number / 1_000_000,
        100_000_000_000.. => number / 1000,
        _ => number,
    })
}

/// The first of these fields that is a text with something in it.
fn text<'a>(value: &'a Value, fields: &[&str]) -> Option<&'a str> {
    fields
        .iter()
        .find_map(|field| value.get(field)?.as_str().filter(|t| !t.trim().is_empty()))
}

/// The input of a call, which some write as JSON inside a string.
fn parsed(input: &Value) -> Value {
    input
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_else(|| input.clone())
}

/// What a tool printed: a string, a list of parts, or else the value written out.
fn output(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(_) | Value::Array(_) => said(value),
        other => other.to_string(),
    }
}

impl Reading {
    /// A call, with an id made up when the agent gives none.
    fn tool(&mut self, id: Option<&str>, name: &str, input: &Value) {
        let made;
        let id = if let Some(id) = id.filter(|id| !id.is_empty()) {
            id
        } else {
            self.calls_made += 1;
            made = format!("call-{}", self.calls_made);
            &made
        };
        self.detailed(Some(id), name, input);
    }

    /// What came of the call with this id, or of the first one that has no answer yet when the agent gives none.
    fn result(&mut self, id: Option<&str>, output: &str, failed: bool) {
        let id = id.map(str::to_owned).or_else(|| {
            self.messages
                .iter()
                .filter_map(|message| message.call.as_ref())
                .find(|call| call.output.is_none())
                .map(|call| call.id.clone())
        });
        if let Some(id) = id {
            self.answered(&id, output, failed);
        }
    }

    fn thought(&mut self, thought: &str) {
        if !thought.trim().is_empty() {
            self.aside(Aside::Reasoning, thought);
        }
    }

    fn grok_line(&mut self, record: &Value) {
        // The rows of the hosts have a role and keep the content under `message`.
        let hosted = record.get("type").is_none();
        let message = hosted.then(|| record.get("message")).flatten();
        let role = message.and_then(|_| text(record, &["role"]));
        let kind =
            text(record, &["type"]).or_else(|| role.filter(|r| matches!(*r, "user" | "assistant")));
        let body = message.unwrap_or(record);
        let content = body.get("content").unwrap_or(&Value::Null);
        match kind {
            Some(role @ ("user" | "assistant")) => {
                let words = said(content);
                if role == "user" {
                    let made = text(record, &["synthetic_reason"]).is_some();
                    if made || super::chats::is_bootstrap(&words) {
                        return;
                    }
                }
                let words = super::chats::query(&words);
                self.hear(role, words);
                let calls = body.get("tool_calls").and_then(Value::as_array);
                for call in calls.into_iter().flatten() {
                    let name = text(call, &["name", "tool"]).unwrap_or("tool");
                    let input = ["arguments", "input", "args"]
                        .iter()
                        .find_map(|field| call.get(field))
                        .map_or(Value::Null, parsed);
                    self.tool(text(call, &["id", "call_id"]), name, &input);
                }
            }
            Some("reasoning") => {
                let thought = text(record, &["text"]).map(str::to_owned).or_else(|| {
                    let summary = record.get("summary")?;
                    summary.as_str().map(str::to_owned).or_else(|| {
                        let parts = summary.as_array()?.iter();
                        let parts = parts.filter_map(|p| text(p, &["text", "summary_text"]));
                        Some(parts.collect::<Vec<_>>().join("\n"))
                    })
                });
                let thought = thought.or_else(|| {
                    let content = record.get("content")?;
                    text(content, &["text"]).map(str::to_owned)
                });
                self.thought(&thought.unwrap_or_default());
            }
            Some("backend_tool_call" | "tool_call") => {
                let name = record
                    .get("kind")
                    .and_then(|kind| text(kind, &["tool_type"]))
                    .or_else(|| text(record, &["name", "tool"]))
                    .unwrap_or("tool");
                let input = ["kind", "arguments", "input"]
                    .iter()
                    .find_map(|field| record.get(field))
                    .map_or(Value::Null, parsed);
                self.tool(text(record, &["tool_call_id", "call_id"]), name, &input);
            }
            Some("tool_result") => {
                let printed = ["content", "output", "result"]
                    .iter()
                    .find_map(|field| record.get(field))
                    .map_or_else(String::new, output);
                let failed = ["is_error", "isError"]
                    .iter()
                    .any(|field| record.get(field) == Some(&Value::Bool(true)));
                self.result(text(record, &["tool_call_id", "call_id"]), &printed, failed);
            }
            _ => {}
        }
    }

    fn muse_line(&mut self, record: &Value) {
        // Several records may be packed into one.
        if record.get("payload").is_none()
            && let Some(children) = record.get("children").and_then(Value::as_array)
        {
            for child in children {
                let inner = child.get("record_json").and_then(Value::as_str);
                if let Some(inner) = inner.and_then(|text| serde_json::from_str(text).ok()) {
                    self.muse_record(&inner);
                }
            }
            return;
        }
        self.muse_record(record);
    }

    fn muse_record(&mut self, record: &Value) {
        let Some(payload) = record.get("payload") else {
            return;
        };
        self.at = time(record.get("recorded_at"));
        if text(record, &["payload_type"]) == Some("runtime.user_intent.accepted") {
            let blocks = payload.get("refill_blocks").and_then(Value::as_array);
            let words: Vec<&str> = blocks
                .into_iter()
                .flatten()
                .filter_map(|block| text(block, &["text"]))
                .collect();
            self.hear("user", &words.join("\n"));
            return;
        }
        let run = text(payload, &["kind"]) == Some("run");
        let Some(event) = payload.get("event").filter(|_| run) else {
            return;
        };
        let list = |name| event.get(name).and_then(Value::as_array).into_iter();
        match text(event, &["kind"]) {
            Some("assistant_message_committed") => {
                self.hear("assistant", text(event, &["text"]).unwrap_or_default());
            }
            Some("assistant_tool_calls_committed") => {
                for call in list("tool_calls").flatten() {
                    let name = text(call, &["name"]).unwrap_or("tool");
                    let input = call.get("args").map_or(Value::Null, parsed);
                    self.tool(text(call, &["call_id"]), name, &input);
                }
            }
            Some("tool_result_batch_committed") => {
                for result in list("results").flatten() {
                    let (printed, failed) = muse_result(text(result, &["text"]).unwrap_or(""));
                    self.result(text(result, &["tool_call_id"]), &printed, failed);
                }
            }
            Some("terminal") => match text(event, &["terminal"]) {
                Some("cancelled") => self.aside(Aside::Interrupted, ""),
                // The log records an error of the API only as why the run failed.
                Some("failed") => {
                    if let Some(reason) = text(event, &["reason"]) {
                        self.aside(Aside::Error, reason);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn omp_line(&mut self, record: &Value) {
        match text(record, &["type"]) {
            Some("compaction") => self.aside(Aside::Compaction, ""),
            Some("custom_message") => {
                if record.get("display") == Some(&Value::Bool(true)) {
                    let words = record.get("content").map_or_else(String::new, said);
                    self.hear("assistant", &words);
                }
            }
            Some("message") => {
                if let Some(message) = record.get("message") {
                    self.omp_message(message);
                }
            }
            _ => {}
        }
    }

    fn omp_message(&mut self, message: &Value) {
        let content = message.get("content").unwrap_or(&Value::Null);
        match text(message, &["role"]) {
            Some("toolResult") => {
                let failed = message.get("isError") == Some(&Value::Bool(true));
                self.result(text(message, &["toolCallId"]), &output(content), failed);
            }
            // What the user ran in its terminal.
            Some(role @ ("bashExecution" | "pythonExecution")) => {
                let (name, field) = if role == "bashExecution" {
                    ("bash", "command")
                } else {
                    ("python", "code")
                };
                let source = message
                    .get(field)
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.tool(None, name, &json!({ "command": source }));
                let printed = message.get("output").and_then(Value::as_str);
                let failed = message.get("cancelled") == Some(&Value::Bool(true))
                    || message
                        .get("exitCode")
                        .and_then(Value::as_i64)
                        .is_some_and(|c| c != 0);
                self.result(None, printed.unwrap_or_default(), failed);
            }
            Some("fileMention") => {
                let files = message.get("files").and_then(Value::as_array);
                let named: Vec<String> = files
                    .into_iter()
                    .flatten()
                    .filter_map(|file| text(file, &["path"]))
                    .map(|path| format!("@{path}"))
                    .collect();
                self.hear("user", &named.join("\n"));
            }
            Some(role @ ("user" | "assistant")) => {
                if let Some(words) = content.as_str() {
                    self.hear(role, words);
                    return;
                }
                let parts = content.as_array().map_or(&[][..], Vec::as_slice);
                for part in parts {
                    match text(part, &["type"]) {
                        Some("text") => self.hear(role, text(part, &["text"]).unwrap_or("")),
                        Some("thinking") => {
                            self.thought(text(part, &["thinking", "text"]).unwrap_or(""));
                        }
                        Some("toolCall") => {
                            let name = text(part, &["name"]).unwrap_or("tool");
                            let input = part.get("arguments").unwrap_or(&Value::Null);
                            self.tool(text(part, &["id"]), name, input);
                        }
                        _ => {}
                    }
                }
                if parts.is_empty() && text(message, &["stopReason"]) == Some("aborted") {
                    self.aside(Aside::Interrupted, "");
                }
            }
            _ => {}
        }
    }

    /// One part of a message of `OpenCode`, of either of its releases.
    pub(super) fn opencode_part(&mut self, role: &str, part: &Value) {
        match text(part, &["type"]) {
            Some("text") if part.get("synthetic") != Some(&Value::Bool(true)) => {
                self.hear(role, text(part, &["text"]).unwrap_or(""));
            }
            Some("reasoning") => self.thought(text(part, &["text"]).unwrap_or("")),
            Some("tool") => {
                let id = text(part, &["callID", "id"]);
                let name = text(part, &["tool", "name"]).unwrap_or("tool");
                let state = part.get("state").unwrap_or(&Value::Null);
                self.tool(id, name, state.get("input").unwrap_or(&Value::Null));
                let error = state.get("error").filter(|e| !e.is_null()).map(|error| {
                    error
                        .as_str()
                        .or_else(|| text(error, &["message"]))
                        .map_or_else(|| error.to_string(), str::to_owned)
                });
                // `OpenCode` 2 keeps what a tool printed as parts of its content.
                let printed = state
                    .get("output")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| state.get("content").map(said).filter(|c| !c.is_empty()));
                let status = text(state, &["status"]);
                let failed = error.is_some();
                if printed.is_some() || failed || status == Some("completed") {
                    self.result(id, &printed.or(error).unwrap_or_default(), failed);
                }
            }
            Some("patch") => {
                let input = json!({ "files": part.get("files") });
                self.tool(None, "patch", &input);
                self.result(None, "", false);
            }
            _ => {}
        }
    }
}

/// What a result of a tool of Muse printed, and whether it failed. A command's is in an envelope.
fn muse_result(printed: &str) -> (String, bool) {
    let shell: Value = serde_json::from_str(printed).unwrap_or_default();
    let ended = shell.get("terminal_status").and_then(Value::as_str);
    let running = shell.get("execution_state").and_then(Value::as_str);
    if let Some(output) = shell.get("output").and_then(Value::as_str)
        && (ended.is_some() || running.is_some())
    {
        return (output.to_owned(), ended.is_some_and(|e| e != "completed"));
    }
    // A call that never ran says so only in words.
    let failed = [
        "tool failed: ",
        "tool denied: ",
        "tool unavailable: ",
        "tool cancelled",
    ]
    .iter()
    .any(|start| printed.starts_with(start));
    (printed.to_owned(), failed)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::super::testing::Place;
    use super::super::{Aside, Message, chat_window, session_file_of};

    /// What each message of a chat is, in a few words.
    fn brief(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .map(|message| match (&message.call, &message.aside) {
                (Some(call), _) => format!(
                    "{} {} -> {}{}",
                    call.name,
                    call.command.as_deref().unwrap_or(""),
                    call.output.as_deref().unwrap_or("?"),
                    if call.failed { " (failed)" } else { "" }
                ),
                (None, Some(aside)) => format!("{aside:?} {}", message.text),
                (None, None) => format!(
                    "{} {}",
                    if message.from_user { ">" } else { "<" },
                    message.text
                ),
            })
            .collect()
    }

    /// The chat of the session `id` of `agent` under the directory of a test.
    fn chat(place: &Place, agent: &str, id: &str) -> Vec<String> {
        let file = session_file_of(&place.roots(), agent, id).expect("a session");
        brief(&chat_window(agent, &file, 100).messages)
    }

    #[test]
    fn a_chat_of_grok_shows_its_calls_and_reasoning() {
        let place = Place::new("chat-grok");
        place.write(
            "grok/sessions/g/s-1/summary.json",
            r#"{"info":{"id":"s-1"}}"#,
        );
        place.write(
            "grok/sessions/g/s-1/chat_history.jsonl",
            concat!(
                r#"{"type":"user","content":"<user_info>linux</user_info>"}"#,
                "\n",
                r#"{"type":"user","synthetic_reason":"reminder","content":"put in"}"#,
                "\n",
                r#"{"type":"user","content":[{"type":"text","text":"<user_query>\nRivet\n</user_query>"}]}"#,
                "\n",
                r#"{"type":"reasoning","summary":[{"text":"Weigh it"}]}"#,
                "\n",
                r#"{"type":"assistant","content":"","tool_calls":[{"name":"run","arguments":"{\"command\":\"ls\"}"}]}"#,
                "\n",
                r#"{"type":"tool_result","content":"a.rs","is_error":true}"#,
                "\n",
                r#"{"type":"assistant","content":"Riveted"}"#,
                "\n",
            ),
        );
        assert_eq!(
            chat(&place, "grok", "s-1"),
            [
                "> Rivet",
                "Reasoning Weigh it",
                "run ls -> a.rs (failed)",
                "< Riveted"
            ]
        );
    }

    #[test]
    fn a_chat_of_muse_and_of_omp_shows_their_calls_and_how_a_turn_ended() {
        let place = Place::new("chat-muse-omp");
        place.write(
            "muse/2026/01/02/m-1/session.jsonl",
            concat!(
                r#"{"payload_type":"runtime.user_intent.accepted","payload":{"refill_blocks":[{"text":"Drill"}]}}"#,
                "\n",
                r#"{"payload":{"kind":"run","event":{"kind":"assistant_tool_calls_committed","tool_calls":[{"call_id":"c","name":"bash","args":"{\"command\":\"make\"}"}]}}}"#,
                "\n",
                r#"{"payload":{"kind":"run","event":{"kind":"tool_result_batch_committed","results":[{"tool_call_id":"c","text":"{\"output\":\"built\",\"terminal_status\":\"completed\"}"}]}}}"#,
                "\n",
                r#"{"payload":{"kind":"run","event":{"kind":"terminal","terminal":"cancelled"}}}"#,
                "\n",
            ),
        );
        assert_eq!(
            chat(&place, "muse", "m-1"),
            ["> Drill", "bash make -> built", "Interrupted "]
        );
        place.write(
            "omp/bucket/1_o-1.jsonl",
            concat!(
                r#"{"type":"session","id":"o-1","cwd":"/d"}"#,
                "\n",
                r#"{"type":"message","message":{"role":"user","content":"Dive"}}"#,
                "\n",
                r#"{"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":"Deep"},{"type":"toolCall","id":"t","name":"read","arguments":{}}]}}"#,
                "\n",
                r#"{"type":"message","message":{"role":"toolResult","toolCallId":"t","content":[{"type":"text","text":"pearl"}]}}"#,
                "\n",
                r#"{"type":"message","message":{"role":"bashExecution","command":"pwd","output":"/d","exitCode":1}}"#,
                "\n",
                r#"{"type":"compaction"}"#,
                "\n",
            ),
        );
        assert_eq!(
            chat(&place, "omp", "o-1"),
            [
                "> Dive",
                "Reasoning Deep",
                "read  -> pearl",
                "bash pwd -> /d (failed)",
                "Compaction "
            ]
        );
    }

    #[test]
    fn a_chat_of_opencode_shows_the_parts_of_its_database() {
        let place = Place::new("chat-opencode");
        place.write("opencode/opencode.db", "");
        let db = Connection::open(place.path("opencode/opencode.db")).expect("database");
        db.execute_batch(
            "CREATE TABLE session (id TEXT, title TEXT, directory TEXT, time_created INTEGER,
                time_updated INTEGER, parent_id TEXT, time_archived INTEGER);
            CREATE TABLE message (id TEXT, session_id TEXT, data TEXT, time_created INTEGER);
            CREATE TABLE part (message_id TEXT, data TEXT, time_created INTEGER);
            INSERT INTO session VALUES ('ses_1', 'Looms', '/o', 1000, 2000, NULL, NULL);
            INSERT INTO message VALUES ('m1', 'ses_1', '{\"role\":\"user\"}', 1),
                ('m2', 'ses_1', '{\"role\":\"assistant\"}', 2);
            INSERT INTO part VALUES ('m1', '{\"type\":\"text\",\"text\":\"Weave\"}', 1),
                ('m2', '{\"type\":\"reasoning\",\"text\":\"Warp\"}', 2),
                ('m2', '{\"type\":\"tool\",\"tool\":\"edit\",\"callID\":\"e\",\"state\":{\"status\":\"completed\",\"input\":{\"filePath\":\"a\",\"oldString\":\"x\",\"newString\":\"y\"},\"output\":\"ok\"}}', 3),
                ('m2', '{\"type\":\"text\",\"text\":\"Woven\"}', 4);",
        )
        .expect("rows");
        let file = session_file_of(&place.roots(), "opencode", "ses_1").expect("a session");
        let shown = chat_window("opencode", &file, 100).messages;
        assert_eq!(
            brief(&shown),
            ["> Weave", "Reasoning Warp", "edit  -> ok", "< Woven"]
        );
        let call = shown[2].call.as_ref().expect("a call");
        assert_eq!(call.files[0].counts(), (1, 1));
        assert_eq!(shown[1].aside, Some(Aside::Reasoning));
        // What was only said is what others than a chat are told.
        let told = super::super::conversation("opencode", &file);
        assert_eq!(brief(&told), ["> Weave", "< Woven"]);
    }
}
