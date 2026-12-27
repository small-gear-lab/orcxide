//! The site a cookie domain belongs to, and the choice of sites of an import.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/shared/browser/cookies/cookie-import-sites.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::net::IpAddr;

/// A person can pick this many sites for one import.
pub const MOST_SITES: usize = 200;

/// The registrable domain of a cookie's domain, or the host itself for addresses and unlisted names. None for a bare
/// public suffix, which names no single site.
pub fn site(domain: &str) -> Option<String> {
    let host = domain.trim_start_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "/\\?#@".contains(c)) {
        return None;
    }
    if host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        return Some(host);
    }
    if let Some(site) = psl::domain_str(&host) {
        return Some(site.to_owned());
    }
    let suffix = psl::suffix(host.as_bytes()).is_some_and(|suffix| suffix.is_known());
    (!suffix).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_belongs_to_its_registrable_domain() {
        assert_eq!(site(".www.example.co.uk").as_deref(), Some("example.co.uk"));
        assert_eq!(site("foo.github.io").as_deref(), Some("foo.github.io"));
        assert_eq!(site("127.0.0.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(site("localhost").as_deref(), Some("localhost"));
        assert_eq!(site("co.uk"), None);
        assert_eq!(site("a/b"), None);
    }
}
