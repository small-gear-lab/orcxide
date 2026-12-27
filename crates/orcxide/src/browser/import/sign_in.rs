//! The offer to import one site's login from another browser on this computer, shown on its sign-in page: which
//! pages are sign-in pages, which browser last wrote cookies for a site, and what was answered.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/sign-in-import/` and `src/main/foreign-sqlite-readers/readers/browser-site-cookie-query.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::chromium::Snapshot;
use super::sites;
use super::sources::{self, Places};

const SIGN_IN_PATHS: [&str; 10] = [
    "login",
    "log-in",
    "log_in",
    "logon",
    "signin",
    "sign-in",
    "sign_in",
    "signon",
    "servicelogin",
    "authenticate",
];
const SIGN_IN_HOSTS: [&str; 7] = [
    "login", "signin", "auth", "sso", "accounts", "id", "identity",
];
// A signed-in person passes through these (OAuth consent, device codes); an import there could swap accounts.
const SIGNED_IN_FLOW: [&str; 9] = [
    "oauth",
    "oauth2",
    "authorize",
    "consent",
    "device",
    "callback",
    "logout",
    "signout",
    "sign-out",
];
// Article and documentation paths like /docs/guides/login are not sign-in pages.
const NOT_SIGN_IN_PREFIXES: [&str; 9] = [
    "docs",
    "doc",
    "guide",
    "guides",
    "help",
    "blog",
    "wiki",
    "articles",
    "reference",
];

/// A page to sign in on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The registrable domain, such as "github.com".
    pub site: String,
    /// Only the host says sign-in (accounts.example.com): the page must also show a field to sign in with.
    pub needs_field: bool,
}

fn segment(said: &str) -> &str {
    match said.rsplit_once('.') {
        Some((name, "php" | "htm" | "html" | "asp" | "aspx" | "jsp" | "do")) => name,
        _ => said,
    }
}

/// Whether `url` looks like a sign-in page, and of which site. Only an `https` page of a public name does: nothing is
/// imported onto a page that is not encrypted, and a local server has nothing in another browser.
pub fn page(url: &str) -> Option<Page> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(end);
    let host = authority.rsplit('@').next()?;
    // An address in brackets is a number.
    if host.starts_with('[') {
        return None;
    }
    let host = host.split(':').next()?.to_ascii_lowercase();
    if !host.contains('.') || host.ends_with(".localhost") || host.parse::<IpAddr>().is_ok() {
        return None;
    }
    let path = after.split(['?', '#']).next()?.to_ascii_lowercase();
    let segments: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty())
        .map(segment)
        .collect();
    if segments.iter().any(|part| SIGNED_IN_FLOW.contains(part)) {
        return None;
    }
    let article = segments
        .first()
        .is_some_and(|first| NOT_SIGN_IN_PREFIXES.contains(first));
    let head = &segments[..segments.len().min(2)];
    let last = head.last().copied();
    // Rails-style sign-in forms: /session, /sessions/new.
    let form = (head.len() == 1 && last == Some("session"))
        || (head.len() == 2 && last == Some("new") && matches!(head[0], "session" | "sessions"));
    let by_path = !article && (head.iter().any(|part| SIGN_IN_PATHS.contains(part)) || form);
    let by_host = host
        .split('.')
        .next()
        .is_some_and(|label| SIGN_IN_HOSTS.contains(&label));
    if !by_path && !by_host {
        return None;
    }
    let site = sites::site(&host).filter(|site| site.contains('.'))?;
    Some(Page {
        site,
        needs_field: !by_path,
    })
}

/// Says in the page whether it shows a field to sign in with: a password, or the account name asked before one.
pub const FIELD_PROBE: &str = r"(() => {
  const visible = (el) => {
    if (el.disabled || el.readOnly) return false
    if (typeof el.checkVisibility === 'function' && !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false
    const rect = el.getBoundingClientRect()
    if (rect.width < 2 || rect.height < 2) return false
    const style = getComputedStyle(el)
    return style.visibility !== 'hidden' && style.display !== 'none' && Number(style.opacity) > 0.05
  }
  const accountName = /user|email|login|account|identifier/i
  for (const input of document.querySelectorAll('input')) {
    const type = (input.getAttribute('type') || 'text').toLowerCase()
    const autocomplete = (input.getAttribute('autocomplete') || '').toLowerCase()
    if (autocomplete.includes('new-password')) continue
    const credential =
      type === 'password' ||
      type === 'email' ||
      autocomplete.includes('username') ||
      autocomplete.includes('webauthn') ||
      autocomplete.includes('current-password') ||
      (type === 'text' && accountName.test((input.name || '') + ' ' + (input.id || '')))
    if (credential && visible(input)) return true
  }
  return false
})()";

/// The browser profile that a site's login is offered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub family: &'static str,
    pub label: &'static str,
    pub directory: String,
    pub profile: String,
    /// When it last wrote a cookie of the site, in milliseconds since 1970.
    pub newest: i64,
}

/// Chromium counts microseconds from 1601.
const CHROMIUM_EPOCH: i64 = 11_644_473_600_000_000;

