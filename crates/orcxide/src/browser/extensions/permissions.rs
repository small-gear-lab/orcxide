//! What an extension can do, in the words of Chromium's install warnings, the riskiest first.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/shared/browser/extensions/browser-extension-permission-warnings.ts` and
//! `src/renderer/src/components/browser-pane/assemble-chrome/extensions/browser-extension-permission-messages.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;

use crate::i18n::{tr, trf};

const MOST_NAMED_HOSTS: usize = 3;

/// The warning of a permission, with its place among them; none for one that Chrome says nothing of.
fn warning(permission: &str) -> Option<(u8, &'static str)> {
    Some(match permission {
        "debugger" => (1, "Access the page debugger backend"),
        "nativeMessaging" => (2, "Communicate with cooperating native applications"),
        "desktopCapture" | "tabCapture" => (3, "Capture content of your screen"),
        "history" => (5, "Read and change your browsing history"),
        "tabs" | "webNavigation" | "declarativeNetRequestFeedback" => {
            (6, "Read your browsing history")
        }
        "management" => (7, "Manage your other extensions"),
        "privacy" => (8, "Change your privacy-related settings"),
        "proxy" => (9, "Change your proxy settings"),
        "contentSettings" => (
            10,
            "Change which sites can use cookies, JavaScript, your camera, microphone and location",
        ),
        "clipboardRead" => (11, "Read data you copy and paste"),
        "identity.email" => (12, "Know your email address"),
        "geolocation" => (13, "Detect your physical location"),
        "topSites" => (14, "Read a list of your most frequently visited websites"),
        "bookmarks" => (15, "Read and change your bookmarks"),
        "downloads" => (16, "Manage your downloads"),
        "clipboardWrite" => (17, "Modify data you copy and paste"),
        "declarativeNetRequest" => (18, "Block content on any page"),
        "notifications" => (19, "Display notifications"),
        _ => return None,
    })
}

/// The host of a pattern; `None` when it covers every site.
fn host(pattern: &str) -> Option<String> {
    let (scheme, rest) = pattern.split_once("://")?;
    let named = rest.split('/').next().unwrap_or_default();
    if scheme == "file" {
        return Some("file://".to_owned());
    }
    (named != "*" && !named.is_empty()).then(|| named.to_owned())
}

fn sites(patterns: &[String]) -> Option<(u8, String)> {
    if patterns.is_empty() {
        return None;
    }
    let named: Option<BTreeSet<String>> = patterns.iter().map(|pattern| host(pattern)).collect();
    let Some(named) = named else {
        return Some((
            0,
            tr("Read and change all your data on all websites").to_owned(),
        ));
    };
    // `*.example.com` covers `example.com`.
    let shown: Vec<&str> = named
        .iter()
        .filter(|host| host.starts_with("*.") || !named.contains(&format!("*.{host}")))
        .map(String::as_str)
        .collect();
    let first = shown[..shown.len().min(MOST_NAMED_HOSTS)].join(", ");
    let said = if shown.len() <= MOST_NAMED_HOSTS {
        trf("Read and change your data on {}", &[&first])
    } else {
        let more = shown.len() - MOST_NAMED_HOSTS;
        let template = if more == 1 {
            "Read and change your data on {} and {} other site"
        } else {
            "Read and change your data on {} and {} other sites"
        };
        trf(template, &[&first, &more.to_string()])
    };
    Some((4, said))
}

/// What is said of an extension that asks for `permissions` and may reach `hosts`.
pub fn warnings(permissions: &[String], hosts: &[String]) -> Vec<String> {
    let mut held: BTreeSet<(u8, &'static str)> =
        permissions.iter().filter_map(|p| warning(p)).collect();
    // "Read and change your browsing history" already covers reading it.
    if held.iter().any(|&(place, _)| place == 5) {
        held.retain(|&(place, _)| place != 6);
    }
    let mut ranked: Vec<(u8, String)> = held
        .into_iter()
        .map(|(place, words)| (place, tr(words).to_owned()))
        .chain(sites(hosts))
        .collect();
    ranked.sort_by_key(|&(place, _)| place);
    ranked.into_iter().map(|(_, said)| said).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(values: &[&str]) -> Vec<String> {
        values.iter().map(|&v| v.to_owned()).collect()
    }

    #[test]
    fn the_riskiest_access_is_said_first() {
        assert_eq!(
            warnings(
                &owned(&["storage", "tabs", "history", "debugger"]),
                &owned(&["<all_urls>"])
            ),
            [
                "Read and change all your data on all websites",
                "Access the page debugger backend",
                "Read and change your browsing history",
            ]
        );
        assert_eq!(
            warnings(
                &[],
                &owned(&[
                    "https://a.test/*",
                    "*://*.a.test/*",
                    "https://b.test/*",
                    "https://c.test/*",
                    "https://d.test/*"
                ])
            ),
            ["Read and change your data on *.a.test, b.test, c.test and 1 other site"]
        );
    }
}
