// The names a variable of a project can have, and the reading of `.env` text, are ported from Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/repository/project/parse-dotenv-block.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The environment variables of a project.

use std::collections::BTreeMap;

/// The longest name a variable can have.
const LONGEST: usize = 128;

/// `[A-Z_][A-Z0-9_]*`, not longer than Orca takes.
#[must_use]
pub fn env_name_is_valid(name: &str) -> bool {
    let mut letters = name.chars();
    let first = letters
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_');
    first
        && name.len() <= LONGEST
        && letters.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// What `KEY=VALUE` lines say, and how many lines said nothing that could be taken.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Dotenv {
    pub entries: BTreeMap<String, String>,
    pub skipped: usize,
}

fn blank_or_comment(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

/// The value that `text` starts with a quote for, when that quote is closed with nothing but a comment after it.
fn quoted(text: &str, quote: char) -> Option<String> {
    let mut body = String::new();
    let mut letters = text.char_indices().skip(1);
    while let Some((at, c)) = letters.next() {
        // A last `\"` still closes the value, as in "C:\dir\".
        if quote == '"' && c == '\\' && at + 2 < text.len() {
            let Some((_, next)) = letters.next() else {
                break;
            };
            match next {
                '\\' | '"' => body.push(next),
                'n' => body.push('\n'),
                'r' => body.push('\r'),
                't' => body.push('\t'),
                _ => body.extend([c, next]),
            }
        } else if c == quote && blank_or_comment(&text[at + c.len_utf8()..]) {
            return Some(body);
        } else {
            body.push(c);
        }
    }
    None
}

/// Where the first quote that nothing escapes is, at or after `from`.
fn bare_quote(text: &str, quote: char, from: usize) -> Option<usize> {
    let mut escaped = false;
    text.char_indices()
        .skip_while(|(at, _)| *at < from)
        .find_map(|(at, c)| {
            if escaped {
                escaped = false;
                None
            } else if quote == '"' && c == '\\' {
                escaped = true;
                None
            } else {
                (c == quote).then_some(at)
            }
        })
}

/// A value over several lines, such as a key in PEM, and the last of its lines.
fn over_lines(lines: &[&str], at: usize, opening: &str, quote: char) -> Option<(String, usize)> {
    if bare_quote(opening, quote, 1).is_some() {
        return None;
    }
    let (last, close) = lines
        .iter()
        .enumerate()
        .skip(at + 1)
        .find_map(|(n, line)| Some((n, bare_quote(line, quote, 0)?)))?;
    if !blank_or_comment(&lines[last][close + 1..]) {
        return None;
    }
    let mut all = opening.to_owned();
    for line in &lines[at + 1..=last] {
        all.push('\n');
        all.push_str(line);
    }
    Some((quoted(&all, quote)?, last))
}

/// A `#` starts a comment only after a space, so that `#fff` and the fragment of a URL stay.
fn without_comment(raw: &str) -> &str {
    let comment = raw
        .char_indices()
        .zip(raw.chars().skip(1))
        .find(|((_, space), next)| space.is_whitespace() && *next == '#');
    comment.map_or(raw, |((at, _), _)| &raw[..at]).trim()
}

/// Read pasted or imported `.env` text.
#[must_use]
pub fn parse_dotenv(text: &str) -> Dotenv {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut read = Dotenv::default();
    let mut at = 0;
    while at < lines.len() {
        let number = at;
        at += 1;
        // Spaces at the end belong to a quoted value that goes on.
        let line = lines[number].trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export")
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map_or(line, str::trim_start);
        let Some((name, raw)) = line.split_once('=') else {
            read.skipped += 1;
            continue;
        };
        let name = name.trim().to_uppercase();
        if !env_name_is_valid(&name) {
            read.skipped += 1;
            continue;
        }
        let opening = raw.trim_start();
        let quote = opening.chars().next().filter(|c| "\"'`".contains(*c));
        let value = quote.and_then(|quote| {
            quoted(opening.trim_end(), quote).or_else(|| {
                let (value, last) = over_lines(&lines, number, opening, quote)?;
                at = last + 1;
                Some(value)
            })
        });
        let value = value.unwrap_or_else(|| without_comment(raw).to_owned());
        read.entries.insert(name, value);
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_text_is_read_as_orca_reads_it() {
        let read = parse_dotenv(
            "# a comment\nexport A=1 # said\nb = \"two\\nlines\" # c\nC='it's'\nD=#fff\r\nKEY=\"-----\nxx\n-----\"\nnot a line\n1X=2\n",
        );
        let entries: Vec<(&str, &str)> = read
            .entries
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            entries,
            [
                ("A", "1"),
                ("B", "two\nlines"),
                ("C", "it's"),
                ("D", "#fff"),
                ("KEY", "-----\nxx\n-----"),
            ]
        );
        assert_eq!(read.skipped, 2);
    }
}
