// How the facts of `MEMORY.md` are read and changed is ported from Orca (https://github.com/stablyai/orca),
// commit 5958ef38f8c1:
//   src/shared/bot-memory-lines.ts (parseBotMemoryFacts, countBotMemoryLines, addBotMemoryFact,
//     editBotMemoryFact, findBotMemoryFact, botMemorySourceLink)
//   src/shared/bot-memory-fences.ts
//   src/shared/bot-memory-quick-add.ts (botMemoryFactHasWords)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The memory of a bot as its owner sees it: every line with words in it is one fact, optionally dated and with where
//! it is from. A change touches its own line and no other byte of the file.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;

/// Lines of `MEMORY.md` a chat loads at start; the rest stays on disk for the bot to read.
pub const MEMORY_LINES: usize = 200;
/// A memory larger than this is not read into the window.
const LARGEST: u64 = 1024 * 1024;
/// What comes before where a fact is from.
const SOURCE: &str = " · from: ";
/// The line a new bot's memory starts with, which says how it is written.
const INTRO: &str = "One line per fact, newest first. Longer notes go in memory/<topic>.md.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// Which line of the file it is, the first being 0.
    pub line: usize,
    /// `YYYY-MM-DD`, when the line starts with one.
    pub date: Option<String>,
    pub text: String,
    /// Where it came from; none for what the owner said.
    pub source: Option<String>,
}

struct Parts<'a> {
    /// The bullet, or the space before the words.
    prefix: &'a str,
    date: Option<&'a str>,
    text: &'a str,
    source: Option<&'a str>,
}

/// A line without its end, and the end.
fn split(line: &str) -> (&str, &str) {
    let words = line.strip_suffix('\n').unwrap_or(line);
    let words = words.strip_suffix('\r').unwrap_or(words);
    line.split_at(words.len())
}

/// The fence a line opens or closes.
fn fence(line: &str) -> Option<(char, usize)> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.chars().take_while(|&c| c == mark).count();
    // A backtick fence has no backtick after it; with one it is a span within a line.
    (length >= 3 && !(mark == '`' && line[length..].contains('`'))).then_some((mark, length))
}

/// For each place between lines, the first above the first line, the line that opens the code fence it is in.
fn openers(lines: &[&str]) -> Vec<Option<usize>> {
    let mut open: Option<(char, usize, usize)> = None;
    let mut found = vec![None];
    for (at, line) in lines.iter().enumerate() {
        match (fence(line), open) {
            (Some((mark, length)), None) => open = Some((mark, length, at)),
            // It closes on the same mark at least as many times, with nothing after it.
            (Some((mark, length)), Some((opened, of, _)))
                if mark == opened && length >= of && line.trim().chars().all(|c| c == opened) =>
            {
                open = None;
            }
            _ => {}
        }
        found.push(open.map(|(_, _, at)| at));
    }
    found
}

/// Headings, table rows, comments and rules are no facts.
fn is_no_fact(line: &str) -> bool {
    let heading = line.trim_start_matches('#');
    let marks = line.len() - heading.len();
    line == INTRO
        || ((1..=6).contains(&marks) && heading.chars().next().is_none_or(char::is_whitespace))
        || line.starts_with('|')
        || line.starts_with("<!--")
        || (!line.is_empty()
            && line
                .chars()
                .all(|c| c.is_whitespace() || matches!(c, '*' | '_' | '=' | ':' | '-')))
        || fence(line).is_some()
}

/// The bullet of a list line, with its spaces.
fn bullet(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix(['-', '*'])?;
    let words = rest.trim_start();
    (words.len() < rest.len()).then(|| &line[..line.len() - words.len()])
}

/// `YYYY-MM-DD` at the start, and what follows it.
fn dated(body: &str) -> Option<(&str, &str)> {
    let date = body.get(..10)?;
    let shaped = date.bytes().enumerate().all(|(at, byte)| {
        if at == 4 || at == 7 {
            byte == b'-'
        } else {
            byte.is_ascii_digit()
        }
    });
    let rest = &body[10..];
    let after = rest.trim_start();
    let marked = after.strip_prefix([':', '\u{2013}', '\u{2014}', '-']);
    let text = match marked {
        Some(text) => text.trim_start(),
        None if after.len() < rest.len() => after,
        None => return None,
    };
    shaped.then_some((date, text))
}

