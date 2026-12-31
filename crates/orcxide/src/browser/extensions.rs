//! The Chrome extensions of a browser profile: what is kept of them in the profile, and what their manifests ask for.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/extensions/installation/browser-extension-manifest.ts` and
//! `permissions/browser-extension-permission-summary.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod crx;
pub mod loader;
pub mod permissions;
pub mod store;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::i18n::tr;

/// The extensions of a profile, in its directory.
const KEPT: &str = "orcxide-extensions.json";
/// Why the browser could not start some of them, by their ids.
const FAILED: &str = "orcxide-extensions-failed.json";
const MOST_JSON: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Webstore,
    Unpacked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub source: Source,
    /// The directory that the browser loads.
    pub path: PathBuf,
    pub enabled: bool,
    /// How often it was asked to be read from its folder again.
    #[serde(default)]
    pub reloaded: u32,
    #[serde(default)]
    pub permissions: Vec<String>,
    /// The sites it can read and change.
    #[serde(default)]
    pub hosts: Vec<String>,
}

/// What a manifest says of an extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub permissions: Vec<String>,
    pub hosts: Vec<String>,
    key: Option<Vec<u8>>,
}

/// The id of Chromium: the first 16 bytes of the SHA-256 of `bytes` in hex, with the digits written `a` to `p`.
pub fn id_of(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    let mut hex = String::new();
    for byte in &hash[..16] {
        let _ = write!(hex, "{byte:02x}");
    }
    hex.chars()
        .filter_map(|digit| {
            let value = u8::try_from(digit.to_digit(16)?).ok()?;
            Some(char::from(b'a' + value))
        })
        .collect()
}

/// Whether `id` has the form of an id of an extension.
pub fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn json(file: &Path) -> Option<Value> {
    let held = fs::metadata(file).ok()?;
    (held.is_file() && held.len() <= MOST_JSON)
        .then(|| fs::read(file).ok())
        .flatten()
        .and_then(|bytes| {
            let text = String::from_utf8(bytes).ok()?;
            serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
        })
}

fn strings(value: &Value) -> impl Iterator<Item = String> + '_ {
    let listed = value
        .as_array()
        .map_or_else(Default::default, Vec::as_slice);
    listed
        .iter()
        .filter_map(|entry| entry.as_str().map(str::to_owned))
}

fn sorted(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values.dedup();
    values
}

/// The text of `__MSG_name__` in the default language of the extension, or in English.
pub fn message(folder: &Path, raw: &str, default: Option<&str>) -> Option<String> {
    let key = raw.strip_prefix("__MSG_")?.strip_suffix("__")?;
    let plain = |locale: &&str| {
        !locale.is_empty()
            && locale
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    let locales = default.into_iter().chain(["en", "en_US"]).filter(plain);
    for locale in locales {
        let file = folder.join("_locales").join(locale).join("messages.json");
        let Some(Value::Object(messages)) = json(&file) else {
            continue;
        };
        let found = messages
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .and_then(|(_, entry)| entry["message"].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty());
        if let Some(text) = found {
            return Some(text.to_owned());
        }
    }
    None
}

pub fn clamped(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim();
    if name.chars().count() <= 128 {
        return name.to_owned();
    }
    let kept: String = name.chars().take(127).collect();
    format!("{kept}…")
}

/// Read the manifest of the extension in `folder`.
pub fn manifest(folder: &Path) -> Result<Manifest, &'static str> {
    let unreadable = "The folder has no readable manifest.json.";
    let held = json(&folder.join("manifest.json")).ok_or(unreadable)?;
    if held.get("theme").is_some() || held.get("app").is_some() {
        return Err("Themes and apps are not extensions.");
    }
    if held["manifest_version"].as_u64() != Some(3) {
        return Err("Manifest V2 extensions are no longer supported");
    }
    let raw = held["name"].as_str().ok_or(unreadable)?;
    let default = held["default_locale"].as_str();
    let name = message(folder, raw, default).unwrap_or_else(|| raw.to_owned());
    let version = held["version"].as_str().ok_or(unreadable)?;
    let declared: Vec<String> = strings(&held["permissions"]).collect();
    let is_host = |p: &String| p == "<all_urls>" || p.contains("://");
    let scripts = held["content_scripts"].as_array();
    let matched = scripts
        .into_iter()
        .flatten()
        .flat_map(|script| strings(&script["matches"]));
    let hosts = declared
        .iter()
        .filter(|p| is_host(p))
        .cloned()
        .chain(strings(&held["host_permissions"]))
        .chain(matched)
        .collect();
    let key = held["key"].as_str().and_then(|key| {
        base64::engine::general_purpose::STANDARD
            .decode(key.trim())
            .ok()
    });
    Ok(Manifest {
        name: clamped(&name),
        version: clamped(version),
        permissions: sorted(declared.into_iter().filter(|p| !is_host(p)).collect()),
        hosts: sorted(hosts),
        key,
    })
}

