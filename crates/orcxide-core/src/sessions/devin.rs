//! The histories of Devin: a database, and the transcripts of releases without one.
//!
//! What their records mean and where they are is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/devin/session-scanner-devin-sources.ts,
//! src/main/ai-vault/scanners/devin/session-scanner-devin-parser.ts and
//! src/main/ai-vault/scanners/devin/session-scanner-devin-sqlite.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::databases::{
    candidate, columns, counts, number, open, query, revision, seconds, split, text,
};
use super::{Candidate, Reading, document, entries, said};

/// `cli` is the directory of the command line of Devin.
pub(super) fn find(cli: &Path, found: &mut Vec<Candidate>, listed: &mut Vec<PathBuf>) {
    let file = cli.join("sessions.db");
    let mut held = HashSet::new();
    if let Some(db) = open(&file) {
        listed.push(file.clone());
        held.extend(query(&db, "SELECT id FROM sessions", [], |row| {
            text(row, "id")
        }));
        let nodes: HashMap<String, u64> = counts(&db, "message_nodes");
        let sql = "SELECT * FROM sessions WHERE hidden = 0";
        found.extend(query(&db, sql, [], |row| {
            let id = text(row, "id")?;
            let millis = match seconds(row, "last_activity_at") {
                0 => seconds(row, "created_at"),
                last => last,
            };
            let count = nodes.get(&id).copied().unwrap_or(0);
            let title = text(row, "title");
            let revision = revision(&(count, title, number(row, "main_chain_id")));
            candidate("devin", &file, &id, millis, revision)
        }));
    }
    for directory in ["transcripts", "agent_logs"] {
        for transcript in entries(&cli.join(directory)) {
            // The database wins over the transcript of the same session, and keeps a hidden one hidden.
            let known = transcript
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| held.contains(stem));
            if !known && transcript.extension().is_some_and(|e| e == "json") {
                found.extend(Candidate::of("devin", transcript, &[]));
            }
        }
    }
}

pub(super) fn read(key: &Path, reading: &mut Reading) -> Option<()> {
    match split(key) {
        Some((file, id)) => row(file, id, reading),
        None => transcript(key, reading),
    }
}

fn row(file: &Path, id: &str, reading: &mut Reading) -> Option<()> {
    let db = open(file)?;
    let sql = "SELECT * FROM sessions WHERE id = ?1 AND hidden = 0";
    let (title, directory, head) = query(&db, sql, [id], |row| {
        let head = row.get::<_, Option<i64>>("main_chain_id").ok().flatten();
        Some((text(row, "title"), text(row, "working_directory"), head))
    })
    .pop()?;
    reading.id = Some(id.to_owned());
    reading.named = title;
    reading.directory = directory.map(PathBuf::from);
    if columns(&db, "message_nodes").is_empty() {
        return Some(());
    }
    // The conversation that is shown runs from its last message back to the first.
    let sql = "SELECT parent_node_id, chat_message FROM message_nodes \
               WHERE session_id = ?1 AND node_id = ?2";
    let mut next = head;
    let mut seen = HashSet::new();
    let mut chain = Vec::new();
    while let Some(node) = next.filter(|node| seen.insert(*node)) {
        let Some((parent, message)) = query(&db, sql, (id, node), |row| {
            let parent = row.get::<_, Option<i64>>("parent_node_id").ok().flatten();
            Some((parent, text(row, "chat_message")))
        })
        .pop() else {
            break;
        };
        next = parent;
        chain.extend(message.and_then(|m| serde_json::from_str::<Value>(&m).ok()));
    }
    for message in chain.iter().rev() {
        let Some(role @ ("user" | "assistant")) = message.get("role").and_then(Value::as_str)
        else {
            continue;
        };
        // What has the role of the user and was not typed is put in by Devin.
        let typed = message
            .pointer("/metadata/is_user_input")
            .is_some_and(|input| input.as_bool() == Some(true) || input.as_u64() == Some(1));
        if role == "assistant" || typed {
            reading.hear(role, &said(message.get("content").unwrap_or(&Value::Null)));
        }
    }
    Some(())
}

fn transcript(file: &Path, reading: &mut Reading) -> Option<()> {
    let record = document(file)?;
    let field = |name| record.get(name).and_then(Value::as_str);
    reading.id = field("session_id")
        .or_else(|| field("sessionId"))
        .map(str::to_owned);
    reading.directory = field("working_directory").map(PathBuf::from);
    for step in record.get("steps")?.as_array()? {
        let source = step.get("source").and_then(Value::as_str);
        if source == Some("system") {
            continue;
        }
        let typed = source == Some("user")
            || step
                .pointer("/metadata/is_user_input")
                .and_then(Value::as_bool)
                == Some(true);
        let answer = source == Some("agent")
            || step.get("role").and_then(Value::as_str) == Some("assistant")
            || step.get("tool_calls").is_some_and(|calls| !calls.is_null());
        if !typed && !answer {
            continue;
        }
        let message = step.get("message");
        let words = [
            message.and_then(|m| m.get("content")).or(message),
            step.get("text"),
            step.get("content"),
        ]
        .into_iter()
        .flatten()
        .map(said)
        .find(|words| !words.trim().is_empty());
        if let Some(words) = words {
            reading.hear(if typed { "user" } else { "assistant" }, &words);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::super::resume_arguments;
    use super::super::testing::{Place, told};

    #[test]
    fn the_database_and_transcripts_of_devin_are_read() {
        let place = Place::new("devin");
        place.write("devin/sessions.db", "");
        Connection::open(place.path("devin/sessions.db"))
            .expect("database")
            .execute_batch(
                "CREATE TABLE sessions (id TEXT, working_directory TEXT, title TEXT, model TEXT,
                    created_at INTEGER, last_activity_at INTEGER, main_chain_id INTEGER, hidden INTEGER);
                CREATE TABLE message_nodes (session_id TEXT, node_id INTEGER, parent_node_id INTEGER,
                    created_at INTEGER, chat_message TEXT);
                INSERT INTO sessions VALUES ('quiet-owl', '/d', 'Nests', 'm', 1, 2, 3, 0),
                    ('secret', '/d', 'Hidden', 'm', 1, 2, NULL, 1);
                INSERT INTO message_nodes VALUES
                    ('quiet-owl', 1, NULL, 1, '{\"role\":\"user\",\"content\":\"Perch\",\"metadata\":{\"is_user_input\":true}}'),
                    ('quiet-owl', 2, 1, 1, '{\"role\":\"user\",\"content\":\"put in\"}'),
                    ('quiet-owl', 3, 2, 1, '{\"role\":\"assistant\",\"content\":\"Perched\"}'),
                    ('quiet-owl', 4, 1, 1, '{\"role\":\"assistant\",\"content\":\"a branch left\"}');",
            )
            .expect("rows");
        for name in ["secret", "quiet-owl"] {
            place.write(
                &format!("devin/transcripts/{name}.json"),
                r#"{"steps":[{"source":"user","message":"Stale"}]}"#,
            );
        }
        place.write(
            "devin/transcripts/old-fox.json",
            r#"{"session_id":"old-fox","working_directory":"/f","steps":[
                {"source":"system","message":"rules"},
                {"source":"user","message":{"content":"Burrow"}},
                {"source":"agent","message":"Burrowed"}]}"#,
        );
        assert_eq!(
            told(&place.roots()),
            [
                "devin old-fox [Burrow] /f burrow\nburrowed",
                "devin quiet-owl [Nests] /d perch\nperched",
            ]
        );
        assert_eq!(resume_arguments("devin", "s"), ["--resume", "s"]);
    }
}
