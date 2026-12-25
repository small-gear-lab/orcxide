//! A conversation of Claude Code again, up to one of its records, as a conversation of its own. The one it is made
//! from is only read.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use serde_json::Value;

/// Where a new conversation ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// Before this record: what is rewound to is said again.
    Before,
    /// With the whole turn this record is in.
    TurnEnd,
}

/// Whether the record is words of the user, which begin a turn.
fn is_prompt(record: &Value) -> bool {
    let flag = |name| record.get(name).and_then(Value::as_bool) == Some(true);
    let content = record.pointer("/message/content");
    record.get("type").and_then(Value::as_str) == Some("user")
        && !flag("isMeta")
        && !flag("isSidechain")
        && content.is_some_and(|content| {
            content.is_string()
                || content.as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .all(|part| part.get("type").and_then(Value::as_str) != Some("tool_result"))
                })
        })
}

/// Write the conversation of `file` beside it, ending at the record of the id `record`, and give the id it is taken
/// up by.
///
/// # Errors
///
/// When the conversation cannot be read, does not hold the record or nothing before it, or the new one cannot be
/// written.
pub fn branch_conversation(file: &Path, record: &str, until: Until) -> io::Result<String> {
    let text = fs::read_to_string(file)?;
    let records: Vec<Option<Value>> = text
        .lines()
        .map(|line| serde_json::from_str(line).ok())
        .collect();
    let of = |value: &Option<Value>, key: &str| {
        value
            .as_ref()
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let at = records
        .iter()
        .position(|value| of(value, "uuid").as_deref() == Some(record))
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let end = match until {
        Until::Before => at,
        Until::TurnEnd => records[at + 1..]
            .iter()
            .position(|value| value.as_ref().is_some_and(is_prompt))
            .map_or(records.len(), |next| at + 1 + next),
    };
    let kept = &records[..end];
    let answered = kept
        .iter()
        .any(|value| of(value, "type").as_deref() == Some("assistant"));
    if !answered {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    let id = fs::read_to_string("/proc/sys/kernel/random/uuid")?
        .trim()
        .to_owned();
    let mut written = String::with_capacity(text.len());
    // A line that is not a record, such as one that is being written, is left out.
    for mut value in kept.iter().flatten().cloned() {
        if let Some(session) = value.get_mut("sessionId") {
            *session = Value::String(id.clone());
        }
        written.push_str(&value.to_string());
        written.push('\n');
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(file.with_file_name(format!("{id}.jsonl")))?
        .write_all(written.as_bytes())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::super::testing::Place;
    use super::{Until, branch_conversation};

    #[test]
    fn a_conversation_is_branched_before_a_prompt_or_after_its_turn() {
        let place = Place::new("fork");
        let said = concat!(
            r#"{"type":"user","uuid":"1","sessionId":"a","message":{"content":"one"}}"#,
            "\n",
            r#"{"type":"assistant","uuid":"2","sessionId":"a","message":{"content":[{"type":"text","text":"first"}]}}"#,
            "\n",
            r#"{"type":"user","uuid":"3","sessionId":"a","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}"#,
            "\n",
            r#"{"type":"user","uuid":"4","sessionId":"a","message":{"content":"two"}}"#,
            "\n",
            r#"{"type":"assistant","uuid":"5","sessionId":"a","message":{"content":"second"}}"#,
            "\n",
        );
        place.write("a.jsonl", said);
        let file = place.path("a.jsonl");
        let made = |record, until| {
            let id = branch_conversation(&file, record, until).expect("branched");
            std::fs::read_to_string(file.with_file_name(format!("{id}.jsonl"))).expect("written")
        };
        for text in [made("4", Until::Before), made("2", Until::TurnEnd)] {
            assert_eq!(text.lines().count(), 3, "{text}");
            assert!(!text.contains(r#""sessionId":"a""#) && !text.contains("two"));
        }
        assert!(branch_conversation(&file, "1", Until::Before).is_err());
        assert!(branch_conversation(&file, "9", Until::Before).is_err());
        assert_eq!(std::fs::read_to_string(&file).expect("kept"), said);
    }
}