impl Manifest {
    /// The id the browser gives the extension of `folder`: of its key, else of where it is.
    pub fn id(&self, folder: &Path) -> String {
        let path = folder.as_os_str().as_encoded_bytes();
        id_of(self.key.as_deref().unwrap_or(path))
    }
}

/// The extensions of the profile in `directory`, by name.
pub fn list(directory: &Path) -> Vec<Extension> {
    json(&directory.join(KEPT))
        .and_then(|held| serde_json::from_value::<Vec<Extension>>(held).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|held| is_id(&held.id))
        .collect()
}

fn write(directory: &Path, listed: &[Extension]) -> Result<(), String> {
    let said = |error: std::io::Error| error.to_string();
    fs::create_dir_all(directory).map_err(said)?;
    let text = serde_json::to_vec_pretty(listed).map_err(|error| error.to_string())?;
    // The browser's guard reads it while it is written.
    let new = directory.join(format!("{KEPT}.new"));
    fs::write(&new, text).map_err(said)?;
    fs::rename(new, directory.join(KEPT)).map_err(said)
}

/// Keep `extension`, in place of one of its id.
pub fn keep(directory: &Path, extension: Extension) -> Result<(), String> {
    let mut listed = list(directory);
    listed.retain(|held| held.id != extension.id);
    listed.push(extension);
    listed.sort_by_key(|held| (held.name.to_lowercase(), held.id.clone()));
    write(directory, &listed)
}

/// "Load unpacked": keep the extension that is in `folder`, turned on.
pub fn load_unpacked(directory: &Path, folder: &Path) -> Result<Extension, String> {
    let folder = fs::canonicalize(folder)
        .map_err(|_| tr("The folder has no readable manifest.json.").to_owned())?;
    let read = manifest(&folder).map_err(|why| tr(why).to_owned())?;
    let extension = Extension {
        id: read.id(&folder),
        name: read.name,
        version: read.version,
        source: Source::Unpacked,
        path: folder,
        enabled: true,
        reloaded: 0,
        permissions: read.permissions,
        hosts: read.hosts,
    };
    keep(directory, extension.clone())?;
    Ok(extension)
}

/// "Reload from folder": read the folder of an unpacked extension again, which the browser then does too.
pub fn reload(directory: &Path, id: &str) -> Result<(), String> {
    let mut listed = list(directory);
    for held in &mut listed {
        if held.id == id {
            let read = manifest(&held.path).map_err(|why| tr(why).to_owned())?;
            held.name = read.name;
            held.version = read.version;
            held.permissions = read.permissions;
            held.hosts = read.hosts;
            held.reloaded = held.reloaded.wrapping_add(1);
        }
    }
    write(directory, &listed)
}

pub fn turn(directory: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let mut listed = list(directory);
    for held in &mut listed {
        if held.id == id {
            held.enabled = enabled;
        }
    }
    write(directory, &listed)
}

