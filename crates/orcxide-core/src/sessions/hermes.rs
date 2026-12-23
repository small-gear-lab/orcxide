//! The histories of Hermes, in the `state.db` of its home and of each profile.
//!
//! What their records mean and where they are is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/hermes/session-scanner-hermes-sources.ts,
//! src/main/ai-vault/scanners/hermes/session-scanner-hermes-sqlite.ts,
//! src/main/ai-vault/scanners/hermes/hermes-state-db-schema.ts,
//! src/main/ai-vault/scanners/hermes/hermes-state-db-conversations.ts,
//! src/main/ai-vault/scanners/hermes/hermes-state-db-messages.ts and
//! src/main/ai-vault/scanners/hermes/hermes-state-db-activity.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, Row};
use serde_json::Value;

use super::databases::{candidate, columns, number, open, query, revision, seconds, split, text};
use super::{Candidate, Reading, entries, said};

/// The receipts of the gateway, which say what sessions are one to the user.
const RECEIPT: &str = "gateway.local_policy.v1:";

/// A session ended for one of these is followed by a new one of the same chat.
const RESETS: [&str; 6] = [
    "session_reset",
    "session_switch",
    "idle",
    "daily",
    "suspended",
    "resume_pending_expired",
];

#[derive(Debug, Default)]
struct Segment {
    id: String,
    parent: Option<String>,
    source: Option<String>,
    key: Option<String>,
    config: Value,
    directory: Option<String>,
    title: Option<String>,
    end: Option<String>,
    /// In milliseconds.
    started: u64,
    ended: Option<u64>,
    active: u64,
    put_away: bool,
}

impl Segment {
    fn of(row: &Row<'_>) -> Option<Self> {
        let config: Value = text(row, "model_config")
            .and_then(|config| serde_json::from_str(&config).ok())
            .unwrap_or(Value::Null);
        Some(Self {
            id: text(row, "id")?,
            parent: text(row, "parent_session_id"),
            source: text(row, "source"),
            key: text(row, "session_key"),
            config,
            directory: text(row, "cwd"),
            title: text(row, "title"),
            end: text(row, "end_reason"),
            started: seconds(row, "started_at"),
            ended: Some(seconds(row, "ended_at")).filter(|ended| *ended > 0),
            active: seconds(row, "last_activity_at"),
            put_away: number(row, "hidden") != 0 || number(row, "archived") != 0,
        })
    }

    fn marked(&self, mark: &str) -> bool {
        self.config.get(mark).is_some_and(|value| !value.is_null())
    }

    fn is_reset_of(&self, parent: Option<&Self>) -> bool {
        self.marked("_reset_from")
            || parent.is_some_and(|parent| {
                parent
                    .end
                    .as_deref()
                    .is_some_and(|end| RESETS.contains(&end))
                    && self.key.is_some()
                    && self.key == parent.key
            })
    }

    fn is_branch_of(&self, parent: Option<&Self>) -> bool {
        self.marked("_branched_from")
            || parent.is_some_and(|parent| {
                parent.end.as_deref() == Some("branched")
                    && parent.ended.is_some_and(|ended| self.started >= ended)
            })
    }

    /// Whether this goes on where `parent` was compressed.
    fn continues(&self, parent: &Self) -> bool {
        parent.end.as_deref() == Some("compression")
            && !self.marked("_branched_from")
            && !self.marked("_delegate_from")
            && !self.is_reset_of(Some(parent))
            && self.source.as_deref() != Some("tool")
    }
}

struct Database {
    segments: HashMap<String, Segment>,
    children: HashMap<String, Vec<String>>,
}

impl Database {
    fn read(db: &Connection) -> Self {
        let segments: HashMap<String, Segment> =
            query(db, "SELECT * FROM sessions", [], Segment::of)
                .into_iter()
                .map(|segment| (segment.id.clone(), segment))
                .collect();
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        for segment in segments.values() {
            if let Some(parent) = &segment.parent {
                children
                    .entry(parent.clone())
                    .or_default()
                    .push(segment.id.clone());
            }
        }
        Self { segments, children }
    }

    /// The session and those that go on from it, each after its compression.
    fn chain<'a>(&'a self, first: &'a Segment) -> Vec<&'a Segment> {
        let mut chain = vec![first];
        let mut seen = HashSet::from([first.id.as_str()]);
        let mut last = first;
        while last.end.as_deref() == Some("compression") {
            // One that was compressed again first, then an open one, then the latest.
            let next = self
                .children
                .get(&last.id)
                .into_iter()
                .flatten()
                .filter_map(|id| self.segments.get(id))
                .filter(|child| child.continues(last))
                .max_by_key(|child| {
                    let rank = match (child.end.as_deref(), child.ended) {
                        (Some("compression"), _) => 2,
                        (_, None) => 1,
                        _ => 0,
                    };
                    (
                        rank,
                        child.active.max(child.started),
                        child.started,
                        &child.id,
                    )
                });
            let Some(next) = next.filter(|next| seen.insert(next.id.as_str())) else {
                break;
            };
            chain.push(next);
            last = next;
        }
        chain
    }

