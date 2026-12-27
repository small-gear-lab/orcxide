//! The histories of Grok, Cursor and Antigravity.
//!
//! What their records mean and where they are is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/grok/session-scanner-grok-parser.ts,
//! src/main/ai-vault/scanners/grok/session-scanner-grok-sources.ts,
//! src/main/ai-vault/scanners/grok/session-scanner-grok-user-text.ts,
//! src/main/ai-vault/scanners/grok/session-scanner-grok-agent-host-metadata.ts,
//! src/main/ai-vault/scanners/grok/session-scanner-grok-agent-host-paths.ts,
//! src/main/ai-vault/scanners/cursor/session-scanner-cursor-parser.ts,
//! src/main/ai-vault/scanners/cursor/session-scanner-cursor-chat-meta.ts,
//! src/main/ai-vault/scanners/antigravity/session-scanner-antigravity-parser.ts,
//! src/main/ai-vault/scanners/antigravity/session-scanner-antigravity-paths.ts,
//! src/main/ai-vault/scanners/antigravity/antigravity-history-prompt.ts and
//! src/main/ai-vault/scanners/antigravity/session-scanner-antigravity-metadata.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::databases::{self, open, text};
use super::{Candidate, Reading, Roots, add, document, each_line, entries, said};

/// The rows with the role of the user that Grok shows as prompts although it made them.
const GROK_PROMPTS: [&str; 5] = [
    "interjection",
    "scheduler_fired",
    "agent_message",
    "parent_agent_message",
    "parent_human_message",
];

pub(super) fn find(roots: &Roots, found: &mut Vec<Candidate>) {
    for group in entries(&roots.grok.join("sessions")) {
        for session in entries(&group) {
            let history = session.join("chat_history.jsonl");
            found.extend(Candidate::of(
                "grok",
                session.join("summary.json"),
                &[history],
            ));
        }
    }
    for host in [
        roots.grok.join("agent-host"),
        roots.grok_desktop.join("agent-host-daemon"),
    ] {
        for project in entries(&host.join("projects")) {
            for session in entries(&project.join("agent-transcripts")) {
                let Some(id) = session.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let transcript = session.join(format!("{id}.jsonl"));
                let about = host.join("sessions").join(id).join("meta.json");
                found.extend(Candidate::of("grok", transcript, &[about]));
            }
        }
    }
    cursor_sessions(&roots.cursor, found);
    antigravity_sessions(&roots.antigravity, found);
}

/// What is between `<user_query>` and its end, which may not be written yet.
pub(super) fn query(text: &str) -> &str {
    text.split_once("<user_query>").map_or(text, |(_, rest)| {
        rest.split_once("</user_query>")
            .map_or(rest, |(query, _)| query)
            .trim()
    })
}

/// The context that Grok opens a session with, and nothing the user asked.
pub(super) fn is_bootstrap(text: &str) -> bool {
    let Some(rest) = text.trim().strip_prefix("<user_info>") else {
        return false;
    };
    rest.split_once("</user_info>").map_or_else(
        || !rest.contains("<user_query>"),
        |(_, after)| {
            let after = after.trim();
            after.is_empty()
                || (after.starts_with("<git_status>") && after.ends_with("</git_status>"))
        },
    )
}

/// A turn of a transcript of the form that Cursor writes.
fn turn(line: &Value, agent: &str, reading: &mut Reading) {
    let Some(role @ ("user" | "assistant")) = line.get("role").and_then(Value::as_str) else {
        return;
    };
    let content = line
        .pointer("/message/content")
        .or_else(|| line.get("content"));
    let text = said(content.unwrap_or(&Value::Null));
    if role == "assistant" {
        reading.hear(role, &text);
        return;
    }
    let made_up = line
        .get("synthetic_reason")
        .and_then(Value::as_str)
        .is_some_and(|reason| !reason.is_empty());
    if agent == "grok" && (made_up || is_bootstrap(&text)) {
        return;
    }
    let mut text = query(&text).trim_start();
    // Cursor puts the time before what was typed.
    if let Some(rest) = text.strip_prefix("<timestamp>")
        && let Some((_, rest)) = rest.split_once("</timestamp>")
    {
        text = rest.trim_start();
    }
    reading.hear(role, text);
}

