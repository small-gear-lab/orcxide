//! The cookies of a Chromium browser.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/chromium/chromium-cookie-snapshot.ts`, `prepare-import.ts`, `scan-source-rows.ts`,
//! `finalize-import.ts`, `sources/chromium-cookie-time.ts`, `sources/browser-cookie-source-partition.ts` and
//! `policy/cookie-import-site-filter.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Value as Cell;
use rusqlite::{Connection, OpenFlags};
use serde_json::json;

use super::decrypt::{Keys, latin1};
use super::sites;
use super::sources::cookie_database;
use crate::browser::cookies::{Cookie, Read, same_site_of};

/// Seconds from the year 1601, which Chromium counts from, to 1970.
const EPOCH: i64 = 11_644_473_600;

/// Why nothing was read, as Orca names it.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NoDatabase,
    CopyFailed,
    NoCookies,
    NoCookiesForSites,
    Unreadable,
    /// Every one that was found is expired or cannot be taken.
    NoValidCookies,
}

/// A directory of copies that is removed with what is in it.
pub struct Snapshot {
    directory: PathBuf,
    pub file: PathBuf,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn state(file: &Path) -> Option<(u64, u64, u64, i64, i64)> {
    let found = fs::metadata(file).ok()?;
    Some((
        found.dev(),
        found.ino(),
        found.len(),
        found.mtime(),
        found.mtime_nsec(),
    ))
}

impl Snapshot {
    /// A copy of the database `source`, with what was not yet written into it, in a new directory of `scratch` that
    /// only this person can read. A browser holds its database while it runs, so it is read from a copy.
    pub fn take(source: &Path, scratch: &Path) -> Option<Self> {
        static TAKEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let number = TAKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let directory = scratch.join(format!("orcxide-import-{}-{number}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .ok()?;
        let file = directory.join(source.file_name()?);
        let snapshot = Self { directory, file };
        let with = |path: &Path| PathBuf::from(format!("{}-wal", path.display()));
        for _ in 0..5 {
            let (database, log) = (state(source), state(&with(source)));
            let _ = fs::remove_file(with(&snapshot.file));
            fs::copy(source, &snapshot.file).ok()?;
            if log.is_some() && fs::copy(with(source), with(&snapshot.file)).is_err() {
                continue;
            }
            if database == state(source) && log == state(&with(source)) {
                return Some(snapshot);
            }
        }
        None
    }

    pub fn open(&self) -> rusqlite::Result<Connection> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let database = Connection::open_with_flags(&self.file, flags)?;
        // The file is another program's: nothing that it defines is run.
        database.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA query_only = ON;")?;
        Ok(database)
    }
}

/// A row by the names of its columns.
type Row = BTreeMap<String, Cell>;

fn rows(database: &Connection) -> rusqlite::Result<Vec<Row>> {
    let mut asked = database.prepare("SELECT * FROM cookies ORDER BY rowid")?;
    let names: Vec<String> = asked.column_names().map(str::to_owned).collect();
    let rows = asked.query_map([], |row| {
        (0..names.len())
            .map(|at| Ok((names[at].clone(), row.get::<_, Cell>(at)?)))
            .collect::<rusqlite::Result<Row>>()
    })?;
    rows.collect()
}

fn text<'a>(row: &'a Row, column: &str) -> &'a str {
    match row.get(column) {
        Some(Cell::Text(text)) => text,
        _ => "",
    }
}

const fn number(row_value: Option<&Cell>) -> Option<i64> {
    match row_value {
        Some(Cell::Integer(number)) => Some(*number),
        _ => None,
    }
}

/// The schema of the database, which says how values are encrypted.
fn schema(database: &Connection) -> Option<i64> {
    let version: Cell = database
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |row| {
            row.get(0)
        })
        .ok()?;
    let version = match version {
        Cell::Integer(number) => number,
        Cell::Text(text) => text.parse().ok()?,
        _ => return None,
    };
    (version > 0).then_some(version)
}

/// Seconds since 1970 of a time of Chromium; 0 for none.
pub const fn unix_time(chromium: i64) -> i64 {
    if chromium == 0 {
        return 0;
    }
    let seconds = chromium / 1_000_000 - EPOCH;
    if seconds < 0 { 0 } else { seconds }
}

/// The site under which a partitioned cookie is kept: a scheme and a host, and nothing else.
fn partition_site(said: &str) -> Option<String> {
    let (scheme, rest) = said.split_once("://")?;
    let host = rest.strip_suffix('/').unwrap_or(rest);
    let plain = !host.is_empty() && !host.contains(['/', '?', '#', '@', ' ']);
    let port = host.rsplit(']').next().is_some_and(|end| end.contains(':'));
    (matches!(scheme, "http" | "https") && plain && !port).then(|| format!("{scheme}://{host}"))
}

