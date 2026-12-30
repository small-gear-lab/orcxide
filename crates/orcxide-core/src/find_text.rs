// What finding in a file matches and what replacing writes follows monaco-editor 0.55.1
// (https://github.com/microsoft/monaco-editor), the editor of Orca:
//   esm/vs/editor/common/model/textModelSearch.js
//   esm/vs/editor/contrib/find/browser/findModel.js
//   esm/vs/editor/contrib/find/browser/replacePattern.js
// Copyright (c) 2016 - present Microsoft Corporation. MIT License: see licenses/monaco-editor-MIT.txt.

//! Finding in the text of a file: as it is written or as a regular expression, in the whole of it or in a part.
//! Lines end with `\n`, and all places are in bytes.

use std::ops::{ControlFlow, Range};

use fancy_regex::{Captures, Regex};

/// No more matches than these are counted and marked; replacing all goes over every one.
pub const LIMIT: usize = 19_999;

/// What ends a word besides white space, Monaco's `wordSeparators`.
const SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/? \t\r\n";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// What is sought.
#[derive(Debug)]
pub struct Query {
    pattern: Regex,
    /// It may run over the end of a line; otherwise each line is searched by itself.
    over_lines: bool,
    options: Options,
}

/// Whether a regular expression names the end of a line, so that it has to see more than one.
fn names_a_line_end(sought: &str) -> bool {
    let mut characters = sought.chars();
    while let Some(character) = characters.next() {
        match character {
            '\n' => return true,
            '\\' if matches!(characters.next(), Some('n' | 'r' | 'W')) => return true,
            _ => {}
        }
    }
    false
}

impl Query {
    /// Nothing for an empty text and for a regular expression that is not one.
    #[must_use]
    pub fn new(sought: &str, options: Options) -> Option<Self> {
        if sought.is_empty() {
            return None;
        }
        let over_lines = if options.regex {
            names_a_line_end(sought)
        } else {
            sought.contains('\n')
        };
        let escaped;
        let source = if options.regex {
            sought
        } else {
            escaped = fancy_regex::escape(sought);
            &escaped
        };
        let flags = match (options.case, over_lines) {
            (true, false) => "",
            (true, true) => "(?m)",
            (false, false) => "(?i)",
            (false, true) => "(?im)",
        };
        Some(Self {
            pattern: Regex::new(&format!("{flags}{source}")).ok()?,
            over_lines,
            options,
        })
    }

    /// Give each match inside `scope` to `found`, with where its piece of text starts.
    fn each(
        &self,
        text: &str,
        scope: Range<usize>,
        mut found: impl FnMut(Range<usize>, &Captures<'_>) -> ControlFlow<()>,
    ) {
        let inside = &text[scope.clone()];
        let pieces: Box<dyn Iterator<Item = &str>> = if self.over_lines {
            Box::new(std::iter::once(inside))
        } else {
            Box::new(inside.split('\n'))
        };
        let mut start = scope.start;
        for piece in pieces {
            let searched = piece.strip_suffix('\r').unwrap_or(piece);
            for captures in self.pattern.captures_iter(searched) {
                // An expression that takes too long to try finds no more.
                let Ok(captures) = captures else { return };
                let Some(whole) = captures.get(0) else {
                    continue;
                };
                let range = whole.start()..whole.end();
                if self.options.word && !whole_word(searched, &range) {
                    continue;
                }
                let range = start + range.start..start + range.end;
                if found(range, &captures).is_break() {
                    return;
                }
            }
            start += piece.len() + 1;
        }
    }

    /// The first [`LIMIT`] matches inside `scope`.
    #[must_use]
    pub fn matches(&self, text: &str, scope: Range<usize>) -> Vec<Range<usize>> {
        let mut matches = Vec::new();
        self.each(text, scope, |range, _| {
            matches.push(range);
            if matches.len() < LIMIT {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        });
        matches
    }

    /// Every match inside `scope` with what is written in its place. `$1` and the like stand for groups only when a
    /// regular expression is sought.
    #[must_use]
    pub fn replacements(
        &self,
        text: &str,
        scope: Range<usize>,
        replacement: &str,
    ) -> Vec<(Range<usize>, String)> {
        let pattern = self.options.regex.then(|| pieces(replacement));
        let mut replacements = Vec::new();
        self.each(text, scope, |range, captures| {
            let written = pattern.as_ref().map_or_else(
                || replacement.to_owned(),
                |pieces| written(pieces, captures),
            );
            replacements.push((range, written));
            ControlFlow::Continue(())
        });
        replacements
    }
}

fn whole_word(line: &str, range: &Range<usize>) -> bool {
    let separator = |character: char| SEPARATORS.contains(character);
    let matched = &line[range.clone()];
    let left = line[..range.start].chars().next_back();
    let right = line[range.end..].chars().next();
    (left.is_none_or(separator) || matched.chars().next().is_some_and(separator))
        && (right.is_none_or(separator) || matched.chars().next_back().is_some_and(separator))
}

#[derive(Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    /// A group, with the changes of case that were asked for before it.
    Group(usize, Vec<char>),
}

/// The parts of the replacement of a regular expression: `$1`, `$&`, `$$`, `\n`, `\t`, `\\`, `\u`, `\l`, `\U`, `\L`.
fn pieces(replacement: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut cases = Vec::new();
    let mut characters = replacement.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => match characters.next() {
                // A backslash at the end stands for itself, as two do.
                Some('\\') | None => text.push('\\'),
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some(case @ ('u' | 'U' | 'l' | 'L')) => cases.push(case),
                Some(other) => text.extend(['\\', other]),
            },
            '$' => {
                let group = match characters.peek().copied() {
                    Some('$') => {
                        characters.next();
                        text.push('$');
                        continue;
                    }
                    Some('&' | '0') => {
                        characters.next();
                        0
                    }
                    Some(digit @ '1'..='9') => {
                        characters.next();
                        let mut group = digit as usize - '0' as usize;
                        if let Some(more) = characters.peek().and_then(|c| c.to_digit(10)) {
                            characters.next();
                            group = group * 10 + more as usize;
                        }
                        group
                    }
                    _ => {
                        text.push('$');
                        continue;
                    }
                };
                if !text.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut text)));
                }
                pieces.push(Piece::Group(group, std::mem::take(&mut cases)));
            }
            other => text.push(other),
        }
    }
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    pieces
}

