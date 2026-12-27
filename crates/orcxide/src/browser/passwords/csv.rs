//! The CSV file of passwords that browsers and password managers write.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-csv-import.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use super::origin::origin;
use super::vault::Row;

pub const MAX_BYTES: u64 = 1024 * 1024;
const MAX_ROWS: usize = 3000;
const MAX_URL: usize = 2048;
const MAX_FIELD: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    TooLarge,
    TooManyRows,
    MissingColumns,
    Malformed,
}

impl Refused {
    pub const fn said(self) -> &'static str {
        match self {
            Self::TooLarge => "The file is too large to import.",
            Self::Malformed => "The CSV file is not valid.",
            Self::MissingColumns => {
                "The CSV file is missing required columns. It needs URL, username and password columns."
            }
            Self::TooManyRows => "The CSV file has too many rows.",
        }
    }
}

pub struct Read {
    pub rows: Vec<Row>,
    /// Rows over a length limit or with text after a closing quote. The vault judges the address and password.
    pub invalid: usize,
}

/// What the columns are called, by Chrome, Edge, Firefox, Safari, 1Password, Bitwarden, `LastPass`, Dashlane and
/// Proton Pass, in the order of which one is taken.
const URL: &[&str] = &[
    "url",
    "website",
    "origin",
    "hostname",
    "login_uri",
    "login url",
];
const USERNAME: &[&str] = &[
    "username",
    "user",
    "login",
    "account",
    "login_username",
    "email",
];
const PASSWORD: &[&str] = &["password", "login_password"];
const NOTE: &[&str] = &["note", "notes", "comment", "comments", "extra"];

/// The records of RFC 4180. A record is `None` when text follows a closing quote on its line; `None` for the whole
/// text when a quote is not closed or a field of lines is followed by text, as later rows may be swallowed.
fn records(text: &str) -> Option<Vec<Option<Vec<String>>>> {
    let mut records = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let (mut quoted, mut unreadable) = (false, false);
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if characters.next_if_eq(&'"').is_some() {
                field.push('"');
            } else {
                // Padding after a closing quote is dropped; other text means a stray quote.
                while characters.next_if(|&c| c == ' ' || c == '\t').is_some() {}
                quoted = false;
                if characters
                    .peek()
                    .is_some_and(|next| !matches!(next, ',' | '\r' | '\n'))
                {
                    if field.contains(['\n', '\r']) {
                        return None;
                    }
                    unreadable = true;
                }
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => record.push(std::mem::take(&mut field)),
            '\n' | '\r' => {
                record.push(std::mem::take(&mut field));
                let done = std::mem::take(&mut record);
                records.push((!unreadable).then_some(done));
                unreadable = false;
                if c == '\r' {
                    characters.next_if_eq(&'\n');
                }
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return None;
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push((!unreadable).then_some(record));
    }
    // A blank line reads as one empty field; it is not a row.
    records.retain(|record: &Option<Vec<String>>| {
        record
            .as_ref()
            .is_none_or(|record| record.len() > 1 || record.first().is_some_and(|f| !f.is_empty()))
    });
    Some(records)
}

/// The length of `http:` or `https:` and the slashes after it at the start of `text`.
fn web_scheme(text: &str) -> Option<usize> {
    let lower: String = text
        .chars()
        .take(6)
        .collect::<String>()
        .to_ascii_lowercase();
    let name = ["https:", "http:"]
        .into_iter()
        .find(|name| lower.starts_with(name))?;
    let rest = &text[name.len()..];
    let slashes = rest.len() - rest.trim_start_matches(['/', '\\']).len();
    Some(name.len() + slashes)
}

/// Whether `value` is a whole host, with a port or not.
fn complete_host(value: &str) -> bool {
    let value = value
        .rsplit_once(':')
        .filter(|(_, port)| {
            (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit())
        })
        .map_or(value, |(host, _)| host);
    let looks = |host: &str| {
        if host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        if let Some(address) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            return !address.is_empty()
                && address
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
        }
        host.split_once('.').is_some_and(|(first, rest)| {
            !first.is_empty()
                && !first.contains(|c: char| c.is_whitespace() || "@:/?#\\,".contains(c))
                && !rest.is_empty()
                && !rest.contains(|c: char| c.is_whitespace() || "@:?#\\,/".contains(c))
        })
    };
    if looks(value) {
        return true;
    }
    // Dots that are written encoded must not get an ambiguous address past the checks.
    if !value.contains('%') && value.is_ascii() {
        return false;
    }
    url::Url::parse(&format!("https://{value}")).is_ok_and(|parsed| {
        parsed.path() == "/"
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.host_str().is_some_and(looks)
    })
}

