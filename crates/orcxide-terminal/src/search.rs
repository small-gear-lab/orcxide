//! Finding text and links in the screen and its history.

use std::ops::Range;

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::RegexSearch;

use crate::links::Target;

/// Which way a search goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Towards {
    Older,
    Newer,
}

pub fn select_next<T: EventListener>(term: &mut Term<T>, text: &str, towards: Towards) -> bool {
    if text.is_empty() {
        return false;
    }
    let Ok(mut regex) = RegexSearch::new(&literal(text)) else {
        return false;
    };
    let selected = term.selection.as_ref().and_then(|s| s.to_range(term));
    let (origin, direction, side) = match towards {
        Towards::Older => {
            let origin = selected.map_or_else(
                || Point::new(term.bottommost_line(), term.last_column()),
                |range| range.start.sub(term, Boundary::None, 1),
            );
            (origin, Direction::Left, Side::Left)
        }
        Towards::Newer => {
            let origin = selected.map_or_else(
                || Point::new(term.topmost_line(), Column(0)),
                |range| range.end.add(term, Boundary::None, 1),
            );
            (origin, Direction::Right, Side::Left)
        }
    };
    let Some(found) = term.search_next(&mut regex, origin, direction, side, None) else {
        return false;
    };
    let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
    selection.update(*found.end(), Side::Right);
    term.selection = Some(selection);
    term.scroll_to_point(*found.start());
    true
}

/// The pattern that matches the text and nothing else.
fn literal(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len());
    for character in text.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(character) {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern
}

/// What is at a cell, and the cells that show it, by line of the grid and column.
pub fn links_at<T>(term: &Term<T>, point: Point) -> Vec<(Vec<Point>, Target)> {
    let grid = term.grid();
    if let Some(link) = grid[point].hyperlink() {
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
        assert_eq!(literal("a.b(c)"), r"a\.b\(c\)");
    }
}
