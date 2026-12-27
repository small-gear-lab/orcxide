//! Cookies brought into a profile of the browser from a file, and the reading of those of Firefox.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/main/browser/cookies/imports/import-cookie-file.ts`, `sources/browser-cookie-validation.ts`,
//! `sources/browser-cookie-firefox-import.ts`, `policy/cookie-import-exclusions.ts` and what
//! `src/shared/browser/cookies/browser-cookie-import-failure-copy.ts` says.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{Map, Value, json};

use super::Session;
use super::import::chromium::{Refused, Snapshot};
use super::import::sites;
use crate::i18n::{tr, trf};

/// Google's cookies that are bound to the device they were made on: elsewhere they end the sign-in.
const BOUND_TO_ITS_DEVICE: [&str; 5] = [
    "SIDCC",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "__Secure-STRP",
    "AEC",
];

/// What was read for an import: the cookies as the `DevTools` protocol takes them, and how many entries were left out.
#[derive(Debug, Default)]
pub struct Read {
    pub cookies: Vec<Value>,
    pub skipped: usize,
    /// Of those left out: the ones whose value could not be decrypted.
    pub undecryptable: usize,
    /// Of those left out: the ones whose site partition could not be read.
    pub unreadable_partitions: usize,
}

/// A cookie as a file or a database says it.
#[derive(Debug, Default)]
pub struct Cookie<'a> {
    pub name: &'a str,
    pub value: &'a str,
    pub domain: &'a str,
    pub path: &'a str,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<&'static str>,
    /// In seconds; none for a cookie of a session.
    pub expires: Option<f64>,
    pub partition: Option<Value>,
    pub priority: Option<&'static str>,
}

fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0., |since| since.as_secs_f64())
}

impl Cookie<'_> {
    /// As Chromium is told of it; none for one it would not take, or that has expired.
    pub fn param(self, now: f64) -> Option<Value> {
        let host = self.domain.trim_start_matches('.').to_ascii_lowercase();
        let odd = |c: char| c.is_whitespace() || "/\\?#@".contains(c);
        let pair = self.name.len() + self.value.len();
        let broken = |text: &str| {
            text.chars().any(|c| c.is_ascii_control() || c == ';')
                || text.starts_with([' ', '\t'])
                || text.ends_with([' ', '\t'])
        };
        let google = host == "google.com" || host.ends_with(".google.com");
        if host.is_empty()
            || host.contains(odd)
            || pair == 0
            || pair > 4096
            || broken(self.name)
            || broken(self.value)
            || self.name.contains('=')
            || self.expires.is_some_and(|at| at < now)
            || google && BOUND_TO_ITS_DEVICE.contains(&self.name)
        {
            return None;
        }
        let path = if self.path.is_empty() { "/" } else { self.path };
        let scheme = if self.secure { "https" } else { "http" };
        let mut param = json!({ "name": self.name, "value": self.value, "path": path,
            "secure": self.secure, "httpOnly": self.http_only });
        // With a domain it is of the hosts under it too; with an address alone it is of that host.
        if self.domain.starts_with('.') {
            param["domain"] = json!(self.domain);
        } else {
            param["url"] = json!(format!("{scheme}://{host}/"));
        }
        if let Some(same_site) = self.same_site {
            param["sameSite"] = json!(same_site);
        }
        if let Some(expires) = self.expires {
            param["expires"] = json!(expires);
        }
        if let Some(partition) = self.partition {
            param["partitionKey"] = partition;
        }
        if let Some(priority) = self.priority {
            param["priority"] = json!(priority);
        }
        Some(param)
    }
}

/// 0 is none, 1 lax and 2 strict, as Chromium and Firefox keep it.
pub const fn same_site_of(number: i64) -> Option<&'static str> {
    match number {
        0 => Some("None"),
        1 => Some("Lax"),
        2 => Some("Strict"),
        _ => None,
    }
}

fn same_site(said: &Value) -> Option<&'static str> {
    if let Some(number) = said.as_i64() {
        return same_site_of(number);
    }
    match said.as_str()?.to_ascii_lowercase().as_str() {
        "lax" => Some("Lax"),
        "strict" => Some("Strict"),
        "none" | "no_restriction" => Some("None"),
        _ => None,
    }
}

