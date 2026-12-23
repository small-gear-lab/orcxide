//! The keys of Vim for the built-in editor: what a key does to a text, apart from the window.

use std::ops::Range;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
}

/// What the editor is to do for a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Leave the key to the editor.
    Pass,
    /// The key is used up, and nothing changes.
    Nothing,
    MoveTo(usize),
    /// Put `text` in the place of `range`, and the cursor at `cursor`.
    Replace {
        range: Range<usize>,
        text: &'static str,
        cursor: usize,
    },
    Save,
    Undo,
}

#[derive(Debug, Default)]
pub struct Vim {
    pub mode: Mode,
    /// The `d` that waits for the second one, or the command line after `:`.
    pub pending: String,
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |newline| newline + 1)
}

/// The offset of the newline that ends the line of `at`, or the end of the text.
fn line_end(text: &str, at: usize) -> usize {
    text[at..]
        .find('\n')
        .map_or(text.len(), |newline| at + newline)
}

fn previous(text: &str, at: usize) -> usize {
    text[..at].char_indices().next_back().map_or(at, |(i, _)| i)
}

fn next(text: &str, at: usize) -> usize {
    text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

/// The last character of the line, on which the cursor of normal mode can stand.
fn last(text: &str, at: usize) -> usize {
    let (start, end) = (line_start(text, at), line_end(text, at));
    if start == end {
        start
    } else {
        previous(text, end)
    }
}

/// The same column of the line that starts at `start`, or its last character.
fn column(text: &str, start: usize, column: usize) -> usize {
    text[start..line_end(text, start)]
        .char_indices()
        .nth(column)
        .map_or_else(|| last(text, start), |(i, _)| start + i)
}

fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn word_forward(text: &str, at: usize) -> usize {
    let mut rest = text[at..].char_indices().peekable();
    let Some(&(_, first)) = rest.peek() else {
        return at;
    };
    while rest
        .next_if(|&(_, c)| class(first) != 0 && class(c) == class(first))
        .is_some()
    {}
    while rest.next_if(|&(_, c)| class(c) == 0).is_some() {}
    rest.peek()
        .map_or_else(|| last(text, text.len()), |&(i, _)| at + i)
}

fn word_back(text: &str, at: usize) -> usize {
    let mut before = text[..at].char_indices().rev().peekable();
    while before.next_if(|&(_, c)| class(c) == 0).is_some() {}
    let Some((mut start, first)) = before.next() else {
        return 0;
    };
    while let Some((i, _)) = before.next_if(|&(_, c)| class(c) == class(first)) {
        start = i;
    }
    start
}

/// The line of `at` with its newline, and where the cursor goes when it is gone.
fn delete_line(text: &str, at: usize) -> Action {
    let (start, end) = (line_start(text, at), line_end(text, at));
    let range = if end < text.len() {
        start..end + 1
    } else {
        // The last line takes the newline before it.
        start.saturating_sub(1)..end
    };
    // After the last line is gone, the cursor is on the one before it.
    let cursor = if end + 1 < text.len() {
        start
    } else {
        line_start(text, start.saturating_sub(1))
    };
    Action::Replace {
        range,
        text: "",
        cursor,
    }
}

impl Vim {
    /// `key` is the name of the key, as `escape`, and `typed` what it would write.
    pub fn key(&mut self, key: &str, typed: Option<&str>, text: &str, cursor: usize) -> Action {
        if key == "escape" {
            let was = std::mem::take(&mut self.mode);
            self.pending.clear();
            return if was == Mode::Insert && cursor > line_start(text, cursor) {
                Action::MoveTo(previous(text, cursor))
            } else {
                Action::Nothing
            };
        }
        if self.mode == Mode::Insert {
            return Action::Pass;
        }
        if self.pending.starts_with(':') {
            return self.command(key, typed);
        }
        let Some(typed) = typed else {
            // Keys that write would otherwise change the text in normal mode.
            return match key {
                "enter" | "backspace" | "delete" | "tab" => Action::Nothing,
                _ => Action::Pass,
            };
        };
        let pending = std::mem::take(&mut self.pending);
        if pending == "d" {
            return if typed == "d" {
                delete_line(text, cursor)
            } else {
                Action::Nothing
            };
        }
        self.normal(typed, text, cursor)
    }

    fn command(&mut self, key: &str, typed: Option<&str>) -> Action {
        match key {
            "enter" => {
                let command = std::mem::take(&mut self.pending);
                if command == ":w" {
                    return Action::Save;
                }
            }
            "backspace" => {
                self.pending.pop();
            }
            _ => self.pending.push_str(typed.unwrap_or_default()),
        }
        Action::Nothing
    }

    fn normal(&mut self, typed: &str, text: &str, cursor: usize) -> Action {
        let (start, end) = (line_start(text, cursor), line_end(text, cursor));
        let place = text[start..cursor].chars().count();
        let insert_at = |vim: &mut Self, at| {
            vim.mode = Mode::Insert;
            Action::MoveTo(at)
        };
        match typed {
            "h" => Action::MoveTo(if cursor > start {
                previous(text, cursor)
            } else {
                cursor
            }),
            "l" => Action::MoveTo(next(text, cursor).min(last(text, cursor))),
            "j" if end + 1 < text.len() => Action::MoveTo(column(text, end + 1, place)),
            "k" if start > 0 => Action::MoveTo(column(text, line_start(text, start - 1), place)),
            "w" => Action::MoveTo(word_forward(text, cursor)),
            "b" => Action::MoveTo(word_back(text, cursor)),
            "0" => Action::MoveTo(start),
            "$" => Action::MoveTo(last(text, cursor)),
            "x" if cursor < end => Action::Replace {
                range: cursor..next(text, cursor),
                text: "",
                // Not past the new last character.
                cursor: if next(text, cursor) == end && cursor > start {
                    previous(text, cursor)
                } else {
                    cursor
                },
            },
            "i" => insert_at(self, cursor),
            "a" => insert_at(self, next(text, cursor).min(end)),
            "A" => insert_at(self, end),
            "o" => {
                self.mode = Mode::Insert;
                Action::Replace {
                    range: end..end,
                    text: "\n",
                    cursor: end + 1,
                }
            }
            "u" => Action::Undo,
            "d" | ":" => {
                typed.clone_into(&mut self.pending);
                Action::Nothing
            }
            _ => Action::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Type `keys` in normal mode, and give the text with the cursor as `|`.
    fn typed(text: &str, keys: &str) -> String {
        let mut cursor = text.find('|').expect("cursor");
        let mut text = text.replacen('|', "", 1);
        let mut vim = Vim::default();
        for key in keys.chars() {
            let (name, written) = match key {
                '⎋' => ("escape".to_owned(), None),
                '⏎' => ("enter".to_owned(), None),
                other => (other.to_string(), Some(other.to_string())),
            };
            match vim.key(&name, written.as_deref(), &text, cursor) {
                Action::MoveTo(to) => cursor = to,
                Action::Replace {
                    range,
                    text: new,
                    cursor: to,
                } => {
                    text.replace_range(range, new);
                    cursor = to;
                }
                Action::Pass => {
                    let new = written.expect("written");
                    text.insert_str(cursor, &new);
                    cursor += new.len();
                }
                Action::Save => text.push_str("<saved>"),
                Action::Undo => text.push_str("<undone>"),
                Action::Nothing => {}
            }
        }
        text.insert(cursor, '|');
        text
    }

    #[test]
    fn the_cursor_moves() {
        let text = "|one two.x\nあい\n\nlast";
        assert_eq!(typed(text, "l"), "o|ne two.x\nあい\n\nlast");
        assert_eq!(typed(text, "w"), "one |two.x\nあい\n\nlast");
        assert_eq!(typed(text, "ww"), "one two|.x\nあい\n\nlast");
        assert_eq!(typed(text, "$"), "one two.|x\nあい\n\nlast");
        assert_eq!(typed(text, "$0"), text);
        assert_eq!(typed(text, "$b"), "one two|.x\nあい\n\nlast");
        assert_eq!(typed(text, "llj"), "one two.x\nあ|い\n\nlast");
        assert_eq!(typed(text, "jj"), "one two.x\nあい\n|\nlast");
        assert_eq!(typed(text, "jjjk"), "one two.x\nあい\n|\nlast");
        assert_eq!(typed(text, "hk"), text);
    }

    #[test]
    fn text_is_deleted_and_written() {
        assert_eq!(typed("a|bc", "x"), "a|c");
        assert_eq!(typed("ab|c", "x"), "a|b");
        assert_eq!(typed("one\nt|wo\nsix", "dd"), "one\n|six");
        assert_eq!(typed("one\nt|wo", "dd"), "|one");
        assert_eq!(typed("one\nt|wo\n", "dd"), "|one\n");
        assert_eq!(typed("on|e\n", "j"), "on|e\n");
        assert_eq!(typed("|only", "dd"), "|");
        assert_eq!(typed("a|b", "iX⎋"), "a|Xb");
        assert_eq!(typed("a|b", "aX⎋"), "ab|X");
        assert_eq!(typed("|ab\ncd", "oX⎋"), "ab\n|X\ncd");
        assert_eq!(typed("|ab", "zq"), "|ab");
        assert_eq!(typed("|ab", "u"), "|ab<undone>");
    }

    #[test]
    fn w_after_a_colon_saves() {
        assert_eq!(typed("|a", ":w⏎"), "|a<saved>");
        assert_eq!(typed("|a", ":q⏎"), "|a");
        assert_eq!(typed("|a", ":w⎋⏎"), "|a");
    }
}
