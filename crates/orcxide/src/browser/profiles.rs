//! The profiles of the browser: each a directory of its own under `browser/` of the data directory, with its cookies,
//! logins, history and storage.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c, what a profile is called and that the
//! default one is never removed: `src/main/browser/sessions/profiles/`,
//! `src/renderer/src/components/settings/browser/profiles/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Session, route};
use crate::i18n::tr;

/// The id of the profile that is there without being made.
pub const DEFAULT: &str = "default";

/// The file of a profile that holds what it was called.
const LABEL: &str = "orcxide-label";

/// The file of a profile that says where its cookies were last imported from.
const SOURCE: &str = "orcxide-source";

/// As long as a name may be.
const LONGEST: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub label: String,
}

/// Whether `id` names a directory of a profile.
pub fn plain(id: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    !id.is_empty() && id.chars().all(plain) && !id.ends_with("_part")
}

/// The profiles that are under `root`, and under each of `old` where one that was not used since is left: the default
/// first.
pub fn list(root: &Path, old: &[PathBuf]) -> Vec<Profile> {
    let all = || std::iter::once(root).chain(old.iter().map(PathBuf::as_path));
    let ids: BTreeSet<String> = all()
        .flat_map(|directory| fs::read_dir(directory).into_iter().flatten().flatten())
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| plain(id) && id != DEFAULT)
        .collect();
    let labelled = |id: String| {
        let label = all()
            .find_map(|at| fs::read_to_string(at.join(&id).join(LABEL)).ok())
            .unwrap_or_default();
        let label = label.trim();
        let label = if label.is_empty() { &id } else { label }.to_owned();
        Profile { id, label }
    };
    let default = Profile {
        id: DEFAULT.to_owned(),
        label: tr("Default").to_owned(),
    };
    std::iter::once(default)
        .chain(ids.into_iter().map(labelled))
        .collect()
}

/// Note that the cookies of the profile `id` under `root` were imported from `source`, such as "Chromium (Work)".
pub fn keep_source(root: &Path, id: &str, source: Option<&str>) {
    if !plain(id) {
        return;
    }
    let file = root.join(id).join(SOURCE);
    // It is only shown: failing to note it is no failure of the import.
    let _ = match source {
        Some(source) => fs::create_dir_all(root.join(id)).and_then(|()| fs::write(file, source)),
        None => fs::remove_file(file),
    };
}

/// Where the cookies of the profile `id` were last imported from.
pub fn source(root: &Path, id: &str) -> Option<String> {
    let said = fs::read_to_string(root.join(id).join(SOURCE)).ok()?;
    Some(said.chars().take(200).collect()).filter(|said: &String| !said.is_empty())
}

/// The file of a profile that was made to hold imported cookies.
const IMPORTED: &str = "orcxide-imported";

/// Note that the profile `id` under `root` was made to hold imported cookies.
pub fn mark_imported(root: &Path, id: &str) -> Result<(), String> {
    fs::write(root.join(id).join(IMPORTED), "").map_err(|error| error.to_string())
}

pub fn is_imported(root: &Path, id: &str) -> bool {
    root.join(id).join(IMPORTED).is_file()
}

/// A new profile under `root` that is called `label`.
pub fn create(root: &Path, old: &[PathBuf], label: &str) -> Result<Profile, String> {
    let label: String = label.trim().chars().take(LONGEST).collect();
    if label.is_empty() {
        return Err(tr("Failed to create profile.").to_owned());
    }
    let mut number = 1;
    let taken = |id: String| {
        let mut all = std::iter::once(root).chain(old.iter().map(PathBuf::as_path));
        all.any(|at| at.join(&id).exists())
    };
    while taken(format!("profile-{number}")) {
        number += 1;
    }
    let id = format!("profile-{number}");
    let directory = root.join(&id);
    let failed = |error: std::io::Error| format!("{}: {error}", directory.display());
    fs::create_dir_all(&directory).map_err(failed)?;
    fs::write(directory.join(LABEL), &label).map_err(failed)?;
    Ok(Profile { id, label })
}

