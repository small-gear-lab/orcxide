//! The visited pages of another browser.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/foreign-sqlite-readers/readers/browser-history.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Value as Cell;

use super::chromium::{Snapshot, unix_time};
use crate::browser::history::{KEPT, Visit, normalized};
use crate::browser::kagi;

/// Why nothing was read.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    Locked,
    Unreadable,
}

#[derive(Debug, Clone, Copy)]
pub enum Format {
    Chromium,
    Firefox,
}

/// An address as it is kept: of the web, without a user name, a password or a session token.
fn kept_url(url: &str) -> Option<String> {
    if url.is_empty() || url.len() > 2048 {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or_default();
    (!host.is_empty()).then(|| kagi::redacted(&format!("{scheme}://{host}{after}")).into_owned())
}

/// The pages of the database `file`, the last visited first.
pub fn read(file: &Path, format: Format, scratch: &Path) -> Result<Vec<Visit>, Refused> {
    if !file.is_file() {
        return Err(Refused::NotFound);
    }
    let snapshot = Snapshot::take(file, scratch).ok_or(Refused::Locked)?;
    let asked = match format {
        Format::Chromium => {
            "SELECT url, title, visit_count, last_visit_time FROM urls
             WHERE hidden = 0 AND visit_count > 0 AND url != ''
             ORDER BY last_visit_time DESC LIMIT ?1"
        }
        Format::Firefox => {
            "SELECT url, title, visit_count, last_visit_date FROM moz_places
             WHERE hidden = 0 AND visit_count > 0 AND last_visit_date IS NOT NULL
             ORDER BY last_visit_date DESC LIMIT ?1"
        }
    };
    let rows = || -> rusqlite::Result<Vec<(Cell, Cell, Cell, Cell)>> {
        let database = snapshot.open()?;
        let mut asked = database.prepare(asked)?;
        let limit = i64::try_from(KEPT * 2).unwrap_or(i64::MAX);
        let rows = asked.query_map([limit], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect()
    };
    let rows = rows().map_err(|_| Refused::Unreadable)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    let mut seen = HashSet::new();
    let found = rows.into_iter().filter_map(|(url, title, count, at)| {
        let Cell::Text(url) = url else {
            return None;
        };
        let url = kept_url(&url)?;
        let Cell::Integer(at) = at else {
            return None;
        };
        // Both count in microseconds, Chromium from 1601 and Firefox from 1970.
        let at = match format {
            Format::Chromium if unix_time(at) > 0 => unix_time(at) * 1000 + at / 1000 % 1000,
            Format::Chromium => 0,
            Format::Firefox => at / 1000,
        };
        if at <= 0 || !seen.insert(normalized(&url)) {
            return None;
        }
        let title = match title {
            Cell::Text(title) => title.trim().chars().take(512).collect::<String>(),
            _ => String::new(),
        };
        let count = match count {
            Cell::Integer(count) if count > 0 => u32::try_from(count.min(100_000)).unwrap_or(1),
            _ => 1,
        };
        Some(Visit {
            title: kagi::redacted(&title).into_owned(),
            url,
            // A wrong clock must not keep a page at the top for good.
            last_visited_at: at.min(now),
            count,
        })
    });
    Ok(found.take(KEPT).collect())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::browser::import::sources::tests::scratch;

    #[test]
    fn the_pages_of_a_chromium_history_are_read_without_secrets() {
        let root = scratch("visits-of-others");
        let file = root.join("History");
        let database = Connection::open(&file).expect("database");
        database
            .execute_batch(
                "CREATE TABLE urls (url, title, visit_count, last_visit_time, hidden);
                INSERT INTO urls VALUES ('https://user:word@a.test/x', ' A ', 3, 13300000000000000, 0);
                INSERT INTO urls VALUES ('https://kagi.com/search?token=s&q=a', 'K', 1, 13200000000000000, 0);
                INSERT INTO urls VALUES ('chrome://version', 'no', 1, 13300000000000000, 0);
                INSERT INTO urls VALUES ('https://hidden.test/', 'no', 1, 13300000000000000, 1);",
            )
            .expect("written");
        drop(database);
        let found = read(&file, Format::Chromium, &root).expect("read");
        let urls: Vec<&str> = found.iter().map(|v| v.url.as_str()).collect();
        assert_eq!(urls, ["https://a.test/x", "https://kagi.com/search?q=a"]);
        assert_eq!(found[0].title, "A");
        assert_eq!(found[0].count, 3);
        assert_eq!(found[0].last_visited_at, 1_655_526_400_000);
        let missing = read(&root.join("none"), Format::Chromium, &root);
        assert_eq!(missing, Err(Refused::NotFound));
    }
}
