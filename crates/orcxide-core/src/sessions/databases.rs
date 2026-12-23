//! Sessions that are rows of a `SQLite` database. A database is opened read-only, and only read.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Params, Row};

use super::{Candidate, Stamp};

pub(super) fn open(file: &Path) -> Option<Connection> {
    // Never made: a database that is not there stays so.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(file, flags).ok()?;
    // The agent may be writing.
    db.busy_timeout(Duration::from_millis(1500)).ok()?;
    Some(db)
}

/// What `one` makes of each row. A statement the database does not fit gives nothing.
pub(super) fn query<T>(
    db: &Connection,
    sql: &str,
    values: impl Params,
    mut one: impl FnMut(&Row<'_>) -> Option<T>,
) -> Vec<T> {
    let mut found = Vec::new();
    let Ok(mut statement) = db.prepare(sql) else {
        return found;
    };
    let Ok(mut rows) = statement.query(values) else {
        return found;
    };
    while let Ok(Some(row)) = rows.next() {
        found.extend(one(row));
    }
    found
}

/// The columns of `table`, none when there is no such table. Releases of the agents differ in them.
pub(super) fn columns(db: &Connection, table: &str) -> Vec<String> {
    query(
        db,
        "SELECT name FROM pragma_table_info(?1)",
        [table],
        |row| row.get(0).ok(),
    )
}

/// The text in a column, when there is such a column and it holds some.
pub(super) fn text(row: &Row<'_>, column: &str) -> Option<String> {
    let text = row.get_ref(column).ok()?.as_str().ok()?;
    (!text.trim().is_empty()).then(|| text.to_owned())
}

/// The number in a column, or 0.
pub(super) fn number(row: &Row<'_>, column: &str) -> u64 {
    match row.get_ref(column) {
        Ok(ValueRef::Integer(number)) => u64::try_from(number).unwrap_or(0),
        _ => 0,
    }
}

/// Milliseconds of a column of seconds, which may have a fraction.
pub(super) fn seconds(row: &Row<'_>, column: &str) -> u64 {
    match row.get_ref(column) {
        Ok(ValueRef::Real(seconds)) => Duration::try_from_secs_f64(seconds)
            .map_or(0, |t| u64::try_from(t.as_millis()).unwrap_or(0)),
        _ => number(row, column).saturating_mul(1000),
    }
}

/// A number that differs when what stands for the content of a row does.
pub(super) fn revision(content: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

/// How many rows of `table` each session has.
pub(super) fn counts(db: &Connection, table: &str) -> HashMap<String, u64> {
    let sql = format!("SELECT session_id, COUNT(*) AS n FROM {table} GROUP BY session_id");
    query(db, &sql, [], |row| {
        Some((text(row, "session_id")?, number(row, "n")))
    })
    .into_iter()
    .collect()
}

/// The session `id` of the database `file`, changed at `millis`. `revision` differs when its content does.
pub(super) fn candidate(
    agent: &'static str,
    file: &Path,
    id: &str,
    millis: u64,
    revision: u64,
) -> Option<Candidate> {
    // The key is the file and the id, which must be told apart again.
    if id.contains('#') {
        return None;
    }
    let mut key = file.as_os_str().to_owned();
    key.push("#");
    key.push(id);
    Some(Candidate {
        agent,
        modified: millis / 1000,
        file: PathBuf::from(key),
        stamp: Stamp::of_row(millis, revision),
        row: true,
    })
}

/// The database and the id of a key that [`candidate`] made.
pub(super) fn split(key: &Path) -> Option<(&Path, &str)> {
    let (file, id) = key.to_str()?.rsplit_once('#')?;
    let file = Path::new(file);
    file.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e == "db" || e == "sqlite")
        .then_some((file, id))
}
