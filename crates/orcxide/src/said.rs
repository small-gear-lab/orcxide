// What the text of a notification says follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/ipc/notifications/notification-options.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What an agent said last, for the text of a notification: its reply, its question or the tool it asks for. Its
//! hook keeps it beside its status, and the window reads it.

use std::fs;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use markdown::mdast::Node;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::trf;

/// How much of a text is looked at, and how much of it is shown.
const SCANNED: usize = 4096;
const SHOWN: usize = 180;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Said {
    Reply(String),
    Question(String),
    Tool { name: String, input: String },
}

fn said_file(file: &Path) -> PathBuf {
    file.with_extension("said")
}

/// Keep what an event of an agent says for the status `state` that it brings.
pub fn keep(file: &Path, state: &str, input: &str) -> io::Result<()> {
    let payload: Value = serde_json::from_str(input).unwrap_or_default();
    let said = match state {
        "done" => reply(file, &payload),
        "waiting" => asked(&payload),
        _ => {
            keep_request(file, &payload)?;
            return match fs::remove_file(said_file(file)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
    };
    match said {
        Some(said) => fs::write(said_file(file), serde_json::to_string(&said)?),
        // An event that says nothing leaves what an earlier one said of the same turn.
        None => Ok(()),
    }
}

/// The request that the agent of the status file was given last.
pub fn last_request(file: &Path) -> Option<String> {
    fs::read_to_string(file.with_extension("last-prompt")).ok()
}

/// The first request that the agent of the status file was given.
pub fn first_request(file: &Path) -> Option<String> {
    fs::read_to_string(file.with_extension("prompt")).ok()
}

fn keep_request(file: &Path, payload: &Value) -> io::Result<()> {
    let Some(prompt) = text(payload, &["prompt"]) else {
        return Ok(());
    };
    fs::write(file.with_extension("last-prompt"), cut(prompt, SCANNED))?;
    if file.with_extension("prompt").exists() {
        return Ok(());
    }
    fs::write(file.with_extension("prompt"), cut(prompt, SCANNED))
}

fn text<'a>(payload: &'a Value, fields: &[&str]) -> Option<&'a str> {
    fields
        .iter()
        .find_map(|field| payload.get(field)?.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn reply(file: &Path, payload: &Value) -> Option<Said> {
    let fields = [
        "last_assistant_message",
        "lastAssistantMessage",
        "last-assistant-message",
        "prompt_response",
    ];
    text(payload, &fields)
        .map(str::to_owned)
        .or_else(|| last_of_transcript(file))
        .map(|reply| Said::Reply(cut(&reply, orcxide_core::RESULT_NOTE_MAX)))
}

fn asked(payload: &Value) -> Option<Said> {
    let input = payload.get("tool_input");
    let question = input
        .and_then(|input| input.get("questions")?.get(0)?.get("question")?.as_str())
        .or_else(|| text(payload, &["message"]));
    if let Some(question) = question {
        return Some(Said::Question(cut(question, SCANNED)));
    }
    let name = text(payload, &["tool_name", "toolName"])?;
    let input = input.map_or_default(|input| {
        let fields = ["command", "file_path", "path", "url", "pattern"];
        text(input, &fields).map_or_else(|| input.to_string(), str::to_owned)
    });
    Some(Said::Tool {
        name: cut(name, 60),
        input: cut(&input, SCANNED),
    })
}

/// The last words of the assistant in the conversation whose file the hook was told of.
fn last_of_transcript(file: &Path) -> Option<String> {
    let path = fs::read_to_string(file.with_extension("transcript")).ok()?;
    let end = transcript_end(Path::new(path.trim())).ok()?;
    end.lines().rev().find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        if entry.get("type")?.as_str()? != "assistant" {
            return None;
        }
        let content = entry.get("message")?.get("content")?.as_array()?;
        let words: Vec<&str> = content
            .iter()
            .filter_map(|part| part.get("text")?.as_str())
            .collect();
        (!words.is_empty()).then(|| words.join(" "))
    })
}

