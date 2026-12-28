//! The saved passwords of a Chromium browser.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-chromium-import.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::Path;

use rusqlite::types::Value as Cell;

use super::vault::Row;
use crate::browser::import::chromium::{Snapshot, unix_time};
use crate::browser::import::decrypt::Keys;

/// The store of this computer and the one of the account; a profile may have either or both.
const DATABASES: [&str; 2] = ["Login Data", "Login Data For Account"];

/// Why nothing was read.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    CopyFailed,
    ReadFailed,
}

/// What was read; it holds passwords, so it has no `Debug`.
#[derive(Default)]
pub struct Read {
    pub rows: Vec<Row>,
    pub undecryptable: usize,
}

struct Login {
    url: String,
    username: String,
    sealed: Vec<u8>,
    created_at: Option<i64>,
}

fn logins(snapshot: &Snapshot) -> rusqlite::Result<Vec<Login>> {
    let database = snapshot.open()?;
    let columns: BTreeSet<String> = database
        .prepare("PRAGMA table_info(logins)")?
        .query_map([], |row| row.get("name"))?
        .collect::<rusqlite::Result<_>>()?;
    let or_zero = |name: &'static str| if columns.contains(name) { name } else { "0" };
    let asked = format!(
        "SELECT origin_url, username_value, password_value, {}, {}, {} FROM logins",
        or_zero("blacklisted_by_user"),
        // 0 is a form of a page; the others are HTTP authentication and Android.
        or_zero("scheme"),
        or_zero("date_created"),
    );
    let mut asked = database.prepare(&asked)?;
    let mut rows = asked.query([])?;
    let mut logins = Vec::new();
    while let Some(row) = rows.next()? {
        // "Never save" rows carry no password.
        if row.get::<_, i64>(3)? != 0 || row.get::<_, i64>(4)? != 0 {
            continue;
        }
        let (Cell::Text(url), Cell::Blob(sealed)) = (row.get(0)?, row.get(2)?) else {
            continue;
        };
        // An empty one is a federated sign-in, which has no password.
        if sealed.is_empty() {
            continue;
        }
        let username = match row.get(1)? {
            Cell::Text(username) => username,
            _ => String::new(),
        };
        let created: i64 = row.get(5)?;
        logins.push(Login {
            url,
            username,
            sealed,
            // Microseconds since 1601 there, milliseconds since 1970 here.
            created_at: (created > 0)
                .then(|| unix_time(created).saturating_mul(1000))
                .filter(|at| *at > 0),
        });
    }
    Ok(logins)
}

/// The logins of the profile in `folder`, read from copies in `scratch`. The keyring is asked, by `keys`, only when
/// there is something to decrypt.
pub fn read(folder: &Path, scratch: &Path, keys: impl FnOnce() -> Keys) -> Result<Read, Refused> {
    let sources: Vec<_> = DATABASES
        .iter()
        .map(|name| folder.join(name))
        .filter(|file| file.exists())
        .collect();
    if sources.is_empty() {
        return Err(Refused::NotFound);
    }
    let mut found = Vec::new();
    for source in sources {
        let snapshot = Snapshot::take(&source, scratch).ok_or(Refused::CopyFailed)?;
        found.extend(logins(&snapshot).map_err(|_| Refused::ReadFailed)?);
    }
    let keys = (!found.is_empty()).then(keys);
    let mut seen = BTreeSet::new();
    let mut read = Read::default();
    for login in found {
        let opened = keys
            .as_ref()
            .and_then(|keys| keys.open(&login.sealed, None));
        let Some(password) = opened.and_then(|plain| String::from_utf8(plain).ok()) else {
            read.undecryptable += 1;
            continue;
        };
        // Both stores often hold the same login.
        if seen.insert((login.url.clone(), login.username.clone(), password.clone())) {
            read.rows.push(Row {
                url: login.url,
                username: login.username,
                password,
                note: String::new(),
                created_at: login.created_at,
            });
        }
    }
    Ok(read)
}

#[cfg(test)]
pub mod tests {
    use std::fs;

    use rusqlite::Connection;

    use super::*;
    use crate::browser::import::chromium::tests::PASSWORD;
    use crate::browser::import::decrypt::seal;
    use crate::browser::import::secrets::Secrets;
    use crate::browser::import::sources::tests::scratch;

    /// The database `file` of saved logins, with these (address, username, sealed password, never, scheme) rows.
    pub fn database(file: &Path, rows: &[(&str, &str, Vec<u8>, bool, i64)]) {
        fs::create_dir_all(file.parent().expect("in a folder")).expect("directory");
        let database = Connection::open(file).expect("database");
        database
            .execute_batch(
                "CREATE TABLE logins (origin_url TEXT, username_value TEXT, password_value BLOB,
                     blacklisted_by_user INTEGER, scheme INTEGER, date_created INTEGER)",
            )
            .expect("table");
        for (url, username, sealed, never, scheme) in rows {
            database
                .execute(
                    "INSERT INTO logins VALUES (?1, ?2, ?3, ?4, ?5, 13300000000000000)",
                    rusqlite::params![url, username, sealed, never, scheme],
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
    fn the_logins_of_both_stores_are_read_once_each_and_the_rest_left() {
        let root = scratch("chromium-passwords");
        let folder = root.join("profile");
        assert_eq!(read(&folder, &root, keys).err(), Some(Refused::NotFound));
        let sealed = || seal::cbc("v11", PASSWORD, b"made-up");
        let row = |url, username, sealed| (url, username, sealed, false, 0);
        database(
            &folder.join("Login Data"),
            &[
                row("https://example.com/login", "marta", sealed()),
                ("https://never.test/", "", Vec::new(), true, 0),
                ("https://basic.test/", "http-auth", sealed(), false, 1),
                row("https://federated.test/", "google", Vec::new()),
                row("https://bound.test/", "v20", b"v20 sealed".to_vec()),
            ],
        );
        database(
            &folder.join("Login Data For Account"),
            &[row("https://example.com/login", "marta", sealed())],
        );
        let found = read(&folder, &root, keys).expect("read");
        assert_eq!(found.undecryptable, 1);
        let said: Vec<_> = found
            .rows
            .iter()
            .map(|row| (&*row.url, &*row.username, &*row.password, row.created_at))
            .collect();
        assert_eq!(
            said,
            [(
                "https://example.com/login",
                "marta",
                "made-up",
                Some(1_655_526_400_000)
            )]
        );
        let left = fs::read_dir(&root).expect("there").flatten().count();
        assert_eq!(left, 1, "the copies are gone");
        let locked = read(&folder, &root, || Keys::new(&Secrets::default())).expect("read");
        assert_eq!((locked.rows.len(), locked.undecryptable), (0, 3));
    }

    #[test]
    fn the_keyring_is_not_asked_where_nothing_is_saved_and_another_file_is_refused() {
        let root = scratch("chromium-passwords-none");
        let folder = root.join("profile");
        database(&folder.join("Login Data"), &[]);
        let found = read(&folder, &root, || panic!("not asked")).expect("read");
        assert_eq!((found.rows.len(), found.undecryptable), (0, 0));
        fs::write(folder.join("Login Data"), "not a database").expect("written");
        assert_eq!(read(&folder, &root, keys).err(), Some(Refused::ReadFailed));
    }
}