/// When the cookie database `file` last wrote a cookie of `site` that an import would take, in milliseconds.
fn newest_in(file: &Path, firefox: bool, site: &str, now: i64, scratch: &Path) -> Option<i64> {
    let snapshot = Snapshot::take(file, scratch)?;
    let database = snapshot.open().ok()?;
    let table = if firefox { "moz_cookies" } else { "cookies" };
    let column = |name: &str| database.column_exists(None, table, name).unwrap_or(false);
    let host = if firefox { "host" } else { "host_key" };
    let fresh = match (firefox, column("updateTime"), column("last_update_utc")) {
        (true, true, _) => "MAX(COALESCE(updateTime, 0), creationTime)",
        (true, false, _) => "creationTime",
        (false, _, true) => "MAX(COALESCE(last_update_utc, 0), creation_utc)",
        (false, _, false) => "creation_utc",
    };
    let unexpired = if firefox {
        // Firefox 142 (schema 16) stores expiry in milliseconds; older schemas in seconds.
        "CASE WHEN (SELECT user_version FROM pragma_user_version) >= 16 THEN expiry ELSE expiry * 1000 END > ?2"
            .to_owned()
    } else {
        let never = if column("has_expires") {
            "has_expires = 0"
        } else {
            "expires_utc = 0"
        };
        // Rows bound to the application cannot be decrypted, so they would import nothing.
        format!(
            "({never} OR expires_utc > ?2) AND COALESCE(substr(encrypted_value, 1, 3), X'') != CAST('v20' AS BLOB)"
        )
    };
    let now = if firefox {
        now
    } else {
        now.saturating_mul(1000).saturating_add(CHROMIUM_EPOCH)
    };
    let mut asked = database
        .prepare(&format!(
            "SELECT name, {host}, {fresh} FROM {table}
             WHERE ({host} = ?1 OR {host} = '.' || ?1 OR {host} LIKE '%.' || ?1) AND {unexpired}
             ORDER BY {fresh} DESC"
        ))
        .ok()?;
    let mut rows = asked.query(rusqlite::params![site, now]).ok()?;
    while let Ok(Some(row)) = rows.next() {
        let name: String = row.get(0).unwrap_or_default();
        let host: String = row.get(1).unwrap_or_default();
        if crate::browser::cookies::bound_to_its_device(&name, &host) {
            continue;
        }
        let at: i64 = row.get(2).unwrap_or_default();
        let at = if firefox {
            at / 1000
        } else {
            (at - CHROMIUM_EPOCH) / 1000
        };
        if at > 0 {
            return Some(at);
        }
    }
    None
}

/// The browser profile on this computer that most recently wrote cookies for `site`.
pub fn source(places: &Places, site: &str, now: i64, scratch: &Path) -> Option<Source> {
    let mut found: Option<Source> = None;
    for browser in sources::detect(places) {
        let firefox = sources::chromium(browser.family).is_none();
        for profile in &browser.profiles {
            let file = if firefox {
                Some(profile.folder.join("cookies.sqlite"))
            } else {
                sources::cookie_database(&profile.folder)
            };
            let newest = file
                .filter(|file| file.is_file())
                .and_then(|file| newest_in(&file, firefox, site, now, scratch));
            if let Some(newest) = newest
                && found.as_ref().is_none_or(|found| newest > found.newest)
            {
                found = Some(Source {
                    family: browser.family,
                    label: browser.label,
                    directory: profile.directory.clone(),
                    profile: profile.name.clone(),
                    newest,
                });
            }
        }
    }
    found
}

/// How many sites are remembered for one profile.
const MOST_DECLINED: usize = 500;
const MOST_IMPORTED: usize = 2000;

/// What was answered and imported, by profile of the browser.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// "Don't ask" for these sites.
    declined: BTreeMap<String, Vec<String>>,
    /// When each site was last imported, in milliseconds.
    imported: BTreeMap<String, BTreeMap<String, i64>>,
}

/// What the offer remembers.
#[derive(Debug, Default)]
pub struct Memory {
    kept: Kept,
    /// Where it is written; nowhere without it.
    file: Option<PathBuf>,
    /// Answered in this run: the profile and the site.
    quiet: BTreeSet<(String, String)>,
}

impl Memory {
    pub fn read(file: Option<PathBuf>) -> Self {
        let kept = file
            .as_ref()
            .and_then(|file| fs::read(file).ok())
            .and_then(|read| serde_json::from_slice(&read).ok())
            .unwrap_or_default();
        Self {
            kept,
            file,
            quiet: BTreeSet::new(),
        }
    }

    fn keep(&self) {
        if let (Some(file), Ok(written)) = (&self.file, serde_json::to_vec(&self.kept)) {
            // What is not remembered is asked again.
            let _ = fs::write(file, written);
        }
    }

    /// Whether the offer for `site` in `profile` was answered: nothing is offered then.
    pub fn answered(&self, profile: &str, site: &str) -> bool {
        self.quiet.contains(&(profile.to_owned(), site.to_owned()))
            || self
                .kept
                .declined
                .get(profile)
                .is_some_and(|sites| sites.iter().any(|declined| declined == site))
    }

