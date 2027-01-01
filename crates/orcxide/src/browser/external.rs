//! Links of a page that another application is for, as `mailto:`: asked about, and remembered for a site.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/main/browser/guest-lifecycle/prompts/browser-external-app-launch.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::{Path, PathBuf};

/// What the browser opens itself, and what runs or reads something here: never handed to another application.
const NEVER: [&str; 22] = [
    "about",
    "afp",
    "blob",
    "chrome",
    "chrome-extension",
    "data",
    "devtools",
    "disk",
    "disks",
    "file",
    "filesystem",
    "hcp",
    "http",
    "https",
    "ie.http",
    "javascript",
    "ms-help",
    "nntp",
    "res",
    "shell",
    "vbscript",
    "view-source",
];

/// The scheme of `url`, where it is for another application.
pub fn scheme_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let scheme = parsed.scheme();
    (!NEVER.contains(&scheme) && scheme != "vnd.ms.radio").then(|| scheme.to_owned())
}

/// The world of a page that [`script`] runs in, where the page does not reach [`BINDING`].
pub const WORLD: &str = "orcxide";

/// What [`script`] tells the address of such a link by.
pub const BINDING: &str = "orcxideExternalApp";

/// Keeps a page from going to a link for another application, and tells of it by [`BINDING`]. Left to go there, the
/// browser asks in a dialog of its own, which nobody sees, and the tab takes no click or key from then on.
pub fn script() -> String {
    let never = serde_json::json!(NEVER);
    format!(
        "navigation.addEventListener('navigate', event => {{ \
         const url = event.destination.url; \
         const scheme = url.slice(0, url.indexOf(':')).toLowerCase(); \
         if ({never}.includes(scheme) || scheme === 'vnd.ms.radio' || !event.cancelable) return; \
         event.preventDefault(); {BINDING}(url); }})"
    )
}

/// The site of the page at `url` that an answer may be remembered for: one that nobody on the way can pass for.
pub fn site_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost");
    let safe = parsed.scheme() == "https" || (parsed.scheme() == "http" && local);
    safe.then(|| parsed.origin().ascii_serialization())
}

fn file(profile: &Path) -> PathBuf {
    profile.join("orcxide-external-apps")
}

/// Whether `site` was allowed to open links of `scheme` without asking.
pub fn allowed(profile: &Path, site: &str, scheme: &str) -> bool {
    let kept = std::fs::read_to_string(file(profile)).unwrap_or_default();
    let sought = format!("{site} {scheme}");
    kept.lines().any(|line| line == sought)
}

/// Do not ask again when `site` opens a link of `scheme`.
///
/// # Errors
///
/// When it cannot be written.
pub fn allow(profile: &Path, site: &str, scheme: &str) -> std::io::Result<()> {
    if allowed(profile, site, scheme) {
        return Ok(());
    }
    let kept = std::fs::read_to_string(file(profile)).unwrap_or_default();
    std::fs::write(file(profile), format!("{kept}{site} {scheme}\n"))
}

/// Every site that was allowed to open links of a scheme without asking.
pub fn allowances(profile: &Path) -> Vec<(String, String)> {
    let kept = std::fs::read_to_string(file(profile)).unwrap_or_default();
    kept.lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(site, scheme)| (site.to_owned(), scheme.to_owned()))
        .collect()
}

/// Ask again when `site` opens a link of `scheme`.
///
/// # Errors
///
/// When it cannot be written.
pub fn forget(profile: &Path, site: &str, scheme: &str) -> std::io::Result<()> {
    let kept = std::fs::read_to_string(file(profile)).unwrap_or_default();
    let forgotten = format!("{site} {scheme}");
    let left: String = kept
        .lines()
        .filter(|line| *line != forgotten)
        .flat_map(|line| [line, "\n"])
        .collect();
    std::fs::write(file(profile), left)
}

#[cfg(test)]
mod tests {
    use super::{allow, allowed, scheme_of, site_of};

    #[test]
    fn only_links_for_other_applications_are_told_apart() {
        assert_eq!(scheme_of("mailto:a@b.example").as_deref(), Some("mailto"));
        for url in [
            "https://a.example",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:,x",
        ] {
            assert_eq!(scheme_of(url), None, "{url}");
        }
        assert_eq!(
            site_of("https://a.example/x").as_deref(),
            Some("https://a.example")
        );
        assert_eq!(site_of("http://a.example/"), None);
        assert!(site_of("http://localhost:3000/").is_some());
    }

    #[test]
    fn an_answer_is_remembered_for_its_site_and_scheme() {
        let profile = std::env::temp_dir().join(format!("orcxide-external-{}", std::process::id()));
        std::fs::create_dir_all(&profile).expect("directory");
        let _ = std::fs::remove_file(super::file(&profile));
        allow(&profile, "https://a.example", "mailto").expect("kept");
        assert!(allowed(&profile, "https://a.example", "mailto"));
        assert!(!allowed(&profile, "https://a.example", "tel"));
        assert!(!allowed(&profile, "https://b.example", "mailto"));
        let _ = std::fs::remove_dir_all(&profile);
    }
}