/// What a group stands for. A number with more digits than there are groups is a group followed by digits.
fn group(captures: &Captures<'_>, mut number: usize) -> String {
    let mut after = String::new();
    while number > 0 {
        if number < captures.len() {
            let said = captures.get(number).map_or("", |group| group.as_str());
            return format!("{said}{after}");
        }
        after = format!("{}{after}", number % 10);
        number /= 10;
    }
    if after.is_empty() {
        captures
            .get(0)
            .map_or_else(String::new, |whole| whole.as_str().to_owned())
    } else {
        format!("${after}")
    }
}

fn written(pieces: &[Piece], captures: &Captures<'_>) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Group(number, cases) => {
                let mut cases = cases.iter().copied().peekable();
                for character in group(captures, *number).chars() {
                    match cases.peek().copied() {
                        Some('u' | 'U') => out.extend(character.to_uppercase()),
                        Some('l' | 'L') => out.extend(character.to_lowercase()),
                        _ => out.push(character),
                    }
                    // A small letter changes one character, a capital one all that follow.
                    if matches!(cases.peek(), Some('u' | 'l')) {
                        cases.next();
                    }
                }
            }
        }
    }
    out
}

/// The match that comes after what is selected, around the end to the first.
#[must_use]
pub fn after(matches: &[Range<usize>], selected: &Range<usize>) -> Option<usize> {
    let from = selected.end;
    matches
        .iter()
        .position(|found| found != selected && found.start >= from)
        .or_else(|| (!matches.is_empty()).then_some(0))
}

/// The match that comes before what is selected, around the start to the last.
#[must_use]
pub fn before(matches: &[Range<usize>], selected: &Range<usize>) -> Option<usize> {
    let to = selected.start;
    matches
        .iter()
        .rposition(|found| found != selected && found.end <= to)
        .or_else(|| matches.len().checked_sub(1))
}

/// The part that "Find in Selection" searches: what is selected, or its whole lines when it has more than one.
#[must_use]
pub fn scope(text: &str, selected: Range<usize>) -> Option<Range<usize>> {
    if selected.is_empty() {
        return None;
    }
    if !text[selected.clone()].contains('\n') {
        return Some(selected);
    }
    let start = text[..selected.start].rfind('\n').map_or(0, |at| at + 1);
    let end = if text[..selected.end].ends_with('\n') {
        // Nothing of the last line is selected.
        selected.end - 1
    } else {
        text[selected.end..]
            .find('\n')
            .map_or(text.len(), |at| selected.end + at)
    };
    Some(start..end)
}

