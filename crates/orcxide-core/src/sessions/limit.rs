// What the records of a turn that a usage limit ended look like follows Orca (https://github.com/stablyai/orca),
// commit 482c3f7633df:
//   src/shared/agent-hook-listener/providers/codex/codex-turn-transcript.ts
//   src/main/claude/structured/journal/claude-usage-limits.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether a usage limit ended the last turn of a session.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use serde_json::Value;

/// How much of the end of a session is looked at: the last turn ends there.
const TAIL: u64 = 256 * 1024;

/// A turn that a usage limit ended, with nothing said since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitCut {
    /// Tells one from the next: the time of its record.
    pub turn: String,
    /// When the limit ends, in seconds since 1970, when the session says.
    pub resets: Option<u64>,
}

/// The cut at the end of the session in `file` of `claude` or `codex`.
#[must_use]
pub fn limit_cut(agent: &str, file: &Path) -> Option<LimitCut> {
    let mut text = Vec::new();
    let mut open = File::open(file).ok()?;
    let length = open.metadata().ok()?.len();
    open.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    open.read_to_end(&mut text).ok()?;
    // A first line that was cut is no record, and is passed over.
    let records = text
        .split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok());
    match agent {
        "claude" => records.fold(None, |cut, record| claude(cut, &record)),
        "codex" => {
            records
                .fold((None, None), |seen, record| codex(seen, &record))
                .0
        }
        _ => None,
    }
}

fn time_of(record: &Value) -> String {
    record["timestamp"].as_str().unwrap_or_default().to_owned()
}

fn claude(cut: Option<LimitCut>, record: &Value) -> Option<LimitCut> {
    let flag = |name: &str| record[name].as_bool() == Some(true);
    if flag("isSidechain") || flag("isMeta") {
        return cut;
    }
    match record["type"].as_str() {
        Some("user") => None,
        Some("assistant") => {
            let said = record["message"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase();
            // A refusal for too many requests in a moment has the same error, and names no reset.
            let limit = flag("isApiErrorMessage")
                && record["error"] == "rate_limit"
                && (said.contains("resets") || said.contains("usage limit"));
            limit.then(|| LimitCut {
                turn: time_of(record),
                resets: None,
            })
        }
        _ => cut,
    }
}

/// The cut so far, and the latest reset of the windows that are used up.
type Codex = (Option<LimitCut>, Option<u64>);

fn codex((cut, resets): Codex, record: &Value) -> Codex {
    if record["type"] != "event_msg" {
        return (cut, resets);
    }
    let payload = &record["payload"];
    match payload["type"].as_str() {
        Some("token_count") if payload["rate_limits"].is_object() => {
            let spent = ["primary", "secondary"]
                .iter()
                .map(|name| &payload["rate_limits"][name])
                .filter(|window| {
                    window["used_percent"]
                        .as_f64()
                        .is_some_and(|used| used >= 100.0)
                })
                .filter_map(|window| window["resets_at"].as_u64())
                .max();
            (cut, spent)
        }
        Some("user_message" | "task_started" | "turn_started") => (None, resets),
        Some("task_complete" | "turn_complete") => {
            let code = &payload["error"]["codex_error_info"];
            let limit =
                code == "usage_limit_exceeded" || code.get("usage_limit_exceeded").is_some();
            let cut = limit.then(|| LimitCut {
                turn: time_of(record),
                resets,
            });
            (cut, resets)
        }
        _ => (cut, resets),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut_of(agent: &str, name: &str, lines: &[&str]) -> Option<LimitCut> {
        let file =
            std::env::temp_dir().join(format!("orcxide-limit-{name}-{}", std::process::id()));
        std::fs::write(&file, lines.join("\n")).expect("write");
        let cut = limit_cut(agent, &file);
        let _ = std::fs::remove_file(&file);
        cut
    }

    const LIMIT: &str = r#"{"type":"assistant","timestamp":"t2","isApiErrorMessage":true,"error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your session limit · resets 3pm"}]}}"#;

    #[test]
    fn a_limit_that_ended_the_last_turn_of_claude_is_found() {
        let asked = r#"{"type":"user","timestamp":"t1","message":{"content":"go"}}"#;
        let found = cut_of("claude", "claude", &[asked, LIMIT]).expect("found");
        assert_eq!(found.turn, "t2");
        // Something said since, or a refusal of a moment, is no cut.
        assert_eq!(cut_of("claude", "after", &[LIMIT, asked]), None);
        let busy = LIMIT.replace("You've hit your session limit · resets 3pm", "Overloaded");
        assert_eq!(cut_of("claude", "busy", &[asked, &busy]), None);
    }

    #[test]
    fn a_limit_of_codex_says_when_it_ends() {
        let count = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":100.0,"resets_at":500},"secondary":{"used_percent":20.0,"resets_at":900}}}}"#;
        let end = r#"{"type":"event_msg","timestamp":"t3","payload":{"type":"task_complete","error":{"codex_error_info":"usage_limit_exceeded"}}}"#;
        let found = cut_of("codex", "codex", &[count, end]).expect("found");
        assert_eq!(found.resets, Some(500));
        let next = r#"{"type":"event_msg","payload":{"type":"task_started"}}"#;
        assert_eq!(cut_of("codex", "next", &[count, end, next]), None);
    }
}
