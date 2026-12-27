//! The private session link of Kagi: searches through it are signed in. Its token is a secret, so it is left out of
//! every address that is shown or kept.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/shared/browser/navigation/browser-url.ts`, `kagi-token-query.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::borrow::Cow;

/// The path and the query of an address of Kagi over HTTPS, with no user or port of its own; `www` is told too.
fn kagi(url: &str) -> Option<(&'static str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, rest) = rest.split_at(end);
    let host = ["kagi.com", "www.kagi.com"]
        .into_iter()
        .find(|known| host.eq_ignore_ascii_case(known))?;
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    Some((host, path, query))
}

/// What a part of a query says, its escapes read.
fn decoded(part: &str) -> String {
    let mut bytes = Vec::with_capacity(part.len());
    let mut rest = part.bytes();
    while let Some(byte) = rest.next() {
        let escaped = |mut rest: std::str::Bytes<'_>| {
            let hex = [rest.next()?, rest.next()?];
            u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()
        };
        match (byte, escaped(rest.clone())) {
            (b'%', Some(read)) => {
                bytes.push(read);
                rest.nth(1);
            }
            (b'+', _) => bytes.push(b' '),
            _ => bytes.push(byte),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn name(parameter: &str) -> String {
    decoded(parameter.split('=').next().unwrap_or_default())
}

/// The link as it is kept; none for what is no private session link.
pub fn session_link(typed: &str) -> Option<String> {
    let (host, path, query) = kagi(typed.trim())?;
    if !matches!(path, "/search" | "/search/") {
        return None;
    }
    let parameters = || query.split('&').filter(|parameter| !parameter.is_empty());
    let token = parameters().find(|parameter| name(parameter) == "token")?;
    let value = token.split_once('=')?.1;
    if decoded(value).trim().is_empty() {
        return None;
    }
    let mut kept: Vec<&str> = parameters()
        .filter(|parameter| !["q", "token"].contains(&name(parameter).as_str()))
        .collect();
    kept.push(token);
    Some(format!("https://{host}{path}?{}", kept.join("&")))
}

/// `url` without the token of a session link, which is how it is shown and kept.
pub fn redacted(url: &str) -> Cow<'_, str> {
    let Some((_, _, query)) = kagi(url) else {
        return url.into();
    };
    if !query.split('&').any(|parameter| name(parameter) == "token") {
        return url.into();
    }
    let kept: Vec<&str> = query
        .split('&')
        .filter(|parameter| name(parameter) != "token")
        .collect();
    let (before, after) = url.split_once('?').unwrap_or((url, ""));
    let fragment = after.find('#').map_or("", |at| &after[at..]);
    let mark = if kept.is_empty() { "" } else { "?" };
    format!("{before}{mark}{}{fragment}", kept.join("&")).into()
}

/// A snapshot of a page, whose first line ends in its address.
pub fn redacted_snapshot(listed: &str) -> String {
    let (head, rest) = listed.split_at(listed.find('\n').unwrap_or(listed.len()));
    match head.rsplit_once(" \u{2014} ") {
        Some((title, url)) => format!("{title} \u{2014} {}{rest}", redacted(url)),
        None => listed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_private_session_link_of_kagi_is_kept() {
        assert_eq!(
            session_link(" https://Kagi.com/search?q=old&token=a.b&token=c#x "),
            Some("https://kagi.com/search?token=a.b".to_owned())
        );
        for wrong in [
            "http://kagi.com/search?token=a",
            "https://kagi.com.example/search?token=a",
            "https://user@kagi.com/search?token=a",
            "https://kagi.com:8443/search?token=a",
            "https://kagi.com/other?token=a",
            "https://kagi.com/search?token=%20",
            "https://kagi.com/search?q=a",
        ] {
            assert_eq!(session_link(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_token_is_left_out_of_what_is_shown() {
        assert_eq!(
            redacted("https://kagi.com/search?token=secret&q=a%20b#top"),
            "https://kagi.com/search?q=a%20b#top"
        );
        assert_eq!(
            redacted("https://www.kagi.com/search?t%6Fken=secret"),
            "https://www.kagi.com/search"
        );
        assert_eq!(
            redacted_snapshot("Results \u{2014} https://kagi.com/search?token=s&q=a\n[1] a"),
            "Results \u{2014} https://kagi.com/search?q=a\n[1] a"
        );
        let other = "https://example.com/?token=kept";
        assert_eq!(redacted(other), other);
    }
}
