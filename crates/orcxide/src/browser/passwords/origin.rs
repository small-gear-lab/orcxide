//! The site a login belongs to, and which saved logins a page may be offered.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-origin.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use url::Url;

use super::Entry;
use crate::browser::import::sites;
fn web(url: &str) -> Option<Url> {
    let parsed = Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    // Commas are allowed in host names, which lets two addresses in a line pass as one.
    parsed.host_str().filter(|host| !host.contains(','))?;
    Some(parsed)
}

/// `scheme://host[:port]` of an http(s) URL.
pub fn origin(url: &str) -> Option<String> {
    Some(web(url)?.origin().ascii_serialization())
}

/// eTLD+1 of the host of an origin, private suffixes included; an address and a single label are their own.
pub fn registrable(url: &str) -> Option<String> {
    let parsed = web(url)?;
    let host = parsed.host_str()?;
    Some(sites::site(host).unwrap_or_else(|| host.to_owned()))
}

fn recency(entry: &Entry) -> (i64, i64) {
    (entry.last_used_at.unwrap_or(-1), entry.updated_at)
}

/// The logins of the origin of `page`, and then those of the same scheme and port on its registrable domain, each
/// with the last used first.
pub fn matching<'a>(entries: &'a [Entry], page: &str) -> (Vec<&'a Entry>, Vec<&'a Entry>) {
    let (mut exact, mut same_site) = (Vec::new(), Vec::new());
    let Some(page) = web(page) else {
        return (exact, same_site);
    };
    let site = registrable(page.as_str());
    for entry in entries {
        let Some(candidate) = web(&entry.origin) else {
            continue;
        };
        if candidate.origin() == page.origin() {
            exact.push(entry);
        } else if candidate.scheme() == page.scheme()
            && candidate.port() == page.port()
            && registrable(candidate.as_str()) == site
        {
            same_site.push(entry);
        }
    }
    exact.sort_by_key(|entry| std::cmp::Reverse(recency(entry)));
    same_site.sort_by_key(|entry| std::cmp::Reverse(recency(entry)));
    (exact, same_site)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(origin: &str, used: Option<i64>) -> Entry {
        Entry {
            id: origin.to_owned(),
            origin: origin.to_owned(),
            username: String::new(),
            created_at: 0,
            updated_at: 0,
            last_used_at: used,
        }
    }

    #[test]
    fn an_origin_is_that_of_a_web_address() {
        assert_eq!(
            origin("HTTPS://Example.com:443/a?b").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin("http://localhost:8080/x").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(origin("file:///etc/passwd"), None);
        assert_eq!(origin("https://a.test,b.test/"), None);
        assert_eq!(origin("example.com"), None);
    }

    #[test]
    fn a_page_is_offered_its_own_logins_and_those_of_its_site_alone() {
        let entries = [
            entry("https://example.com", Some(1)),
            entry("https://login.example.com", None),
            entry("http://example.com", None),
            entry("https://example.com:8443", None),
            entry("https://example.net", None),
            entry("https://one.github.io", None),
            entry("https://login.example.com", Some(5)),
        ];
        let (exact, same) = matching(&entries, "https://login.example.com/sign-in");
        let origins =
            |found: Vec<&Entry>| found.iter().map(|e| e.origin.clone()).collect::<Vec<_>>();
        assert_eq!(
            origins(exact),
            ["https://login.example.com", "https://login.example.com"]
        );
        assert_eq!(origins(same), ["https://example.com"]);
        // Each customer of a shared host is its own site.
        let (exact, same) = matching(&entries, "https://two.github.io/");
        assert!(exact.is_empty() && same.is_empty());
    }
}