/// Where a part of `old` is after it became `new` by one change.
#[must_use]
pub fn followed(part: &Range<usize>, old: &str, new: &str) -> Range<usize> {
    let (before, after) = (old.as_bytes(), new.as_bytes());
    let head = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let tail = before[head..]
        .iter()
        .rev()
        .zip(after[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (before.len() - tail, after.len() - tail);
    let moved = |at: usize| {
        if at <= head {
            at
        } else if at >= old_end {
            at - old_end + new_end
        } else {
            new_end
        }
    };
    let end = if part.end >= old_end && part.end >= head {
        // What is typed at its end is inside it.
        part.end - old_end + new_end
    } else {
        moved(part.end)
    };
    let mut start = moved(part.start).min(new.len());
    let mut end = end.min(new.len()).max(start);
    while !new.is_char_boundary(start) {
        start -= 1;
    }
    while !new.is_char_boundary(end) {
        end += 1;
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::{Options, Query, after, before, followed, scope};

    fn found<'a>(text: &'a str, sought: &str, options: Options) -> Vec<&'a str> {
        Query::new(sought, options).map_or_else(Vec::new, |query| {
            query
                .matches(text, 0..text.len())
                .into_iter()
                .map(|range| &text[range])
                .collect()
        })
    }

    const PLAIN: Options = Options {
        case: false,
        word: false,
        regex: false,
    };
    const REGEX: Options = Options {
        regex: true,
        ..PLAIN
    };

    #[test]
    fn a_text_is_sought_as_it_is_written_or_as_a_regular_expression() {
        let text = "a.b A.B axb\n";
        assert_eq!(found(text, "a.b", PLAIN), ["a.b", "A.B"]);
        assert_eq!(found(text, "a.b", REGEX), ["a.b", "A.B", "axb"]);
        let case = Options {
            case: true,
            ..PLAIN
        };
        assert_eq!(found(text, "a.b", case), ["a.b"]);
        assert_eq!(found(text, "a(", REGEX), [] as [&str; 0]);
        assert_eq!(found(text, "", PLAIN), [] as [&str; 0]);
        // Look-arounds and back-references, as Monaco's expressions have them.
        assert_eq!(found("aa ab", r"(\w)\1", REGEX), ["aa"]);
        assert_eq!(found("ab ac", r"a(?=c)", REGEX).len(), 1);
    }

    #[test]
    fn each_line_is_searched_by_itself_unless_the_expression_names_its_end() {
        let text = "one two\nthree\r\nfour";
        assert_eq!(found(text, r"^\w+", REGEX), ["one", "three", "four"]);
        assert_eq!(found(text, r"\w+$", REGEX), ["two", "three", "four"]);
        assert_eq!(found(text, r"two\s+three", REGEX), [] as [&str; 0]);
        assert_eq!(found(text, r"two\nthree", REGEX), ["two\nthree"]);
    }

    #[test]
    fn a_whole_word_ends_at_a_separator() {
        let word = Options {
            word: true,
            ..PLAIN
        };
        let text = "cat concat cat_2 (cat) cat.";
        assert_eq!(found(text, "cat", word).len(), 3);
    }

    #[test]
    fn matches_stay_inside_the_part_that_is_searched() {
        let text = "aa\naa aa\naa";
        let query = Query::new("aa", PLAIN).expect("query");
        assert_eq!(query.matches(text, 3..8), [3..5, 6..8]);
        // Lines that are selected in part are searched whole.
        assert_eq!(scope(text, 4..10), Some(3..11));
        assert_eq!(scope(text, 1..3), Some(0..2));
        assert_eq!(scope(text, 4..5), Some(4..5));
        assert_eq!(scope(text, 4..4), None);
    }

    #[test]
    fn groups_stand_in_the_replacement_of_an_expression_only() {
        let text = "john smith";
        let replaced = |sought: &str, with: &str, options| {
            Query::new(sought, options)
                .expect("query")
                .replacements(text, 0..text.len(), with)
                .into_iter()
                .map(|(_, written)| written)
                .collect::<Vec<_>>()
        };
        let names = r"(\w+) (\w+)";
        assert_eq!(replaced(names, r"$2, $1", REGEX), ["smith, john"]);
        assert_eq!(replaced(names, r"\u$1 \U$2", REGEX), ["John SMITH"]);
        assert_eq!(
            replaced(names, r"$$ $& $0 $5 $10", REGEX),
            ["$ john smith john smith $5 john0"]
        );
        assert_eq!(replaced(names, r"a\nb\tc\\", REGEX), ["a\nb\tc\\"]);
        assert_eq!(replaced("john", r"$1\n", PLAIN), [r"$1\n"]);
    }

    #[test]
    fn stepping_goes_around_the_ends() {
        let matches = [0..2, 4..6, 8..10];
        assert_eq!(after(&matches, &(0..2)), Some(1));
        assert_eq!(after(&matches, &(8..10)), Some(0));
        assert_eq!(after(&matches, &(3..3)), Some(1));
        assert_eq!(before(&matches, &(4..6)), Some(0));
        assert_eq!(before(&matches, &(0..2)), Some(2));
        assert_eq!(after(&[], &(0..0)), None);
        assert_eq!(before(&[], &(0..0)), None);
    }

    #[test]
    fn the_searched_part_follows_what_is_typed() {
        let old = "ab cd ef";
        assert_eq!(followed(&(3..5), old, "xab cd ef"), 4..6);
        assert_eq!(followed(&(3..5), old, "ab cXd ef"), 3..6);
        assert_eq!(followed(&(3..5), old, "ab cdX ef"), 3..6);
        assert_eq!(followed(&(3..5), old, "ab cd efX"), 3..5);
        assert_eq!(followed(&(3..5), old, "ab ef"), 3..3);
    }
}