/// The last part of a conversation that is kept in a file.
pub fn transcript_end(path: &Path) -> io::Result<String> {
    let mut transcript = fs::File::open(path)?;
    let length = transcript.metadata()?.len();
    transcript.seek(SeekFrom::Start(length.saturating_sub(64 * 1024)))?;
    let mut bytes = Vec::new();
    transcript.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `text` with at most `length` characters; the last one says that there was more.
pub fn cut(text: &str, length: usize) -> String {
    if text.char_indices().nth(length).is_none() {
        return text.to_owned();
    }
    let kept: String = text.chars().take(length.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words of a Markdown text, without its marks.
fn plain(text: &str) -> String {
    fn collect(node: &Node, into: &mut String) {
        match node {
            Node::Text(text) => into.push_str(&text.value),
            Node::InlineCode(code) => into.push_str(&code.value),
            Node::Code(code) => into.push_str(&code.value),
            Node::Break(_) => into.push(' '),
            _ => {
                for child in node.children().into_iter().flatten() {
                    collect(child, into);
                }
                let block = matches!(
                    node,
                    Node::Paragraph(_) | Node::Heading(_) | Node::ListItem(_) | Node::TableCell(_)
                );
                if block {
                    into.push(' ');
                }
            }
        }
    }
    let Ok(tree) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) else {
        return text.to_owned();
    };
    let mut words = String::new();
    collect(&tree, &mut words);
    words
}

impl Said {
    /// What the agent of the status file `file` said last.
    pub fn read(file: &Path) -> Option<Self> {
        serde_json::from_str(&fs::read_to_string(said_file(file)).ok()?).ok()
    }

    /// Whether it is a bot's reply of only the quiet marker.
    pub fn quiet(&self) -> bool {
        matches!(self, Self::Reply(text) if orcxide_core::is_quiet_bot_reply(text))
    }

    /// The text of a notification, none when there is nothing but marks.
    pub fn body(&self) -> Option<String> {
        let body = match self {
            Self::Reply(text) | Self::Question(text) => cut(&one_line(&plain(text)), SHOWN),
            Self::Tool { name, input } => {
                let input = cut(&one_line(input), SHOWN);
                if input.is_empty() {
                    trf("Using {}", &[name])
                } else {
                    trf("Using {}: {}", &[name, &input])
                }
            }
        };
        (!body.is_empty()).then_some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{SHOWN, Said, keep};

    #[test]
    fn the_reply_the_question_or_the_tool_is_told() {
        let root = std::env::temp_dir().join(format!("orcxide-said-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("a.status");
        let body = || Said::read(&file).and_then(|said| said.body());

        let done = r###"{"last_assistant_message": "## Done\n\nI **fixed** the `greeting`:\n\n- one\n- two"}"###;
        keep(&file, "done", done).expect("kept");
        assert_eq!(
            body().as_deref(),
            Some("Done I fixed the greeting: one two")
        );
        // An end that says nothing leaves it.
        keep(&file, "done", "{}").expect("kept");
        assert!(body().is_some());
        keep(&file, "working", r#"{"prompt": "Fix it"}"#).expect("forgotten");
        assert_eq!(body(), None);
        keep(&file, "working", r#"{"prompt": "And more"}"#).expect("later");
        assert_eq!(super::first_request(&file).as_deref(), Some("Fix it"));

        let ask = r#"{"tool_name": "Bash", "tool_input": {"command": "rm -r build"}}"#;
        keep(&file, "waiting", ask).expect("kept");
        assert_eq!(body().as_deref(), Some("Using Bash: rm -r build"));
        let ask = r#"{"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Which one?"}]}}"#;
        keep(&file, "waiting", ask).expect("kept");
        assert_eq!(body().as_deref(), Some("Which one?"));

        let transcript = root.join("s.jsonl");
        let line = |kind: &str, text: &str| serde_json::json!({"type": kind, "message": {"content": [{"type": "text", "text": text}]}});
        let lines = format!(
            "{}\n{}\n",
            line("assistant", &"long ".repeat(100)),
            line("user", "no")
        );
        std::fs::write(&transcript, lines).expect("write");
        std::fs::write(
            file.with_extension("transcript"),
            transcript.display().to_string(),
        )
        .expect("write");
        keep(&file, "done", "{}").expect("kept");
        let said = body().expect("reply");
        assert_eq!(said.chars().count(), SHOWN);
        assert!(said.starts_with("long long") && said.ends_with('…'));
        let _ = std::fs::remove_dir_all(&root);
    }
}
