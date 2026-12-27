//! The site a login belongs to, and which saved logins a page may be offered.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-origin.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use url::Url;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
