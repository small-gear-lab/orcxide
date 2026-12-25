// The outputs of a running cell, their budget, and reading their text follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/notebook/kernel/ipynb-kernel-outputs.ts
//   src/renderer/src/components/editor/notebook/kernel/ipynb-kernel-output-budget.ts
//   src/renderer/src/components/editor/notebook/document/ipynb-parse.ts
//   src/renderer/src/components/editor/notebook/outputs/ipynb-ansi.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a cell printed, as nbformat keeps it.

use serde_json::{Value, json};

const STREAM_LIMIT: usize = 2 * 1024 * 1024;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;
const COUNT_LIMIT: usize = 2000;
const TRUNCATED: &str = "Output truncated: orcxide kept the start of this cell's output and discarded the rest. To \
                         keep all of it, write it to a file instead.\n";

/// A text that nbformat keeps as a string or as lines.
#[must_use]
pub fn joined(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Apply the rewrites of a terminal by `\r`, as of progress bars. A `\r` at the end stays for what follows.
#[must_use]
pub fn collapse_carriage_returns(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    let count = text.split('\n').count();
    let lines: Vec<&str> = text
        .split('\n')
        .enumerate()
        .map(|(at, line)| {
            // Before a line end, `\r` is a part of it.
            let line = if at + 1 < count {
                line.trim_end_matches('\r')
            } else {
                line
            };
            let body = line.strip_suffix('\r').unwrap_or(line);
            let start = body.rfind('\r').map_or(0, |found| found + 1);
            &line[start..]
        })
        .collect();
    lines.join("\n")
}

/// The text without the escape sequences that color a terminal.
#[must_use]
pub fn without_ansi(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        }
    }
    plain
}

/// An output as it goes into the file: the lines of a stream apart, and without what only a running kernel uses.
pub(super) fn stored(output: &Value) -> Value {
    let mut output = output.clone();
    if let Some(members) = output.as_object_mut() {
        members.remove("transient");
        if members.get("output_type").and_then(Value::as_str) == Some("stream")
            && let Some(Value::String(text)) = members.get("text")
        {
            let lines = text.split_inclusive('\n').collect::<Vec<_>>().into();
            members.insert("text".to_owned(), lines);
        }
    }
    output
}

/// The outputs of a cell while it runs.
#[derive(Debug, Default)]
pub struct LiveOutputs {
    pub outputs: Vec<Value>,
    /// `clear_output(wait=True)`: clear when the next output arrives, so that updates do not flicker.
    clear_next: bool,
    truncated: bool,
    size: usize,
}

fn kind(output: &Value) -> Option<&str> {
    output.get("output_type").and_then(Value::as_str)
}

fn size(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().map(size).sum(),
        Value::Object(members) => members.iter().map(|(k, v)| k.len() + size(v)).sum(),
        _ => 8,
    }
}

fn head(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

fn output_of(of: &str, content: &Value) -> Value {
    let field = |name: &str, default: Value| content.get(name).cloned().unwrap_or(default);
    if of == "error" {
        return json!({"output_type": of, "ename": field("ename", "".into()),
            "evalue": field("evalue", "".into()), "traceback": field("traceback", json!([]))});
    }
    let mut output = json!({"output_type": "display_data", "data": field("data", json!({})),
        "metadata": field("metadata", json!({}))});
    if of == "execute_result" {
        output["output_type"] = of.into();
        output["execution_count"] = field("execution_count", Value::Null);
    } else if let Some(transient) = content
        .get("transient")
        .filter(|t| t["display_id"].is_string())
    {
        output["transient"] = transient.clone();
    }
    output
}

impl LiveOutputs {
    /// Outputs that only say something of orcxide, as that the kernel died.
    #[must_use]
    pub fn notice(text: &str) -> Value {
        json!({"output_type": "stream", "name": "stderr", "text": text})
    }

    /// Take a message of the kernel of the type `of`.
    pub fn apply(&mut self, of: &str, content: &Value) {
        if of == "clear_output" {
            self.clear_next = true;
            if content["wait"] != true {
                self.clear();
            }
            return;
        }
        if of == "update_display_data" {
            self.update(content);
            return;
        }
        if self.clear_next {
            self.clear();
        }
        // The first error and the first result are kept even after the rest was cut.
        let first = matches!(of, "error" | "execute_result")
            && !self.outputs.iter().any(|output| kind(output) == Some(of));
        if first {
            let output = output_of(of, content);
            if size(&output) <= TOTAL_LIMIT {
                self.outputs.push(output);
            } else {
                self.truncate();
            }
        } else if !self.truncated {
            if of == "stream" {
                self.stream(content);
            } else {
                let output = output_of(of, content);
                self.size += size(&output);
                if self.size > TOTAL_LIMIT || self.outputs.len() >= COUNT_LIMIT {
                    self.truncate();
                } else {
                    self.outputs.push(output);
                }
            }
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn truncate(&mut self) {
        if !self.truncated {
            self.truncated = true;
            self.outputs.push(Self::notice(TRUNCATED));
        }
    }

    fn stream(&mut self, content: &Value) {
        let name = content["name"].as_str().unwrap_or("stdout");
        let chunk = content["text"].as_str().unwrap_or_default();
        let count = self.outputs.len();
        let last = self
            .outputs
            .last_mut()
            .filter(|last| kind(last) == Some("stream") && last["name"] == name);
        let previous = last.as_ref().and_then(|last| last["text"].as_str());
        // Only the line that is not finished can be written over.
        let previous = previous.unwrap_or_default();
        let kept = previous.rfind('\n').map_or(0, |at| at + 1);
        let tail = collapse_carriage_returns(&format!("{}{chunk}", &previous[kept..]));
        let mut text = format!("{}{tail}", &previous[..kept]);
        let grown = text.len().saturating_sub(previous.len());
        let over = text.len() > STREAM_LIMIT || self.size + grown > TOTAL_LIMIT;
        if over {
            let room = STREAM_LIMIT.min(previous.len() + TOTAL_LIMIT.saturating_sub(self.size));
            head(&text, room).to_owned().clone_into(&mut text);
        }
        self.size += grown;
        match last {
            Some(last) => last["text"] = text.into(),
            None if count < COUNT_LIMIT => {
                self.outputs
                    .push(json!({"output_type": "stream", "name": name, "text": text}));
            }
            None => self.truncate(),
        }
        if over {
            self.truncate();
        }
    }

    fn update(&mut self, content: &Value) {
        let id = &content["transient"]["display_id"];
        if !id.is_string() || size(content) > TOTAL_LIMIT {
            return;
        }
        for output in &mut self.outputs {
            if output["transient"]["display_id"] == *id {
                output["data"] = content["data"].clone();
                output["metadata"] = content["metadata"].clone();
            }
        }
    }
}
