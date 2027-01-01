//! `orcxide bot asks`: the newest questions a bot asked with choices, and what became of each.
//!
//! Follows Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6:
//! `src/main/runtime/rpc/methods/bots/chats/bots-asks.ts` and `src/cli/bots/bot-asks-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

/// As many are listed.
pub const MOST: usize = 20;

#[derive(Debug, PartialEq, Eq)]
pub struct Ask {
    pub question: String,
    /// `pending`, `answered` or `cancelled:dismissed`, in Orca's words.
    pub state: &'static str,
    /// Seconds since 1970.
    pub at: u64,
}

/// The asks in the transcript of Claude Code in `file`.
pub fn of_transcript(file: &Path) -> Vec<Ask> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let mut asks: Vec<(String, Ask)> = Vec::new();
    for line in text.lines() {
        // Most records say nothing of a question, and a transcript is long.
        if !line.contains("AskUserQuestion") && !line.contains("tool_result") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let at = record["timestamp"]
            .as_str()
            .and_then(|at| at.parse::<jiff::Timestamp>().ok())
            .map_or(0, |at| u64::try_from(at.as_second()).unwrap_or_default());
        for block in record["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if block["type"] == "tool_use" && block["name"] == "AskUserQuestion" {
                let questions: Vec<&str> = block["input"]["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|question| question["question"].as_str())
                    .collect();
                let id = block["id"].as_str().unwrap_or_default().to_owned();
                asks.push((
                    id,
                    Ask {
                        question: questions.join(" "),
                        state: "pending",
                        at,
                    },
                ));
            } else if block["type"] == "tool_result"
                && let Some((_, ask)) = asks
                    .iter_mut()
                    .find(|(id, _)| block["tool_use_id"] == id.as_str())
            {
                ask.state = if block["is_error"] == true {
                    "cancelled:dismissed"
                } else {
                    "answered"
                };
            }
        }
    }
    asks.into_iter().map(|(_, ask)| ask).collect()
}

/// The reply for the asks of `bot`, each with the chat it was asked in.
pub fn said(mut found: Vec<(String, Ask)>, ago: impl Fn(u64) -> String) -> (Value, String) {
    found.sort_by_key(|(_, ask)| std::cmp::Reverse(ask.at));
    found.truncate(MOST);
    let rows: Vec<String> = found
        .iter()
        .map(|(chat, ask)| {
            format!(
                "{}  chat:{chat}  {}  {}",
                ask.state,
                ago(ask.at),
                json!(ask.question)
            )
        })
        .collect();
    let records: Vec<Value> = found
        .iter()
        .map(|(chat, ask)| {
            json!({"chatId": chat, "question": ask.question, "state": ask.state,
                "at": ask.at.saturating_mul(1000)})
        })
        .collect();
    let text = if rows.is_empty() {
        "No asks.".to_owned()
    } else {
        rows.join("\n")
    };
    (json!(records), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_pending_answered_or_dismissed() {
        let file = std::env::temp_dir().join(format!("orcxide-asks-{}.jsonl", std::process::id()));
        let ask = |id: &str, words: &str, second: u8| {
            json!({"type": "assistant", "timestamp": format!("2026-01-01T00:00:0{second}Z"),
                "message": {"content": [{"type": "tool_use", "name": "AskUserQuestion", "id": id,
                    "input": {"questions": [{"question": words}]}}]}})
        };
        let answer = |id: &str, is_error: bool| {
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": id, "is_error": is_error}]}})
        };
        let lines = [
            ask("a", "Ship it?", 1),
            answer("a", false),
            ask("b", "Delete it?", 2),
            answer("b", true),
            ask("c", "Now?", 3),
        ];
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        fs::write(&file, text.join("\n")).expect("written");
        let found = of_transcript(&file)
            .into_iter()
            .map(|ask| ("one".to_owned(), ask))
            .collect();
        let (_, text) = said(found, |_| "now".to_owned());
        assert_eq!(
            text,
            "pending  chat:one  now  \"Now?\"\ncancelled:dismissed  chat:one  now  \"Delete it?\"\n\
             answered  chat:one  now  \"Ship it?\""
        );
        let _ = fs::remove_file(&file);
    }
}