    fn listable(&self, segment: &Segment) -> bool {
        let parent = segment.parent.as_ref().and_then(|id| self.segments.get(id));
        (segment.parent.is_none() || segment.is_branch_of(parent) || segment.is_reset_of(parent))
            && !segment.marked("_delegate_from")
            && segment.source.as_deref() != Some("tool")
            && !segment.put_away
    }
}

/// The session a receipt belongs to, and the sessions it took over from one another, the oldest first.
fn receipt(value: &str) -> Option<(String, Vec<String>)> {
    let value: Value = serde_json::from_str(value).ok()?;
    let owner = value.get("session_id")?.as_str()?.to_owned();
    let lineage = value
        .get("lineage")?
        .as_array()?
        .iter()
        .map(|id| id.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    Some((owner, lineage))
}

/// Where each conversation of a lineage starts: at the first, and after each reset.
fn starts<'a>(database: &Database, lineage: &'a [String]) -> Vec<&'a String> {
    lineage
        .iter()
        .enumerate()
        .filter(|(at, _)| {
            *at == 0
                || database
                    .segments
                    .get(&lineage[at - 1])
                    .is_some_and(|before| before.end.as_deref() == Some("session_reset"))
        })
        .map(|(_, id)| id)
        .collect()
}

/// `default` for the database of the home, else the name of the profile.
fn profile_of(file: &Path) -> &str {
    let profile = file.parent();
    let named = profile
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|name| name == "profiles");
    profile
        .filter(|_| named)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("default")
}

fn is_profile(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-');
    name != "default"
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(plain)
}

pub(super) fn find(home: &Path, found: &mut Vec<Candidate>, listed: &mut Vec<PathBuf>) {
    let profiles = entries(&home.join("profiles"))
        .into_iter()
        .filter(|profile| {
            profile
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_profile)
        });
    for directory in std::iter::once(home.to_owned()).chain(profiles) {
        let file = directory.join("state.db");
        let Some(db) = open(&file) else {
            continue;
        };
        listed.push(file.clone());
        conversations(&db, &file, found);
    }
}

fn conversations(db: &Connection, file: &Path, found: &mut Vec<Candidate>) {
    let database = Database::read(db);
    let sql = "SELECT session_id, COUNT(*) AS n, MAX(timestamp) AS last FROM messages \
               GROUP BY session_id";
    let messages: HashMap<String, (u64, u64)> = query(db, sql, [], |row| {
        Some((
            text(row, "session_id")?,
            (number(row, "n"), seconds(row, "last")),
        ))
    })
    .into_iter()
    .collect();
    let mut owners = HashMap::new();
    let mut superseded = HashSet::new();
    let sql = "SELECT value FROM state_meta WHERE key GLOB ?1";
    for (owner, lineage) in query(db, sql, [format!("{RECEIPT}*")], |row| {
        receipt(&text(row, "value")?)
    }) {
        let mut starts = starts(&database, &lineage);
        starts.pop();
        superseded.extend(starts.into_iter().cloned());
        for id in lineage {
            owners.insert(id, owner.clone());
        }
    }
    let mut newest: HashMap<&str, Candidate> = HashMap::new();
    for first in database.segments.values() {
        if !database.listable(first) || superseded.contains(&first.id) {
            continue;
        }
        let id = owners.get(&first.id).unwrap_or(&first.id);
        let mut count = 0;
        let mut millis = 0;
        let mut titles = Vec::new();
        for segment in database.chain(first) {
            let (said, last) = messages.get(&segment.id).copied().unwrap_or_default();
            count += said;
            millis = millis.max(last).max(segment.active).max(segment.started);
            titles.push(segment.title.as_deref());
        }
        // Without a message there is nothing to take up.
        if count == 0 {
            continue;
        }
        let revision = revision(&(count, titles));
        if let Some(session) = candidate("hermes", file, id, millis, revision)
            && newest
                .get(id.as_str())
                .is_none_or(|kept| kept.modified < session.modified)
        {
            newest.insert(id, session);
        }
    }
    found.extend(newest.into_values());
}

/// What a message says. What is made of parts is JSON behind a mark.
fn words(content: &str) -> String {
    content.strip_prefix("\0json:").map_or_else(
        || content.to_owned(),
        |parts| serde_json::from_str::<Value>(parts).map_or_default(|parts| said(&parts)),
    )
}

