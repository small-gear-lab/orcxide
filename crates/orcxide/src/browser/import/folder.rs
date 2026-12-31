//! A browser that is not listed: the folder of a profile of it, or of several, that the person names.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/import/browser-import-folder-discovery.ts`, `browser-import-folder.ts` and the paths that
//! `src/main/ipc/browser/browser-data-import-ipc.ts` turns down.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::history::{self, Format};
use super::sources::Profile;

const MOST_ENTRIES: usize = 512;
const MOST_PROFILES: usize = 64;
const MOST_HISTORY: u64 = 1024 * 1024 * 1024;
const MOST_JSON: u64 = 4 * 1024 * 1024;

/// Why a folder gives no profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    /// An address of a browser's own page was pasted.
    Address,
    InvalidPath,
    TooMany,
    Unrecognized,
    Unreadable,
}

impl Issue {
    pub const fn said(self) -> &'static str {
        match self {
            Self::Address => {
                "Open that address in your browser, then copy the profile folder path it shows."
            }
            Self::InvalidPath => "Paste the full path, or browse for the folder.",
            Self::TooMany => "This folder has too many items. Choose an individual profile folder.",
            Self::Unrecognized => {
                "No profiles found. Choose a profile folder or its parent folder."
            }
            Self::Unreadable => {
                "Couldn’t read this profile. Check its permissions or try another folder."
            }
        }
    }
}

/// What was typed or pasted, as the path of a directory; `~/` is under `home`.
pub fn pasted(input: &str, home: Option<&Path>) -> Result<PathBuf, Issue> {
    let path = input.trim();
    let quoted = ['"', '\''].iter().find_map(|&quote| {
        path.strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
    });
    let path = quoted.unwrap_or(path);
    let scheme = path.split(':').next().unwrap_or_default();
    if path.contains(':')
        && ["chrome", "about", "brave", "edge", "vivaldi"]
            .iter()
            .any(|own| scheme.eq_ignore_ascii_case(own))
    {
        return Err(Issue::Address);
    }
    if path.is_empty()
        || path.len() > 32767
        || path.chars().any(char::is_control)
        || path.starts_with("//")
    {
        return Err(Issue::InvalidPath);
    }
    let under_home = path.strip_prefix("~/").zip(home);
    let path = under_home.map_or_else(|| PathBuf::from(path), |(rest, home)| home.join(rest));
    let plain: PathBuf = path
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    let root = plain.parent().is_none();
    let climbs = plain.components().any(|part| part == Component::ParentDir);
    if !plain.is_absolute() || root || climbs {
        return Err(Issue::InvalidPath);
    }
    Ok(plain)
}

/// A file that is one, and no link to one.
fn regular(file: &Path) -> bool {
    fs::symlink_metadata(file).is_ok_and(|held| held.is_file())
}

/// What makes a folder a profile.
#[derive(Debug, Clone, Copy)]
enum Holds {
    History(Format),
    /// A Chromium profile without a history.
    Preferences,
}

fn holds(folder: &Path) -> Option<Holds> {
    if !fs::symlink_metadata(folder).is_ok_and(|held| held.is_dir()) {
        return None;
    }
    if regular(&folder.join("History")) {
        Some(Holds::History(Format::Chromium))
    } else if regular(&folder.join("places.sqlite")) {
        Some(Holds::History(Format::Firefox))
    } else {
        ["Preferences", "Secure Preferences"]
            .iter()
            .any(|file| regular(&folder.join(file)))
            .then_some(Holds::Preferences)
    }
}

fn shown(name: &str) -> String {
    let kept = name.chars().filter(|c| !c.is_control()).collect::<String>();
    kept.trim().chars().take(100).collect()
}

fn folder_name(folder: &Path) -> String {
    shown(
        &folder
            .file_name()
            .unwrap_or(folder.as_os_str())
            .to_string_lossy(),
    )
}

fn json(file: &Path) -> Option<Value> {
    let held = fs::symlink_metadata(file).ok()?;
    (held.is_file() && held.len() <= MOST_JSON)
        .then(|| serde_json::from_slice(&fs::read(file).ok()?).ok())
        .flatten()
}

fn profile(folder: PathBuf, name: String) -> Profile {
    Profile {
        name,
        directory: folder.display().to_string(),
        account: None,
        folder,
    }
}

