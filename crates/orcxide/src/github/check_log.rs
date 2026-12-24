// The part of the log of a failed job that is shown, and how it is made safe to show, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/source-control/checks/logs/check-job-log-tail-slice.ts
//   src/shared/source-control/checks/logs/check-job-log-excerpt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The end of the log of a job, with the errors that came earlier.

use std::collections::BTreeSet;

use super::item::clean;

const LINES: usize = 200;
const RECENT: usize = 100;
const CONTEXT: usize = 2;
const EARLIER: usize = 30;
const BYTES: usize = 16 * 1024;
const SEPARATOR: &str = "… earlier errors …";

/// `text` without the sequences that colour it or move the cursor of a terminal.
fn without_escapes(text: &str) -> String {
    let mut said = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(c) = letters.next() {
        if c != '\u{1b}' {
            said.push(c);
            continue;
        }
        match letters.next() {
            // Up to the letter that ends it.
            Some('[') => {
                letters.find(|c| ('@'..='~').contains(c));
            }
            // Up to the bell or the string terminator.
            Some(']') => {
                while let Some(c) = letters.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && letters.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    said
}

fn is_error(line: &str) -> bool {
    let line = without_escapes(line).to_lowercase();
    let word = |marker: &str| {
        line.match_indices(marker).any(|(at, _)| {
            let before = line[..at].chars().next_back();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    };
    word("error:")
        || [
            "##[error]",
            "::error",
            "failed",
            "exit code",
            "enoent",
            "eacces",
            "panic:",
            "assertionerror",
        ]
        .iter()
        .any(|marker| line.contains(marker))
}

/// The newest bytes of `text`, at most `most` of them.
fn newest(text: &str, most: usize) -> &str {
    let mut start = text.len().saturating_sub(most);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The lines before `recent` that tell of an error, the newest ones, with what is around them.
fn earlier_errors(lines: &[&str], recent: usize) -> Vec<usize> {
    let mut found = BTreeSet::new();
    for index in (0..recent).rev() {
        if !is_error(lines[index]) {
            continue;
        }
        let around = index.saturating_sub(CONTEXT)..=(index + CONTEXT).min(recent - 1);
        for one in around.rev() {
            found.insert(one);
            if found.len() == EARLIER {
                return found.into_iter().collect();
            }
        }
    }
    found.into_iter().collect()
}

fn cut(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let recent = lines.len().saturating_sub(RECENT);
    if recent == 0 {
        return newest(&lines.join("\n"), BYTES).to_owned();
    }
    let earlier = earlier_errors(&lines, recent);
    if earlier.is_empty() {
        let tail = lines[lines.len().saturating_sub(LINES)..].join("\n");
        return newest(&tail, BYTES).to_owned();
    }
    let mut before: Vec<&str> = earlier.into_iter().map(|index| lines[index]).collect();
    before.push(SEPARATOR);
    let before = before.join("\n");
    // The errors are kept even when the newest lines alone would fill what there is.
    let Some(left) = BYTES.checked_sub(before.len() + 1) else {
        return newest(&before, BYTES).to_owned();
    };
    let tail = lines[recent..].join("\n");
    format!("{before}\n{}", newest(&tail, left))
}

/// What is shown of `log`.
pub fn tail(log: &str) -> String {
    clean(&without_escapes(&cut(&log
        .replace('\r', "\n")
        .replace("\n\n", "\n"))))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn a_log_keeps_its_end_and_the_errors_before_it() {
        assert_eq!(tail("a\r\n\u{1b}[31mb\u{1b}[0m\u{1b}]0;t\u{7}c"), "a\nbc");
        let mut log = "first\nerror: broken\nlast of the start\n".to_owned();
        for number in 0..500 {
            let _ = writeln!(log, "line {number}");
        }
        let said = tail(&log);
        assert!(said.starts_with(&format!(
            "first\nerror: broken\nlast of the start\nline 0\n{SEPARATOR}\nline 400\n"
        )));
        assert!(said.ends_with("line 499"));
        assert_eq!(tail(&"x\n".repeat(300)).lines().count(), LINES);
        assert_eq!(tail(&"é".repeat(BYTES)).len(), BYTES);
        assert!(!is_error("noerror: none"));
    }
}