pub(super) fn read(key: &Path, reading: &mut Reading) -> Option<()> {
    let (file, id) = split(key)?;
    let db = open(file)?;
    let database = Database::read(&db);
    let sql = "SELECT value FROM state_meta WHERE key = ?1";
    let taken_over = query(&db, sql, [format!("{RECEIPT}{id}")], |row| {
        receipt(&text(row, "value")?)
    })
    .pop();
    let start = taken_over
        .as_ref()
        .and_then(|(_, lineage)| starts(&database, lineage).pop())
        .map_or(id, String::as_str);
    let first = database.segments.get(start).filter(|s| !s.put_away)?;
    let chain = database.chain(first);
    reading.id = Some(format!("{id}@{}", profile_of(file)));
    reading.named = chain.iter().rev().find_map(|s| s.title.clone());
    reading.directory = first
        .directory
        .as_deref()
        .or_else(|| first.config.get("cwd")?.as_str())
        .map(PathBuf::from);
    let has = columns(&db, "messages");
    let hidden_from_user = has.iter().any(|c| c == "display_metadata");
    let sql = "SELECT * FROM messages WHERE session_id = ?1 AND role IN ('user', 'assistant') \
               ORDER BY id";
    // A compression writes messages again: copies of one share a place, an id or a time.
    let mut shown: Vec<Option<(String, String)>> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for segment in chain {
        for (role, content, keys, removed) in query(&db, sql, [&segment.id], |row| {
            let metadata = text(row, "display_metadata")
                .filter(|_| hidden_from_user)
                .and_then(|m| serde_json::from_str::<Value>(&m).ok());
            if metadata.is_some_and(|m| {
                m.get("model_only")
                    .is_some_and(|v| v.as_bool() == Some(true) || v.as_u64() == Some(1))
            }) {
                return None;
            }
            let role = text(row, "role")?;
            let mut keys = Vec::new();
            if let Ok(order) = row.get::<_, i64>("display_order") {
                keys.push(format!("slot:{}:{order}", segment.id));
            }
            keys.extend(text(row, "message_uid").map(|uid| format!("uid:{uid}")));
            if keys.is_empty() {
                keys.push(format!("copy:{role}:{}", seconds(row, "timestamp")));
            }
            // Neither shown nor kept by a compression: taken back.
            let flag = |name| row.get::<_, i64>(name).ok();
            let removed = flag("active") == Some(0) && flag("compacted").unwrap_or(0) == 0;
            Some((
                role,
                text(row, "content").unwrap_or_default(),
                keys,
                removed,
            ))
        }) {
            let at = keys
                .iter()
                .find_map(|key| places.get(key).copied())
                .unwrap_or_else(|| {
                    shown.push(None);
                    shown.len() - 1
                });
            places.extend(keys.into_iter().map(|key| (key, at)));
            shown[at] = (!removed).then_some((role, content));
        }
    }
    for (role, content) in shown.into_iter().flatten() {
        reading.hear(&role, &words(&content));
    }
    (!reading.messages.is_empty()).then_some(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::super::resume_arguments;
    use super::super::testing::{Place, told};

    const TABLES: &str = "
        CREATE TABLE sessions (id TEXT, parent_session_id TEXT, started_at REAL, source TEXT,
            session_key TEXT, model_config TEXT, cwd TEXT, title TEXT, ended_at REAL, end_reason TEXT,
            hidden INTEGER, archived INTEGER);
        CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT,
            timestamp REAL, active INTEGER, compacted INTEGER);
        CREATE TABLE state_meta (key TEXT, value TEXT);
    ";

    fn database(place: &Place, file: &str, rows: &str) {
        place.write(file, "");
        Connection::open(place.path(file))
            .expect("database")
            .execute_batch(&format!("{TABLES}{rows}"))
            .expect("rows");
    }

    #[test]
    fn the_conversations_of_hermes_and_its_profiles_are_read() {
        let place = Place::new("hermes");
        database(
            &place,
            "hermes/state.db",
            "INSERT INTO sessions VALUES
                ('a', NULL, 1.5, 'cli', NULL, NULL, '/h', NULL, 2, 'compression', 0, 0),
                ('b', 'a', 2, 'cli', NULL, NULL, '/h', 'Wings', NULL, NULL, 0, 0),
                ('sub', 'b', 3, 'cli', NULL, '{\"_delegate_from\":\"b\"}', '/h', NULL, NULL, NULL, 0, 0),
                ('t', NULL, 3, 'tool', NULL, NULL, '/h', 'Tool', NULL, NULL, 0, 0),
                ('empty', NULL, 3, 'cli', NULL, NULL, '/h', 'Empty', NULL, NULL, 0, 0);
            INSERT INTO messages VALUES
                (1, 'a', 'user', 'Flap', 1.6, 0, 1),
                (2, 'a', 'user', 'taken back', 1.7, 0, 0),
                (3, 'b', 'user', 'Flap', 1.6, 1, 0),
                (4, 'b', 'assistant', char(0) || 'json:[{\"type\":\"text\",\"text\":\"Flapped\"}]', 2.5, 1, 0),
                (5, 'sub', 'user', 'delegated', 3, 1, 0),
                (6, 't', 'user', 'tool', 3, 1, 0);",
        );
        database(
            &place,
            "hermes/profiles/work/state.db",
            "INSERT INTO sessions VALUES
                ('w', NULL, 1, 'cli', NULL, '{\"cwd\":\"/w\"}', NULL, NULL, NULL, NULL, 0, 0);
            INSERT INTO messages VALUES (1, 'w', 'user', 'Glide', 1, 1, 0);",
        );
        assert_eq!(
            told(&place.roots()),
            [
                "hermes a@default [Wings] /h flap\nflapped",
                "hermes w@work [Glide] /w glide",
            ]
        );
        assert_eq!(
            resume_arguments("hermes", "w@work"),
            ["-p", "work", "--resume", "w"]
        );
    }
}