fn other_scheme(item: &str) -> bool {
    const NAMES: &[&str] = &[
        "mailto",
        "ssh",
        "otpauth",
        "sip",
        "sips",
        "xmpp",
        "acct",
        "tel",
        "sms",
        "urn",
        "news",
        "data",
        "javascript",
        "about",
        "cid",
        "mid",
        "im",
        "pres",
        "geo",
        "magnet",
        "bitcoin",
    ];
    item.split_once(':')
        .is_some_and(|(name, _)| NAMES.iter().any(|known| name.eq_ignore_ascii_case(known)))
}

/// An address of the web with the comma and what follows it cut off the end of its authority. `None` when it cannot
/// be told which site was meant; empty when it is none.
fn without_list(candidate: &str) -> Option<&str> {
    let Some(scheme) = web_scheme(candidate) else {
        return Some(candidate);
    };
    let rest = &candidate[scheme..];
    let authority = &rest[..rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len())];
    let Some(first) = authority.find(',') else {
        return Some(candidate);
    };
    let spaced = |at: usize| {
        authority[at..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
    };
    let last_at = authority.rfind('@');
    if let Some(last_at) = last_at.filter(|&at| first < at) {
        // Spaces do not survive in a username, so ", " separates a list; another comma after a whole host and
        // before "@" is refused.
        let mut start = 0;
        for (comma, _) in authority[..last_at].match_indices(',') {
            let segment = &authority[start..comma];
            let host = segment.rsplit('@').next().unwrap_or_default().trim_end();
            if complete_host(host) {
                return spaced(comma + 1).then(|| candidate[..scheme + comma].trim_end());
            }
            start = comma + 1;
        }
    }
    let host_start = last_at.map_or(0, |at| at + 1);
    let Some(comma) = authority[host_start..].find(',').map(|at| at + host_start) else {
        return Some(candidate);
    };
    let before = authority[host_start..comma].trim_end();
    let later = || {
        let after = &rest[comma + 1..];
        after.chars().all(|c| c == ',' || c.is_whitespace())
            || spaced(comma + 1)
            || authority[comma + 1..]
                .split(',')
                .map(str::trim)
                .find(|item| !item.is_empty())
                .is_some_and(|item| complete_host(item) || other_scheme(item))
    };
    if complete_host(before) && later() {
        Some(candidate[..scheme + comma].trim_end())
    } else {
        Some("")
    }
}

fn resolve(raw: &str) -> Option<String> {
    // The parser of addresses drops tabs and line ends everywhere; the checks of the authority must too.
    let candidate = raw.replace(['\t', '\r', '\n'], "");
    if web_scheme(&candidate).is_none() {
        return Some(String::new());
    }
    let cleaned = without_list(&candidate)?;
    Some(if origin(cleaned).is_some() {
        cleaned.to_owned()
    } else {
        String::new()
    })
}

/// Whether `text` starts with `scheme://`, after spaces.
fn starts_address(text: &str) -> bool {
    text.trim_start()
        .split_once("://")
        .is_some_and(|(name, _)| {
            name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        })
}

/// Bitwarden and Proton Pass join several addresses with commas: the first of the web.
fn first_address(cell: &str) -> String {
    if !cell.contains(',') {
        return cell.to_owned();
    }
    let mut start = 0;
    for (comma, _) in cell.match_indices(',') {
        if !starts_address(&cell[comma + 1..]) {
            continue;
        }
        match resolve(cell[start..comma].trim()) {
            None => return String::new(),
            Some(found) if !found.is_empty() => return found,
            Some(_) => start = comma + 1,
        }
    }
    resolve(cell[start..].trim()).unwrap_or_default()
}

