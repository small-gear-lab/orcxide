// The reading of a file path and of the line after it is ported in part from Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/terminal/links/terminal-links.ts
//   src/shared/terminal/links/terminal-file-link-line-suffix.ts
//   src/shared/terminal/links/terminal-bare-file-link-detection.ts
// Which words are handles of terminals and IDs of orchestration tasks is ported from commit 7873f6ff7468:
//   src/renderer/src/components/terminal-pane/links/handles/terminal-handle-extraction.ts
//   src/renderer/src/components/terminal-pane/links/handles/terminal-orchestration-task-links.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a word on the screen may name: a web address, a file, a terminal or an orchestration task. Whether the file is there is for the caller to
//! find out, which is why several readings are given.

use std::ops::Range;

use crate::search::address_range;

/// Something on the screen that can be opened, and the cells that show it, as rows and columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenLink {
    pub target: Target,
    pub cells: Vec<(u16, u16)>,
}

/// What a link leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Address(String),
    File {
        /// As written, so it may be relative or start with `~/`.
        path: String,
        line: Option<u32>,
        column: Option<u32>,
        /// Relative to the root of the repository, as a diff of git names files.
        from_root: bool,
    },
    /// `term_…`, the handle of a terminal.
    Terminal(String),
    /// `task_…`, the ID of an orchestration task.
    Task(String),
}

/// Names without a dot that are taken for files; any other such word needs a `/` or a line.
const EXTENSIONLESS: [&str; 14] = [
    "Makefile",
    "makefile",
    "Dockerfile",
    "Containerfile",
    "Rakefile",
    "Gemfile",
    "Procfile",
    "Justfile",
    "justfile",
    "LICENSE",
    "README",
    "NOTICE",
    "CHANGELOG",
    "Vagrantfile",
];

/// The longest word that is looked at.
const LONGEST: usize = 1024;

/// The readings of what covers the character at `index` of a line, the best first, with what each covers.
pub fn readings(line: &[char], index: usize) -> Vec<(Range<usize>, Target)> {
    let mut found = Vec::new();
    if let Some(range) = address_range(line, index) {
        let address: String = line[range.clone()].iter().collect();
        if let Some(target) = file_address(&address) {
            found.push((range.clone(), target));
        }
        found.push((range, Target::Address(address)));
        return found;
    }
    if let Some(word) = word_around(line, index) {
        files(line, word, &mut found);
    }
    // A name with spaces can only be told apart between quotes.
    if let Some(quoted) = quoted_around(line, index)
        && line[quoted.clone()].contains(&' ')
    {
        files(line, quoted, &mut found);
    }
    found.retain(|(range, _)| range.contains(&index));
    // After the files: a file of such a name that is there is what is meant.
    found.extend(handle_around(line, index));
    found
}

/// The handle of a terminal or the ID of a task that covers the character at `index`: its prefix and what follows of
/// letters, digits, `_` and `-`, with none of them before it.
fn handle_around(line: &[char], index: usize) -> Option<(Range<usize>, Target)> {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !line.get(index).copied().is_some_and(part) {
        return None;
    }
    let start = line[..index]
        .iter()
        .rposition(|&c| !part(c))
        .map_or(0, |at| at + 1);
    let end = line[index..]
        .iter()
        .position(|&c| !part(c))
        .map_or(line.len(), |at| index + at);
    if end - start > LONGEST {
        return None;
    }
    let token: String = line[start..end].iter().collect();
    // As long as Orca takes them: the whole of an ID, what follows the prefix of a handle.
    let target = match token.split_once('_')? {
        ("term", body) if !body.is_empty() && body.len() <= 128 => Target::Terminal(token),
        ("task", body) if !body.is_empty() && token.len() <= 128 => Target::Task(token),
        _ => return None,
    };
    Some((start..end, target))
}

fn ends_word(c: char) -> bool {
    c.is_whitespace() || c.is_control() || "\"'`<>|、。，「」『』（）【】".contains(c)
}

