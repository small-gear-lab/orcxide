//! What `OpenCode` used, read from its databases.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
//! `src/main/opencode-usage/{opencode-database-discovery,opencode-usage-row-queries,opencode-usage-row-parsing}.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Params};
use serde_json::{Map, Value, json};

use super::{Event, Tokens};

/// A row, by the names of its columns.
type Row = Map<String, Value>;

/// The columns of a session that say what it used.
const USAGE: [&str; 6] = [
    "cost",
    "tokens_input",
    "tokens_output",
    "tokens_reasoning",
    "tokens_cache_read",
    "tokens_cache_write",
];
/// The other columns of a session, with what stands for one that is absent.
const META: [(&str, &str); 7] = [
    ("project_id", "NULL"),
    ("directory", "NULL"),
    ("title", "NULL"),
    ("model", "NULL"),
    ("fork_session_id", "NULL"),
    ("time_created", "0"),
    ("time_updated", "NULL"),
];

/// `opencode.db` and `opencode-<channel>.db` of the data directory; a path that is a file stands for itself.
/// The database of the usual name comes first, as it is the live one.
pub(super) fn databases(at: &Path) -> Vec<PathBuf> {
    if at.is_file() {
        return vec![at.to_owned()];
    }
    let Ok(entries) = std::fs::read_dir(at) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".db")?.strip_prefix("opencode"))
                .is_some_and(|channel| channel.is_empty() || channel.starts_with('-'))
        })
        .collect();
    found.sort_by_key(|path| (!path.ends_with("opencode.db"), path.clone()));
    found
}

fn query(db: &Connection, sql: &str, values: impl Params) -> Vec<Row> {
    let mut found = Vec::new();
    let Ok(mut statement) = db.prepare(sql) else {
        return found;
    };
    let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let Ok(mut rows) = statement.query(values) else {
        return found;
    };
    while let Ok(Some(row)) = rows.next() {
        let cells = names.iter().enumerate().map(|(at, name)| {
            let value = match row.get_ref(at) {
                Ok(ValueRef::Integer(number)) => json!(number),
                Ok(ValueRef::Real(number)) => json!(number),
                Ok(ValueRef::Text(text)) => json!(String::from_utf8_lossy(text)),
                _ => Value::Null,
            };
            (name.clone(), value)
        });
        found.push(cells.collect());
    }
    found
}

fn columns(db: &Connection, table: &str) -> HashSet<String> {
    query(
        db,
        "SELECT name FROM pragma_table_info(?1)",
        rusqlite::params![table],
    )
    .iter()
    .filter_map(|row| row.get("name")?.as_str().map(str::to_owned))
    .collect()
}