/// The profiles of `folder`: itself where it is one, else those in it. Only its own children are looked at.
pub fn discover(folder: &Path) -> Result<Vec<Profile>, Issue> {
    let root = fs::canonicalize(folder).map_err(|_| Issue::Unreadable)?;
    let direct = holds(&root).is_some().then(|| {
        let preferences = json(&root.join("Preferences"));
        let name = preferences
            .as_ref()
            .and_then(|p| p["profile"]["name"].as_str())
            .map(shown)
            .filter(|name| !name.is_empty());
        profile(root.clone(), name.unwrap_or_else(|| folder_name(&root)))
    });
    if let Some(direct) = &direct
        && !regular(&root.join("Local State"))
    {
        return Ok(vec![direct.clone()]);
    }
    let firefox = root.join("Profiles");
    let container = if regular(&root.join("profiles.ini")) && firefox.is_dir() {
        firefox
    } else {
        root.clone()
    };
    let inside = fs::read_dir(&container).map_err(|_| Issue::Unreadable)?;
    let state = json(&root.join("Local State"));
    let named = |directory: &str| {
        state
            .as_ref()
            .and_then(|s| s["profile"]["info_cache"][directory]["name"].as_str())
            .map(shown)
            .filter(|name| !name.is_empty())
    };
    let mut found = Vec::new();
    for (count, entry) in inside.flatten().enumerate() {
        if count >= MOST_ENTRIES {
            return Err(Issue::TooMany);
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "System Profile" || name == "Guest Profile" || holds(&entry.path()).is_none() {
            continue;
        }
        let shown = named(&name).unwrap_or_else(|| folder_name(&entry.path()));
        found.push(profile(entry.path(), shown));
    }
    if found.len() > MOST_PROFILES {
        return Err(Issue::TooMany);
    }
    if found.is_empty() {
        return direct.map(|direct| vec![direct]).ok_or(Issue::Unrecognized);
    }
    let used = state
        .as_ref()
        .and_then(|s| s["profile"]["last_used"].as_str())
        .unwrap_or("Default");
    found.sort_by_key(|p| (!p.folder.ends_with(used), p.name.to_lowercase()));
    Ok(found)
}

/// How many pages of history a profile would bring, or why none.
pub fn pages(folder: &Path, scratch: &Path) -> Result<usize, &'static str> {
    let nothing = "No compatible history found in this profile.";
    let Some(Holds::History(format)) = holds(folder) else {
        return Err(nothing);
    };
    let file = folder.join(match format {
        Format::Chromium => "History",
        Format::Firefox => "places.sqlite",
    });
    let size: u64 = ["", "-wal", "-journal"]
        .iter()
        .filter_map(|suffix| {
            let mut name = file.clone().into_os_string();
            name.push(suffix);
            fs::symlink_metadata(name).ok()
        })
        .map(|held| held.len())
        .sum();
    if size > MOST_HISTORY {
        return Err("This profile’s history exceeds the 1 GB import limit.");
    }
    match history::read(&file, format, scratch) {
        Ok(visits) if visits.is_empty() => Err(nothing),
        Ok(visits) => Ok(visits.len()),
        Err(history::Refused::Locked) => {
            Err("History is in use. Quit the other browser and try again.")
        }
        Err(_) => Err("Couldn’t read this profile. Check its permissions or try another folder."),
    }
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
    fn a_pasted_path_is_a_full_one() {
        let home = Path::new("/home/made-up");
        let pasted = |input| pasted(input, Some(home));
        assert_eq!(pasted(" '/a/b/' "), Ok(PathBuf::from("/a/b")));
        assert_eq!(pasted("~/x"), Ok(home.join("x")));
        assert_eq!(pasted("chrome://version"), Err(Issue::Address));
        assert_eq!(pasted("About:support"), Err(Issue::Address));
        for wrong in ["", "x/y", "/", "//host/share", "/a/../b"] {
            assert_eq!(pasted(wrong), Err(Issue::InvalidPath), "{wrong}");
        }
    }

    #[test]
    fn a_folder_is_one_profile_or_those_in_it() {
        let root = scratch("folder-discover");
        put(
            &root.join("data/Local State"),
            r#"{"profile": {"last_used": "Profile 2",
            "info_cache": {"Default": {"name": "Ann"}, "Profile 2": {"name": "Ben"}}}}"#,
        );
        put(&root.join("data/Default/Preferences"), "{}");
        put(&root.join("data/Profile 2/History"), "");
        put(&root.join("data/System Profile/Preferences"), "{}");
        let names = |folder: &str| {
            discover(&root.join(folder))
                .map(|found| found.into_iter().map(|p| p.name).collect::<Vec<_>>())
        };
        assert_eq!(names("data"), Ok(vec!["Ben".to_owned(), "Ann".to_owned()]));
        assert_eq!(names("data/Default"), Ok(vec!["Default".to_owned()]));
        put(&root.join("fox/profiles.ini"), "");
        put(&root.join("fox/Profiles/a.default/places.sqlite"), "");
        assert_eq!(names("fox"), Ok(vec!["a.default".to_owned()]));
        put(&root.join("empty/note"), "");
        assert_eq!(names("empty"), Err(Issue::Unrecognized));
        assert_eq!(names("missing"), Err(Issue::Unreadable));
    }
}
