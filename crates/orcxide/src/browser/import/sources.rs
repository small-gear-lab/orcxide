//! The browsers of this computer that data can be imported from, and their profiles.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/sources/browser-cookie-source-profiles.ts`, `browser-cookie-detection.ts`,
//! `linux-browser-root.ts`, `firefox-profile-discovery.ts` and `firefox-profiles-ini.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// A browser built on Chromium, and where Linux has it and its keys.
#[derive(Debug)]
pub struct Chromium {
    pub family: &'static str,
    pub label: &'static str,
    /// What its key is kept under in the keyring.
    pub service: &'static str,
    pub account: &'static str,
    /// The `application` attributes of its key in the Secret Service.
    pub applications: &'static [&'static str],
    /// The `KWallet` entry of its key: the folder and the entry in it.
    pub wallet: (&'static str, &'static str),
    /// The ids under which the desktop portal keeps a secret for it.
    pub portal_ids: &'static [&'static str],
    /// Under `$XDG_CONFIG_HOME`.
    root: &'static str,
    flatpak: Option<&'static str>,
    /// Under the home directory.
    snaps: &'static [&'static str],
}

pub const CHROMIUM: [Chromium; 5] = [
    Chromium {
        family: "chrome",
        label: "Google Chrome",
        service: "Chrome Safe Storage",
        account: "Chrome",
        applications: &["chrome"],
        wallet: ("Chrome Keys", "Chrome Safe Storage"),
        portal_ids: &["com.google.Chrome", ""],
        root: "google-chrome",
        flatpak: Some("com.google.Chrome"),
        snaps: &[],
    },
    Chromium {
        family: "edge",
        label: "Microsoft Edge",
        service: "Microsoft Edge Safe Storage",
        account: "Microsoft Edge",
        applications: &["chromium", "microsoft-edge"],
        wallet: ("Chromium Keys", "Chromium Safe Storage"),
        portal_ids: &["com.microsoft.Edge", "org.chromium.Chromium", ""],
        root: "microsoft-edge",
        flatpak: Some("com.microsoft.Edge"),
        snaps: &[],
    },
    Chromium {
        family: "brave",
        label: "Brave",
        service: "Brave Safe Storage",
        account: "Brave",
        applications: &["brave"],
        wallet: ("Brave Keys", "Brave Safe Storage"),
        portal_ids: &["com.brave.Browser", "org.chromium.Chromium", ""],
        root: "BraveSoftware/Brave-Browser",
        flatpak: Some("com.brave.Browser"),
        snaps: &["snap/brave/current/.config/BraveSoftware/Brave-Browser"],
    },
    Chromium {
        family: "chromium",
        label: "Chromium",
        service: "Chromium Safe Storage",
        account: "Chromium",
        applications: &["chromium"],
        wallet: ("Chromium Keys", "Chromium Safe Storage"),
        portal_ids: &["org.chromium.Chromium", ""],
        root: "chromium",
        flatpak: Some("org.chromium.Chromium"),
        snaps: &["snap/chromium/common/chromium"],
    },
    Chromium {
        family: "vivaldi",
        label: "Vivaldi",
        service: "Vivaldi Safe Storage",
        account: "Vivaldi",
        // Vivaldi on Linux keeps Chrome's keyring and KWallet entry names.
        applications: &["chrome"],
        wallet: ("Chrome Keys", "Chrome Safe Storage"),
        portal_ids: &["com.vivaldi.Vivaldi", "org.chromium.Chromium", ""],
        root: "vivaldi",
        flatpak: Some("com.vivaldi.Vivaldi"),
        snaps: &["snap/vivaldi/current/.config/vivaldi"],
    },
];

pub fn chromium(family: &str) -> Option<&'static Chromium> {
    CHROMIUM.iter().find(|browser| browser.family == family)
}

/// Where the browsers of a person are looked for.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`.
    pub config: PathBuf,
}

impl Places {
    pub fn new(home: PathBuf, config: Option<PathBuf>) -> Self {
        let config = config
            .filter(|config| config.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Self { home, config }
    }

    /// Those of this person; none without a home directory.
    pub fn of_environment() -> Option<Self> {
        let set = |name| std::env::var_os(name).map(PathBuf::from);
        Some(Self::new(set("HOME")?, set("XDG_CONFIG_HOME")))
    }
}

/// A profile of a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// Tells it apart within its browser.
    pub directory: String,
    /// The signed-in account, for telling "Person 1" from "Person 2".
    pub account: Option<String>,
    pub folder: PathBuf,
}

