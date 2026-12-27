//! The histories of `OpenCode`, of `OpenCode` 2 and of `ZCode`.
//!
//! What their records mean and where they are is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/opencode/session-scanner-opencode-parser.ts,
//! src/main/ai-vault/scanners/opencode/session-scanner-opencode-sources.ts,
//! src/main/ai-vault/scanners/opencode/sqlite/session-scanner-opencode-sqlite.ts,
//! src/main/ai-vault/scanners/opencode/sqlite/session-scanner-opencode-sqlite-list.ts,
//! src/main/ai-vault/scanners/opencode/sqlite/session-scanner-opencode-sqlite-discovery.ts,
//! src/main/ai-vault/scanners/opencode2/session-scanner-opencode2-sqlite.ts,
//! src/main/ai-vault/scanners/opencode2/session-scanner-opencode2-sqlite-list.ts,
//! src/main/ai-vault/scanners/opencode2/session-scanner-opencode2-message.ts,
//! src/main/native-chat/transcript-history/opencode/opencode2-session-parts.ts,
//! src/main/ai-vault/scanners/zcode/session-scanner-zcode-sources.ts,
//! src/main/ai-vault/scanners/zcode/session-scanner-zcode-order.ts and
//! src/main/ai-vault/scanners/zcode/session-scanner-zcode-visibility.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;

use super::databases::{candidate, columns, counts, number, open, query, split, text};
use super::{Candidate, Reading, Roots, document, entries, said};

/// Find the sessions, and add the databases that were listed to `listed`.
pub(super) fn find(roots: &Roots, found: &mut Vec<Candidate>, listed: &mut Vec<PathBuf>) {
    let databases = databases(roots);
    // The ids that a database holds: their older files are not looked at.
    let mut held = HashSet::new();
    let mut rows: HashMap<(&'static str, String), Candidate> = HashMap::new();
    for file in &databases {
        let Some(db) = open(file) else {
            continue;
        };
        listed.push(file.clone());
        let beta = file
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| matches!(n, "opencode-next.db" | "opencode-local.db"));
        let mut list = |agent, sessions: Vec<(String, Candidate)>| {
            for (id, session) in sessions {
                let kept = rows.get(&(agent, id.clone()));
                if kept.is_none_or(|kept| kept.modified < session.modified) {
                    rows.insert((agent, id), session);
                }
            }
        };
        if !beta {
            held.extend(ids(&db, "session"));
            list("opencode", v1_sessions(&db, "opencode", file));
        }
        held.extend(ids(&db, "session_v2"));
        list("opencode2", v2_sessions(&db, file));
    }
    found.extend(rows.into_values());
    legacy_sessions(&roots.opencode.join("storage"), &held, found);
    if let Some(db) = open(&roots.zcode) {
        listed.push(roots.zcode.clone());
        found.extend(
            v1_sessions(&db, "zcode", &roots.zcode)
                .into_iter()
                .map(|(_, session)| session),
        );
    }
}

/// `opencode.db` and `opencode-<channel>.db`, and the one `OPENCODE_DB` names.
fn databases(roots: &Roots) -> Vec<PathBuf> {
    let mut found = entries(&roots.opencode);
    found.retain(|file| {
        file.file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".db")?.strip_prefix("opencode"))
            .is_some_and(|channel| channel.is_empty() || channel.starts_with('-'))
    });
    if let Some(named) = &roots.opencode_db
        && !found.contains(named)
    {
        found.push(named.clone());
    }
    found
}

fn ids(db: &Connection, table: &str) -> Vec<String> {
    let sql = format!("SELECT id FROM {table}");
    query(db, &sql, [], |row| text(row, "id"))
}

/// The conditions that leave out children and what was put away.
fn top_level(columns: &[String]) -> String {
    let mut conditions = String::new();
    for column in ["parent_id", "time_archived"] {
        if columns.iter().any(|c| c == column) {
            conditions.push_str(" AND ");
            conditions.push_str(column);
            conditions.push_str(" IS NULL");
        }
    }
    conditions
}

/// The time the move to `OpenCode` 2 was completed, when it was.
fn moved_at(db: &Connection) -> Option<u64> {
    let sql = "SELECT value, time_updated FROM kv WHERE key = 'migration.v1-v2'";
    query(db, sql, [], |row| {
        let value: Value = serde_json::from_str(&text(row, "value")?).ok()?;
        (value.get("phase")?.as_str()? == "completed").then(|| number(row, "time_updated"))
    })
    .pop()
}