fn number(value: Option<&Value>) -> f64 {
    let number = match value {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    number.filter(|n| n.is_finite() && *n > 0.0).unwrap_or(0.0)
}

fn text(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// An object, also when it is written as a text.
fn object(value: Option<&Value>) -> Option<Row> {
    match value? {
        Value::Object(found) => Some(found.clone()),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()?
            .as_object()
            .cloned(),
        _ => None,
    }
}

fn extract(column: &str, path: &str) -> String {
    format!("CASE WHEN json_valid({column}) THEN json_extract({column}, '{path}') END")
}

/// The sessions of the tables that hold them: `session_v2` where it has one, else `session`.
fn session_source(tables: &[(&str, HashSet<String>)]) -> String {
    let selects: Vec<String> = tables
        .iter()
        .enumerate()
        .map(|(index, (table, _))| {
            // Lower tables only add what the higher ones leave out.
            let holders: Vec<(String, &HashSet<String>)> = tables[index..]
                .iter()
                .enumerate()
                .map(|(offset, (_, columns))| {
                    let alias = if offset == 0 {
                        "t".to_owned()
                    } else {
                        format!("o{}", index + offset)
                    };
                    (alias, columns)
                })
                .collect();
            let of = |name: &str| -> Vec<String> {
                holders
                    .iter()
                    .filter(|(_, columns)| columns.contains(name))
                    .map(|(alias, _)| format!("{alias}.{name}"))
                    .collect()
            };
            let meta = META.iter().map(|&(name, fallback)| {
                let found = of(name);
                let value = match found.as_slice() {
                    [] => fallback.to_owned(),
                    [one] => one.clone(),
                    _ if holders.len() == 1 => found[0].clone(),
                    _ => format!("COALESCE({}, {fallback})", found.join(", ")),
                };
                format!("{value} AS {name}")
            });
            // The highest figure of the generations, as a migration can drop messages.
            let usage = USAGE.iter().map(|&name| {
                let found = of(name);
                let value = if found.is_empty() {
                    "0".to_owned()
                } else if found.len() == 1 || holders.len() == 1 {
                    found[0].clone()
                } else {
                    let guarded: Vec<_> =
                        found.iter().map(|c| format!("COALESCE({c}, 0)")).collect();
                    format!("MAX({})", guarded.join(", "))
                };
                format!("{value} AS {name}")
            });
            let columns: Vec<String> = meta.chain(usage).collect();
            let mut joins = String::new();
            for (offset, (other, _)) in tables[index + 1..].iter().enumerate() {
                let alias = format!("o{}", index + offset + 1);
                let _ = write!(joins, " LEFT JOIN {other} {alias} ON {alias}.id = t.id");
            }
            let not: Vec<String> = tables[..index]
                .iter()
                .map(|(other, _)| format!("NOT EXISTS (SELECT 1 FROM {other} o WHERE o.id = t.id)"))
                .collect();
            let not = if not.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", not.join(" AND "))
            };
            format!(
                "SELECT t.id, {} FROM {table} t{joins}{not}",
                columns.join(", ")
            )
        })
        .collect();
    format!("({})", selects.join(" UNION ALL "))
}

/// The model of the newest answer that names one, for a session that names none.
fn latest_model(db: &Connection) -> String {
    if !columns(db, "session_message").contains("type") {
        return "NULL".to_owned();
    }
    let model = extract("sm.data", "$.model");
    format!(
        "(SELECT {model} FROM session_message sm WHERE sm.session_id = s.id AND sm.type = 'assistant' \
         AND typeof({model}) = 'text' AND TRIM({model}) != '' ORDER BY sm.time_created DESC, sm.id DESC LIMIT 1)"
    )
}

/// The messages that say what they used, by session. Those of `session_message` replace the frozen ones of
/// `message`.
fn messages(db: &Connection, sessions: &[Row]) -> HashMap<String, Vec<Row>> {
    let ids = sessions.iter().filter_map(|s| s.get("id")).cloned();
    let ids = Value::from(ids.collect::<Vec<_>>()).to_string();
    let forked: HashMap<&str, f64> = sessions
        .iter()
        .filter(|s| !s.get("fork_session_id").is_none_or(Value::is_null))
        .filter_map(|s| Some((s.get("id")?.as_str()?, number(s.get("time_created")))))
        .collect();
    let usage: Vec<String> = USAGE
        .iter()
        .map(|name| {
            let path = name.replace('_', ".");
            format!("json_extract(m.data, '$.{path}') AS {name}")
        })
        .collect();
    let usage = usage.join(", ");
    let read = |table: &str, is_usage: &str, model: &str| {
        let mut by_session = HashMap::<String, Vec<Row>>::new();
        if columns(db, table).is_empty() {
            return by_session;
        }
        let sql = format!(
            "SELECT m.session_id, m.time_created, {model} AS model, {usage} FROM {table} m \
             WHERE m.session_id IN (SELECT value FROM json_each(?1)) AND {is_usage} AND {} IS NOT NULL",
            extract("m.data", "$.tokens")
        );
        for row in query(db, &sql, rusqlite::params![ids]) {
            let Some(session) = text(row.get("session_id")) else {
                continue;
            };
            // A fork starts at nothing: what was copied into it is left out.
            let began = forked.get(session.as_str());
            if began.is_some_and(|&began| number(row.get("time_created")) < began) {
                continue;
            }
            by_session.entry(session).or_default().push(row);
        }
        by_session
    };
    let legacy_model = "CASE WHEN json_extract(m.data, '$.modelID') IS NOT NULL THEN \
        json_object('id', json_extract(m.data, '$.modelID'), 'providerID', json_extract(m.data, '$.providerID')) END";
    let live = if columns(db, "session_message").contains("type") {
        "m.type IN ('assistant', 'compaction')"
    } else {
        "1"
    };
    let assistant = format!("{} = 'assistant'", extract("m.data", "$.role"));
    let mut found = read("message", &assistant, legacy_model);
    found.extend(read(
        "session_message",
        live,
        "json_extract(m.data, '$.model')",
    ));
    found
}

/// The rows of the sessions that keep their own totals: one for each message, and one for what no message holds.
fn session_rows(db: &Connection, source: &str) -> Vec<Row> {
    let has_usage: Vec<String> = USAGE[1..].iter().map(|n| format!("s.{n}")).collect();
    let model = latest_model(db);
    let project = project_join(db);
    let sql = format!(
        "SELECT s.id, s.id AS session_id, s.time_created, s.time_updated, s.directory, s.title, p.worktree, \
         s.fork_session_id, COALESCE(NULLIF(TRIM(s.model), ''), {model}) AS session_model, s.cost, {} \
         FROM {source} s {project} WHERE (({}) > 0 OR s.cost > 0) ORDER BY s.time_created, s.id",
        has_usage.join(", "),
        has_usage.join(" + ")
    );
    let sessions = query(db, &sql, []);
    let messages = messages(db, &sessions);
    // Forks of the first OpenCode copy older messages, their time and usage included.
    let copied: HashSet<String> = ["message", "session_message"]
        .iter()
        .filter(|table| !columns(db, table).is_empty())
        .flat_map(|table| {
            let sql = format!(
                "SELECT DISTINCT m.time_created FROM {table} m JOIN {source} s ON s.id = m.session_id \
                 WHERE s.fork_session_id IS NULL AND m.time_created < s.time_created"
            );
            query(db, &sql, [])
        })
        .filter_map(|row| row.get("time_created").map(Value::to_string))
        .collect();
    let mut counted = HashSet::new();
    let mut found = Vec::new();
    for session in sessions {
        let id = text(session.get("id")).unwrap_or_default();
        let created = number(session.get("time_created"));
        // Which day is unknown, and only the first one never moves.
        let mut rest = session.clone();
        if created > 0.0 {
            rest.insert("time_updated".to_owned(), json!(created));
        }
        let mut split = Vec::new();
        for message in messages.get(&id).into_iter().flatten() {
            let time = number(message.get("time_created"));
            let mut row = session.clone();
            row.insert("time_created".to_owned(), json!(time));
            row.insert("time_updated".to_owned(), json!(time));
            if let Some(model) = text(message.get("model")) {
                row.insert("session_model".to_owned(), json!(model));
            }
            for name in USAGE {
                let used = number(message.get(name));
                row.insert(name.to_owned(), json!(used));
                let left = (number(rest.get(name)) - used).max(0.0);
                rest.insert(name.to_owned(), json!(left));
            }
            let stamp = message.get("time_created").map(Value::to_string);
            if stamp.is_some_and(|stamp| copied.contains(&stamp)) {
                let mut key = message.clone();
                key.remove("session_id");
                let key = Value::Object(key).to_string();
                if time < created && counted.contains(&key) {
                    continue;
                }
                counted.insert(key);
            }
            split.push(row);
        }
        // Subtracting costs can leave a trace that is no real cost.
        if number(rest.get("cost")) < 1e-6 {
            rest.insert("cost".to_owned(), json!(0));
        }
        found.push(rest);
        found.append(&mut split);
    }
    for row in &mut found {
        let of = |name| number(row.get(name));
        let total: f64 = USAGE[1..].iter().map(|n| of(*n)).sum();
        let data = json!({
            "cost": of("cost"),
            "tokens": {
                "input": of("tokens_input"),
                "output": of("tokens_output"),
                "reasoning": of("tokens_reasoning"),
                "total": total,
                "cache": {"read": of("tokens_cache_read"), "write": of("tokens_cache_write")},
            },
        });
        row.insert("data".to_owned(), data);
    }
    found
}

fn project_join(db: &Connection) -> &'static str {
    if columns(db, "project").is_empty() {
        "LEFT JOIN (SELECT NULL AS id, NULL AS worktree) p ON 1 = 0"
    } else {
        "LEFT JOIN project p ON p.id = s.project_id"
    }
}

