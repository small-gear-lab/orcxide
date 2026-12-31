//! The extensions of a profile of another Chromium that can be brought over: those of the Chrome Web Store. Only
//! their ids and names are read of it; each is then downloaded from the store.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/import/browser-extensions-discovery.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path};

use serde_json::{Map, Value};

use crate::browser::extensions::{clamped, is_id, message};

const MOST_PREFERENCES: u64 = 32 * 1024 * 1024;
pub const NOT_OF_STORE: &str = "Only Chrome Web Store extensions can be imported";
pub const OLD_MANIFEST: &str = "Manifest V2 extensions are no longer supported";

/// An extension of the other browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub name: String,
    /// Why it cannot be brought.
    pub skipped: Option<&'static str>,
}

/// The settings of each extension in `Preferences` and `Secure Preferences`, the latter over the former.
fn settings(profile: &Path) -> Option<BTreeMap<String, Map<String, Value>>> {
    let mut merged: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut found = false;
    for name in ["Preferences", "Secure Preferences"] {
        let file = profile.join(name);
        let small = fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MOST_PREFERENCES);
        let read = small
            .then(|| fs::read(&file).ok())
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let Some(mut held) = read else {
            continue;
        };
        found = true;
        let Value::Object(listed) = held["extensions"]["settings"].take() else {
            continue;
        };
        for (id, entry) in listed {
            if let Value::Object(entry) = entry
                && is_id(&id)
            {
                merged.entry(id).or_default().extend(entry);
            }
        }
    }
    found.then_some(merged)
}

fn disabled(entry: &Map<String, Value>) -> bool {
    let reasons = match entry.get("disable_reasons") {
        Some(Value::Array(reasons)) => !reasons.is_empty(),
        Some(Value::Number(reasons)) => reasons.as_i64() != Some(0),
        _ => false,
    };
    reasons || entry.get("state").and_then(Value::as_i64) == Some(0)
}

fn name_of(profile: &Path, entry: &Map<String, Value>, manifest: &Value, id: &str) -> String {
    let Some(raw) = manifest["name"].as_str().filter(|n| !n.trim().is_empty()) else {
        return id.to_owned();
    };
    // The folder of its messages, only where it is one below `Extensions`.
    let folder = entry
        .get("path")
        .and_then(Value::as_str)
        .map(Path::new)
        .filter(|path| {
            path.components()
                .all(|part| matches!(part, Component::Normal(_)))
        })
        .map(|path| profile.join("Extensions").join(path));
    let default = manifest["default_locale"].as_str();
    let said = folder.and_then(|folder| message(&folder, raw, default));
    clamped(said.as_deref().unwrap_or(raw))
}

/// The extensions of the profile in `profile`, by name; none when it keeps no list of them.
pub fn discover(profile: &Path) -> Vec<Found> {
    // Chromium's numbers for where an extension is from.
    const UNPACKED: i64 = 4;
    const OWN_PARTS: [i64; 3] = [5, 8, 10];
    let mut found = Vec::new();
    for (id, entry) in settings(profile).unwrap_or_default() {
        if disabled(&entry) {
            continue;
        }
        let location = entry.get("location").and_then(Value::as_i64);
        let own = location.is_some_and(|l| OWN_PARTS.contains(&l))
            || ["was_installed_by_default", "was_installed_by_oem"]
                .iter()
                .any(|key| entry.get(*key) == Some(&Value::Bool(true)));
        let manifest = entry.get("manifest").filter(|m| m.is_object());
        if own || manifest.is_some_and(|m| m.get("theme").is_some() || m.get("app").is_some()) {
            continue;
        }
        let Some(manifest) = manifest else {
            // Chromium keeps no manifest of an unpacked one.
            if location == Some(UNPACKED) {
                found.push(Found {
                    name: id.clone(),
                    id,
                    skipped: Some(NOT_OF_STORE),
                });
            }
            continue;
        };
        let updates = manifest["update_url"].as_str().filter(|u| !u.is_empty());
        let of_store = updates.map(|url| url.starts_with("https://clients2.google.com/"));
        let outside = location == Some(UNPACKED)
            || entry.get("from_webstore") == Some(&Value::Bool(false))
            || of_store == Some(false);
        let skipped = if outside {
            Some(NOT_OF_STORE)
        } else {
            (manifest["manifest_version"].as_u64() != Some(3)).then_some(OLD_MANIFEST)
        };
        found.push(Found {
            name: name_of(profile, &entry, manifest, &id),
            id,
            skipped,
        });
    }
    found.sort_by_key(|found| (found.name.to_lowercase(), found.id.clone()));
    found
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::browser::import::sources::tests::scratch;
    use serde_json::json;

    /// A profile whose list has these extensions of the store.
    pub fn profile_with(profile: &Path, extensions: &[(&str, &str)]) {
        let settings: Map<String, Value> = extensions
            .iter()
            .map(|(id, name)| {
                let entry = json!({ "from_webstore": true, "location": 1,
                    "manifest": { "name": name, "manifest_version": 3 } });
                ((*id).to_owned(), entry)
            })
            .collect();
        fs::create_dir_all(profile).expect("directory");
        let held = json!({ "extensions": { "settings": settings } });
        fs::write(profile.join("Preferences"), held.to_string()).expect("written");
    }

    #[test]
    fn only_those_of_the_store_that_are_on_can_be_brought() {
        let root = scratch("extension-discovery");
        let id = |letter: char| letter.to_string().repeat(32);
        let manifest =
            |name: &str, version: u8| json!({ "name": name, "manifest_version": version });
        let settings = json!({
            id('a'): { "from_webstore": true, "path": "a/1", "manifest": {
                "name": "__MSG_n__", "manifest_version": 3, "default_locale": "fr" } },
            id('b'): { "state": 0, "manifest": manifest("Off", 3) },
            id('c'): { "location": 5, "manifest": manifest("Part", 3) },
            id('d'): { "location": 4 },
            id('e'): { "from_webstore": true, "manifest": manifest("Old", 2) },
            id('f'): { "from_webstore": false, "manifest": manifest("Side", 3) },
            "not-an-id": { "manifest": manifest("No", 3) },
        });
        fs::create_dir_all(root.join("Extensions/a/1/_locales/fr")).expect("directory");
        fs::write(
            root.join("Extensions/a/1/_locales/fr/messages.json"),
            r#"{"n": {"message": "Bloqueur"}}"#,
        )
        .expect("written");
        let held = json!({ "extensions": { "settings": settings } });
        fs::write(root.join("Secure Preferences"), held.to_string()).expect("written");
        let found: Vec<(String, Option<&str>)> = discover(&root)
            .into_iter()
            .map(|f| (f.name, f.skipped))
            .collect();
        assert_eq!(
            found,
            [
                ("Bloqueur".to_owned(), None),
                (id('d'), Some(NOT_OF_STORE)),
                ("Old".to_owned(), Some(OLD_MANIFEST)),
                ("Side".to_owned(), Some(NOT_OF_STORE)),
            ]
        );
    }
}
