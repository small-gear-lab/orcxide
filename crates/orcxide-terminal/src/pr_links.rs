// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/terminal/links/terminal-github-pr-link-detector.ts
//   src/shared/terminal/links/terminal-github-pr-link-detector.test.ts
//   src/shared/terminal/links/terminal-http-url-extraction.ts (the underscores that open an emphasis)
//   src/shared/github/repositories/links.ts (what an address of a pull request says)
//   src/shared/text/prose-url-boundary.ts (what ends an address in prose)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The addresses of pull requests of GitHub in what a process writes, over the pieces it writes it in.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

/// An address of a pull request that a terminal showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullLink {
    pub url: String,
    pub number: u64,
}

const MARKER: &str = "/pull/";
const SCHEMES: [&str; 2] = ["https://", "http://"];
const TRAILING: &str = "),.;:!?*`]}\u{060C}\u{061B}\u{061F}\u{06D4}";
/// Stands for a move of the cursor, which no address goes across.
const GUARD: char = '\u{fffd}';
const MAX_CARRY: usize = 512;
const MAX_URL: usize = 2048;

/// Colors and the like take no room on the screen.
static SGR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*m").ok());
static PROSE_END: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^[\p{Ps}\p{Pe}\p{Pi}\p{Pf}\p{Z}\x{3001}\x{3002}\x{FF0C}\x{FF0E}\x{FF01}\x{FF1F}\x{FF1A}\x{FF1B}\x{FF61}\x{FF64}\x{2026}\x{2025}\x{2014}]$",
    )
    .ok()
});
static EMPHASIS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|[^\p{L}\p{N}_])(_{1,3})$").ok());
static ITEM: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^/[^/]+/[^/]+/pull/([0-9]+)(?:/.*)?$").ok());

/// Looks through the output of one terminal. Each address is given once.
#[derive(Debug, Default)]
pub struct Detector {
    carry: String,
    /// The start of a character whose rest has not come.
    partial: Vec<u8>,
    seen: HashSet<String>,
}

/// The `_`, `__` or `___` right before `at`, unless it belongs to a word.
fn opener(text: &str, at: usize) -> &str {
    let before = &text[..at];
    if !before.ends_with('_') {
        return "";
    }
    let found = EMPHASIS.as_ref().and_then(|found| found.captures(before));
    found
        .and_then(|found| found.get(1))
        .map_or("", |found| found.as_str())
}

fn trimmed<'a>(candidate: &'a str, emphasis: &str) -> &'a str {
    let trim = |text: &'a str| text.trim_end_matches(|c| TRAILING.contains(c));
    let url = trim(candidate);
    match url.strip_suffix(emphasis) {
        Some(inside) if !emphasis.is_empty() => trim(inside),
        _ => url,
    }
}

fn last_scheme(text: &str) -> Option<usize> {
    SCHEMES.iter().filter_map(|scheme| text.rfind(scheme)).max()
}

/// The start of a scheme that the text ends in.
fn scheme_fragment(text: &str) -> &str {
    if !text.ends_with(['h', 't', 'p', 's', ':', '/']) {
        return "";
    }
    for scheme in SCHEMES {
        for length in (1..scheme.len()).rev() {
            if text.ends_with(&scheme[..length]) {
                return &text[text.len() - length..];
            }
        }
    }
    ""
}

/// What of `text` the next piece may finish.
fn carried(text: &str) -> String {
    let mut start = text.len().saturating_sub(MAX_CARRY);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let tail = &text[start..];
    let fragment = scheme_fragment(tail);
    let with_opener = if fragment.is_empty() {
        String::new()
    } else {
        format!("{}{fragment}", opener(text, text.len() - fragment.len()))
    };
    let ended = |from: usize| text[from..].contains(char::is_whitespace);
    if let Some(at) = last_scheme(tail).map(|at| start + at) {
        // Whitespace after the latest scheme has ended every address before it.
        if !ended(at) {
            return format!("{}{}", opener(text, at), &text[at..]);
        }
        return if with_opener.is_empty() {
            opener(text, text.len()).to_owned()
        } else {
            with_opener
        };
    }
    let emphasis = if fragment.is_empty() {
        opener(text, text.len())
    } else {
        ""
    };
    if with_opener.is_empty() && emphasis.is_empty() {
        return String::new();
    }
    // An earlier address that goes on past the limit owns what follows it.
    if start > 0 && last_scheme(&text[..start]).is_some_and(|at| !ended(at)) {
        return String::new();
    }
    if with_opener.is_empty() {
        emphasis.to_owned()
    } else {
        with_opener
    }
}

fn ends_address(text: &str, at: usize, c: char) -> bool {
    if matches!(c, '"' | '\'' | '<' | '>' | '\x07') || c.is_whitespace() {
        return true;
    }
    // The end of a hyperlink of the terminal (OSC 8).
    if c == '\x1b' {
        return text[at + 1..].starts_with(['\\', ']']);
    }
    let mut encoded = [0; 4];
    !c.is_ascii()
        && PROSE_END
            .as_ref()
            .is_some_and(|end| end.is_match(c.encode_utf8(&mut encoded)))
}

/// The number of the pull request at `url`.
fn pull(url: &str) -> Option<u64> {
    if url.contains(['\x1b', GUARD]) {
        return None;
    }
    let rest = SCHEMES.iter().find_map(|scheme| url.strip_prefix(scheme))?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_at(rest.find('/')?);
    if host.rsplit('@').next()?.is_empty() {
        return None;
    }
    let number = ITEM.as_ref()?.captures(path)?.get(1)?.as_str();
    number.parse().ok().filter(|&number| number > 0)
}

