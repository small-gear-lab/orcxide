// That the place where an agent acts on a page is shown follows Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/browser-pane/agent-cursor/use-browser-agent-cursor.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where an agent last moved or pressed the mouse on a page. The command line that acts for it is another process
//! than the window: it notes the place in the directory of the profile, which the window reads as it shows the page.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A note older than this is of an action that is over.
const FRESH: u64 = 5_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    /// The tab, as the browser names it.
    pub tab: String,
    /// In the pixels of the page, from the top left of what it shows.
    pub x: f64,
    pub y: f64,
    pub press: bool,
    /// Milliseconds since 1970.
    pub at: u64,
}

fn file(profile: &Path) -> PathBuf {
    profile.join("orcxide-agent-cursor.json")
}

fn now() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// Note where the agent acts on `tab`. Nothing depends on it but what is drawn, so a failure is left be.
pub fn note(profile: &Path, tab: &str, (x, y): (f64, f64), press: bool) {
    let mark = Mark {
        tab: tab.to_owned(),
        x,
        y,
        press,
        at: now(),
    };
    let Ok(text) = serde_json::to_string(&mark) else {
        return;
    };
    // Whole or not at all: the window may read it at any moment.
    let made = file(profile).with_extension(std::process::id().to_string());
    if fs::write(&made, text).is_ok() {
        let _ = fs::rename(&made, file(profile));
    }
}

/// The last note of `tab`, while it is fresh.
pub fn read(profile: &Path, tab: &str) -> Option<Mark> {
    let mark: Mark = serde_json::from_str(&fs::read_to_string(file(profile)).ok()?).ok()?;
    (mark.tab == tab && now().saturating_sub(mark.at) < FRESH).then_some(mark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_reads_where_the_agent_pressed_on_its_tab() {
        let profile = std::env::temp_dir().join(format!("orcxide-cursor-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        assert_eq!(read(&profile, "one"), None);
        note(&profile, "one", (3., 4.), true);
        let mark = read(&profile, "one").expect("a mark");
        assert!((mark.x - 3.).abs() < f64::EPSILON && mark.press);
        assert_eq!(read(&profile, "two"), None);
        let _ = fs::remove_dir_all(&profile);
    }
}