/// The run of characters around `index`, without the punctuation of the sentence around it.
fn word_around(line: &[char], index: usize) -> Option<Range<usize>> {
    if line.get(index).is_none_or(|&c| ends_word(c)) {
        return None;
    }
    let mut start = line[..index]
        .iter()
        .rposition(|&c| ends_word(c))
        .map_or(0, |at| at + 1);
    let mut end = line[index..]
        .iter()
        .position(|&c| ends_word(c))
        .map_or(line.len(), |at| index + at);
    if end - start > LONGEST {
        return None;
    }
    while start < end && "([{".contains(line[start]) {
        start += 1;
    }
    // `--file=src/a.rs`
    if line.get(start) == Some(&'-')
        && let Some(equals) = line[start..end].iter().position(|&c| c == '=')
    {
        start += equals + 1;
    }
    loop {
        let word = &line[start..end];
        let count = |wanted| word.iter().filter(|&&c| c == wanted).count();
        let unbalanced = |open, close| count(close) > count(open);
        let drop = match word.last() {
            Some('.' | ',' | ';' | ':' | '!' | '?') => true,
            Some(')') => unbalanced('(', ')') && location(line, start..end).is_none(),
            Some(']') => unbalanced('[', ']'),
            Some('}') => unbalanced('{', '}'),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= 1;
    }
    (start < end).then_some(start..end)
}

/// What stands between a pair of quotes around `index`.
fn quoted_around(line: &[char], index: usize) -> Option<Range<usize>> {
    ['"', '\'', '`'].into_iter().find_map(|quote| {
        let before = line.get(..index)?;
        if before.iter().filter(|&&c| c == quote).count() % 2 == 0 {
            return None;
        }
        let start = before.iter().rposition(|&c| c == quote)? + 1;
        let end = index + line[index..].iter().position(|&c| c == quote)?;
        (start < end && end - start <= LONGEST).then_some(start..end)
    })
}

/// The number that starts at `at`, and where it ends.
fn number(line: &[char], at: usize) -> Option<(u32, usize)> {
    let end = at
        + line
            .get(at..)?
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
    let digits: String = line[at..end].iter().collect();
    let value: u32 = digits.parse().ok()?;
    (value > 0).then_some((value, end))
}

/// Where the characters after `at` go on after `expected`.
fn after(line: &[char], at: usize, expected: &str) -> Option<usize> {
    expected.chars().try_fold(at, |at, wanted| {
        (line.get(at) == Some(&wanted)).then_some(at + 1)
    })
}

/// A line and column, and where their text ends.
type Location = (u32, Option<u32>, usize);

/// `:12`, `:12:5`, `(12)`, `(12,5)` or `#L12`, right at `at`.
fn suffix_at(line: &[char], at: usize) -> Option<Location> {
    if let Some(from) = after(line, at, ":") {
        let (row, mut end) = number(line, from)?;
        let mut column = None;
        if let Some((found, to)) = after(line, end, ":").and_then(|from| number(line, from)) {
            (column, end) = (Some(found), to);
        }
        return Some((row, column, end));
    }
    if let Some(from) = after(line, at, "#L") {
        let (row, mut end) = number(line, from)?;
        let mut column = None;
        if let Some((found, to)) = after(line, end, "C").and_then(|from| number(line, from)) {
            (column, end) = (Some(found), to);
        }
        return Some((row, column, end));
    }
    let (row, mut end) = number(line, after(line, at, "(")?)?;
    let mut column = None;
    if let Some(from) = after(line, end, ",") {
        let from = after(line, from, " ").unwrap_or(from);
        let (found, to) = number(line, from)?;
        (column, end) = (Some(found), to);
    }
    let end = after(line, end, ")")?;
    // `page(2).txt` is a name.
    let goes_on =
        line.get(end) == Some(&'.') && line.get(end + 1).is_some_and(|c| c.is_alphanumeric());
    (!goes_on).then_some((row, column, end))
}

/// The first suffix inside a word, and where the path before it ends.
fn location(line: &[char], word: Range<usize>) -> Option<(usize, Location)> {
    (word.start + 1..word.end).find_map(|at| suffix_at(line, at).map(|found| (at, found)))
}

/// What tools say after a path instead: `"a.py", line 3`, `a.sh: line 3`, `a.php on line 3`.
fn told_after(line: &[char], end: usize) -> Option<Location> {
    let end_of_name = match line.get(end) {
        Some('"' | '\'') => end + 1,
        _ => end,
    };
    [", line ", ": line ", " on line ", " line ", ":line "]
        .iter()
        .find_map(|words| number(line, after(line, end_of_name, words)?))
        .map(|(row, _)| (row, None, end))
}

fn files(line: &[char], word: Range<usize>, found: &mut Vec<(Range<usize>, Target)>) {
    let text = |range: Range<usize>| -> String { line[range].iter().collect() };
    let mut add = |range: Range<usize>, path: String, at: Option<(u32, Option<u32>)>| {
        let row = at.map(|(row, _)| row);
        if !names_a_file(&path, row.is_some()) {
            return;
        }
        let target = |path: String, from_root| Target::File {
            path,
            line: row,
            column: at.and_then(|(_, column)| column),
            from_root,
        };
        let diffed = path.strip_prefix("a/").or_else(|| path.strip_prefix("b/"));
        let diffed = diffed.map(str::to_owned);
        found.push((range.clone(), target(path, false)));
        if let Some(diffed) = diffed {
            found.push((range, target(diffed, true)));
        }
    };
    if let Some((end, (row, column, to))) = location(line, word.clone()) {
        add(word.start..to, text(word.start..end), Some((row, column)));
    } else if let Some((row, column, _)) = told_after(line, word.end) {
        add(word.clone(), text(word), Some((row, column)));
        return;
    }
    // The whole word may be the name.
    add(word.clone(), text(word), None);
}

/// Whether a word is worth asking the file system about.
fn names_a_file(path: &str, has_line: bool) -> bool {
    if path.contains("://") || !path.chars().any(|c| c.is_alphabetic() || c == '/') {
        return false;
    }
    has_line || path.contains('/') || path.contains('.') || EXTENSIONLESS.contains(&path)
}

/// The file a `file://` address names, when it is one of this machine.
pub fn file_address(address: &str) -> Option<Target> {
    let rest = address.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let characters: Vec<char> = rest.chars().collect();
    let (end, at) = location(&characters, 0..characters.len())
        .map_or((characters.len(), None), |(end, (row, column, _))| {
            (end, Some((row, column)))
        });
    Some(Target::File {
        path: percent_decoded(&characters[..end].iter().collect::<String>()),
        line: at.map(|(row, _)| row),
        column: at.and_then(|(_, column)| column),
        from_root: false,
    })
}

fn percent_decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, mut tail)) = rest.split_first() {
        let escaped = (first == b'%')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                tail = &tail[2..];
            }
            None => bytes.push(first),
        }
        rest = tail;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Every word of `line` that may name a file, with the bytes it covers and its readings, the best first.
