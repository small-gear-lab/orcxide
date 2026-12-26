//! "Appearance" and "Fit to Width": how a site is shown, kept for each site in the directory of the profile.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 544803b9c:
//! `src/shared/browser/site-settings/browser-site-display.ts`,
//! `src/main/browser/site-settings/display/browser-site-display-store.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The file of the profile that holds what is not as usual.
const KEPT: &str = "orcxide-display.json";

/// The script that scales a page to the width of its room; it says where it is from.
pub const FIT_WIDTH: &str = include_str!("fit_width.js");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Light,
    Dark,
}

impl Scheme {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// How one site is shown; the usual way without anything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    /// None matches the window.
    pub color_scheme: Option<Scheme>,
    pub fit_width: bool,
}

/// The site of a page: the host of a web address, whatever its port, or the file. Other pages have none.
pub fn site(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    match scheme {
        "file" => url.split(['?', '#']).next().map(str::to_owned),
        "http" | "https" => {
            let authority = rest.split(['/', '?', '#']).next()?;
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            // An address of IPv6 has colons of its own, in brackets.
            let end = if host.starts_with('[') {
                host.find(']').map(|at| at + 1)
            } else {
                host.find(':')
            };
            let host = &host[..end.unwrap_or(host.len())];
            (!host.is_empty()).then(|| host.to_ascii_lowercase())
        }
        _ => None,
    }
}

fn kept(profile: &Path) -> BTreeMap<String, Display> {
    fs::read(profile.join(KEPT))
        .ok()
        .and_then(|read| serde_json::from_slice(&read).ok())
        .unwrap_or_default()
}

pub fn of(profile: &Path, site: &str) -> Display {
    kept(profile).get(site).copied().unwrap_or_default()
}

/// Keep how `site` is shown; one that is shown the usual way is forgotten.
pub fn keep(profile: &Path, site: &str, display: Display) -> Result<(), String> {
    let mut all = kept(profile);
    if display == Display::default() {
        all.remove(site);
    } else {
        all.insert(site.to_owned(), display);
    }
    let written = serde_json::to_vec(&all).map_err(|error| error.to_string())?;
    fs::write(profile.join(KEPT), written).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_that_fits_the_width_is_one_function() {
        // It is put between parentheses and called; one of its own too many is a syntax error in the page.
        let count = |wanted: char| FIT_WIDTH.matches(wanted).count();
        assert_eq!(count('('), count(')'));
        assert_eq!(count('{'), count('}'));
    }

    #[test]
    fn a_site_is_a_host_of_the_web_or_a_file() {
        assert_eq!(
            site("http://localhost:8000/a"),
            site("http://localhost:9000")
        );
        assert_eq!(
            site("https://u@Example.com/a?b"),
            Some("example.com".into())
        );
        assert_eq!(site("http://[::1]:80/"), Some("[::1]".into()));
        assert_eq!(
            site("file:///a/b.html?c#d"),
            Some("file:///a/b.html".into())
        );
        assert_eq!(site("about:blank"), None);
        assert_eq!(site("chrome-error://chromewebdata/"), None);
    }

    #[test]
    fn a_site_shown_the_usual_way_is_forgotten() {
        let profile = std::env::temp_dir().join(format!("orcxide-display-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        let dark = Display {
            color_scheme: Some(Scheme::Dark),
            fit_width: true,
        };
        keep(&profile, "example.com", dark).expect("kept");
        assert_eq!(of(&profile, "example.com"), dark);
        assert_eq!(of(&profile, "other.example"), Display::default());
        keep(&profile, "example.com", Display::default()).expect("kept");
        assert_eq!(kept(&profile), BTreeMap::new());
        fs::remove_dir_all(&profile).expect("remove");
    }
}
