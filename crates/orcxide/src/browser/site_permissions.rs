//! What a page of the built-in browser asks for (camera, microphone, location and the like), and what was answered
//! for each site, which is kept per profile.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6:
//! `src/shared/browser/site-settings/browser-site-permission.ts`,
//! `src/main/browser/site-settings/permissions/browser-site-permission-store.ts` and
//! `src/renderer/src/components/browser-pane/page-prompts/browser-site-permission-copy.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::external;

/// What a site can ask for: the name that is kept, the name the protocol of the browser has for it, the name of the
/// setting, and what the site asks to do. In the order the question and the settings list them.
pub const PERMISSIONS: [(&str, &[&str], &str, &str); 8] = [
    ("camera", &["camera"], "Camera", "Use your camera"),
    (
        "microphone",
        &["microphone"],
        "Microphone",
        "Use your microphone",
    ),
    (
        "location",
        &["geolocation"],
        "Location",
        "Know your location",
    ),
    (
        "notifications",
        &["notifications"],
        "Notifications",
        "Show notifications",
    ),
    (
        "clipboard",
        &["clipboard-read"],
        "Clipboard",
        "See text and images copied to the clipboard",
    ),
    ("midi", &["midi"], "MIDI devices", "Use your MIDI devices"),
    (
        "window-management",
        &["window-management"],
        "Window management",
        "Manage windows on all your displays",
    ),
    (
        "idle-detection",
        &["idle-detection"],
        "Device use",
        "Know when you are actively using this device",
    ),
];

/// How an answer for a link of another application is listed.
pub const EXTERNAL_APP: &str = "external-app:";

/// What [`script`] asks by.
pub const BINDING: &str = "orcxidePermission";

/// The function of the page that an answer is given to.
pub const ANSWER: &str = "__orcxideAnswered";

/// Has a page wait, where it asks for one of [`PERMISSIONS`], until the answer was given to the browser. The browser
/// has no window to ask in, and tells nobody that a page asked.
pub fn script() -> String {
    format!(
        r"(() => {{
  if (window.{ANSWER}) return;
  const waiting = new Map();
  let last = 0;
  Object.defineProperty(window, '{ANSWER}', {{ value: id => {{
    const done = waiting.get(id);
    waiting.delete(id);
    if (done) done();
  }} }});
  const ask = names => new Promise(done => {{
    if (!names.length || typeof window.{BINDING} !== 'function') return done();
    const id = ++last;
    waiting.set(id, done);
    window.{BINDING}(JSON.stringify({{ id, names }}));
  }});
  const wrap = (owner, key, names) => {{
    const real = owner && owner[key];
    if (typeof real !== 'function') return;
    owner[key] = function (...args) {{
      return ask(names(args)).then(() => real.apply(this, args));
    }};
  }};
  wrap(navigator.mediaDevices, 'getUserMedia', ([wanted]) =>
    [wanted && wanted.video && 'camera', wanted && wanted.audio && 'microphone'].filter(Boolean));
  wrap(navigator.clipboard, 'read', () => ['clipboard']);
  wrap(navigator.clipboard, 'readText', () => ['clipboard']);
  wrap(navigator, 'requestMIDIAccess', () => ['midi']);
  wrap(window, 'getScreenDetails', () => ['window-management']);
  wrap(window.Notification, 'requestPermission', () => ['notifications']);
  wrap(window.IdleDetector, 'requestPermission', () => ['idle-detection']);
  const where = navigator.geolocation;
  if (!where) return;
  const once = where.getCurrentPosition.bind(where);
  const watch = where.watchPosition.bind(where);
  const clear = where.clearWatch.bind(where);
  const watches = new Map();
  let watched = 0;
  where.getCurrentPosition = (...args) => {{ ask(['location']).then(() => once(...args)); }};
  where.watchPosition = (...args) => {{
    const own = ++watched;
    watches.set(own, null);
    ask(['location']).then(() => {{ if (watches.has(own)) watches.set(own, watch(...args)); }});
    return own;
  }};
  where.clearWatch = own => {{
    const real = watches.get(own);
    watches.delete(own);
    if (real !== undefined && real !== null) clear(real);
  }};
}})()"
    )
}

/// The site that an answer is kept for: a page that nobody on the way can pass for, and every local file as one.
pub fn site_of(url: &str) -> Option<String> {
    if url.starts_with("file:") {
        return Some("file://".to_owned());
    }
    external::site_of(url)
}

/// The decisions of each site: `true` allows, `false` blocks.
pub type Sites = BTreeMap<String, BTreeMap<String, bool>>;

fn file(profile: &Path) -> PathBuf {
    profile.join("orcxide-site-permissions.json")
}

fn read(profile: &Path) -> Sites {
    let kept = std::fs::read_to_string(file(profile)).unwrap_or_default();
    serde_json::from_str(&kept).unwrap_or_default()
}

/// What was answered for `site` about `permission`.
pub fn decision(profile: &Path, site: &str, permission: &str) -> Option<bool> {
    read(profile).get(site)?.get(permission).copied()
}

/// Keep what was answered; none forgets it, so that the site is asked again.
///
/// # Errors
///
/// When it cannot be written.
pub fn keep(
    profile: &Path,
    site: &str,
    permissions: &[&str],
    decision: Option<bool>,
) -> std::io::Result<()> {
    let mut sites = read(profile);
    let decisions = sites.entry(site.to_owned()).or_default();
    for &permission in permissions {
        if let Some(scheme) = permission.strip_prefix(EXTERNAL_APP) {
            // A link of another application is only ever allowed, or asked about again.
            if decision.is_none() {
                external::forget(profile, site, scheme)?;
            }
        } else if let Some(allowed) = decision {
            decisions.insert(permission.to_owned(), allowed);
        } else {
            decisions.remove(permission);
        }
    }
    if decisions.is_empty() {
        sites.remove(site);
    }
    std::fs::write(file(profile), json!(sites).to_string())
}

/// Every site with something remembered, with the links of other applications that it may open.
pub fn listed(profile: &Path) -> Sites {
    let mut sites = read(profile);
    for (site, scheme) in external::allowances(profile) {
        sites
            .entry(site)
            .or_default()
            .insert(format!("{EXTERNAL_APP}{scheme}"), true);
    }
    sites
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_kept_per_site_until_it_is_forgotten() {
        let profile =
            std::env::temp_dir().join(format!("orcxide-permissions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).expect("directory");
        let site = "https://meet.example";
        keep(&profile, site, &["camera", "microphone"], Some(true)).expect("kept");
        keep(&profile, site, &["location"], Some(false)).expect("kept");
        external::allow(&profile, site, "mailto").expect("kept");
        assert_eq!(decision(&profile, site, "camera"), Some(true));
        assert_eq!(decision(&profile, site, "location"), Some(false));
        assert_eq!(decision(&profile, "https://other.example", "camera"), None);
        assert_eq!(listed(&profile)[site].len(), 4);
        keep(&profile, site, &["camera", "external-app:mailto"], None).expect("forgotten");
        assert_eq!(decision(&profile, site, "camera"), None);
        assert!(!external::allowed(&profile, site, "mailto"));
        keep(&profile, site, &["microphone", "location"], None).expect("forgotten");
        assert!(listed(&profile).is_empty());
        assert_eq!(site_of("file:///tmp/x.html").as_deref(), Some("file://"));
        assert_eq!(site_of("http://far.example/"), None);
        let _ = std::fs::remove_dir_all(&profile);
    }
}