/// A browser that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    pub family: &'static str,
    pub label: &'static str,
    pub profiles: Vec<Profile>,
    /// The `directory` of the one used last.
    pub selected: String,
}

impl Browser {
    pub fn profile(&self, directory: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.directory == directory)
    }
}

/// The family of a browser that is not listed, of which the person names a folder.
pub const FOLDER: &str = "folder";

/// The profiles of a browser that is not listed: `folder` itself where it holds a history, else the folders in it that
/// do. Its cookies and passwords are under a key that is not known, so its history is what can be brought over.
pub fn folder_profiles(folder: &Path) -> Vec<Profile> {
    let holds = |folder: &Path| {
        ["History", "places.sqlite"]
            .iter()
            .any(|file| folder.join(file).is_file())
    };
    let folders = if holds(folder) {
        vec![folder.to_owned()]
    } else {
        let inside = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut inside: Vec<PathBuf> = inside
            .map(|entry| entry.path())
            .filter(|f| holds(f))
            .collect();
        inside.sort();
        inside
    };
    folders
        .into_iter()
        .map(|folder| {
            let name = folder.file_name().unwrap_or(folder.as_os_str());
            Profile {
                name: name.to_string_lossy().into_owned(),
                directory: folder.display().to_string(),
                account: None,
                folder,
            }
        })
        .collect()
}

/// Whether a name that a browser says is one directory of it.
fn plain(directory: &str) -> bool {
    !directory.is_empty()
        && directory != "."
        && !directory.contains(['\0', '/', '\\'])
        && !directory.contains("..")
}

/// The cookie database of a Chromium profile.
pub fn cookie_database(profile: &Path) -> Option<PathBuf> {
    [profile.join("Network/Cookies"), profile.join("Cookies")]
        .into_iter()
        .find(|file| file.is_file())
}

/// The install used last, of the native one and those of Flatpak and Snap.
fn root(browser: &Chromium, places: &Places) -> PathBuf {
    let native = places.config.join(browser.root);
    let flatpak = browser.flatpak.map(|id| {
        let app = places.home.join(".var/app").join(id);
        app.join("config").join(browser.root)
    });
    let snaps = browser.snaps.iter().map(|snap| places.home.join(snap));
    std::iter::once(native.clone())
        .chain(flatpak)
        .chain(snaps)
        .filter_map(|root| {
            let state = fs::metadata(root.join("Local State")).ok()?;
            state.is_file().then(|| (state.modified().ok(), root))
        })
        .max_by_key(|(at, _)| *at)
        .map_or(native, |(_, root)| root)
}

/// A profile as `Local State` names it: its directory, its name and its account.
type Named = (String, String, Option<String>);

/// The profiles that `Local State` names, and those it says were used last.
fn named_profiles(root: &Path) -> (Vec<Named>, Vec<String>) {
    let only = || {
        let name = "Default".to_owned();
        (vec![(name.clone(), name, None)], Vec::new())
    };
    let state: Option<Value> = fs::read(root.join("Local State"))
        .ok()
        .and_then(|read| serde_json::from_slice(&read).ok());
    let Some(profile) = state.as_ref().and_then(|state| state.get("profile")) else {
        return only();
    };
    let Some(cache) = profile.get("info_cache").and_then(Value::as_object) else {
        return only();
    };
    let text = |info: &Value, key: &str| {
        let said = info.get(key).and_then(Value::as_str).map(str::trim);
        said.filter(|said| !said.is_empty()).map(str::to_owned)
    };
    let found: Vec<_> = cache
        .iter()
        .filter(|(directory, _)| plain(directory))
        .map(|(directory, info)| {
            let name = text(info, "name").unwrap_or_else(|| directory.clone());
            (directory.clone(), name, text(info, "user_name"))
        })
        .collect();
    if found.is_empty() {
        return only();
    }
    let last = profile.get("last_used").into_iter();
    let active = profile
        .get("last_active_profiles")
        .and_then(Value::as_array);
    let preferred = last
        .chain(active.into_iter().flatten())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (found, preferred)
}

