//! Finding text and links in the screen and its history.

use std::borrow::Cow;
use std::ops::{Range, RangeInclusive};

use crate::graphics::SCHEME;
use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use regex::{Regex, RegexBuilder};

use crate::links::Target;

/// The first and the last cell of a match.
type Match = RangeInclusive<Point>;

/// Which way a search goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Towards {
    Older,
    Newer,
    /// The match that begins where the selection does, or else the next newer one: for a text that is being typed.
    Here,
}

/// What is looked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case_sensitive: bool,
    /// The text is a regular expression.
    pub regex: bool,
}

impl Query {
    /// The query ready to search with.
    ///
    /// # Errors
    ///
    /// When there is nothing to look for, or the expression is not valid.
    pub(crate) fn compile(&self) -> Result<Regex, BadPattern> {
        if self.text.is_empty() {
            return Err(BadPattern);
        }
        let pattern = if self.regex {
            Cow::from(&self.text)
        } else {
            regex::escape(&self.text).into()
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .build()
            .map_err(|_| BadPattern)
    }
}

/// The text is not a regular expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadPattern;

/// No more matches than this are counted, as in Orca.
pub const MOST: usize = 1000;

/// How many places match, and which of them is selected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    /// At most [`MOST`].
    pub count: usize,
    /// From the oldest, starting at 0; absent when none of those counted is selected.
    pub current: Option<usize>,
}

/// Whether a line goes on on the next one.
fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    term.grid()[line][term.last_column()]
        .flags
        .contains(Flags::WRAPLINE)
}

/// The matches in the lines from `first` to `last`, the oldest first. A line that wraps is one line, without the blanks
/// at its end, so that `^` and `$` are its ends.
fn matches<T>(term: &Term<T>, regex: &Regex, first: Line, last: Line) -> Vec<Match> {
    let mut found = Vec::new();
    let mut text = String::new();
    // Where each character of the text begins and ends on the grid, by the byte it starts at.
    let mut places: Vec<(usize, Point, Point)> = Vec::new();
    let mut line = first;
    while line <= last {
        for column in 0..term.columns() {
            let cell = &term.grid()[line][Column(column)];
            let here = Point::new(line, Column(column));
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                // The right half of a wide character belongs to it.
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                    && let Some(before) = places.last_mut()
                {
                    before.2 = here;
                }
                continue;
            }
            places.push((text.len(), here, here));
            text.push(if cell.c == '\t' { ' ' } else { cell.c });
        }
        if line < last && wraps(term, line) {
            line += 1;
            continue;
        }
        let place = |byte: usize| places.partition_point(|&(at, ..)| at <= byte) - 1;
        found.extend(
            regex
                .find_iter(text.trim_end_matches(' '))
                .filter(|m| !m.is_empty())
                .map(|m| places[place(m.start())].1..=places[place(m.end() - 1)].2),
        );
        text.clear();
        places.clear();
        line += 1;
    }
    found
}

fn all<T>(term: &Term<T>, regex: &Regex) -> Vec<Match> {
    matches(term, regex, term.topmost_line(), term.bottommost_line())
}

/// Count the matches of the screen and the history.
pub fn count<T: EventListener>(term: &Term<T>, regex: &Regex) -> Found {
    let selected = term.selection.as_ref().and_then(|s| s.to_range(term));
    let mut found = all(term, regex);
    found.truncate(MOST);
    Found {
        count: found.len(),
        current: selected.and_then(|s| {
            found
                .iter()
                .position(|m| s.start == *m.start() && s.end == *m.end())
        }),
    }
}

/// The matches that reach the lines that are seen.
pub fn visible<T>(term: &Term<T>, regex: &Regex) -> Vec<Match> {
    // A match may begin above the view and end below it, on a line that wraps; not without end.
    const BEYOND: i32 = 100;
    let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
    let rows = i32::try_from(term.screen_lines()).unwrap_or(i32::MAX);
    let top = Line(offset.saturating_neg());
    let bottom = Line(rows - 1 - offset);
    let mut first = top;
    while first > term.topmost_line() && first.0 > top.0 - BEYOND && wraps(term, first - 1) {
        first -= 1;
    }
    let mut last = bottom;
    while last < term.bottommost_line() && last.0 < bottom.0 + BEYOND && wraps(term, last) {
        last += 1;
    }
    matches(term, regex, first, last)
}

/// Select a match, and bring it into view. The search goes on from what is selected, and around the ends; without a
/// selection it starts at the oldest line.
pub fn select_next<T: EventListener>(term: &mut Term<T>, regex: &Regex, towards: Towards) -> bool {
    let selected = term.selection.as_ref().and_then(|s| s.to_range(term));
    let found = all(term, regex);
    let next = match towards {
        Towards::Older => found
            .iter()
            .rev()
            .find(|m| selected.is_none_or(|s| *m.start() < s.start))
            .or_else(|| found.last()),
        Towards::Newer => found
            .iter()
            .find(|m| selected.is_none_or(|s| *m.start() > s.end))
            .or_else(|| found.first()),
        Towards::Here => found
            .iter()
            .find(|m| selected.is_none_or(|s| *m.start() >= s.start))
            .or_else(|| found.first()),
    };
    let Some(next) = next else {
        term.selection = None;
        return false;
    };
    let mut selection = Selection::new(SelectionType::Simple, *next.start(), Side::Left);
    selection.update(*next.end(), Side::Right);
    term.selection = Some(selection);
    term.scroll_to_point(*next.start());
    true
}

