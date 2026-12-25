//! What is typed as an address, made into one that the browser takes.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/shared/browser/navigation/browser-url.ts`, `scheme-less-host-port.ts`, `http-default-local-host.ts` and
//! `browser-file-path-url.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
//!
//! What is typed into the address bar and is no address is searched for, as `browser-url.ts` and
//! `unknown-scheme-search.ts` do; the links of Kagi with a token of their own are not ported.

use std::fmt::Write as _;
use std::net::{Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

/// Where the address bar searches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    #[default]
    Google,
    DuckDuckGo,
    Bing,
    Kagi,
}

impl SearchEngine {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::DuckDuckGo => "duckduckgo",
            Self::Bing => "bing",
            Self::Kagi => "kagi",
        }
    }

    fn search(self, query: &str) -> String {
        let before = match self {
            Self::Google => "https://www.google.com/search?q=",
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Bing => "https://www.bing.com/search?q=",
            Self::Kagi => "https://kagi.com/search?q=",
        };
        let mut url = before.to_owned();
        encode(&mut url, query, b"-_.!~*'()");
        url
    }
}

/// `text` as a part of an address: the letters, the digits and `kept` as they are.
fn encode(url: &mut String, text: &str, kept: &[u8]) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || kept.contains(&byte) {
            url.push(char::from(byte));
        } else {
            let _ = write!(url, "%{byte:02X}");
        }
    }
}

/// Two or three numbers with dots, or two around a slash or a colon, are asked about and not opened; `127.` is opened.
fn numbers(typed: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let dotted = (2..=3).contains(&typed.split('.').count()) && typed.split('.').all(digits);
    let pair = typed.split_once([':', '/']).is_some_and(|(left, right)| {
        let number = |part: &str| {
            let part = part.strip_prefix(['+', '-']).unwrap_or(part);
            part.replacen('.', "", 1)
                .bytes()
                .all(|b| b.is_ascii_digit())
                && part.bytes().any(|b| b.is_ascii_digit())
        };
        number(left) && number(right)
    });
    !typed.starts_with("127.") && (dotted || pair)
}

/// Whether what has no scheme is a question rather than the address of a host.
fn asked(typed: &str) -> bool {
    if typed.contains(char::is_whitespace) || numbers(typed) {
        return true;
    }
    let authority = typed.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, _) = host_and_port(authority);
    // A path, a query or a port says that a host is meant, one of a single name too.
    let named = typed.contains(['/', '?', '#', ':']) && !host.is_empty() && typed != "?";
    let odd = host.starts_with('.')
        || host.contains("..")
        || host
            .chars()
            .any(|c| c.is_ascii() && !c.is_ascii_alphanumeric() && !"._-".contains(c))
            && !host.starts_with('[');
    let single = !typed.contains(['.', ':']) && !local(host);
    // `c#` and `why?` are words.
    let sign = typed.ends_with(['#', '?']) && single;
    sign || odd && !typed.contains(['@', ':']) || single && !named
}

/// Whether what has a scheme that no browser opens is a sentence, such as an error that was copied.
fn sentence(typed: &str) -> bool {
    let Some((scheme, rest)) = typed.split_once(':') else {
        return false;
    };
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    if !is_scheme || !typed.contains(char::is_whitespace) || rest.starts_with("//") {
        return false;
    }
    let scheme = scheme.to_ascii_lowercase();
    // Operators of search engines.
    let operator = [
        "site", "cache", "link", "related", "inurl", "intitle", "from", "to",
    ];
    operator.contains(&scheme.as_str())
        || !["http", "https", "file", "data"].contains(&scheme.as_str())
            && !rest.starts_with(|c: char| c.is_ascii_digit())
            && !rest.contains("://")
}

/// The address that `typed` in the address bar means: an address as [`address`] reads it, or a search.
pub fn typed_address(typed: &str, engine: SearchEngine) -> String {
    let typed = typed.trim();
    if typed.is_empty() || typed.starts_with('/') {
        return address(typed);
    }
    let meant = address(typed);
    // Kept as typed, so it has a scheme of its own.
    let search = if meant == typed {
        sentence(typed) || numbers(typed)
    } else {
        !typed.contains("://") && asked(typed)
    };
    if search { engine.search(typed) } else { meant }
}

/// Schemes whose `scheme:digits` form is an address of its own, never a host and its port.
const NO_HOSTS: [&str; 20] = [
    "about",
    "blob",
    "callto",
    "data",
    "fax",
    "file",
    "ftp",
    "http",
    "https",
    "javascript",
    "mailto",
    "mms",
    "sip",
    "sips",
    "sms",
    "tel",
    "urn",
    "view-source",
    "ws",
    "wss",
];

/// An address of a private network, which speaks HTTP more often than not.
fn private_v4(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    matches!(first, 0 | 10 | 127)
        // Carrier-grade NAT, Tailscale among it.
        || (first == 100 && (64..=127).contains(&second))
        || ip.is_private()
        || ip.is_link_local()
}