pub(super) fn grok(file: &Path, reading: &mut Reading) -> Option<()> {
    if file.extension().is_some_and(|e| e == "jsonl") {
        return grok_hosted(file, reading);
    }
    let summary = document(file)?;
    reading.id = summary
        .pointer("/info/id")
        .and_then(Value::as_str)
        .or_else(|| file.parent()?.file_name()?.to_str())
        .map(str::to_owned);
    reading.directory = summary
        .pointer("/info/cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    reading.named = ["generated_title", "session_summary"]
        .iter()
        .find_map(|name| summary.get(name)?.as_str().filter(|t| !t.trim().is_empty()))
        .map(str::to_owned);
    reading.note_model(summary.get("current_model_id"));
    let branch = summary
        .get("head_branch")
        .and_then(serde_json::Value::as_str);
    reading.branch = branch.map(str::to_owned);
    // A session may be only its summary.
    let _ = each_line(&file.with_file_name("chat_history.jsonl"), |line| {
        let content = line.get("content").unwrap_or(&Value::Null);
        match line.get("type").and_then(Value::as_str) {
            Some("user") => {
                let reason = line.get("synthetic_reason").and_then(Value::as_str);
                let text = said(content);
                if reason.is_none_or(|r| r.is_empty() || GROK_PROMPTS.contains(&r))
                    && !is_bootstrap(&text)
                {
                    reading.hear("user", query(&text));
                }
            }
            Some("assistant") => reading.hear("assistant", query(&said(content))),
            _ => {}
        }
    });
    Some(())
}

/// A session of the hosts of Grok, whose transcript is as that of Cursor.
fn grok_hosted(file: &Path, reading: &mut Reading) -> Option<()> {
    let id = file.file_stem()?.to_str()?;
    each_line(file, |line| turn(&line, "grok", reading))?;
    // `<host>/projects/<slug>/agent-transcripts/<id>/<id>.jsonl`
    let host = file.ancestors().nth(5)?;
    let about = document(&host.join("sessions").join(id).join("meta.json"));
    if let Some(about) = about.filter(|a| a.get("sessionId").and_then(Value::as_str) == Some(id)) {
        reading.directory = about
            .get("workspacePaths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find_map(Value::as_str)
            .map(PathBuf::from);
        reading.named = about
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned);
    }
    Some(())
}

/// `projects/<slug>/agent-transcripts/…/<id>.jsonl`, described in `chats/<workspace>/<id>/meta.json`.
fn cursor_sessions(home: &Path, found: &mut Vec<Candidate>) {
    let chats = entries(&home.join("chats"));
    for project in entries(&home.join("projects")) {
        let before = found.len();
        add(found, "cursor", &project.join("agent-transcripts"), 1);
        for candidate in &mut found[before..] {
            let Some(id) = candidate.file.file_stem().map(ToOwned::to_owned) else {
                continue;
            };
            let about = chats
                .iter()
                .map(|workspace| workspace.join(&id).join("meta.json"))
                .find(|about| about.is_file());
            if let Some(about) = about {
                candidate.watch(&[about]);
            }
        }
    }
}

pub(super) fn cursor(file: &Path, reading: &mut Reading) -> Option<()> {
    each_line(file, |line| turn(&line, "cursor", reading))?;
    let id = file.file_stem()?;
    let home = file
        .ancestors()
        .find(|path| path.file_name().is_some_and(|n| n == "projects"))?
        .parent()?;
    let about = entries(&home.join("chats"))
        .iter()
        .find_map(|workspace| document(&workspace.join(id).join("meta.json")));
    if let Some(about) = about {
        let field = |name| {
            about
                .get(name)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        };
        reading.named = field("title").map(str::to_owned);
        reading.directory = field("cwd").map(PathBuf::from);
    }
    Some(())
}

/// The transcript of a conversation: the whole one when there is one, else the other, else its chunks.
fn antigravity_transcript(logs: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let kinds = ["transcript_full", "transcript"];
    for kind in kinds {
        let file = logs.join(format!("{kind}.jsonl"));
        if file.is_file() {
            return Some((file, Vec::new()));
        }
    }
    kinds.iter().find_map(|kind| {
        let mut chunks = chunks_of(&logs.join("chunks").join(kind));
        (!chunks.is_empty()).then(|| (chunks.remove(0), chunks))
    })
}

/// The chunks of a transcript in their order, `chunk_10` after `chunk_2`.
fn chunks_of(directory: &Path) -> Vec<PathBuf> {
    let mut chunks = entries(directory);
    chunks.retain(|chunk| chunk.extension().is_some_and(|e| e == "jsonl"));
    chunks.sort_by_key(|chunk| {
        let name = chunk.to_string_lossy();
        let number: String = name.chars().filter(char::is_ascii_digit).collect();
        (number.len(), number, chunk.clone())
    });
    chunks
}

fn antigravity_sessions(home: &Path, found: &mut Vec<Candidate>) {
    // What says where the conversations ran and how they are named.
    let about = [
        home.join("history.jsonl"),
        home.join("cache/conversation_metadata.json"),
        home.join("cache/projects.json"),
        home.join("cache/last_conversations.json"),
        home.join(SUMMARIES),
        home.join("conversation_summaries.db-wal"),
    ];
    for conversation in entries(&home.join("brain")) {
        let logs = conversation.join(".system_generated/logs");
        let Some((file, more)) = antigravity_transcript(&logs) else {
            continue;
        };
        if let Some(mut candidate) = Candidate::of("antigravity", file, &more) {
            candidate.watch(&about);
            found.push(candidate);
        }
    }
}

pub(super) fn antigravity(file: &Path, reading: &mut Reading) -> Option<()> {
    let logs = file
        .ancestors()
        .find(|path| path.file_name().is_some_and(|n| n == "logs"))?;
    let conversation = logs.parent()?.parent()?;
    let id = conversation.file_name()?.to_str()?;
    reading.id = Some(id.to_owned());
    let files = match antigravity_transcript(logs)? {
        (first, more) if first == file => [vec![first], more].concat(),
        _ => vec![file.to_owned()],
    };
    for file in files {
        each_line(&file, |line| {
            let field = |name| line.get(name).and_then(Value::as_str);
            match (field("source"), field("type"), field("content")) {
                (Some("USER_EXPLICIT" | "USER"), Some("USER_INPUT" | "REQUEST"), Some(content)) => {
                    let request =
                        content
                            .split_once("<USER_REQUEST>")
                            .map_or(content, |(_, rest)| {
                                rest.rsplit_once("</USER_REQUEST>")
                                    .map_or(rest, |(request, _)| request)
                            });
                    reading.hear("user", request);
                }
                (Some("MODEL"), Some("PLANNER_RESPONSE"), Some(content)) => {
                    reading.hear("assistant", content);
                }
                _ => {}
            }
        })?;
    }
    antigravity_about(conversation.parent()?.parent()?, id, reading);
    Some(())
}

const SUMMARIES: &str = "conversation_summaries.db";

/// The title and the directories that the database of `home` has for a conversation.
fn antigravity_summary(home: &Path, id: &str) -> (Option<String>, Option<PathBuf>) {
    let Some(db) = open(&home.join(SUMMARIES)) else {
        return (None, None);
    };
    let sql = "SELECT * FROM conversation_summaries WHERE conversation_id = ?1";
    let found = databases::query(&db, sql, [id], |row| {
        let directory = text(row, "workspace_uris")
            .and_then(|uris| serde_json::from_str(&uris).ok())
            .and_then(|uris| workspace_of(&uris));
        Some((text(row, "title"), directory))
    });
    found.into_iter().next().unwrap_or_default()
}

/// Where a conversation ran and how it is named, as the files of `home` say.
fn antigravity_about(home: &Path, id: &str, reading: &mut Reading) {
    // The history names one directory, or none that can be trusted.
    let mut told: Vec<String> = Vec::new();
    let _ = each_line(&home.join("history.jsonl"), |line| {
        if line.get("conversationId").and_then(Value::as_str) == Some(id)
            && let Some(workspace) = line.get("workspace").and_then(Value::as_str)
            && !workspace.trim().is_empty()
        {
            told.push(workspace.trim().to_owned());
        }
    });
    told.dedup();
    let cache = |name: &str| document(&home.join("cache").join(name)).unwrap_or(Value::Null);
    let metadata = cache("conversation_metadata.json");
    let summary = metadata
        .get("conversations")
        .and_then(|all| all.get(id)?.get("summary"));
    // The database has what the user renamed it to last.
    let (title, directory) = antigravity_summary(home, id);
    reading.named = title.or_else(|| {
        summary
            .and_then(|s| s.get("Title")?.as_str())
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
    });
    reading.directory = match told.as_slice() {
        [one] => Some(PathBuf::from(one)),
        [] => {
            let last = cache("last_conversations.json");
            let of_last = last.as_object().and_then(|all| {
                all.iter()
                    .find(|(path, value)| path.starts_with('/') && value.as_str() == Some(id))
            });
            let of_project = || {
                let project = summary?.get("ProjectID")?.as_str()?;
                // Paths and projects, one way round or the other.
                cache("projects.json")
                    .as_object()?
                    .iter()
                    .find_map(|(key, value)| {
                        let value = value.as_str()?;
                        if key.starts_with('/') && value == project {
                            Some(key.clone())
                        } else {
                            (key == project && value.starts_with('/')).then(|| value.to_owned())
                        }
                    })
            };
            of_last
                .map(|(path, _)| PathBuf::from(path))
                .or_else(|| of_project().map(PathBuf::from))
                .or(directory)
                .or_else(|| workspace_of(summary?.get("WorkspaceURIs")?))
        }
        _ => None,
    };
}

/// The directory among `file:` addresses: one that is not temporary, if any.
fn workspace_of(addresses: &Value) -> Option<PathBuf> {
    let paths: Vec<PathBuf> = addresses
        .as_array()?
        .iter()
        .filter_map(|address| {
            let path = address.as_str()?.strip_prefix("file://")?;
            path.starts_with('/').then(|| unescaped(path))
        })
        .collect();
    let lasting = paths.iter().find(|path| !path.starts_with("/tmp"));
    lasting.or_else(|| paths.first()).cloned()
}

/// A path of an address, with its `%xx` as bytes.
fn unescaped(path: &str) -> PathBuf {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let escaped = (first == b'%')
            .then(|| std::str::from_utf8(after.get(..2)?).ok())
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = escaped {
            bytes.push(byte);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes))
}