    /// Whether the other browser wrote nothing since the site was last imported: what was imported did not sign the
    /// person in, and would not now.
    pub fn nothing_newer(&self, profile: &str, site: &str, newest: i64) -> bool {
        let at = self
            .kept
            .imported
            .get(profile)
            .and_then(|sites| sites.get(site));
        at.is_some_and(|at| newest <= *at)
    }

    /// "Not now", "Don't ask" or an import: quiet until the next start, and for good with "Don't ask".
    pub fn answer(&mut self, profile: &str, site: &str, for_good: bool) {
        self.quiet.insert((profile.to_owned(), site.to_owned()));
        if for_good {
            let declined = self.kept.declined.entry(profile.to_owned()).or_default();
            if !declined.iter().any(|declined| declined == site) {
                declined.push(site.to_owned());
                let over = declined.len().saturating_sub(MOST_DECLINED);
                declined.drain(..over);
                self.keep();
            }
        }
    }

    /// Note that cookies of `sites` were imported into `profile` at `now`.
    pub fn imported(&mut self, profile: &str, sites: &BTreeSet<String>, now: i64) {
        if sites.is_empty() {
            return;
        }
        let kept = self.kept.imported.entry(profile.to_owned()).or_default();
        for site in sites {
            kept.insert(site.clone(), now);
        }
        while kept.len() > MOST_IMPORTED {
            let oldest = kept.iter().min_by_key(|(_, at)| **at);
            let Some(oldest) = oldest.map(|(site, _)| site.clone()) else {
                break;
            };
            kept.remove(&oldest);
        }
        self.keep();
    }

    /// The cookies of `profile` were cleared: what was imported is gone. With `declined` too when the profile is.
    pub fn forget(&mut self, profile: &str, declined: bool) {
        self.quiet.retain(|(quiet, _)| quiet != profile);
        self.kept.imported.remove(profile);
        if declined {
            self.kept.declined.remove(profile);
        }
        self.keep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::import::chromium::tests::cookie_database;
    use crate::browser::import::sources::tests::scratch;

    #[test]
    fn sign_in_pages_are_told_by_their_address() {
        let of = |url| page(url).map(|page| (page.site, page.needs_field));
        let github = |needs| Some(("github.com".to_owned(), needs));
        assert_eq!(of("https://github.com/login"), github(false));
        assert_eq!(
            of("https://github.com/users/sign_in.php?x=1"),
            github(false)
        );
        assert_eq!(of("https://github.com/sessions/new"), github(false));
        assert_eq!(of("https://github.com/session"), github(false));
        assert_eq!(
            of("https://accounts.example.co.uk/"),
            Some(("example.co.uk".to_owned(), true))
        );
        for url in [
            "http://github.com/login",
            "https://localhost/login",
            "https://app.localhost/login",
            "https://10.0.0.1/login",
            "https://[::1]/login",
            "https://github.com/",
            "https://github.com/login/oauth/authorize",
            "https://github.com/docs/guides/login",
            "https://github.com/a/b/login",
            "file:///login",
        ] {
            assert_eq!(of(url), None, "{url}");
        }
    }

    #[test]
    fn the_browser_that_wrote_last_is_offered_and_without_cookies_of_the_site_none() {
        let root = scratch("sign-in-source");
        let places = Places::new(root.join("home"), None);
        cookie_database(
            &root.join("home/.config/google-chrome/Default"),
            &[(".example.com", "a", "b")],
        );
        let chromium = root.join("home/.config/chromium/Default");
        cookie_database(&chromium, &[("app.example.com", "a", "b")]);
        let set = |folder: &Path, at: i64| {
            rusqlite::Connection::open(folder.join("Cookies"))
                .expect("database")
                .execute(
                    "UPDATE cookies SET creation_utc = ?1",
                    [at * 1000 + CHROMIUM_EPOCH],
                )
                .expect("set");
        };
        set(&root.join("home/.config/google-chrome/Default"), 1000);
        set(&chromium, 2000);
        let found = source(&places, "example.com", 5000, &root).expect("found");
        assert_eq!((found.family, found.newest), ("chromium", 2000));
        assert!(source(&places, "other.test", 5000, &root).is_none());
    }

    #[test]
    fn what_was_answered_is_remembered_and_forgotten_with_the_cookies() {
        let file = scratch("sign-in-memory").join("memory.json");
        let mut memory = Memory::read(Some(file.clone()));
        memory.answer("default", "a.test", false);
        memory.answer("default", "b.test", true);
        memory.imported("default", &BTreeSet::from(["c.test".to_owned()]), 100);
        assert!(memory.answered("default", "a.test"));
        assert!(!memory.answered("other", "a.test"));
        assert!(memory.nothing_newer("default", "c.test", 100));
        assert!(!memory.nothing_newer("default", "c.test", 101));
        let mut again = Memory::read(Some(file));
        assert!(!again.answered("default", "a.test"), "until the next start");
        assert!(again.answered("default", "b.test"));
        again.forget("default", false);
        assert!(!again.nothing_newer("default", "c.test", 100));
        assert!(again.answered("default", "b.test"));
        again.forget("default", true);
        assert!(!again.answered("default", "b.test"));
    }
}