/// Each row that says what was used, however the database of this release keeps it.
fn rows(db: &Connection) -> Vec<Row> {
    let tables: Vec<(&str, HashSet<String>)> = ["session_v2", "session"]
        .into_iter()
        .map(|table| (table, columns(db, table)))
        .filter(|(_, columns)| columns.contains("id"))
        .collect();
    if tables.is_empty() {
        return Vec::new();
    }
    let source = session_source(&tables);
    // The totals of the sessions also hold usage that no message explains.
    let totals = tables
        .iter()
        .any(|(_, columns)| USAGE[..5].iter().all(|name| columns.contains(*name)));
    if totals {
        let found = session_rows(db, &source);
        if !found.is_empty() {
            return found;
        }
    }
    let project = project_join(db);
    let message_columns = "s.directory, s.title, p.worktree, s.model AS session_model";
    if !columns(db, "session_message").is_empty() {
        let answer = if columns(db, "session_message").contains("type") {
            "sm.type = 'assistant'".to_owned()
        } else {
            format!("{} IS NOT NULL", extract("sm.data", "$.tokens.input"))
        };
        let sql = format!(
            "SELECT sm.id, sm.session_id, sm.time_created, sm.time_updated, sm.data, {message_columns} \
             FROM session_message sm JOIN {source} s ON s.id = sm.session_id {project} WHERE {answer} \
             ORDER BY sm.time_created, sm.id"
        );
        let found = query(db, &sql, []);
        if !found.is_empty() {
            return found;
        }
    }
    let sql = format!(
        "SELECT m.id, m.session_id, m.time_created, m.time_updated, m.data, {message_columns} \
         FROM message m JOIN {source} s ON s.id = m.session_id {project} WHERE {} = 'assistant' \
         ORDER BY m.time_created, m.id",
        extract("m.data", "$.role")
    );
    query(db, &sql, [])
}