fn flag(said: &Value) -> bool {
    said.as_bool() == Some(true) || said.as_i64() == Some(1)
}

/// The partition of a cookie of a file; an error for one that cannot be said again.
fn partition(entry: &Map<String, Value>) -> Result<Option<Value>, ()> {
    if entry.get("partitionKeyOpaque").is_some_and(flag) {
        return Err(());
    }
    let cross = |said: Option<&Value>| said.and_then(Value::as_bool).unwrap_or(true);
    match entry.get("partitionKey") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(site)) if !site.is_empty() => Ok(Some(json!({
            "topLevelSite": site,
            "hasCrossSiteAncestor": cross(entry.get("_crHasCrossSiteAncestor")),
        }))),
        Some(Value::Object(key)) => {
            let site = key.get("topLevelSite").and_then(Value::as_str).ok_or(())?;
            let ancestor = cross(key.get("hasCrossSiteAncestor"));
            Ok(Some(
                json!({ "topLevelSite": site, "hasCrossSiteAncestor": ancestor }),
            ))
        }
        Some(_) => Err(()),
    }
}

/// One entry of a file of cookies, as browser extensions, Puppeteer and Playwright write them.
fn of_entry(entry: &Value, now: f64) -> Option<Value> {
    let entry = entry.as_object()?;
    let text = |key: &str| entry.get(key).and_then(Value::as_str);
    let number = |key: &str| entry.get(key).and_then(Value::as_f64);
    let is = |key: &str| entry.get(key).is_some_and(flag);
    let domain = text("domain")?.trim();
    // Exporters that drop the dot still say that the cookie is of the hosts under it.
    let of_hosts_under = entry.get("hostOnly") == Some(&Value::Bool(false));
    let dotted = format!(".{domain}");
    let domain = if of_hosts_under && !domain.starts_with('.') {
        &dotted
    } else {
        domain
    };
    let session = entry.get("session") == Some(&Value::Bool(true));
    let expires = number("expirationDate")
        .filter(|&at| at > 0.)
        .or_else(|| number("expires").filter(|&at| at >= 0.))
        .filter(|_| !session);
    Cookie {
        name: text("name")?,
        value: text("value")?,
        domain,
        path: text("path").unwrap_or("/"),
        secure: is("secure"),
        http_only: is("httpOnly"),
        same_site: entry.get("sameSite").and_then(same_site),
        expires,
        partition: partition(entry).ok()?,
        priority: None,
    }
    .param(now)
}

/// The cookies of a JSON file: a list of them, or the storage state of Playwright, which has one under `cookies`.
pub fn read_file(file: &Path) -> Result<Read, String> {
    let said = |words| tr(words).to_owned();
    let content =
        fs::read_to_string(file).map_err(|_| said("Could not read the selected file."))?;
    let parsed: Value = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|_| said("File is not valid JSON."))?;
    let entries = parsed
        .as_array()
        .or_else(|| parsed.get("cookies").and_then(Value::as_array))
        .ok_or_else(|| said("Expected a JSON array of cookie objects."))?;
    if entries.is_empty() {
        return Err(said("Cookie file is empty."));
    }
    let now = now();
    let cookies: Vec<Value> = entries
        .iter()
        .filter_map(|entry| of_entry(entry, now))
        .collect();
    if cookies.is_empty() {
        let count = entries.len().to_string();
        return Err(trf(
            "No valid cookies found. {} entries were skipped due to missing or invalid fields.",
            &[&count],
        ));
    }
    let skipped = entries.len() - cookies.len();
    Ok(Read {
        cookies,
        skipped,
        ..Read::default()
    })
}

/// Google's cookies that say on which device they were set: brought to another, they sign it out. Orca skips them.
pub fn bound_to_its_device(name: &str, host: &str) -> bool {
    const BOUND: [&str; 5] = [
        "SIDCC",
        "__Secure-1PSIDCC",
        "__Secure-3PSIDCC",
        "__Secure-STRP",
        "AEC",
    ];
    BOUND.contains(&name) && of_google(host)
}