#[must_use]
pub fn mentions(line: &str) -> Vec<(Range<usize>, Vec<Target>)> {
    let characters: Vec<char> = line.chars().collect();
    let mut bytes: Vec<usize> = line.char_indices().map(|(at, _)| at).collect();
    bytes.push(line.len());
    let mut found: Vec<(Range<usize>, Vec<Target>)> = Vec::new();
    let mut at = 0;
    while at < characters.len() {
        let mut read = readings(&characters, at).into_iter();
        let Some((range, target)) = read.next() else {
            at += 1;
            continue;
        };
        at = range.end.max(at + 1);
        if matches!(target, Target::Address(_)) {
            continue;
        }
        let mut targets = vec![target];
        targets.extend(read.filter(|(other, _)| *other == range).map(|(_, t)| t));
        found.push((bytes[range.start]..bytes[range.end], targets));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first reading at the start of `at`, with the text it covers.
    fn read(line: &str, at: &str) -> Option<(String, String, Option<u32>, Option<u32>)> {
        let characters: Vec<char> = line.chars().collect();
        let index = line[..line.find(at).expect("present")].chars().count();
        let (range, target) = readings(&characters, index).into_iter().next()?;
        let covered = characters[range].iter().collect();
        match target {
            Target::File {
                path, line, column, ..
            } => Some((covered, path, line, column)),
            Target::Address(_) | Target::Terminal(_) | Target::Task(_) => None,
        }
    }

    #[test]
    fn a_handle_and_a_task_id_are_read_as_orca_reads_them() {
        let read = |line: &str, at: &str| {
            let characters: Vec<char> = line.chars().collect();
            let index = line[..line.find(at).expect("present")].chars().count();
            readings(&characters, index)
                .into_iter()
                .find_map(|(range, target)| match target {
                    Target::Terminal(id) | Target::Task(id) => {
                        assert_eq!(characters[range].iter().collect::<String>(), id);
                        Some(id)
                    }
                    _ => None,
                })
        };
        let task = Some("task_ab-1".to_owned());
        assert_eq!(read("dispatch task_ab-1.", "ab"), task);
        assert_eq!(read("(task_ab-1) 完了", "task"), task);
        assert_eq!(read("term_12: done", "12"), Some("term_12".to_owned()));
        for line in ["task_", "mytask_1", "a-task_1", "x_term_1", "tasks_1"] {
            assert_eq!(read(line, "_"), None, "{line}");
        }
        let longest = format!("task_{}", "a".repeat(123));
        assert_eq!(read(&longest, "task"), Some(longest.clone()));
        assert_eq!(read(&format!("{longest}a"), "task"), None);
        let handle = format!("term_{}", "1".repeat(128));
        assert_eq!(read(&handle, "term"), Some(handle.clone()));
        assert_eq!(read(&format!("{handle}1"), "term"), None);
    }

    // To be compared with what `read` gives.
    #[allow(clippy::unnecessary_wraps)]
    fn file(
        covered: &str,
        path: &str,
        line: Option<u32>,
        column: Option<u32>,
    ) -> Option<(String, String, Option<u32>, Option<u32>)> {
        Some((covered.to_owned(), path.to_owned(), line, column))
    }

    #[test]
    fn a_path_is_read_with_the_line_a_tool_prints() {
        for (printed, covered, line, column) in [
            ("src/a.rs", "src/a.rs", None, None),
            ("  --> src/a.rs:12:5", "src/a.rs:12:5", Some(12), Some(5)),
            ("src/a.rs:12:let x = 1;", "src/a.rs:12", Some(12), None),
            ("(see src/a.rs:12).", "src/a.rs:12", Some(12), None),
            ("src/a.rs(12,5): error", "src/a.rs(12,5)", Some(12), Some(5)),
            (
                "src/a.rs(12, 5): error",
                "src/a.rs(12, 5)",
                Some(12),
                Some(5),
            ),
            ("src/a.rs#L12", "src/a.rs#L12", Some(12), None),
            ("File \"src/a.rs\", line 12", "src/a.rs", Some(12), None),
            ("src/a.rs: line 12: oops", "src/a.rs", Some(12), None),
            ("詳しくは「src/a.rs:12」。", "src/a.rs:12", Some(12), None),
            ("--file=src/a.rs", "src/a.rs", None, None),
        ] {
            let expected = file(covered, "src/a.rs", line, column);
            assert_eq!(read(printed, "src/"), expected, "{printed}");
        }
    }

    #[test]
    fn names_that_are_no_paths_are_left_alone() {
        for (printed, at) in [
            ("hello world", "world"),
            ("took 1.5 s", "1.5"),
            ("a:b", "a"),
        ] {
            assert_eq!(read(printed, at), None, "{printed}");
        }
        assert_eq!(
            read("see Makefile", "Make"),
            file("Makefile", "Makefile", None, None)
        );
        // Past the line number only the whole word is left, a name that no file has.
        assert_eq!(
            read("a.rs:12:let", "let"),
            file("a.rs:12:let", "a.rs:12:let", None, None)
        );
    }

    #[test]
    fn brackets_and_spaces_in_names_are_kept() {
        assert_eq!(
            read("app/(shop)/page.tsx", "page"),
            file("app/(shop)/page.tsx", "app/(shop)/page.tsx", None, None)
        );
        assert_eq!(
            read("photo(2).png", "photo"),
            file("photo(2).png", "photo(2).png", None, None)
        );
        let line: Vec<char> = "cat 'my notes.md'".chars().collect();
        assert!(readings(&line, 9).iter().any(|(_, target)| matches!(
            target,
            Target::File { path, .. } if path == "my notes.md"
        )));
    }

    #[test]
    fn a_diff_of_git_is_also_read_from_the_root() {
        let line: Vec<char> = "+++ b/src/a.rs".chars().collect();
        let paths: Vec<(String, bool)> = readings(&line, 8)
            .into_iter()
            .filter_map(|(_, target)| match target {
                Target::File {
                    path, from_root, ..
                } => Some((path, from_root)),
                Target::Address(_) | Target::Terminal(_) | Target::Task(_) => None,
            })
            .collect();
        assert_eq!(
            paths,
            [
                ("b/src/a.rs".to_owned(), false),
                ("src/a.rs".to_owned(), true)
            ]
        );
    }

    #[test]
    fn a_file_address_of_this_machine_is_a_file() {
        assert_eq!(
            file_address("file:///tmp/a%20b.rs#L3"),
            Some(Target::File {
                path: "/tmp/a b.rs".to_owned(),
                line: Some(3),
                column: None,
                from_root: false,
            })
        );
        assert_eq!(file_address("file://elsewhere/a.rs"), None);
    }
}