#[cfg(test)]
mod tests {
    use super::super::resume_arguments;
    use super::super::testing::{Place, told};

    #[test]
    fn the_histories_of_grok_are_read() {
        let place = Place::new("grok");
        place.write(
            "grok/sessions/g/s-1/summary.json",
            r#"{"info":{"id":"s-1","cwd":"/g"},"generated_title":"Rivets","created_at":"2026-01-01T00:00:00Z"}"#,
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
                r#"{"type":"assistant","content":"Riveted"}"#,
                "\n",
            ),
        );
        let host = "grok_desktop/agent-host-daemon";
        place.write(
            &format!("{host}/projects/p/agent-transcripts/h-1/h-1.jsonl"),
            "{\"role\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"<user_query>Solder</user_query>\"}]}}\n",
        );
        place.write(
            &format!("{host}/sessions/h-1/meta.json"),
            r#"{"sessionId":"h-1","workspacePaths":["/h"],"title":"Tin"}"#,
        );
        assert_eq!(
            told(&place.roots()),
            [
                "grok h-1 [Tin] /h solder",
                "grok s-1 [Rivets] /g rivet\nriveted",
            ]
        );
    }

    #[test]
    fn the_histories_of_cursor_are_read() {
        let place = Place::new("cursor");
        place.write(
            "cursor/projects/w/agent-transcripts/c-1/c-1.jsonl",
            concat!(
                r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Monday</timestamp>\n<user_query>Hinge</user_query>"}]}}"#,
                "\n",
                r#"{"role":"assistant","message":{"content":[{"type":"text","text":"Hinged"}]}}"#,
                "\n",
            ),
        );
        place.write(
            "cursor/chats/hash/c-1/meta.json",
            r#"{"title":"Doors","cwd":"/c","createdAtMs":1}"#,
        );
        assert_eq!(
            told(&place.roots()),
            ["cursor c-1 [Doors] /c hinge\nhinged"]
        );
    }

    #[test]
    fn the_histories_of_antigravity_are_read() {
        let place = Place::new("antigravity");
        let record = |text: &str| {
            format!(
                "{{\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>\\n{text}\\n</USER_REQUEST>\",\"created_at\":\"2026-01-01T00:00:00Z\"}}\n"
            )
        };
        let logs = |id: &str| format!("antigravity/brain/{id}/.system_generated/logs");
        place.write(&format!("{}/transcript.jsonl", logs("a-1")), &record("Cut"));
        place.write(
            &format!("{}/transcript_full.jsonl", logs("a-1")),
            &(record("Carve")
                + "{\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"content\":\"Carved\"}\n"),
        );
        for (chunk, text) in [("chunk_10", "Second"), ("chunk_2", "First")] {
            place.write(
                &format!("{}/chunks/transcript/{chunk}.jsonl", logs("a-2")),
                &record(text),
            );
        }
        place.write(
            "antigravity/history.jsonl",
            "{\"conversationId\":\"a-1\",\"workspace\":\"/a\",\"timestamp\":1}\n",
        );
        place.write(
            "antigravity/cache/conversation_metadata.json",
            r#"{"conversations":{"a-2":{"summary":{"Title":"Chunks","WorkspaceURIs":["file:///tmp/x","file:///a%20b"]}}}}"#,
        );
        assert_eq!(
            told(&place.roots()),
            [
                "antigravity a-1 [Carve] /a carve\ncarved",
                "antigravity a-2 [Chunks] /a b first\nsecond",
            ]
        );
    }

    #[test]
    fn a_name_given_in_antigravity_is_read_from_its_database() {
        let place = Place::new("antigravity-db");
        place.write(
            "antigravity/brain/a-3/.system_generated/logs/transcript.jsonl",
            "{\"source\":\"USER\",\"type\":\"REQUEST\",\"content\":\"Etch\"}\n",
        );
        place.write("antigravity/conversation_summaries.db", "");
        rusqlite::Connection::open(place.path("antigravity/conversation_summaries.db"))
            .expect("database")
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT,
                    workspace_uris TEXT, parent_conversation_id TEXT);
                INSERT INTO conversation_summaries VALUES ('a-3', 'Plates', '[\"file:///p\"]', NULL);",
            )
            .expect("rows");
        assert_eq!(told(&place.roots()), ["antigravity a-3 [Plates] /p etch"]);
    }

    #[test]
    fn each_of_these_is_resumed() {
        assert_eq!(
            resume_arguments("antigravity", "a"),
            ["--conversation", "a"]
        );
        for agent in ["grok", "cursor"] {
            assert_eq!(resume_arguments(agent, "s"), ["--resume", "s"]);
        }
    }
}