fn private_v6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return private_v4(mapped);
    }
    let first = ip.segments()[0];
    ip.is_unspecified() || ip.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
}

/// Whether `host`, a name or an address without its port, is spoken to with HTTP when no scheme is said.
fn local(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    if let Some(inner) = host.strip_prefix('[') {
        return inner.trim_end_matches(']').parse().is_ok_and(private_v6);
    }
    host == "localhost"
        || host
            .rsplit_once('.')
            .is_some_and(|(_, last)| last == "localhost" || last == "local")
        || host.parse().is_ok_and(private_v4)
}

/// The host and the port of what comes before the path.
fn host_and_port(authority: &str) -> (&str, Option<&str>) {
    if authority.starts_with('[') {
        let end = authority.find(']').map_or(authority.len(), |at| at + 1);
        let (host, rest) = authority.split_at(end);
        return (host, rest.strip_prefix(':'));
    }
    match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    }
}

fn file_url(path: &str) -> String {
    let mut url = "file://".to_owned();
    encode(&mut url, path, b"/-_.!~*'()");
    url
}

/// The address that `typed` means.
pub fn address(typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() {
        return "about:blank".to_owned();
    }
    if typed.starts_with('/') {
        return file_url(typed);
    }
    let authority = typed.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = host_and_port(authority);
    let number =
        port.is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    if port.is_some() && !number || authority.contains('@') {
        // `scheme:`, with or without `//`.
        let has_scheme = typed.split_once(':').is_some_and(|(scheme, _)| {
            scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        });
        return if has_scheme {
            typed.to_owned()
        } else {
            format!("https://{typed}")
        };
    }
    // `name:123`: a host and its port, unless the name is a scheme or it reads as a time or a ratio.
    if number
        && !host.contains('.')
        && !host.starts_with('[')
        && !host.eq_ignore_ascii_case("localhost")
    {
        let pair = typed.split_once(':').is_some_and(|(left, right)| {
            left != "0"
                && left.len() <= 7
                && [left, right]
                    .iter()
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        });
        if host.len() < 2 || pair || NO_HOSTS.iter().any(|no| host.eq_ignore_ascii_case(no)) {
            return typed.to_owned();
        }
        let scheme = if port == Some("443") { "https" } else { "http" };
        return format!("{scheme}://{typed}");
    }
    let scheme = if local(host) && port != Some("443") {
        "http"
    } else {
        "https"
    };
    format!("{scheme}://{typed}")
}

#[cfg(test)]
mod tests {
    use super::{SearchEngine, address, typed_address};

    #[test]
    fn what_is_no_address_is_searched_for_from_the_address_bar() {
        for typed in [
            "rust",
            "react hooks",
            "c#",
            "why?",
            "2.5",
            "12:30",
            "console.log()",
            "TypeError: x is undefined",
            "site:github.com orca",
        ] {
            let found = typed_address(typed, SearchEngine::Google);
            assert!(
                found.starts_with("https://www.google.com/search?q="),
                "{typed}: {found}"
            );
        }
        for typed in [
            "example.com",
            "localhost",
            "localhost:3000",
            "go/design",
            "devbox:3000",
            "http://a b",
            "about:blank",
            "/tmp/a b",
            "[::1]:80",
            "127.1",
        ] {
            assert_eq!(
                typed_address(typed, SearchEngine::Google),
                address(typed),
                "{typed}"
            );
        }
        assert_eq!(
            typed_address("a&b c", SearchEngine::DuckDuckGo),
            "https://duckduckgo.com/?q=a%26b%20c"
        );
    }

    #[test]
    fn what_is_typed_becomes_an_address_as_in_orca() {
        for (typed, meant) in [
            ("localhost:8000", "http://localhost:8000"),
            (" localhost ", "http://localhost"),
            ("localhost:443", "https://localhost:443"),
            ("127.0.0.1:3000/a?b=c:d", "http://127.0.0.1:3000/a?b=c:d"),
            ("192.168.1.4", "http://192.168.1.4"),
            ("8.8.8.8:80", "https://8.8.8.8:80"),
            ("[::1]:5173", "http://[::1]:5173"),
            ("[2001:db8::1]", "https://[2001:db8::1]"),
            ("devbox:3000", "http://devbox:3000"),
            ("app.local:3000", "http://app.local:3000"),
            ("example.com", "https://example.com"),
            ("example.com:8080/x", "https://example.com:8080/x"),
            ("http://example.com", "http://example.com"),
            ("about:blank", "about:blank"),
            ("tel:911", "tel:911"),
            ("mailto:a@example.com", "mailto:a@example.com"),
            ("data:text/html,<p>", "data:text/html,<p>"),
            ("/tmp/a page#1.html", "file:///tmp/a%20page%231.html"),
            ("", "about:blank"),
        ] {
            assert_eq!(address(typed), meant, "{typed}");
        }
    }
}