fn detect_chromium(browser: &Chromium, places: &Places) -> Option<Browser> {
    let root = root(browser, places);
    let (named, preferred) = named_profiles(&root);
    let mut with_cookies = BTreeSet::new();
    let profiles: Vec<Profile> = named
        .into_iter()
        .filter_map(|(directory, name, account)| {
            let folder = root.join(&directory);
            let cookies = cookie_database(&folder).is_some();
            let logins = ["Login Data", "Login Data For Account"];
            if cookies {
                with_cookies.insert(directory.clone());
            }
            let kept = cookies || logins.iter().any(|file| folder.join(file).exists());
            kept.then_some(Profile {
                name,
                directory,
                account,
                folder,
            })
        })
        .collect();
    let of_use: Vec<&Profile> = profiles
        .iter()
        .filter(|p| with_cookies.contains(&p.directory))
        .collect();
    // A browser that has no cookies at all is not offered.
    let selected = preferred
        .iter()
        .find(|directory| of_use.iter().any(|p| p.directory == **directory))
        .cloned()
        .or_else(|| of_use.first().map(|p| p.directory.clone()))?;
    Some(Browser {
        family: browser.family,
        label: browser.label,
        profiles,
        selected,
    })
}

/// "abc.default-release" is shown as "default-release".
fn firefox_name(directory: &str) -> String {
    directory
        .split_once('.')
        .map_or(directory, |(_, name)| name)
        .to_owned()
}

fn firefox_custom_id(folder: &Path) -> String {
    let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
    let mut hex = String::new();
    for byte in digest.iter().take(8) {
        // Writing into a string does not fail.
        let _ = write!(hex, "{byte:02x}");
    }
    format!("custom-{hex}")
}

/// A section of `profiles.ini`: the name, the path, whether that is relative, and whether it is the default.
type Section = (Option<String>, Option<String>, Option<bool>, bool);

/// The `[ProfileN]` sections of `profiles.ini`: the name, the folder and whether it is the default.
fn of_ini(text: &str, directory: &Path) -> Vec<(String, PathBuf, bool)> {
    let mut found = Vec::new();
    let mut section: Option<Section> = None;
    let mut keep = |section: Option<Section>| {
        let Some((name, Some(path), Some(relative), default)) = section else {
            return;
        };
        let path = PathBuf::from(path);
        let up = path
            .components()
            .any(|part| part == std::path::Component::ParentDir);
        if up || relative == path.is_absolute() || (!relative && path.parent().is_none()) {
            return;
        }
        let folder = if relative { directory.join(path) } else { path };
        let base = folder.file_name().map(|name| name.to_string_lossy());
        let name = name.or_else(|| base.map(std::borrow::Cow::into_owned));
        found.push((name.unwrap_or_default(), folder, default));
    };
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            keep(section.take());
            let name = line.trim_matches(['[', ']']).to_ascii_lowercase();
            let number = name.strip_prefix("profile");
            let numbered =
                number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            section = numbered.then_some((None, None, None, false));
        } else if let (Some(section), Some((key, value))) = (section.as_mut(), line.split_once('='))
        {
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "name" => section.0 = (!value.is_empty()).then(|| value.to_owned()),
                "path" => section.1 = (!value.is_empty()).then(|| value.to_owned()),
                "isrelative" => {
                    section.2 = matches!(value, "0" | "1").then(|| value == "1");
                }
                "default" => section.3 = value == "1",
                _ => {}
            }
        }
    }
    keep(section);
    found
}

/// The profiles of every install of Firefox, those of the usual place first, each folder once.
fn firefox_profiles(places: &Places) -> Vec<Profile> {
    let home = &places.home;
    let flatpak = home.join(".var/app/org.mozilla.firefox");
    let installs = [
        home.join(".mozilla/firefox"),
        places.config.join("mozilla/firefox"),
        home.join("snap/firefox/common/.mozilla/firefox"),
        flatpak.join(".mozilla/firefox"),
        flatpak.join("config/mozilla/firefox"),
    ];
    let mut seen = HashSet::new();
    let mut ids = HashSet::new();
    let mut found = Vec::new();
    let mut new = |folder: &Path| {
        let state = fs::metadata(folder).ok().filter(fs::Metadata::is_dir)?;
        seen.insert((state.dev(), state.ino())).then_some(())
    };
    for (at, install) in installs.iter().enumerate() {
        let mut folders: Vec<String> = fs::read_dir(install)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| plain(name))
            .collect();
        // Firefox usually uses default-release as the primary profile.
        folders.sort_by_key(|name| {
            let rank = if name.contains("default-release") {
                0
            } else {
                1 + u8::from(!name.contains("default"))
            };
            (rank, name.clone())
        });
        for name in folders {
            let folder = install.join(&name);
            if new(&folder).is_none() {
                continue;
            }
            let id = if at == 0 && !name.starts_with("custom-") {
                name.clone()
            } else {
                firefox_custom_id(&folder)
            };
            if ids.insert(id.clone()) {
                found.push(Profile {
                    name: firefox_name(&name),
                    directory: id,
                    account: None,
                    folder,
                });
            }
        }
    }
    // Profiles kept elsewhere are named by `profiles.ini` only.
    for install in &installs {
        let ini = install.join("profiles.ini");
        let small = fs::metadata(&ini).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024);
        let Some(text) = small.then(|| fs::read_to_string(&ini).ok()).flatten() else {
            continue;
        };
        let mut listed = of_ini(&text, install);
        listed.sort_by_key(|(_, _, default)| !default);
        for (name, folder, _) in listed {
            let id = firefox_custom_id(&folder);
            if new(&folder).is_some() && ids.insert(id.clone()) {
                found.push(Profile {
                    name,
                    directory: id,
                    account: None,
                    folder,
                });
            }
        }
    }
    found
}

