//! An exported file that is brought in: passwords as CSV, or cookies as JSON.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/import/browser-import-file.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use crate::browser::cookies;
use crate::browser::passwords::{csv, origin};

const MAX_COOKIE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Passwords,
    Cookies,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub kind: Kind,
    pub path: PathBuf,
    /// The name of the file, without characters that would change how it reads.
    pub name: String,
    /// What it holds that can be imported.
    pub count: usize,
    digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Neither of the two, or nothing in it that can be imported.
    Invalid(String),
    TooLarge,
    Unreadable,
}

/// A name as it is shown: without control characters and marks that turn the direction of the text.
fn shown(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy()
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

/// The text of a regular file of at most `limit` bytes, and what tells it apart from another.
fn text(path: &Path, limit: u64) -> Result<(String, [u8; 32]), Refused> {
    let regular = std::fs::metadata(path).is_ok_and(|held| held.is_file());
    let file = regular
        .then(|| std::fs::File::open(path).ok())
        .flatten()
        .ok_or(Refused::Unreadable)?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::Unreadable)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(Refused::TooLarge);
    }
    let digest = Sha256::digest(&bytes).into();
    Ok((String::from_utf8_lossy(&bytes).into_owned(), digest))
}

const fn limit(kind: Kind) -> u64 {
    match kind {
        Kind::Passwords => csv::MAX_BYTES,
        Kind::Cookies => MAX_COOKIE_BYTES,
    }
}

/// Look at `path`: which of the two it is, and how much it holds.
pub fn choose(path: &Path) -> Result<Chosen, Refused> {
    let name = shown(path);
    let invalid = || Refused::Invalid(name.clone());
    let suffix = path.extension().map(std::ffi::OsStr::to_ascii_lowercase);
    let kind = match suffix.as_ref().and_then(|end| end.to_str()) {
        Some("csv") => Kind::Passwords,
        Some("json") => Kind::Cookies,
        _ => return Err(invalid()),
    };
    let (text, digest) = text(path, limit(kind))?;
    let count = match kind {
        Kind::Passwords => csv::parse(&text).map_or(0, |read| {
            read.rows
                .iter()
                .filter(|row| !row.password.is_empty() && origin::origin(&row.url).is_some())
                .count()
        }),
        Kind::Cookies => cookies::read_text(&text).map_or(0, |read| read.cookies.len()),
    };
    if count == 0 {
        return Err(invalid());
    }
    Ok(Chosen {
        kind,
        path: path.to_owned(),
        name,
        count,
        digest,
    })
}

/// The text of `chosen`, as long as it is still what was looked at.
pub fn read(chosen: &Chosen) -> Option<String> {
    let (text, digest) = text(&chosen.path, limit(chosen.kind)).ok()?;
    (digest == chosen.digest).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::import::sources::tests::scratch;

    #[test]
    fn a_file_is_taken_by_its_ending_and_what_it_holds() {
        let root = scratch("import-file-kinds");
        std::fs::create_dir_all(&root).expect("directory");
        let written = |name: &str, text: &str| {
            let path = root.join(name);
            std::fs::write(&path, text).expect("written");
            path
        };
        let csv = written(
            "logins.CSV",
            "url,username,password\nhttps://example.com,me,made-up\nnot a url,me,x\n",
        );
        let chosen = choose(&csv).expect("passwords");
        assert_eq!((chosen.kind, chosen.count), (Kind::Passwords, 1));
        assert!(read(&chosen).is_some());
        std::fs::write(&csv, "url,username,password\n").expect("changed");
        assert_eq!(read(&chosen), None);

        let json = written(
            "cookies.json",
            r#"[{"name":"a","value":"b","domain":".example.com","path":"/"}]"#,
        );
        assert_eq!(
            choose(&json).map(|c| (c.kind, c.count)),
            Ok((Kind::Cookies, 1))
        );
        for (name, text) in [
            ("empty.json", "[]"),
            ("other.txt", "x"),
            ("bad.csv", "a,b\n"),
        ] {
            assert_eq!(
                choose(&written(name, text)),
                Err(Refused::Invalid(name.to_owned()))
            );
        }
        assert_eq!(choose(&root.join("gone.json")), Err(Refused::Unreadable));
        let large = written("large.csv", &"a".repeat(1024 * 1024 + 1));
        assert_eq!(choose(&large), Err(Refused::TooLarge));
    }
}