/// The partition of a row; an error for one that cannot be said again.
fn partition(row: &Row) -> Result<Option<serde_json::Value>, ()> {
    let Some(site) = row.get("top_frame_site_key") else {
        // Databases without the column have no partitioned cookies.
        return Ok(None);
    };
    let Cell::Text(site) = site else {
        return Err(());
    };
    if site.is_empty() {
        return Ok(None);
    }
    let site = partition_site(site).ok_or(())?;
    let ancestor = match number(row.get("has_cross_site_ancestor")) {
        Some(flag @ (0 | 1)) => flag == 1,
        _ => return Err(()),
    };
    Ok(Some(
        json!({ "topLevelSite": site, "hasCrossSiteAncestor": ancestor }),
    ))
}

/// The cookies of the profile in `folder`, of `only` these sites when some are named. `keys` is asked for only when
/// there is something to decrypt, as it may ask the person to unlock the keyring.
pub fn cookies(
    folder: &Path,
    scratch: &Path,
    only: Option<&[String]>,
    keys: impl FnOnce() -> Keys,
) -> Result<Read, Refused> {
    let source = cookie_database(folder).ok_or(Refused::NoDatabase)?;
    let snapshot = Snapshot::take(&source, scratch).ok_or(Refused::CopyFailed)?;
    let database = snapshot.open().map_err(|_| Refused::Unreadable)?;
    let mut found = rows(&database).map_err(|_| Refused::Unreadable)?;
    let schema = schema(&database);
    let total = found.len();
    if let Some(only) = only {
        // Rows that are not asked for are never decrypted or counted.
        found.retain(|row| {
            sites::site(text(row, "host_key")).is_some_and(|site| only.contains(&site))
        });
    }
    if found.is_empty() {
        return Err(if only.is_some() && total > 0 {
            Refused::NoCookiesForSites
        } else {
            Refused::NoCookies
        });
    }
    let encrypted =
        |row: &Row| matches!(row.get("encrypted_value"), Some(Cell::Blob(b)) if !b.is_empty());
    let keys = found.iter().any(encrypted).then(keys);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0., |since| since.as_secs_f64());
    let mut read = Read::default();
    for row in &found {
        let host = text(row, "host_key");
        if crate::browser::cookies::bound_to_its_device(text(row, "name"), host) {
            continue;
        }
        let value = match row.get("encrypted_value") {
            Some(Cell::Blob(sealed)) if !sealed.is_empty() => {
                let opened = keys.as_ref().and_then(|k| k.cookie(sealed, host, schema));
                let Some(opened) = opened else {
                    read.undecryptable += 1;
                    read.skipped += 1;
                    continue;
                };
                opened
            }
            _ => match row.get("value") {
                Some(Cell::Text(value)) => value.clone(),
                Some(Cell::Blob(value)) => {
                    String::from_utf8(value.clone()).unwrap_or_else(|raw| latin1(raw.as_bytes()))
                }
                _ => String::new(),
            },
        };
        let Ok(partition) = partition(row) else {
            read.unreadable_partitions += 1;
            read.skipped += 1;
            continue;
        };
        let expires = number(row.get("expires_utc")).map_or(0, unix_time);
        let cookie = Cookie {
            name: text(row, "name"),
            value: &value,
            domain: host,
            path: text(row, "path"),
            secure: number(row.get("is_secure")) == Some(1),
            http_only: number(row.get("is_httponly")) == Some(1),
            same_site: number(row.get("samesite")).and_then(same_site_of),
            #[allow(clippy::cast_precision_loss)]
            expires: (expires > 0).then_some(expires as f64),
            partition,
            priority: match number(row.get("priority")) {
                Some(0) => Some("Low"),
                Some(2) => Some("High"),
                Some(1) | None => Some("Medium"),
                Some(_) => None,
            },
        };
        match cookie.param(now) {
            Some(param) => read.cookies.push(param),
            None => read.skipped += 1,
        }
    }
    Ok(read)
}

/// The sites that have cookies in the profile in `folder`, and how many each has, without reading any value.
pub fn cookie_sites(folder: &Path, scratch: &Path) -> Result<Vec<(String, usize)>, Refused> {
    let source = cookie_database(folder).ok_or(Refused::NoDatabase)?;
    let snapshot = Snapshot::take(&source, scratch).ok_or(Refused::CopyFailed)?;
    let database = snapshot.open().map_err(|_| Refused::Unreadable)?;
    hosts(&database, "cookies", "host_key").map_err(|_| Refused::Unreadable)
}