fn detect_firefox(places: &Places) -> Option<Browser> {
    let mut profiles = firefox_profiles(places);
    profiles.retain(|p| {
        p.folder.join("cookies.sqlite").is_file() || p.folder.join("places.sqlite").is_file()
    });
    let selected = profiles
        .iter()
        .find(|p| p.folder.join("cookies.sqlite").is_file())?
        .directory
        .clone();
    Some(Browser {
        family: "firefox",
        label: "Firefox",
        profiles,
        selected,
    })
}

/// The browsers that have data here, those built on Chromium first.
pub fn detect(places: &Places) -> Vec<Browser> {
    CHROMIUM
        .iter()
        .filter_map(|browser| detect_chromium(browser, places))
        .chain(detect_firefox(places))
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        root
    }

    fn put(file: &Path, content: &str) {
        fs::create_dir_all(file.parent().expect("parent")).expect("directory");
        fs::write(file, content).expect("write");
    }

    #[test]
    fn the_browsers_and_their_profiles_are_found_under_the_home() {
        let home = scratch("sources");
        let chrome = home.join(".config/google-chrome");
        put(
            &chrome.join("Local State"),
            r#"{"profile": {"last_used": "Profile 1", "info_cache": {
                "Default": {"name": "Person 1"},
                "Profile 1": {"name": "Work", "user_name": "a@example.com"},
                "../up": {"name": "no"},
                "Profile 2": {"name": "empty"}
            }}}"#,
        );
        put(&chrome.join("Default/Cookies"), "");
        put(&chrome.join("Profile 1/Network/Cookies"), "");
        let firefox = home.join(".mozilla/firefox");
        put(&firefox.join("x.default-release/cookies.sqlite"), "");
        put(&home.join("elsewhere/places.sqlite"), "");
        let elsewhere = home.join("elsewhere").display().to_string();
        put(
            &firefox.join("profiles.ini"),
            &format!("[Profile0]\nName=Other\nIsRelative=0\nPath={elsewhere}\n"),
        );
        let found = detect(&Places::new(home, None));
        let [chrome, firefox] = &found[..] else {
            panic!("{found:?}");
        };
        assert_eq!(chrome.family, "chrome");
        assert_eq!(chrome.selected, "Profile 1");
        let names: Vec<&str> = chrome.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Person 1", "Work"]);
        assert_eq!(
            chrome
                .profile("Profile 1")
                .expect("work")
                .account
                .as_deref(),
            Some("a@example.com")
        );
        let names: Vec<&str> = firefox.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["default-release", "Other"]);
        assert_eq!(firefox.selected, "x.default-release");
    }

    #[test]
    fn the_flatpak_install_used_after_the_native_one_wins() {
        let home = scratch("flatpak");
        let native = home.join(".config/chromium");
        put(&native.join("Local State"), "{}");
        put(&native.join("Default/Cookies"), "");
        let flatpak = home.join(".var/app/org.chromium.Chromium/config/chromium");
        put(&flatpak.join("Local State"), "{}");
        put(&flatpak.join("Default/Cookies"), "");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(flatpak.join("Local State"))
            .and_then(|file| file.set_modified(later))
            .expect("touched");
        let found = detect(&Places::new(home, None));
        assert_eq!(found[0].profiles[0].folder, flatpak.join("Default"));
    }
}