/// Seconds since 1970 of a time in seconds or milliseconds.
#[expect(clippy::cast_possible_truncation, reason = "a time of today")]
fn seconds(value: Option<&Value>) -> Option<i64> {
    let number = number(value);
    let seconds = if number < 1e10 {
        number
    } else {
        number / 1000.0
    };
    (number > 0.0).then_some(seconds as i64)
}

fn model(data: &Row, session: Option<&Value>) -> Option<String> {
    let of = |found: &Row, name: &str, other: &str| {
        text(found.get(name)).or_else(|| text(found.get(other)))
    };
    let named = |id: String, provider: Option<String>| match provider {
        Some(provider) => format!("{provider}/{id}"),
        None => id,
    };
    if let Some(id) = of(data, "modelID", "modelId") {
        return Some(named(id, of(data, "providerID", "providerId")));
    }
    let found = object(data.get("model")).or_else(|| object(session))?;
    let id = of(&found, "modelID", "id")?;
    Some(named(id, text(found.get("providerID"))))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "counts of tokens, which are whole and not negative"
)]
fn event(row: &Row) -> Option<Event> {
    let data = object(row.get("data"))?;
    let tokens = object(data.get("tokens"))?;
    let cache = object(tokens.get("cache")).unwrap_or_default();
    let count = |value: Option<&Value>| number(value) as u64;
    let cached = count(cache.get("read")) + count(cache.get("write"));
    // `OpenCode` tells the input that was not cached; Orca counts both.
    let input = count(tokens.get("input")) + cached;
    let output = count(tokens.get("output"));
    let reasoning = count(tokens.get("reasoning"));
    let total = count(tokens.get("total")).max(input + output + reasoning);
    let cost = number(data.get("cost"));
    if total == 0 && cost <= 0.0 {
        return None;
    }
    let time = object(data.get("time")).unwrap_or_default();
    let at = [
        time.get("completed"),
        time.get("created"),
        row.get("time_updated"),
        row.get("time_created"),
    ]
    .into_iter()
    .find_map(seconds)?;
    let path = object(data.get("path")).unwrap_or_default();
    Some(Event {
        session: text(row.get("session_id"))?,
        at,
        model: model(&data, row.get("session_model")),
        cwd: text(path.get("cwd"))
            .or_else(|| text(row.get("directory")))
            .or_else(|| text(row.get("worktree"))),
        branch: None,
        tokens: Tokens {
            input,
            output,
            cache_read: cached,
            reasoning,
            total,
            ..Tokens::default()
        },
        key: None,
        fast: false,
        cost: (cost > 0.0).then_some(cost),
    })
}

/// What the sessions of a database used.
pub(super) fn read(file: &Path) -> Vec<Event> {
    // Never made: a database that is not there stays so.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(db) = Connection::open_with_flags(file, flags) else {
        return Vec::new();
    };
    // The agent may be writing.
    if db.busy_timeout(Duration::from_millis(1500)).is_err() {
        return Vec::new();
    }
    let found = rows(&db);
    let events = found.iter().filter_map(event);
    // A session that a second database copied counts from the live one, which is read first.
    let mut keyed = BTreeMap::<String, usize>::new();
    events
        .map(|mut event| {
            let nth = keyed.entry(event.session.clone()).or_default();
            *nth += 1;
            event.key = Some(format!("{}#{nth}", event.session));
            event
        })
        .collect()
}