fn parts(line: &str) -> Option<Parts<'_>> {
    let plain = line.trim();
    if is_no_fact(plain) {
        return None;
    }
    let prefix = bullet(line).unwrap_or_else(|| &line[..line.len() - line.trim_start().len()]);
    let body = line[prefix.len()..].trim();
    if body.is_empty() {
        return None;
    }
    let (date, text) = dated(body).map_or((None, body), |(date, text)| (Some(date), text.trim()));
    let at = text.rfind(SOURCE).filter(|&at| at > 0);
    Some(Parts {
        prefix,
        date,
        text: at.map_or(text, |at| text[..at].trim()),
        source: at
            .map(|at| text[at + SOURCE.len()..].trim())
            .filter(|source| !source.is_empty()),
    })
}

/// Each line's fact, if it states one; a line in a code fence never does.
fn facts_of<'a>(lines: &[&'a str]) -> Vec<Option<Parts<'a>>> {
    let openers = openers(lines);
    lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let outside = openers[at].is_none() && openers[at + 1].is_none();
            if outside { parts(line) } else { None }
        })
        .collect()
}

fn lines_of(text: &str) -> Vec<&str> {
    text.split_inclusive('\n')
        .map(|line| split(line).0)
        .collect()
}

#[must_use]
pub fn memory_facts(text: &str) -> Vec<Fact> {
    let found = facts_of(&lines_of(text));
    let facts = found.into_iter().enumerate();
    facts
        .filter_map(|(line, parts)| {
            parts.map(|parts| Fact {
                line,
                date: parts.date.map(str::to_owned),
                text: parts.text.to_owned(),
                source: parts.source.map(str::to_owned),
            })
        })
        .collect()
}

/// How many lines a chat would have to load, counted as the loader counts them.
#[must_use]
pub fn memory_line_count(text: &str) -> usize {
    text.trim_end().lines().count()
}

/// The words of a source and its link, as in "Slack, Dana <https://…>".
#[must_use]
pub fn memory_source_link(source: &str) -> (&str, Option<&str>) {
    let linked = source.strip_suffix('>').and_then(|s| s.rsplit_once('<'));
    let linked = linked.filter(|(_, url)| {
        url.starts_with("https://") && !url.contains(|c: char| c.is_whitespace() || c == '>')
    });
    linked.map_or((source, None), |(words, url)| (words.trim_end(), Some(url)))
}

/// One line, with nothing in it that would read as where the fact is from.
fn single_line(fact: &str) -> String {
    let joined = fact
        .trim()
        .split(['\r', '\n', '\u{b}', '\u{c}', '\u{2028}', '\u{2029}']);
    let joined: Vec<&str> = joined.map(str::trim).filter(|l| !l.is_empty()).collect();
    let mut pieces = joined.join(" ");
    let mut from = 0;
    while let Some(at) = pieces[from..].find('·').map(|at| at + from) {
        let after = pieces[at + '·'.len_utf8()..].trim_start();
        if after
            .get(..5)
            .is_some_and(|word| word.eq_ignore_ascii_case("from:"))
        {
            pieces = format!("{} - {after}", pieces[..at].trim_end());
        }
        from = pieces.len().min(at + 1);
        while !pieces.is_char_boundary(from) {
            from += 1;
        }
    }
    pieces
}

fn fact_line(prefix: &str, date: Option<&str>, text: &str, source: Option<&str>) -> String {
    let date = date.map_or_default(|date| format!("{date} "));
    let source = source.map_or_default(|source| format!("{SOURCE}{source}"));
    format!("{prefix}{date}{text}{source}")
}

/// Whether `text` has words once it is written as a fact: not blank, and not only a mark.
#[must_use]
pub fn memory_fact_has_words(text: &str) -> bool {
    let line = fact_line("- ", Some("2000-01-01"), &single_line(text), None);
    !text.trim().is_empty() && parts(&line).is_some_and(|parts| !parts.text.is_empty())
}

/// Where `fact` is now, found by what it says, since other writes move lines.
#[must_use]
pub fn find_memory_fact(text: &str, fact: &Fact) -> Option<Fact> {
    let same = |found: &Fact| {
        (&found.text, &found.date, &found.source) == (&fact.text, &fact.date, &fact.source)
    };
    let mut found = memory_facts(text);
    found.retain(same);
    let there = found.iter().position(|f| f.line == fact.line);
    found.into_iter().nth(there.unwrap_or(0))
}