fn v1_sessions(db: &Connection, agent: &'static str, file: &Path) -> Vec<(String, Candidate)> {
    let has = columns(db, "session");
    let mut wanted = format!(
        "SELECT id, time_created, time_updated FROM session WHERE 1=1{}",
        top_level(&has)
    );
    if agent == "opencode" && !columns(db, "session_v2").is_empty() {
        wanted.push_str(" AND id NOT IN (SELECT id FROM session_v2)");
        // What was copied to the new form is listed there; what an old release wrote since stays here.
        if let Some(moved) = moved_at(db) {
            wanted = format!("{wanted} AND (time_created > {moved} OR time_updated > {moved})");
        }
    }
    listed_rows(db, agent, file, &wanted, &counts(db, "message"))
}

fn v2_sessions(db: &Connection, file: &Path) -> Vec<(String, Candidate)> {
    let has = columns(db, "session_v2");
    if has.is_empty() {
        return Vec::new();
    }
    let wanted = format!(
        "SELECT id, time_created, time_updated FROM session_v2 WHERE 1=1{}",
        top_level(&has)
    );
    let mut revisions = counts(db, "session_message");
    for (id, parts) in counts(db, "session_part") {
        *revisions.entry(id).or_default() += parts;
    }
    listed_rows(db, "opencode2", file, &wanted, &revisions)
}

fn listed_rows(
    db: &Connection,
    agent: &'static str,
    file: &Path,
    sql: &str,
    revisions: &HashMap<String, u64>,
) -> Vec<(String, Candidate)> {
    query(db, sql, [], |row| {
        let id = text(row, "id")?;
        let millis = match number(row, "time_updated") {
            0 => number(row, "time_created"),
            updated => updated,
        };
        let revision = revisions.get(&id).copied().unwrap_or(0);
        let found = candidate(agent, file, &id, millis, revision)?;
        Some((id, found))
    })
}

pub(super) fn read(agent: &str, key: &Path, reading: &mut Reading) -> Option<()> {
    let Some((file, id)) = split(key) else {
        return legacy(key, reading);
    };
    let db = open(file)?;
    // The id says it where the name does not: `OpenCode` 2 is installed as `opencode` too.
    let in_2 = agent != "zcode" && {
        let sql = "SELECT id FROM session_v2 WHERE id = ?1";
        !query(&db, sql, [id], |row| text(row, "id")).is_empty()
    };
    let table = if in_2 { "session_v2" } else { "session" };
    // Every column: which there are depends on the release.
    let sql = format!("SELECT * FROM {table} WHERE id = ?1");
    let (title, directory) = query(&db, &sql, [id], |row| {
        Some((text(row, "title"), text(row, "directory")))
    })
    .pop()?;
    reading.id = Some(id.to_owned());
    reading.named = title;
    reading.directory = directory.map(PathBuf::from);
    if in_2 {
        v2_messages(&db, id, reading);
    } else {
        v1_messages(&db, agent, id, reading);
    }
    Some(())
}