/// What is at a cell, and the cells that show it, by line of the grid and column.
pub fn links_at<T>(term: &Term<T>, point: Point) -> Vec<(Vec<Point>, Target)> {
    let grid = term.grid();
    // The cells of a picture have a link of their own, which leads nowhere.
    let marked = grid[point].hyperlink();
    if let Some(link) = marked.filter(|marked| !marked.uri().starts_with(SCHEME)) {
        let cells = hyperlink_cells(term, point, link.uri());
        let address = Target::Address(link.uri().to_owned());
        return crate::links::file_address(link.uri())
            .into_iter()
            .chain([address])
            .map(|target| (cells.clone(), target))
            .collect();
    }

    // The line as the program wrote it: a link may wrap over several rows.
    let wraps = |line: Line| {
        grid[line][term.last_column()]
            .flags
            .contains(Flags::WRAPLINE)
    };
    let mut first = point.line;
    while first > term.topmost_line() && wraps(first - 1) {
        first -= 1;
    }
    let mut characters = Vec::new();
    let mut places: Vec<(usize, Point)> = Vec::new();
    let mut clicked = None;
    let mut line = first;
    loop {
        for column in 0..term.columns() {
            let cell = &grid[line][Column(column)];
            let spacer = cell.flags.intersects(Flags::WIDE_CHAR_SPACER);
            if !spacer {
                characters.push(cell.c);
            }
            // The right half of a wide character belongs to the one before.
            let Some(at) = characters.len().checked_sub(1) else {
                continue;
            };
            let here = Point::new(line, Column(column));
            if here == point {
                clicked = Some(at);
            }
            places.push((at, here));
        }
        if line >= term.bottommost_line() || !wraps(line) {
            break;
        }
        line += 1;
    }
    let Some(clicked) = clicked else {
        return Vec::new();
    };
    crate::links::readings(&characters, clicked)
        .into_iter()
        .map(|(range, target)| {
            let cells = places
                .iter()
                .filter(|(at, _)| range.contains(at))
                .map(|&(_, place)| place)
                .collect();
            (cells, target)
        })
        .collect()
}

/// The cells around `point` that lead to the same place.
fn hyperlink_cells<T>(term: &Term<T>, point: Point, uri: &str) -> Vec<Point> {
    let grid = term.grid();
    let same = |column: usize| {
        grid[point.line][Column(column)]
            .hyperlink()
            .is_some_and(|link| link.uri() == uri)
    };
    let start = (0..point.column.0).rev().take_while(|&c| same(c)).last();
    let end = (point.column.0..term.columns()).take_while(|&c| same(c));
    (start.unwrap_or(point.column.0)..=end.last().unwrap_or(point.column.0))
        .map(|column| Point::new(point.line, Column(column)))
        .collect()
}

/// The web address that covers the character at `index`.
pub fn address_range(characters: &[char], index: usize) -> Option<Range<usize>> {
    // Addresses are ASCII here: anything else, such as Japanese punctuation, ends them.
    let part = |c: &char| c.is_ascii_graphic() && !"<>\"'`{}|\\^".contains(*c);
    if !characters.get(index).is_some_and(part) {
        return None;
    }
    let start = characters[..index]
        .iter()
        .rposition(|c| !part(c))
        .map_or(0, |i| i + 1);
    let end = characters[index..]
        .iter()
        .position(|c| !part(c))
        .map_or(characters.len(), |i| index + i);
    let word: String = characters[start..end].iter().collect();
    let begins = ["https://", "http://", "file://"]
        .iter()
        .filter_map(|scheme| word.find(scheme))
        .min()?;
    let mut address = &word[begins..];
    // The punctuation of the sentence around the address is not part of it.
    loop {
        let unbalanced =
            |open, close| address.matches(close).count() > address.matches(open).count();
        let drop = match address.chars().next_back() {
            Some('.' | ',' | ';' | ':' | '!' | '?') => true,
            Some(')') => unbalanced('(', ')'),
            Some(']') => unbalanced('[', ']'),
            _ => false,
        };
        if !drop {
            break;
        }
        address = &address[..address.len() - 1];
    }
    // An address is ASCII, so its bytes are its characters.
    let range = start + begins..start + begins + address.len();
    range.contains(&index).then_some(range)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn around(text: &str, at: &str) -> Option<String> {
        let characters: Vec<char> = text.chars().collect();
        let index = text[..text.find(at).expect("present")].chars().count();
        address_range(&characters, index).map(|range| characters[range].iter().collect())
    }

    #[test]
    fn an_address_is_taken_without_the_punctuation_around_it() {
        let found = Some("https://e.com/a_(b)".to_owned());
        assert_eq!(around("see (https://e.com/a_(b)).", "e.com"), found);
        assert_eq!(around("詳しくはhttps://e.com/a_(b)。", "e.com"), found);
        assert_eq!(around("see https://e.com.", "see"), None);
        assert_eq!(around("plain.text", "text"), None);
    }

    #[test]
    fn what_is_searched_is_not_a_pattern() {
        let query = Query {
            text: "a.b(c)".to_owned(),
            ..Query::default()
        };
        let regex = query.compile().expect("compiled");
        assert!(regex.is_match("A.B(C)") && !regex.is_match("axb(c)"));
    }
}