/// Whether `host` is `google.com` or under it.
pub fn of_google(host: &str) -> bool {
    let host = host
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    host == "google.com" || host.ends_with(".google.com")
}

/// The cookies of the Firefox database `database`, of `only` these sites when some are named. It is read from a copy
/// made in `scratch`, which is removed, since Firefox holds the database while it runs.
pub fn read_firefox(
    database: &Path,
    scratch: &Path,
    only: Option<&[String]>,
) -> Result<Read, Refused> {
    let snapshot = Snapshot::take(database, scratch).ok_or(Refused::CopyFailed)?;
    let read = snapshot
        .open()
        .and_then(|database| rows(&database, only))
        .map_err(|_| Refused::Unreadable)?;
    if read.cookies.is_empty() {
        return Err(match only {
            Some(_) if read.skipped == 0 => Refused::NoCookiesForSites,
            _ => Refused::NoValidCookies,
        });
    }
    Ok(read)
}

fn rows(database: &Connection, only: Option<&[String]>) -> rusqlite::Result<Read> {
    let version: i64 = database.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let has_origin = database.column_exists(None, "moz_cookies", "originAttributes")?;
    let origin = if has_origin { "originAttributes" } else { "''" };
    let mut asked = database.prepare(&format!(
        "SELECT name, value, host, path, expiry, isSecure, isHttpOnly, sameSite, {origin} FROM moz_cookies"
    ))?;
    let mut found = asked.query([])?;
    let (mut read, now) = (Read::default(), now());
    while let Some(row) = found.next()? {
        let text = |at| {
            row.get::<_, Option<String>>(at)
                .map(Option::unwrap_or_default)
        };
        let (name, value, host, path) = (text(0)?, text(1)?, text(2)?, text(3)?);
        if let Some(only) = only
            && !sites::site(&host).is_some_and(|site| only.contains(&site))
        {
            continue;
        }
        if bound_to_its_device(&name, &host) {
            continue;
        }
        let expiry: f64 = row.get(4)?;
        // Since its schema 16 Firefox counts in milliseconds.
        let expiry = if version >= 16 {
            expiry / 1000.
        } else {
            expiry
        };
        let cookie = Cookie {
            name: &name,
            value: &value,
            domain: &host,
            path: &path,
            secure: row.get::<_, i64>(5)? == 1,
            http_only: row.get::<_, i64>(6)? == 1,
            same_site: same_site_of(row.get(7)?),
            expires: (expiry > 0.).then_some(expiry),
            partition: None,
            priority: None,
        };
        // A container or a partition would write over what the person is signed in to outside of it.
        match text(8)?.is_empty().then(|| cookie.param(now)).flatten() {
            Some(param) => read.cookies.push(param),
            None => read.skipped += 1,
        }
    }
    Ok(read)
}

/// What came of clearing Google's cookies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoogleClear {
    Cleared,
    /// There were none.
    Empty,
    /// Some are still there.
    Remaining,
}

/// What takes `cookie`, as the browser gave it, out again: the same cookie, expired. A cookie of one host is named by
/// its address alone, as naming its domain would name the cookie of the domain.
fn expired(cookie: &Value) -> Value {
    let text = |key: &str| cookie[key].as_str().unwrap_or_default();
    let (domain, path) = (text("domain"), text("path"));
    let mut removal = json!({
        "name": text("name"),
        "value": "",
        "url": format!("https://{}{path}", domain.trim_start_matches('.')),
        "path": path,
        "secure": cookie["secure"],
        "expires": 1,
    });
    if domain.starts_with('.') {
        removal["domain"] = json!(domain);
    }
    if cookie["partitionKey"].is_object() {
        removal["partitionKey"] = cookie["partitionKey"].clone();
    }
    removal
}

impl Session {
    fn google_cookies(&mut self) -> Result<Vec<Value>, String> {
        let said = self.of_browser("Storage.getCookies", &json!({}))?;
        let cookies = said["cookies"]
            .as_array()
            .ok_or("Storage.getCookies: no-list")?;
        Ok(cookies
            .iter()
            .filter(|cookie| of_google(cookie["domain"].as_str().unwrap_or_default()))
            .cloned()
            .collect())
    }

