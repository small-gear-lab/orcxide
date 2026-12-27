//! What a profile of the browser was last imported from, for "Refresh": the source, the sites, and the cookies as
//! the profile held them after the import, by a short hash of each value. A site that changed here since is kept.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/refresh/cookie-import-record-model.ts`, `browser-cookie-import-record.ts` and
//! `browser-cookie-refresh.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::sites;
use crate::browser::Session;

/// The file of a profile that holds it.
const FILE: &str = "orcxide-import.json";

/// One cookie as the profile held it: what it is, a short hash of its value and when it expires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fingerprint {
    n: String,
    d: String,
    p: String,
    h: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    e: Option<f64>,
    #[serde(default)]
    ho: bool,
}

impl Fingerprint {
    fn of(cookie: &Value) -> Self {
        let text = |name: &str| cookie[name].as_str().unwrap_or_default().to_owned();
        let hash = Sha256::digest(text("value").as_bytes());
        let hash = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash);
        Self {
            n: text("name"),
            d: text("domain"),
            p: text("path"),
            h: hash.chars().take(16).collect(),
            // A cookie of a session is told with -1.
            e: cookie["expires"].as_f64().filter(|at| *at >= 0.),
            ho: cookie["httpOnly"] == true,
        }
    }

    fn identity(&self) -> (&str, &str, &str) {
        (&self.n, &self.d, &self.p)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Site {
    /// Milliseconds since 1970.
    pub imported_at: i64,
    pub cookies: Vec<Fingerprint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub family: String,
    /// The folder of the profile there, which stays when its name changes.
    pub directory: String,
    pub name: String,
}

impl Source {
    fn same(&self, other: &Self) -> bool {
        self.family == other.family && self.directory == other.directory
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub source: Source,
    /// When an import of every site last ran from this source.
    pub full_import_at: Option<i64>,
    /// When "Refresh" last ran for this source, also when nothing was newer.
    #[serde(default)]
    pub refreshed_at: Option<i64>,
    pub sites: BTreeMap<String, Site>,
}

/// What an import or a refresh writes into the record.
pub struct Written {
    pub source: Source,
    pub full: bool,
    pub at: i64,
    pub refreshed: bool,
    pub sites: BTreeMap<String, Site>,
}

/// Another source replaces the record; an import or a refresh of some sites touches only those.
fn merged(previous: Option<Record>, next: Written) -> Record {
    let keep = previous.filter(|previous| previous.source.same(&next.source));
    let refreshed_at = if next.refreshed {
        Some(next.at)
    } else {
        keep.as_ref().and_then(|keep| keep.refreshed_at)
    };
    let full_import_at = if next.full {
        Some(next.at)
    } else {
        keep.as_ref().and_then(|keep| keep.full_import_at)
    };
    let mut held = keep.filter(|_| !next.full).map(|keep| keep.sites);
    let sites = held.get_or_insert_default();
    sites.extend(next.sites);
    Record {
        source: next.source,
        full_import_at,
        refreshed_at,
        sites: held.unwrap_or_default(),
    }
}

pub fn read(profile: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(profile.join(FILE)).ok()?).ok()
}

/// Note what was written into the profile. With `same_source`, only over a record of that source: it is a refresh,
/// and the record may have been replaced or forgotten meanwhile.
pub fn record(profile: &Path, next: Written, same_source: bool) -> Result<(), String> {
    let previous = read(profile);
    if same_source
        && !previous
            .as_ref()
            .is_some_and(|previous| previous.source.same(&next.source))
    {
        return Ok(());
    }
    let written = serde_json::to_vec(&merged(previous, next)).map_err(|error| error.to_string())?;
    let part = profile.join(format!("{FILE}.part"));
    let failed = |error: std::io::Error| format!("{}: {error}", part.display());
    let _ = fs::remove_file(&part);
    fs::create_dir_all(profile).map_err(failed)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)
        .map_err(failed)?;
    file.write_all(&written).map_err(failed)?;
    fs::rename(&part, profile.join(FILE)).map_err(failed)
}

/// The cookies of the profile are gone: there is nothing to refresh.
pub fn forget(profile: &Path) {
    // One that is not there is forgotten already.
    let _ = fs::remove_file(profile.join(FILE));
}

/// Whether the copy here of a site moved since it was imported: an imported cookie has another value or is gone
/// before its expiry, or a new `HttpOnly` cookie appeared, as after signing in here. Others that were added, such as
/// of analytics and preferences, do not count.
pub fn changed(imported: &[Fingerprint], current: &[Fingerprint], now: f64) -> bool {
    let known: BTreeSet<_> = imported.iter().map(Fingerprint::identity).collect();
    let mut hashes: BTreeMap<_, BTreeSet<&str>> = BTreeMap::new();
    for cookie in current {
        if cookie.ho && !known.contains(&cookie.identity()) {
            return true;
        }
        hashes
            .entry(cookie.identity())
            .or_default()
            .insert(&cookie.h);
    }
    imported.iter().any(|cookie| {
        hashes.get(&cookie.identity()).map_or_else(
            // Expiring on its own is no change.
            || cookie.e.is_none_or(|at| at > now),
            // A live one with another value is a change, also past the old expiry.
            |hashes| !hashes.contains(cookie.h.as_str()),
        )
    })
}