impl Detector {
    /// The addresses that `bytes`, the next of the output, finishes.
    pub fn read(&mut self, bytes: &[u8]) -> Vec<PullLink> {
        let mut raw = std::mem::take(&mut self.carry);
        let mut data = std::mem::take(&mut self.partial);
        data.extend_from_slice(bytes);
        // A character that was cut waits for its rest.
        let last = data.len().saturating_sub(3);
        // Where the last character starts: the bytes that go on one have 10 as their first bits.
        if let Some(start) = data[last..].iter().rposition(|byte| byte & 0xc0 != 0x80)
            && std::str::from_utf8(&data[last + start..])
                .is_err_and(|error| error.error_len().is_none())
        {
            self.partial = data.split_off(last + start);
        }
        raw.push_str(&String::from_utf8_lossy(&data));
        if !raw.contains(MARKER) {
            self.carry = carried(&raw);
            return Vec::new();
        }
        let plain = SGR
            .as_ref()
            .map_or_else(|| raw.clone().into(), |sgr| sgr.replace_all(&raw, ""));
        let text = plain.replace(['\x08', '\x0b', '\x0c'], "\u{fffd}");
        let mut links = Vec::new();
        let mut from = 0;
        while let Some(start) = SCHEMES
            .iter()
            .filter_map(|scheme| text[from..].find(scheme))
            .min()
            .map(|at| from + at)
        {
            let end = text[start..]
                .char_indices()
                .take_while(|&(at, _)| at <= MAX_URL)
                .find(|&(at, c)| ends_address(&text, start + at, c))
                .map(|(at, _)| start + at);
            let Some(end) = end else {
                // Cut off by the end of the piece, where more of the number may come, or too long.
                from = start + 1;
                continue;
            };
            from = end.max(start + 1);
            let candidate = &text[start..end];
            if candidate.len() > MAX_URL || !candidate.contains(MARKER) {
                continue;
            }
            let url = trimmed(candidate, opener(&text, start));
            if self.seen.contains(url) {
                continue;
            }
            if let Some(number) = pull(url) {
                self.seen.insert(url.to_owned());
                links.push(PullLink {
                    url: url.to_owned(),
                    number,
                });
            }
        }
        self.carry = carried(&raw);
        links
    }
}

#[cfg(test)]
mod tests {
    use super::Detector;

    fn found(pieces: &[&[u8]]) -> Vec<String> {
        let mut detector = Detector::default();
        let links = pieces.iter().flat_map(|piece| detector.read(piece));
        links.map(|link| link.url).collect()
    }

    #[test]
    fn the_address_of_a_pull_request_is_found_however_the_output_is_cut() {
        let before = "Docs \x1b]8;;https://example.com/docs\x1b\\docs\x1b]8;;\x1b\\ then ";
        let linked = "\x1b]8;;https://github.com/o/r/pull/42\x1b\\PR #42\x1b]8;;\x1b\\\n";
        let dots = ".".repeat(600);
        let outputs = [
            "Opened \x1b]8;id=pr42;https://github.com/o/r/pull/42\x1b\\PR #42\x1b]8;;\x1b\\\n"
                .to_owned(),
            "Opened \x1b]8;;https://github.com/o/r/pull/42\x07PR #42\x1b]8;;\x07\n".to_owned(),
            format!("{before}{linked}"),
            format!("Log https://example.com/log {dots}\n{before}{linked}"),
            format!("Log https://example.com/log {dots} then https://github.com/o/r/pull/42 ok\n"),
            "Opened _https://github.com/o/r/pull/42_ ok\n".to_owned(),
            "Opened __https://github.com/o/r/pull/42__ ok\n".to_owned(),
            format!("Log {dots}\nOpened _https://github.com/o/r/pull/42_ ok\n"),
            "作成した（https://github.com/o/r/pull/42）。\n".to_owned(),
            // A character that is cut right after one of several bytes.
            "https://github.com/o/r/pull/42「」\n".to_owned(),
            "\x1b[32mhttps://github.com/o/r/pull/\x1b[1m42\x1b[0m.\n".to_owned(),
        ];
        for output in outputs {
            let bytes = output.as_bytes();
            for split in 0..=bytes.len() {
                assert_eq!(
                    found(&[&bytes[..split], &bytes[split..]]),
                    ["https://github.com/o/r/pull/42"],
                    "{output:?} cut at {split}"
                );
            }
        }
    }

    #[test]
    fn other_addresses_and_broken_ones_are_left() {
        for output in [
            "https://github.com/o/r/pull/1\x1b[1D2\n",
            "https://github.com/o/r/issues/1 \n",
            "https://github.com/o/pull/1 \n",
            "https://github.com/o/r/pull/0 \n",
            "github.com/o/r/pull/1 \n",
        ] {
            assert_eq!(found(&[output.as_bytes()]), [""; 0], "{output:?}");
        }
        // Each once, with another host as it is written.
        let twice = b"https://ghe.example:8443/o/r/pull/3 https://ghe.example:8443/o/r/pull/3 \n";
        assert_eq!(found(&[twice]), ["https://ghe.example:8443/o/r/pull/3"]);
    }
}