/// The process of the browser that uses `directory`, as Chromium says it in the lock it keeps there.
fn process_of(directory: &Path) -> Option<u32> {
    let lock = fs::read_link(directory.join("SingletonLock")).ok()?;
    lock.to_str()?.rsplit_once('-')?.1.parse().ok()
}

/// Whether the process `id` still runs; one that ended and was not waited for does not.
fn runs(id: u32) -> bool {
    let stat = fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
    let state = stat.rsplit_once(") ").map(|(_, rest)| rest);
    state.is_some_and(|state| !state.starts_with('Z'))
}

/// Ask the browser of the profile in `directory` to close, and wait until it has ended: it writes what it keeps
/// while it ends, also after it no longer answers.
pub(super) fn close(directory: &Path) {
    let Ok(mut session) = Session::connect(directory) else {
        return;
    };
    let process = process_of(directory);
    // It may be gone before it answers.
    let _ = session.call("Browser.close", &json!({}));
    let deadline = Instant::now() + Duration::from_secs(10);
    while (process.is_some_and(runs) || Session::connect(directory).is_ok())
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Remove the profile `id` with everything in it, also each copy of it that is left in `old`, which would otherwise be
/// brought back. The default one is not removed.
pub fn remove(root: &Path, old: &[PathBuf], id: &str) -> Result<(), String> {
    if !plain(id) || id == DEFAULT {
        return Err(tr("Session profile not found.").to_owned());
    }
    // What it keeps for the SSH hosts goes with it.
    for directory in route::of_profile(root, id) {
        close(&directory);
        remove_tree(&directory)?;
    }
    // The one in use goes last: while it is there, nothing is brought back over it.
    let kept = old.iter().map(|old| old.join(id)).chain([root.join(id)]);
    for directory in kept.filter(|at| at.is_dir()) {
        close(&directory);
        remove_tree(&directory)?;
    }
    Ok(())
}

/// Remove what the browsers of the SSH host `host` keep under `root`, as when the host is removed.
pub fn remove_host(root: &Path, host: &str) -> Result<(), String> {
    for directory in route::of_host(root, host) {
        close(&directory);
        remove_tree(&directory)?;
    }
    Ok(())
}

/// A browser that is ending may still write what it keeps.
fn remove_tree(directory: &PathBuf) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::remove_dir_all(directory) {
            Err(error) if Instant::now() > deadline => {
                return Err(format!("{}: {error}", directory.display()));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
            Ok(()) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("orcxide-profiles-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("data")).expect("directory");
        root
    }

    fn ids(profiles: &[Profile]) -> Vec<&str> {
        profiles.iter().map(|profile| profile.id.as_str()).collect()
    }

    #[test]
    fn a_profile_is_made_under_its_own_name_and_listed_after_the_default() {
        let root = scratch("made").join("data");
        let made = create(&root, &[], "  Work, \u{e9} ").expect("made");
        assert_eq!(made.label, "Work, \u{e9}");
        create(&root, &[], "Work, \u{e9}").expect("made again");
        let listed = list(&root, &[]);
        assert_eq!(ids(&listed), ["default", "profile-1", "profile-2"]);
        assert_eq!(listed[1], made);
        assert!(create(&root, &[], "  ").is_err());
    }

    #[test]
    fn the_browser_of_a_profile_is_known_by_its_lock() {
        let root = scratch("lock");
        std::os::unix::fs::symlink("a-host-42", root.join("SingletonLock")).expect("link");
        assert_eq!(process_of(&root), Some(42));
        assert!(runs(std::process::id()));
    }

    #[test]
    fn a_profile_is_removed_with_what_is_left_of_it_and_the_default_is_not() {
        let base = scratch("removed");
        let (root, old) = (base.join("data"), base.join("run"));
        let made = create(&root, &[], "Work").expect("made");
        let older = [old.clone()];
        fs::create_dir_all(old.join(&made.id)).expect("directory");
        fs::create_dir_all(root.join(DEFAULT)).expect("directory");
        assert!(remove(&root, &older, DEFAULT).is_err());
        assert!(remove(&root, &older, "..").is_err());
        assert_eq!(remove(&root, &older, &made.id), Ok(()));
        assert!(!root.join(&made.id).exists() && !old.join(&made.id).exists());
        assert!(root.join(DEFAULT).exists());
    }
}