/// Whether `after` holds anything that `before` did not; with `expiry`, a later expiry counts.
pub fn differs(before: &[Fingerprint], after: &[Fingerprint], expiry: bool) -> bool {
    let key = |c: &Fingerprint| {
        let expires = c.e.filter(|_| expiry).map(f64::to_bits);
        (c.n.clone(), c.d.clone(), c.p.clone(), c.h.clone(), expires)
    };
    let seen: BTreeSet<_> = before.iter().map(key).collect();
    after.iter().any(|cookie| !seen.contains(&key(cookie)))
}

impl Session {
    /// The cookies of each of `sites` that the profile holds.
    pub fn fingerprints(
        &mut self,
        sites: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, Vec<Fingerprint>>, String> {
        let mut by_site: BTreeMap<String, Vec<Fingerprint>> = BTreeMap::new();
        if sites.is_empty() {
            return Ok(by_site);
        }
        let told = self.of_browser("Storage.getCookies", &json!({}))?;
        for cookie in told["cookies"].as_array().into_iter().flatten() {
            let site = cookie["domain"].as_str().and_then(sites::site);
            if let Some(site) = site.filter(|site| sites.contains(site)) {
                by_site
                    .entry(site)
                    .or_default()
                    .push(Fingerprint::of(cookie));
            }
        }
        Ok(by_site)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, value: &str, http_only: bool, expires: f64) -> Fingerprint {
        Fingerprint::of(
            &json!({ "name": name, "domain": ".example.com", "path": "/", "value": value,
            "httpOnly": http_only, "expires": expires }),
        )
    }

    #[test]
    fn a_site_changed_here_is_told_by_its_values_and_new_logins() {
        let imported = [
            cookie("session", "a", true, 200.),
            cookie("pref", "x", false, -1.),
        ];
        assert!(!changed(&imported, &imported, 100.));
        // Added by a page's script: analytics and preferences.
        let added = [
            imported[0].clone(),
            imported[1].clone(),
            cookie("ga", "1", false, -1.),
        ];
        assert!(!changed(&imported, &added, 100.));
        let signed_in = [
            imported[0].clone(),
            imported[1].clone(),
            cookie("sid", "1", true, -1.),
        ];
        assert!(changed(&imported, &signed_in, 100.));
        let other = [cookie("session", "b", true, 200.), imported[1].clone()];
        assert!(changed(&imported, &other, 100.));
        // Gone before its time is a change; after it, not.
        assert!(changed(&imported, &imported[1..], 100.));
        assert!(!changed(&imported, &imported[1..], 300.));
        // The value itself is not kept.
        assert!(
            !serde_json::to_string(&imported)
                .expect("written")
                .contains("\"a\"")
        );
    }

    #[test]
    fn a_refresh_counts_new_values_and_renewed_expiry_apart() {
        let before = [cookie("session", "a", true, 200.)];
        let renewed = [cookie("session", "a", true, 900.)];
        assert!(!differs(&before, &renewed, false));
        assert!(differs(&before, &renewed, true));
        assert!(differs(
            &before,
            &[cookie("session", "b", true, 200.)],
            false
        ));
        assert!(!differs(&before, &[], false));
    }

    fn written(family: &str, full: bool, at: i64, sites: &[&str]) -> Written {
        Written {
            source: Source {
                family: family.to_owned(),
                directory: "Default".to_owned(),
                name: "Person 1".to_owned(),
            },
            full,
            at,
            refreshed: false,
            sites: sites
                .iter()
                .map(|site| {
                    (
                        (*site).to_owned(),
                        Site {
                            imported_at: at,
                            cookies: Vec::new(),
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn another_source_replaces_the_record_and_a_part_adds_to_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let profile = crate::browser::import::sources::tests::scratch("refresh-record");
        record(
            &profile,
            written("chrome", true, 1, &["a.test", "b.test"]),
            false,
        )
        .expect("kept");
        record(&profile, written("chrome", false, 2, &["c.test"]), false).expect("kept");
        let held = read(&profile).expect("there");
        assert_eq!(held.full_import_at, Some(1));
        assert_eq!(held.sites.len(), 3);
        record(&profile, written("edge", false, 3, &["d.test"]), false).expect("kept");
        let held = read(&profile).expect("there");
        assert_eq!((held.full_import_at, held.sites.len()), (None, 1));
        // A refresh of the source that was replaced writes nothing.
        record(&profile, written("chrome", false, 4, &["e.test"]), true).expect("kept");
        assert_eq!(read(&profile), Some(held));
        let mode = fs::metadata(profile.join(FILE))
            .expect("file")
            .permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
        forget(&profile);
        assert_eq!(read(&profile), None);
    }
}
