// The lines that `terminal read --cursor` pages through, their limits and the shape of a page follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/main/runtime/terminal/output/tail/terminal-tail-buffer.ts
//   src/main/runtime/terminal/output/tail/terminal-tail-line-controls.ts
//   src/main/runtime/terminal/output/tail/terminal-tail-limits.ts
//   src/main/runtime/terminal/output/tail/terminal-tail-read.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The lines that a program wrote, each with a number that stays its own: the screen of a terminal forgets how many
//! lines have left it, so they are counted as they come.

use std::collections::VecDeque;

use orcxide_protocol::TailPage;

/// The most lines that are kept.
const LINES: usize = 2000;
/// The most characters that are kept in them.
const CHARACTERS: usize = 256 * 1024;
/// The most characters of the line that is being written.
const PARTIAL: usize = 4000;

/// Where the reading of an escape sequence is, which may be cut by the end of what arrived.
#[derive(Default, Clone, Copy)]
enum Escape {
    #[default]
    None,
    Started,
    /// A control sequence with its parameter.
    Control(usize),
    /// A string that ends with BEL or `ESC \`.
    Text,
    TextEnding,
    /// One more byte ends it.
    Last,
}

#[derive(Default)]
pub struct Tail {
    lines: VecDeque<String>,
    characters: usize,
    /// How many lines were ended since the beginning.
    completed: u64,
    line: Vec<char>,
    column: usize,
    escape: Escape,
    /// The bytes of a character that has not all arrived.
    unfinished: Vec<u8>,
}

impl Tail {
    pub fn write(&mut self, output: &[u8]) {
        let mut bytes = std::mem::take(&mut self.unfinished);
        bytes.extend_from_slice(output);
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    text.chars().for_each(|character| self.take(character));
                    return;
                }
                Err(error) => {
                    let (good, bad) = rest.split_at(error.valid_up_to());
                    let good = String::from_utf8_lossy(good);
                    good.chars().for_each(|character| self.take(character));
                    let Some(length) = error.error_len() else {
                        self.unfinished = bad.to_vec();
                        return;
                    };
                    self.take(char::REPLACEMENT_CHARACTER);
                    rest = &bad[length..];
                }
            }
        }
    }

    fn take(&mut self, character: char) {
        match self.escape {
            Escape::Started => {
                self.escape = match character {
                    '[' => Escape::Control(0),
                    ']' | 'P' | '_' | '^' | 'X' => Escape::Text,
                    '(' | ')' | '#' | '%' => Escape::Last,
                    _ => Escape::None,
                };
            }
            Escape::Control(parameter) => match character {
                '0'..='9' => {
                    let digit = usize::from(character as u8 - b'0');
                    let parameter = parameter.saturating_mul(10).saturating_add(digit);
                    self.escape = Escape::Control(parameter.min(PARTIAL));
                }
                '@'..='~' => {
                    self.escape = Escape::None;
                    self.control(character, parameter);
                }
                _ => {}
            },
            Escape::Text => match character {
                '\u{7}' => self.escape = Escape::None,
                '\u{1b}' => self.escape = Escape::TextEnding,
                _ => {}
            },
            Escape::TextEnding | Escape::Last => self.escape = Escape::None,
            Escape::None => match character {
                '\u{1b}' => self.escape = Escape::Started,
                '\n' => self.end_line(),
                '\r' => self.column = 0,
                '\u{8}' => self.column = self.column.saturating_sub(1),
                '\t' => self.put('\t'),
                character if character.is_control() => {}
                character => self.put(character),
            },
        }
    }

    /// The controls that change the line itself; the others move about the screen or color it.
    fn control(&mut self, command: char, parameter: usize) {
        match (command, parameter) {
            ('K', 0) => self.line.truncate(self.column),
            ('K', 1) => {
                let until = (self.column + 1).min(self.line.len());
                self.line[..until].fill(' ');
            }
            ('K', 2) => self.line.clear(),
            ('G', _) => self.column = parameter.saturating_sub(1),
            ('C', _) => self.column = (self.column + parameter.max(1)).min(PARTIAL),
            ('D', _) => self.column = self.column.saturating_sub(parameter.max(1)),
            _ => {}
        }
    }

    fn put(&mut self, character: char) {
        if self.column >= PARTIAL {
            return;
        }
        if self.column > self.line.len() {
            self.line.resize(self.column, ' ');
        }
        match self.line.get_mut(self.column) {
            Some(place) => *place = character,
            None => self.line.push(character),
        }
        self.column += 1;
    }

    fn partial(&self) -> String {
        let line: String = self.line.iter().collect();
        line.trim_end().to_owned()
    }

    fn end_line(&mut self) {
        let line = self.partial();
        self.line.clear();
        self.column = 0;
        self.completed += 1;
        self.characters += line.chars().count();
        self.lines.push_back(line);
        while self.lines.len() > LINES || (self.characters > CHARACTERS && self.lines.len() > 1) {
            let gone = self.lines.pop_front().unwrap_or_default();
            self.characters -= gone.chars().count();
        }
    }

    /// The ended lines from `cursor` on, at most `limit` of them; without a cursor, only where the lines are. A line
    /// that is still being written is left for when it has ended.
    pub fn page(&self, cursor: Option<u64>, limit: usize) -> TailPage {
        let latest = self.completed;
        let oldest = latest - self.lines.len() as u64;
        let mut page = TailPage {
            oldest,
            latest,
            next: latest,
            ..TailPage::default()
        };
        let Some(cursor) = cursor.filter(|&cursor| cursor <= latest) else {
            return page;
        };
        let start = cursor.max(oldest);
        let from = usize::try_from(start - oldest).unwrap_or(usize::MAX);
        let limit = limit.clamp(1, LINES);
        page.lines = self.lines.iter().skip(from).take(limit).cloned().collect();
        page.next = start + page.lines.len() as u64;
        page.truncated = cursor < oldest;
        page.limited = page.next < latest;
        page
    }
}

#[cfg(test)]
mod tests {
    use super::Tail;

    #[test]
    fn a_line_keeps_its_number_after_the_ones_before_it_are_gone() {
        let mut tail = Tail::default();
        tail.write(b"one\r\ntwo\r\nthr");
        let page = tail.page(Some(0), 10);
        assert_eq!(
            (page.lines, page.next),
            (vec!["one".into(), "two".into()], 2)
        );
        // The line that was being written comes once it has ended.
        tail.write(b"ee\r\n");
        assert_eq!(tail.page(Some(2), 10).lines, ["three"]);
        for number in 0..2500 {
            tail.write(format!("{number}\n").as_bytes());
        }
        let page = tail.page(Some(0), 2);
        assert!(page.truncated && page.limited);
        assert_eq!((page.oldest, page.latest), (503, 2503));
        assert_eq!(page.lines, ["500", "501"]);
        // A cursor ahead of what was written gets nothing.
        assert_eq!(tail.page(Some(9999), 2).next, 2503);
    }

    #[test]
    fn what_is_drawn_over_is_not_a_line_of_its_own() {
        let mut tail = Tail::default();
        tail.write(b"\x1b[32mloading 1%\rloading 99%\x1b[0m\x1b]0;title\x07\n");
        tail.write(b"abc\x08\x08X\x1b[K\n");
        // A character and a sequence that arrive in two parts.
        tail.write(b"\xe3\x81");
        tail.write(b"\x82\x1b[3");
        tail.write(b"1m!\n");
        assert_eq!(
            tail.page(Some(0), 10).lines,
            ["loading 99%", "aX", "\u{3042}!"]
        );
    }
}