/// Where the files of the extensions from the store are.
pub fn stored(directory: &Path, id: &str) -> PathBuf {
    directory.join("orcxide-extensions").join(id)
}

/// Forget the extension `id`: its files where they are ours, and what it saved. The browser that runs it removes it
/// when it sees that it is no longer listed.
pub fn remove(directory: &Path, id: &str) -> Result<(), String> {
    let mut listed = list(directory);
    listed.retain(|held| held.id != id);
    write(directory, &listed)?;
    if !is_id(id) {
        return Ok(());
    }
    let profile = directory.join("Default");
    let gone = [
        stored(directory, id),
        profile.join("Local Extension Settings").join(id),
        profile.join("Sync Extension Settings").join(id),
        profile
            .join("IndexedDB")
            .join(format!("chrome-extension_{id}_0.indexeddb.leveldb")),
    ];
    for at in gone {
        match fs::remove_dir_all(&at) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {error}", at.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Why the browser could not start each extension, the last time it was asked to.
pub fn failures(directory: &Path) -> BTreeMap<String, String> {
    json(&directory.join(FAILED))
        .and_then(|held| serde_json::from_value(held).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::import::sources::tests::scratch;

    fn put(file: &Path, text: &str) {
        fs::create_dir_all(file.parent().expect("parent")).expect("directory");
        fs::write(file, text).expect("written");
    }

    #[test]
    fn a_manifest_says_its_name_and_what_it_asks_for() {
        let root = scratch("extension-manifest");
        put(
            &root.join("manifest.json"),
            r#"{"manifest_version": 3, "name": "__MSG_appName__", "version": "1.2", "default_locale": "de",
                "permissions": ["tabs", "storage", "https://a.test/*"],
                "host_permissions": ["https://b.test/*"],
                "content_scripts": [{"matches": ["https://a.test/*"], "js": ["c.js"]}]}"#,
        );
        put(
            &root.join("_locales/de/messages.json"),
            r#"{"APPNAME": {"message": "Erfunden"}}"#,
        );
        let read = manifest(&root).expect("manifest");
        assert_eq!(
            (read.name.as_str(), read.version.as_str()),
            ("Erfunden", "1.2")
        );
        assert_eq!(read.permissions, ["storage", "tabs"]);
        assert_eq!(read.hosts, ["https://a.test/*", "https://b.test/*"]);
        assert!(is_id(&read.id(&root)));
        put(
            &root.join("manifest.json"),
            r#"{"manifest_version": 2, "name": "a", "version": "1"}"#,
        );
        assert_eq!(
            manifest(&root),
            Err("Manifest V2 extensions are no longer supported")
        );
    }

    #[test]
    fn an_id_is_that_of_chromium() {
        // What Chrome 159 named an extension loaded from this folder.
        assert_eq!(id_of(b""), "odlameecjipmbmbejkplpemijjgpljce");
    }

    #[test]
    fn extensions_are_kept_turned_off_and_removed_with_what_they_saved() {
        let root = scratch("extension-kept");
        let profile = root.join("profile");
        put(
            &root.join("made/manifest.json"),
            r#"{"manifest_version": 3, "name": "Made", "version": "1"}"#,
        );
        let held = load_unpacked(&profile, &root.join("made")).expect("loaded");
        load_unpacked(&profile, &root.join("made")).expect("loaded again");
        assert_eq!(list(&profile), std::slice::from_ref(&held));
        turn(&profile, &held.id, false).expect("off");
        assert!(!list(&profile)[0].enabled);
        let saved = profile
            .join("Default/Local Extension Settings")
            .join(&held.id);
        put(&saved.join("000003.log"), "x");
        remove(&profile, &held.id).expect("removed");
        assert_eq!(list(&profile), []);
        assert!(!saved.exists());
        // The folder that was loaded stays.
        assert!(root.join("made/manifest.json").is_file());
    }
}
