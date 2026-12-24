//! Which browser a web link of a terminal opens in.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/lib/browser/navigation/http-link-modifier-routing.ts` and `isOAuthAuthorizationUrl` of
//! `src/main/browser/guest-lifecycle/popups/browser-popup-new-tab-intent.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use super::context::percent_decoded;

/// Whether `url` is a web address.
pub fn web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Whether `url` asks a person to sign in for a program, which the browser they are signed in with is for.
fn sign_in(url: &str) -> bool {
    let without_fragment = url.split('#').next().unwrap_or_default();
    let Some((_, query)) = without_fragment.split_once('?') else {
        return false;
    };
    let value = |name: &str| {
        let found = query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)?;
        let decoded = percent_decoded(&found.1.replace('+', " "));
        Some(String::from_utf8_lossy(&decoded).trim().to_owned()).filter(|value| !value.is_empty())
    };
    if value("client_id").is_none() || value("redirect_uri").is_none() {
        return false;
    }
    let Some(said) = value("response_type") else {
        return false;
    };
    let types: Vec<&str> = said.split_whitespace().collect();
    let once = |at: usize| !types[..at].contains(&types[at]);
    types == ["none"]
        || (0..types.len()).all(|at| once(at) && ["code", "token", "id_token"].contains(&types[at]))
}

/// Whether the web link `url` opens in the built-in browser: `in_app` is the setting that says so, and Shift, when
/// held, leads to the system browser, or with `inverts` to the other one of the two.
pub fn opens_in_app(url: &str, shift: bool, in_app: bool, inverts: bool) -> bool {
    if !web(url) || sign_in(url) {
        return false;
    }
    match (shift, inverts) {
        (false, _) => in_app,
        (true, false) => false,
        (true, true) => !in_app,
    }
}

#[cfg(test)]
mod tests {
    use super::opens_in_app;

    #[test]
    fn a_link_opens_where_the_settings_and_shift_say() {
        let at = |shift, in_app, inverts| opens_in_app("http://h/", shift, in_app, inverts);
        for inverts in [false, true] {
            assert!(!at(false, false, inverts));
            assert!(at(false, true, inverts));
        }
        assert!(!at(true, false, false) && !at(true, true, false));
        assert!(at(true, false, true) && !at(true, true, true));
        assert!(!opens_in_app("mailto:a@b", false, true, false));
    }

    #[test]
    fn a_page_to_sign_in_for_a_program_is_the_system_browsers() {
        let asked =
            "https://h/authorize?client_id=a&redirect_uri=http%3A%2F%2Fl&response_type=code";
        assert!(!opens_in_app(asked, false, true, false));
        for other in [
            "https://h/?client_id=a&redirect_uri=b",
            "https://h/?client_id=a&redirect_uri=b&response_type=code+code",
            "https://h/login",
        ] {
            assert!(opens_in_app(other, false, true, false), "{other}");
        }
    }
}