/// The file with the fact at `fact.line` reworded, or removed when there are no words.
///
/// Its bullet, date and source stay. None when that line states no fact, or the new words would not make one.
#[must_use]
pub fn edit_memory_fact(text: &str, fact: &Fact, words: &str) -> Option<String> {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let bare = lines_of(text);
    let old = facts_of(&bare).into_iter().nth(fact.line)??;
    let next = single_line(words);
    if next.is_empty() {
        lines.remove(fact.line);
        return Some(lines.concat());
    }
    let date = old.date;
    let written = [old.prefix, "- "]
        .into_iter()
        .map(|prefix| fact_line(prefix, date, &next, old.source))
        // Without a bullet the words could read as a heading or a rule.
        .find(|line| parts(line).is_some())?;
    let line = format!("{written}{}", split(lines[fact.line]).1);
    lines[fact.line] = &line;
    Some(lines.concat())
}

/// The file with a new fact, the newest first.
///
/// It goes above the first list line that is a fact, else at the end, or above a code fence that the end is in. None when the file states it already, or it has no words.
#[must_use]
pub fn add_memory_fact(text: &str, words: &str, date: &str) -> Option<String> {
    if !memory_fact_has_words(words) {
        return None;
    }
    let line = fact_line("- ", Some(date), &single_line(words), None);
    let wanted = parts(&line)?.text.split_whitespace().collect::<Vec<_>>();
    let bare = lines_of(text);
    let facts = facts_of(&bare);
    if facts
        .iter()
        .flatten()
        .any(|fact| fact.text.split_whitespace().eq(wanted.iter().copied()))
    {
        return None;
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let first = bare
        .iter()
        .zip(&facts)
        .position(|(line, fact)| fact.is_some() && bullet(line).is_some());
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let inserted = format!("{line}{eol}");
    if let Some(at) = first.or_else(|| openers(&bare).last().copied().flatten()) {
        lines.insert(at, &inserted);
        return Some(lines.concat());
    }
    let gap = match () {
        () if text.trim().is_empty() || text.ends_with(&format!("{eol}{eol}")) => String::new(),
        () if text.ends_with('\n') => eol.to_owned(),
        () => format!("{eol}{eol}"),
    };
    Some(format!("{text}{gap}{inserted}"))
}

/// The memory in `home`; empty when there is none.
///
/// # Errors
///
/// When it cannot be read, is not text, or is too large for the window.
pub fn read_memory(home: &Path) -> io::Result<String> {
    let file = home.join("MEMORY.md");
    match fs::metadata(&file) {
        Ok(found) if found.len() > LARGEST => Err(io::Error::other("it is larger than 1 MiB")),
        Ok(_) => fs::read_to_string(&file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// Write `next` in place of `before`, all at once; false, and nothing written, when the file does not say `before`
/// any more. A link stays a link and the file keeps its permissions.
///
/// # Errors
///
/// When it cannot be read or written.
pub fn replace_memory(home: &Path, before: &str, next: &str) -> io::Result<bool> {
    replace_home_file(home, "MEMORY.md", before, next)
}

/// As [`replace_memory`], of the file `name` in `home`.
///
/// # Errors
///
/// When it cannot be read or written.
pub fn replace_home_file(home: &Path, name: &str, before: &str, next: &str) -> io::Result<bool> {
    let linked = home.join(name);
    let file = fs::canonicalize(&linked).unwrap_or(linked);
    let mode = fs::metadata(&file).map_or(0o600, |found| found.permissions().mode() & 0o777);
    let beside = file.with_file_name(format!(".{name}.{}", std::process::id()));
    let mut opened = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&beside)?;
    let written = opened
        .write_all(next.as_bytes())
        .and_then(|()| opened.sync_all())
        .and_then(|()| {
            // Looked at last, to leave another writer as little time as can be.
            let unchanged = match fs::read_to_string(&file) {
                Ok(now) => now == before,
                Err(error) if error.kind() == io::ErrorKind::NotFound => before.is_empty(),
                Err(error) => return Err(error),
            };
            if unchanged {
                fs::rename(&beside, &file)?;
            }
            Ok(unchanged)
        });
    if !matches!(written, Ok(true)) {
        drop(fs::remove_file(&beside));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Memory\n\nOne line per fact, newest first. Longer notes go in memory/<topic>.md.\n\n\
         - 2026-12-01 Deploys go out on Fridays · from: Slack, Dana <https://example.com/a>\r\n\
         * Prefers: short answers\n\
         ```\n- not a fact\n```\n\
         | a | table |\n---\n\
         plain words too\n";

    fn texts(file: &str) -> Vec<String> {
        memory_facts(file).into_iter().map(|f| f.text).collect()
    }

    #[test]
    fn facts_are_read_with_their_dates_and_sources() {
        let facts = memory_facts(FILE);
        assert_eq!(
            texts(FILE),
            [
                "Deploys go out on Fridays",
                "Prefers: short answers",
                "plain words too"
            ]
        );
        assert_eq!(facts[0].date.as_deref(), Some("2026-12-01"));
        let source = facts[0].source.as_deref().expect("source");
        assert_eq!(
            memory_source_link(source),
            ("Slack, Dana", Some("https://example.com/a"))
        );
        assert_eq!(memory_source_link("a call"), ("a call", None));
        assert_eq!(facts[1].date, None);
        assert_eq!(memory_line_count("a\nb\n\n\n"), 2);
        assert_eq!(memory_line_count(""), 0);
    }

    #[test]
    fn a_change_touches_only_its_line() {
        let facts = memory_facts(FILE);
        let changed =
            edit_memory_fact(FILE, &facts[0], "Deploys go out on Mondays").expect("changed");
        assert_eq!(
            changed,
            FILE.replace("Fridays", "Mondays"),
            "the bullet, date, source and line end stay"
        );
        let forgotten = edit_memory_fact(FILE, &facts[1], "").expect("forgotten");
        assert_eq!(forgotten, FILE.replace("* Prefers: short answers\n", ""));
        // Words that would not be a fact get a bullet, or change nothing.
        let dashed = edit_memory_fact(FILE, &facts[2], "# 1 rule").expect("dashed");
        assert_eq!(dashed, FILE.replace("plain words too", "- # 1 rule"));
        assert_eq!(edit_memory_fact(FILE, &facts[2], "***"), None);
    }

    #[test]
    fn a_new_fact_goes_above_the_others_once() {
        let added =
            add_memory_fact(FILE, "The build takes\nten minutes", "2026-12-24").expect("added");
        assert_eq!(
            added,
            FILE.replace(
                "- 2026-12-01",
                "- 2026-12-24 The build takes ten minutes\r\n- 2026-12-01"
            )
        );
        assert_eq!(
            add_memory_fact(&added, "plain  words too", "2026-12-24"),
            None
        );
        assert_eq!(add_memory_fact(FILE, " - ", "2026-12-24"), None);
        assert_eq!(
            add_memory_fact("# Memory\n", "x y", "2026-12-24").as_deref(),
            Some("# Memory\n\n- 2026-12-24 x y\n")
        );
        assert_eq!(
            add_memory_fact("```\ncode", "x y", "2026-12-24").as_deref(),
            Some("- 2026-12-24 x y\n```\ncode")
        );
        // What would read as a source is not one.
        let odd = add_memory_fact("", "heard · from: them", "2026-12-24").expect("added");
        assert_eq!(memory_facts(&odd)[0].source, None);
    }

    #[test]
    fn a_fact_is_found_again_after_lines_moved() {
        let fact = memory_facts(FILE)[1].clone();
        let moved = format!("- new\n{FILE}");
        assert_eq!(
            find_memory_fact(&moved, &fact).map(|f| f.line),
            Some(fact.line + 1)
        );
        assert_eq!(find_memory_fact("- other\n", &fact), None);
    }

    #[test]
    fn a_memory_that_changed_meanwhile_is_not_written_over() {
        let home = std::env::temp_dir().join(format!("orcxide-memory-{}", std::process::id()));
        fs::create_dir_all(&home).expect("directory");
        let real = home.join("real.md");
        fs::write(&real, "- a\n").expect("written");
        std::os::unix::fs::symlink(&real, home.join("MEMORY.md")).expect("linked");
        assert!(!replace_memory(&home, "- old\n", "- b\n").expect("looked"));
        assert_eq!(read_memory(&home).expect("read"), "- a\n");
        assert!(replace_memory(&home, "- a\n", "- b\n").expect("written"));
        assert_eq!(fs::read_to_string(&real).expect("read"), "- b\n");
        assert!(home.join("MEMORY.md").is_symlink());
        assert_eq!(fs::read_dir(&home).expect("read").count(), 2);
        let _ = fs::remove_dir_all(&home);
    }
}