    /// Take Google's cookies out of the profile and leave those of other sites.
    pub fn clear_google_cookies(&mut self) -> Result<GoogleClear, String> {
        let found = self.google_cookies()?;
        if found.is_empty() {
            return Ok(GoogleClear::Empty);
        }
        for cookie in &found {
            // What could not be taken out is found again below.
            let asked = json!({ "cookies": [expired(cookie)] });
            let _ = self.of_browser("Storage.setCookies", &asked);
        }
        Ok(if self.google_cookies()?.is_empty() {
            GoogleClear::Cleared
        } else {
            GoogleClear::Remaining
        })
    }

    /// Put `cookies` in the profile, and say how many the browser would not take.
    pub fn set_cookies(&mut self, cookies: &[Value]) -> usize {
        // One that is refused fails all that are asked with it.
        cookies
            .iter()
            .filter(|cookie| {
                let asked = json!({ "cookies": [cookie] });
                self.of_browser("Storage.setCookies", &asked).is_err()
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("orcxide-cookies-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        root
    }

    fn file(root: &Path, content: &str) -> Result<Read, String> {
        let file = root.join("cookies.json");
        fs::write(&file, content).expect("write");
        read_file(&file)
    }

    #[test]
    fn a_file_of_cookies_is_read_and_what_cannot_be_taken_is_counted() {
        let root = scratch("file");
        let read = file(
            &root,
            r#"{"cookies": [
                {"domain": "example.com", "hostOnly": false, "name": "a", "value": "1", "sameSite": "lax"},
                {"domain": "example.com", "name": "b", "value": "2", "secure": true, "expires": -1},
                {"domain": "example.com", "name": "old", "value": "3", "expirationDate": 1},
                {"domain": "accounts.google.com", "name": "SIDCC", "value": "4"},
                {"domain": "example.com/x", "name": "c", "value": "5"},
                {"name": "d", "value": "6"}
            ]}"#,
        )
        .expect("read");
        assert_eq!(read.skipped, 4);
        assert_eq!(
            read.cookies,
            [
                json!({"name": "a", "value": "1", "path": "/", "secure": false, "httpOnly": false,
                    "domain": ".example.com", "sameSite": "Lax"}),
                json!({"name": "b", "value": "2", "path": "/", "secure": true, "httpOnly": false,
                    "url": "https://example.com/"}),
            ]
        );
    }

    #[test]
    fn a_file_that_is_no_list_of_cookies_is_said_to_be_none() {
        let root = scratch("wrong");
        assert_eq!(
            file(&root, "x").err().as_deref(),
            Some("File is not valid JSON.")
        );
        assert_eq!(
            file(&root, "{}").err().as_deref(),
            Some("Expected a JSON array of cookie objects.")
        );
        assert_eq!(
            file(&root, "[]").err().as_deref(),
            Some("Cookie file is empty.")
        );
    }

    #[test]
    fn a_cookie_is_taken_out_by_the_same_one_expired() {
        let host = json!({ "name": "__Host-a", "domain": "accounts.google.com", "path": "/", "secure": true });
        let removal = expired(&host);
        assert_eq!(removal["url"], "https://accounts.google.com/");
        assert!(removal.get("domain").is_none());
        let of_domain = json!({ "name": "SID", "domain": ".google.com", "path": "/", "secure": true,
            "partitionKey": { "topLevelSite": "https://a.test", "hasCrossSiteAncestor": true } });
        let removal = expired(&of_domain);
        assert_eq!(removal["domain"], ".google.com");
        assert_eq!(removal["partitionKey"], of_domain["partitionKey"]);
    }

    /// Run by hand in a disposable container: it starts the browser that `ORCXIDE_REAL_CHROMIUM` names.
    #[test]
    #[ignore = "starts a real browser"]
    fn a_real_browser_loses_the_google_cookies_and_keeps_the_others() {
        let program = std::env::var("ORCXIDE_REAL_CHROMIUM").expect("a browser is named");
        let root = scratch("real-google-clear");
        // Started directly: the guard that the window starts it with is the program of the window, not of a test.
        let mut browser = std::process::Command::new(program)
            .arg(format!("--user-data-dir={}", root.display()))
            .args(["--headless=new", "--remote-debugging-port=0", "about:blank"])
            .spawn()
            .expect("a browser");
        let started = std::time::Instant::now();
        while !fs::read_to_string(root.join("DevToolsActivePort"))
            .is_ok_and(|said| said.trim().contains('\n'))
        {
            assert!(
                started.elapsed().as_secs() < 30,
                "the browser did not say where it listens"
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let mut session = Session::connect(&root).expect("a session");
        let cookie = |name: &str, url: &str, domain: Option<&str>| {
            let mut cookie = json!({ "name": name, "value": "made-up", "url": url, "path": "/",
                "secure": true, "expires": 4_000_000_000_u64 });
            if let Some(domain) = domain {
                cookie["domain"] = json!(domain);
            }
            cookie
        };
        let mut partitioned = cookie("part", "https://www.google.com/", None);
        partitioned["sameSite"] = json!("None");
        partitioned["partitionKey"] =
            json!({ "topLevelSite": "https://example.com", "hasCrossSiteAncestor": true });
        let made = [
            cookie("host", "https://accounts.google.com/", None),
            cookie("of-domain", "https://google.com/", Some(".google.com")),
            cookie("__Host-h", "https://mail.google.com/", None),
            partitioned,
            cookie("stays", "https://example.com/", Some(".example.com")),
        ];
        assert_eq!(session.set_cookies(&made), 0);
        assert_eq!(session.google_cookies().expect("told").len(), 4);
        assert_eq!(session.clear_google_cookies(), Ok(GoogleClear::Cleared));
        assert_eq!(session.clear_google_cookies(), Ok(GoogleClear::Empty));
        let left = session
            .of_browser("Storage.getCookies", &json!({}))
            .expect("told");
        let left: Vec<&str> = left["cookies"]
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|cookie| cookie["name"].as_str())
            .collect();
        assert_eq!(left, ["stays"]);
        let _ = browser.kill();
        let _ = browser.wait();
    }

    #[test]
    fn only_the_cookies_that_google_binds_to_a_device_are_left_behind() {
        assert!(bound_to_its_device("SIDCC", ".google.com"));
        assert!(!bound_to_its_device("SID", ".google.com"));
        assert!(!bound_to_its_device("SIDCC", ".example.com"));
        assert!(!of_google("notgoogle.com"));
    }

    #[test]
    fn the_cookies_of_a_firefox_profile_are_read_from_a_copy() {
        let root = scratch("firefox");
        let profile = root.join(".mozilla/firefox/abc.default");
        fs::create_dir_all(&profile).expect("directory");
        let database = Connection::open(profile.join("cookies.sqlite")).expect("database");
        database
            .execute_batch(
                "PRAGMA user_version = 16;
                CREATE TABLE moz_cookies (name, value, host, path, expiry, isSecure, isHttpOnly,
                    sameSite, originAttributes);
                INSERT INTO moz_cookies VALUES ('a', '1', '.example.com', '/', 4102444800000, 1, 1, 2, '');
                INSERT INTO moz_cookies VALUES ('b', '2', 'example.com', '/', 1000, 0, 0, 256, '');
                INSERT INTO moz_cookies VALUES ('c', '3', 'example.com', '/', 0, 0, 0, 0,
                    '^userContextId=1');",
            )
            .expect("written");
        drop(database);
        let found = profile.join("cookies.sqlite");
        let read = read_firefox(&found, &root, None).expect("read");
        assert_eq!(read.skipped, 2);
        assert_eq!(
            read.cookies,
            [
                json!({"name": "a", "value": "1", "path": "/", "secure": true, "httpOnly": true,
                "domain": ".example.com", "sameSite": "Strict", "expires": 4_102_444_800.0})
            ]
        );
        let left = fs::read_dir(&root).expect("there").flatten().count();
        assert_eq!(left, 1, "the copy is gone");
        let none = read_firefox(&found, &root, Some(&["other.test".to_owned()]));
        assert_eq!(none.err(), Some(Refused::NoCookiesForSites));
    }
}