/// How many rows of `table` each site has, by the host in `column`.
pub fn hosts(
    database: &Connection,
    table: &str,
    column: &str,
) -> rusqlite::Result<Vec<(String, usize)>> {
    let mut asked = database.prepare(&format!("SELECT {column} FROM {table}"))?;
    let mut found = BTreeMap::new();
    for host in asked.query_map([], |row| row.get::<_, Option<String>>(0))? {
        if let Some(site) = host?.as_deref().and_then(sites::site) {
            *found.entry(site).or_insert(0) += 1;
        }
    }
    Ok(found.into_iter().collect())
}

#[cfg(test)]
pub mod tests {
    use std::fs;

    use super::*;
    use crate::browser::import::decrypt::seal;
    use crate::browser::import::secrets::Secrets;
    use crate::browser::import::sources::tests::scratch;

    /// The password of the keyring that the made-up browser data was sealed with.
    pub const PASSWORD: &[u8] = b"made-up password";

    /// A cookie database of a Chromium browser in `folder`, with these (host, name, value) rows. Values are sealed
    /// with `PASSWORD`.
    pub fn cookie_database(folder: &Path, rows: &[(&str, &str, &str)]) {
        fs::create_dir_all(folder).expect("directory");
        let database = Connection::open(folder.join("Cookies")).expect("database");
        database
            .execute_batch(
                "CREATE TABLE meta (key TEXT, value TEXT); INSERT INTO meta VALUES ('version', '24');
                 CREATE TABLE cookies (creation_utc INTEGER, host_key TEXT, top_frame_site_key TEXT, name TEXT,
                     value TEXT, encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER,
                     is_httponly INTEGER, samesite INTEGER, priority INTEGER)",
            )
            .expect("tables");
        for (host, name, value) in rows {
            let sealed = seal::cbc("v11", PASSWORD, &seal::hashed(host, value));
            database
                .execute(
                    "INSERT INTO cookies VALUES (13300000000000000, ?1, '', ?2, '', ?3, '/', 0, 1, 1, 1, 1)",
                    rusqlite::params![host, name, sealed],
                )
                .expect("row");
        }
    }

    fn keys() -> Keys {
        Keys::new(&Secrets {
            password: Some(PASSWORD.to_vec()),
            portal: Vec::new(),
        })
    }

    #[test]
    fn cookies_of_the_chosen_sites_are_decrypted_from_a_copy_and_the_keyring_is_asked_only_then() {
        let root = scratch("chromium-cookies");
        let folder = root.join("profile");
        cookie_database(
            &folder,
            &[
                (".example.com", "session", "made-up"),
                ("app.other.test", "token", "another"),
            ],
        );
        let only = ["example.com".to_owned()];
        let read = cookies(&folder, &root, Some(&only), keys).expect("read");
        assert_eq!(read.cookies.len(), 1);
        assert_eq!(read.cookies[0]["value"], "made-up");
        assert_eq!(read.undecryptable, 0);
        let none = ["nothing.test".to_owned()];
        let refused = cookies(&folder, &root, Some(&none), || {
            panic!("the keyring is not asked when nothing is to be decrypted")
        });
        assert_eq!(refused.err(), Some(Refused::NoCookiesForSites));
        assert_eq!(
            cookie_sites(&folder, &root).expect("sites"),
            [("example.com".to_owned(), 1), ("other.test".to_owned(), 1)]
        );
        let left = fs::read_dir(&root).expect("there").flatten().count();
        assert_eq!(left, 1, "the copies are gone");
    }

    #[test]
    fn without_the_key_every_cookie_is_counted_as_undecryptable() {
        let root = scratch("chromium-no-key");
        cookie_database(&root.join("profile"), &[(".example.com", "a", "b")]);
        let read = cookies(&root.join("profile"), &root, None, || {
            Keys::new(&Secrets::default())
        })
        .expect("read");
        assert_eq!((read.cookies.len(), read.undecryptable), (0, 1));
    }

    #[test]
    fn a_profile_without_cookies_says_so() {
        let root = scratch("chromium-empty");
        let folder = root.join("profile");
        assert_eq!(
            cookies(&folder, &root, None, keys).err(),
            Some(Refused::NoDatabase)
        );
        cookie_database(&folder, &[]);
        assert_eq!(
            cookies(&folder, &root, None, keys).err(),
            Some(Refused::NoCookies)
        );
    }
}
