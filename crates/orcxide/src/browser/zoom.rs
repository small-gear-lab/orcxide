//! The zoom of the pages: Chrome's steps, kept for each site in the directory of the profile. A site that none is kept
//! for has the usual zoom of the settings.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/shared/browser/site-settings/browser-page-zoom.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::display;

/// Chrome's page zoom presets.
const PERCENTS: [u16; 17] = [
    25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500,
];

/// The file of the profile that holds the zoom of each site that is not at the usual one.
const KEPT: &str = "orcxide-zoom.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    In,
    Out,
    Reset,
}

/// The preset after `step` from `percent`, which need not be one.
pub fn step(percent: u16, step: Step, usual: u16) -> u16 {
    let at = nearest(percent);
    match step {
        Step::In => PERCENTS[(at + 1).min(PERCENTS.len() - 1)],
        Step::Out => PERCENTS[at.saturating_sub(1)],
        Step::Reset => usual,
    }
}

fn nearest(percent: u16) -> usize {
    (0..PERCENTS.len())
        .min_by_key(|&at| PERCENTS[at].abs_diff(percent))
        .unwrap_or_default()
}

/// The preset nearest to what the settings say; 100 when they say none.
pub fn preset(percent: u16) -> u16 {
    if percent == 0 {
        100
    } else {
        PERCENTS[nearest(percent)]
    }
}

fn kept(profile: &Path) -> BTreeMap<String, u16> {
    let all: BTreeMap<String, u16> = fs::read(profile.join(KEPT))
        .ok()
        .and_then(|read| serde_json::from_slice(&read).ok())
        .unwrap_or_default();
    // Zooms were kept for the scheme, host and port before.
    all.into_iter()
        .map(|(key, percent)| (display::site(&key).unwrap_or(key), percent))
        .collect()
}

/// The zoom that the site of the page at `url` has of its own, in percent.
pub fn own(profile: &Path, url: &str) -> Option<u16> {
    let found = display::site(url).and_then(|site| kept(profile).get(&site).copied());
    // The file may say anything: only a preset is taken.
    found.filter(|percent| PERCENTS.contains(percent))
}

/// The zoom of the page at `url`, in percent.
pub fn of(profile: &Path, url: &str, usual: u16) -> u16 {
    own(profile, url).unwrap_or(usual)
}

/// Whether there is a preset further on from `percent`.
pub fn can(percent: u16, direction: Step) -> bool {
    step(percent, direction, percent) != preset(percent)
}

/// Keep `percent` for the site of `url`. Whether there is a site to keep it for.
pub fn keep(profile: &Path, url: &str, percent: u16, usual: u16) -> Result<bool, String> {
    let Some(site) = display::site(url) else {
        return Ok(false);
    };
    let mut all = kept(profile);
    if percent == usual {
        all.remove(&site);
    } else {
        all.insert(site, percent);
    }
    let written = serde_json::to_vec(&all).map_err(|error| error.to_string())?;
    fs::write(profile.join(KEPT), written).map_err(|error| error.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_goes_through_the_presets_and_stops_at_the_ends() {
        assert_eq!(step(100, Step::In, 100), 110);
        assert_eq!(step(100, Step::Out, 100), 90);
        assert_eq!(step(500, Step::In, 100), 500);
        assert_eq!(step(25, Step::Out, 100), 25);
        assert_eq!(step(300, Step::Reset, 125), 125);
        assert_eq!((preset(0), preset(120), preset(9999)), (100, 125, 500));
    }

    #[test]
    fn a_zoom_kept_for_a_scheme_and_port_is_that_of_its_host() {
        let profile = std::env::temp_dir().join(format!("orcxide-zoom-old-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        fs::write(profile.join(KEPT), r#"{"https://Example.com:8443":150}"#).expect("write");
        assert_eq!(own(&profile, "http://example.com/a"), Some(150));
        assert_eq!(keep(&profile, "http://example.com/", 100, 100), Ok(true));
        assert!(kept(&profile).is_empty());
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn there_is_nothing_past_the_ends() {
        assert!(!can(25, Step::Out) && can(25, Step::In));
        assert!(!can(500, Step::In) && can(500, Step::Out));
    }

    #[test]
    fn a_zoom_is_kept_for_the_site() {
        let profile = std::env::temp_dir().join(format!("orcxide-zoom-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        assert_eq!(of(&profile, "http://localhost:8000/a", 100), 100);
        assert_eq!(
            keep(&profile, "http://localhost:8000/a", 150, 100),
            Ok(true)
        );
        assert_eq!(of(&profile, "http://localhost:8000/b?c", 100), 150);
        // Kept for the host: servers on other ports of it have it too.
        assert_eq!(of(&profile, "http://localhost:9000/a", 125), 150);
        assert_eq!(of(&profile, "http://example.com/", 125), 125);
        assert_eq!(keep(&profile, "about:blank", 150, 100), Ok(false));
        assert_eq!(keep(&profile, "http://localhost:8000", 100, 100), Ok(true));
        assert!(kept(&profile).is_empty());
        fs::remove_dir_all(&profile).expect("remove");
    }
}