pub fn parse(text: &str) -> Result<Read, Refused> {
    if text.len() as u64 > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = records(text).ok_or(Refused::Malformed)?.into_iter();
    let header: Vec<String> = records
        .next()
        .flatten()
        .unwrap_or_default()
        .iter()
        .map(|name| name.trim().to_lowercase())
        .collect();
    let column = |aliases: &[&str]| {
        aliases
            .iter()
            .find_map(|alias| header.iter().position(|name| name == alias))
    };
    let (Some(url), Some(username), Some(password)) =
        (column(URL), column(USERNAME), column(PASSWORD))
    else {
        return Err(Refused::MissingColumns);
    };
    let (note, email) = (column(NOTE), column(&["email"]));
    let records: Vec<_> = records.collect();
    if records.len() > MAX_ROWS {
        return Err(Refused::TooManyRows);
    }
    let mut read = Read {
        rows: Vec::new(),
        invalid: 0,
    };
    for record in records {
        let Some(record) = record else {
            read.invalid += 1;
            continue;
        };
        let cell = |at: Option<usize>| {
            at.and_then(|at| record.get(at))
                .cloned()
                .unwrap_or_default()
        };
        // Proton Pass leaves the username empty when a login has only an address of mail.
        let mut named = cell(Some(username));
        if named.is_empty() {
            named = cell(email);
        }
        let row = Row {
            url: first_address(cell(Some(url)).trim()),
            username: named,
            password: cell(Some(password)),
            note: cell(note),
            created_at: None,
        };
        let long = row.url.len() > MAX_URL
            || [&row.username, &row.password, &row.note]
                .iter()
                .any(|field| field.encode_utf16().count() > MAX_FIELD);
        if long {
            read.invalid += 1;
        } else {
            read.rows.push(row);
        }
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::{Refused, first_address, parse};

    #[test]
    fn the_columns_of_other_programs_are_read() {
        let chrome = "\u{feff}name,url,username,password,note\r\n\
            Site,https://example.com/login,marta,\"pa\"\"ss,word\",\"two\nlines\"\r\n\r\n";
        let read = parse(chrome).expect("read");
        assert_eq!((read.rows.len(), read.invalid), (1, 0));
        let row = &read.rows[0];
        assert_eq!(row.url, "https://example.com/login");
        assert_eq!(
            (row.username.as_str(), row.password.as_str()),
            ("marta", "pa\"ss,word")
        );
        assert_eq!(row.note, "two\nlines");
        // Proton Pass: both columns of names, and only an address of mail.
        let proton = "type,url,email,username,password\nlogin,https://a.test,m@a.test,,x\n";
        assert_eq!(parse(proton).expect("read").rows[0].username, "m@a.test");
    }

    #[test]
    fn what_is_not_a_file_of_passwords_is_refused() {
        let refused = |text: &str| parse(text).err();
        assert_eq!(
            refused("url,username\na,b\n"),
            Some(Refused::MissingColumns)
        );
        assert_eq!(
            refused("url,username,password\n\"open,a,b\n"),
            Some(Refused::Malformed)
        );
        let many = format!("url,username,password\n{}", "a,b,c\n".repeat(3001));
        assert_eq!(refused(&many), Some(Refused::TooManyRows));
        assert_eq!(
            refused(&"x".repeat(1024 * 1024 + 1)),
            Some(Refused::TooLarge)
        );
        // A stray quote costs its row alone.
        let stray = "url,username,password\nhttps://a.test,\"a\"b,c\nhttps://b.test,d,e\n";
        let read = parse(stray).expect("read");
        assert_eq!((read.rows.len(), read.invalid), (1, 1));
    }

    #[test]
    fn the_first_web_address_of_a_list_is_taken() {
        for (cell, first) in [
            ("https://a.test/x", "https://a.test/x"),
            ("androidapp://com.example,https://a.test", "https://a.test"),
            ("https://a.test, https://b.test", "https://a.test"),
            ("https://a.test,b.test", "https://a.test"),
            ("https://a.test,, https://b.test", "https://a.test"),
            // Which site is meant cannot be told.
            ("https://a.test,x@evil.test", ""),
            ("https://a,b", ""),
        ] {
            assert_eq!(first_address(cell), first, "{cell}");
        }
    }
}