fn parsed(text: Option<String>) -> Value {
    text.and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn v1_messages(db: &Connection, agent: &str, id: &str, reading: &mut Reading) {
    // `ZCode` numbers its records where their times do not tell the order.
    let order = |table: &str, alias: &str| {
        let numbered = agent == "zcode" && columns(db, table).iter().any(|c| c == "sequence");
        let first = if numbered {
            format!("{alias}.sequence IS NULL, {alias}.sequence, ")
        } else {
            String::new()
        };
        format!("{first}{alias}.time_created")
    };
    let sql = format!(
        "SELECT m.id AS id, m.data AS data, p.data AS part FROM message m \
         JOIN part p ON p.message_id = m.id WHERE m.session_id = ?1 ORDER BY {}, m.id, {}, p.rowid",
        order("message", "m"),
        order("part", "p"),
    );
    // The parts of one message are one thing said.
    let mut said: Vec<(String, String, String)> = Vec::new();
    for (message, data, part) in query(db, &sql, [id], |row| {
        Some((
            text(row, "id")?,
            parsed(text(row, "data")),
            parsed(text(row, "part")),
        ))
    }) {
        // What `ZCode` does not show.
        let hidden = data
            .pointer("/semantics/transcriptVisibility")
            .and_then(Value::as_str)
            == Some("hidden");
        let role = data.get("role").and_then(Value::as_str);
        if reading.chat {
            if let Some(role @ ("user" | "assistant")) = role.filter(|_| !hidden) {
                reading.opencode_part(role, &part);
            }
            continue;
        }
        let (Some(role @ ("user" | "assistant")), Some("text"), Some(words)) = (
            role,
            part.get("type").and_then(Value::as_str),
            part.get("text").and_then(Value::as_str),
        ) else {
            continue;
        };
        if hidden {
            continue;
        }
        match said.last_mut() {
            Some((last, _, all)) if *last == message => {
                all.push('\n');
                all.push_str(words);
            }
            _ => said.push((message, role.to_owned(), words.to_owned())),
        }
    }
    for (_, role, words) in said {
        reading.hear(&role, &words);
    }
}

/// The text of a message of `OpenCode` 2: `text`, or the parts of `content` that are text.
fn v2_text(data: &Value) -> String {
    if let Some(text) = data.get("text") {
        return said(text);
    }
    data.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text")?.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn v2_messages(db: &Connection, id: &str, reading: &mut Reading) {
    let order = if columns(db, "session_message").iter().any(|c| c == "seq") {
        "time_created, seq"
    } else {
        "time_created"
    };
    let sql = format!("SELECT * FROM session_message WHERE session_id = ?1 ORDER BY {order}");
    let messages = query(db, &sql, [id], |row| {
        Some((
            text(row, "id").unwrap_or_default(),
            text(row, "type")?,
            parsed(text(row, "data")),
        ))
    });
    for (message, role, mut data) in messages {
        if role != "user" && role != "assistant" {
            continue;
        }
        // `OpenCode` 2.4 keeps each part of an answer in a row of its own, and `content` empty.
        if role == "assistant"
            && data
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        {
            let sql = "SELECT data FROM session_part WHERE session_id = ?1 AND message_id = ?2 \
                       ORDER BY ordinal";
            let parts = query(db, sql, [id, message.as_str()], |row| {
                Some(parsed(text(row, "data")))
            });
            data["content"] = Value::Array(parts);
        }
        match data.get("content").and_then(Value::as_array) {
            Some(parts) if reading.chat => {
                for part in parts {
                    reading.opencode_part(&role, part);
                }
            }
            _ => reading.hear(&role, &v2_text(&data)),
        }
    }
}

/// The files of releases before the database: `storage/session/<project>/<id>.json`.
fn legacy_sessions(storage: &Path, held: &HashSet<String>, found: &mut Vec<Candidate>) {
    for project in entries(&storage.join("session")) {
        let files = if project.is_dir() {
            entries(&project)
        } else {
            vec![project]
        };
        for file in files {
            let Some(id) = file.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if file.extension().is_some_and(|e| e == "json") && !held.contains(id) {
                let messages = storage.join("message").join(id);
                found.extend(Candidate::of("opencode", file, &[messages]));
            }
        }
    }
}

fn legacy(file: &Path, reading: &mut Reading) -> Option<()> {
    let session = document(file)?;
    let field = |name| session.get(name).and_then(Value::as_str);
    let id = field("id")
        .map(str::to_owned)
        .or_else(|| file.file_stem()?.to_str().map(str::to_owned))?;
    reading.named = field("title").map(str::to_owned);
    reading.directory = field("directory").map(PathBuf::from);
    let storage = file
        .ancestors()
        .find(|path| path.file_name().is_some_and(|n| n == "session"))?
        .parent()?;
    let mut messages: Vec<(u64, PathBuf, Value)> = entries(&storage.join("message").join(&id))
        .into_iter()
        .filter_map(|file| {
            let message = document(&file)?;
            let created = message.pointer("/time/created").and_then(Value::as_u64);
            Some((created.unwrap_or(0), file, message))
        })
        .collect();
    messages.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    for (_, file, message) in messages {
        let Some(role @ ("user" | "assistant")) = message.get("role").and_then(Value::as_str)
        else {
            continue;
        };
        let mut words = message.get("content").map_or_default(said);
        if words.is_empty()
            && let Some(name) = file.file_stem()
        {
            words = entries(&storage.join("part").join(name))
                .iter()
                .filter_map(|part| document(part))
                .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|part| Some(part.get("text")?.as_str()?.to_owned()))
                .collect::<Vec<_>>()
                .join("\n");
        }
        if words.is_empty() {
            let summary = |name| message.get("summary")?.get(name)?.as_str();
            summary("body")
                .or_else(|| summary("title"))
                .unwrap_or_default()
                .clone_into(&mut words);
        }
        reading.hear(role, &words);
    }
    reading.id = Some(id);
    Some(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::super::testing::{Place, told};
    use super::super::{resume_arguments, sessions};

    fn database(place: &Place, file: &str, sql: &str) -> Connection {
        place.write(file, "");
        let db = Connection::open(place.path(file)).expect("database");
        db.execute_batch(sql).expect("rows");
        db
    }

    const V1: &str = "
        CREATE TABLE IF NOT EXISTS session (id TEXT, title TEXT, directory TEXT, time_created INTEGER,
            time_updated INTEGER, parent_id TEXT, time_archived INTEGER);
        CREATE TABLE message (id TEXT, session_id TEXT, data TEXT, time_created INTEGER);
        CREATE TABLE part (message_id TEXT, data TEXT, time_created INTEGER);
        INSERT INTO session VALUES ('ses_1', 'Looms', '/o', 1000, 2000, NULL, NULL),
            ('ses_child', 'child', '/o', 1000, 2000, 'ses_1', NULL),
            ('ses_old', 'archived', '/o', 1000, 2000, NULL, 1500);
        INSERT INTO message VALUES ('m1', 'ses_1', '{\"role\":\"user\"}', 1),
            ('m2', 'ses_1', '{\"role\":\"assistant\"}', 2);
        INSERT INTO part VALUES ('m1', '{\"type\":\"text\",\"text\":\"Weave\"}', 1),
            ('m2', '{\"type\":\"tool\",\"tool\":\"bash\"}', 2),
            ('m2', '{\"type\":\"text\",\"text\":\"Woven\"}', 3);
    ";

    #[test]
    fn the_databases_and_older_files_of_opencode_are_read() {
        let place = Place::new("opencode");
        database(&place, "opencode/opencode.db", V1);
        database(
            &place,
            "opencode/opencode-next.db",
            "CREATE TABLE session_v2 (id TEXT, title TEXT, directory TEXT, time_created INTEGER,
                time_updated INTEGER, parent_id TEXT, time_archived INTEGER);
            CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, data TEXT,
                time_created INTEGER, seq INTEGER);
            CREATE TABLE session_part (message_id TEXT, session_id TEXT, ordinal INTEGER, data TEXT,
                time_updated INTEGER);
            INSERT INTO session_v2 VALUES ('ses_2', NULL, '/two', 1000, 3000, NULL, NULL);
            INSERT INTO session_message VALUES ('a', 'ses_2', 'user', '{\"text\":\"Spin\"}', 1, 1),
                ('b', 'ses_2', 'assistant', '{\"content\":[]}', 2, 2);
            INSERT INTO session_part VALUES
                ('b', 'ses_2', 1, '{\"type\":\"text\",\"text\":\"Spun\"}', 2);",
        );
        place.write(
            "opencode/storage/session/p/ses_json.json",
            r#"{"id":"ses_json","directory":"/j","time":{"created":1,"updated":2}}"#,
        );
        // The database holds this one.
        place.write(
            "opencode/storage/session/p/ses_1.json",
            r#"{"id":"ses_1","title":"Stale"}"#,
        );
        place.write(
            "opencode/storage/message/ses_json/msg_1.json",
            r#"{"role":"user","time":{"created":1}}"#,
        );
        place.write(
            "opencode/storage/part/msg_1/prt_1.json",
            r#"{"type":"text","text":"Dye"}"#,
        );
        assert_eq!(
            told(&place.roots()),
            [
                "opencode ses_1 [Looms] /o weave\nwoven",
                "opencode ses_json [Dye] /j dye",
                "opencode2 ses_2 [Spin] /two spin\nspun",
            ]
        );
        assert_eq!(resume_arguments("opencode", "s"), ["--session", "s"]);
        assert_eq!(resume_arguments("opencode2", "s"), ["--session", "s"]);
    }

    #[test]
    fn a_row_is_read_again_when_it_changed_and_forgotten_when_it_is_gone() {
        let place = Place::new("rows");
        let db = database(&place, "opencode/opencode.db", V1);
        let roots = place.roots();
        let cache = place.path("cache.json");
        let titles = || -> Vec<String> {
            sessions(&roots, 10, Some(&cache))
                .into_iter()
                .map(|s| s.title)
                .collect()
        };
        assert_eq!(titles(), ["Looms"]);
        assert!(
            std::fs::read_to_string(&cache)
                .expect("cache")
                .contains("weave")
        );
        db.execute_batch(
            "UPDATE session SET title = 'Rugs', time_updated = 9000 WHERE id = 'ses_1'",
        )
        .expect("update");
        assert_eq!(titles(), ["Rugs"]);
        db.execute_batch("DELETE FROM session").expect("delete");
        assert_eq!(titles(), [""; 0]);
        // What was said does not stay behind in the cache.
        assert!(
            !std::fs::read_to_string(&cache)
                .expect("cache")
                .contains("weave")
        );
    }

    #[test]
    fn the_database_of_zcode_is_read_without_what_it_hides() {
        let place = Place::new("zcode");
        let db = database(&place, "zcode/db.sqlite", V1);
        db.execute_batch(
            "INSERT INTO message VALUES ('m0', 'ses_1',
                '{\"role\":\"user\",\"semantics\":{\"transcriptVisibility\":\"hidden\"}}', 0);
            INSERT INTO part VALUES ('m0', '{\"type\":\"text\",\"text\":\"put in\"}', 0);",
        )
        .expect("rows");
        assert_eq!(
            told(&place.roots()),
            ["zcode ses_1 [Looms] /o weave\nwoven"]
        );
        assert_eq!(resume_arguments("zcode", "s"), ["--resume", "s"]);
    }
}
