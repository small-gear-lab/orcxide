//! What is on the screen at one moment.

use std::ops::RangeInclusive;

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::CursorShape;

use crate::graphics::SCHEME;
use crate::palette::{self, Palette, Rgb};

/// How a cell takes part in what is searched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// The match that is selected.
    Current,
    Other,
}

/// The shape of the cursor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Block,
    Bar,
    Underline,
}

/// A cell of the screen that has something to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
// Each is an independent attribute of the character.
#[allow(clippy::struct_excessive_bools)]
pub struct Cell {
    pub row: u16,
    pub column: u16,
    /// The character with the combining characters that follow it.
    pub text: String,
    /// Takes two columns.
    pub wide: bool,
    pub foreground: Rgb,
    pub background: Rgb,
    pub bold: bool,
    /// SGR 2: drawn faint.
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub selected: bool,
    pub found: Option<Match>,
}

/// The part of one row of a picture that is on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    pub id: u32,
    /// Where it is on the screen.
    pub row: u16,
    pub column: u16,
    pub width: u16,
    /// Which row of the picture it is, and the column of the screen where the picture starts.
    pub line: u16,
    pub start: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The second column of a wide character has no cell of its own.
    pub cells: Vec<Cell>,
    pub pictures: Vec<Slice>,
    /// Row and column, unless the cursor is hidden or scrolled out of sight.
    pub cursor: Option<(u16, u16)>,
    pub shape: Cursor,
    pub blinks: bool,
    /// How many lines there are above the screen.
    pub history: usize,
    /// How many lines the view is above the newest one.
    pub offset: usize,
}

/// Note that the cell at `at` shows a picture, when its link says so.
fn add_slice(slices: &mut Vec<Slice>, (row, column): (u16, u16), uri: &str) {
    let Some(said) = uri.strip_prefix(SCHEME) else {
        return;
    };
    let mut parts = said.split('/');
    let mut next = || parts.next().and_then(|part| part.parse::<u32>().ok());
    let (Some(id), Some(line), Some(start)) = (next(), next(), next()) else {
        return;
    };
    let (Ok(line), Ok(start)) = (u16::try_from(line), u16::try_from(start)) else {
        return;
    };
    match slices.last_mut() {
        Some(last)
            if (last.id, last.row, last.line, last.column + last.width)
                == (id, row, line, column) =>
        {
            last.width += 1;
        }
        _ => slices.push(Slice {
            id,
            row,
            column,
            width: 1,
            line,
            start,
        }),
    }
}

impl Snapshot {
    pub(crate) fn of<T: EventListener>(
        term: &Term<T>,
        palette: &Palette,
        matches: &[RangeInclusive<Point>],
    ) -> Self {
        let content = term.renderable_content();
        let offset = i32::try_from(content.display_offset).unwrap_or(i32::MAX);
        let position = |line: i32, column: usize| {
            Some((
                u16::try_from(line.saturating_add(offset)).ok()?,
                u16::try_from(column).ok()?,
            ))
        };

        let cursor = (content.mode.contains(TermMode::SHOW_CURSOR)
            && content.cursor.shape != CursorShape::Hidden)
            .then(|| position(content.cursor.point.line.0, content.cursor.point.column.0))
            .flatten();

        let mut pictures = Vec::new();
        let cells = content
            .display_iter
            .inspect(|c| {
                if let Some(at) = position(c.point.line.0, c.point.column.0)
                    && let Some(link) = c.hyperlink()
                {
                    add_slice(&mut pictures, at, link.uri());
                }
            })
            .filter(|c| {
                !c.flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            })
            .filter_map(|c| {
                let (row, column) = position(c.point.line.0, c.point.column.0)?;
                let (mut ink, mut paper) = (c.fg, c.bg);
                if c.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut ink, &mut paper);
                }
                if palette.bold_is_bright && c.flags.contains(Flags::BOLD) {
                    ink = palette::brightened(ink);
                }
                let foreground = palette::resolve(ink, content.colors, palette);
                let background = palette::resolve(paper, content.colors, palette);
                let underline = c.flags.intersects(Flags::ALL_UNDERLINES);
                let strikeout = c.flags.contains(Flags::STRIKEOUT);
                let selected = content.selection.is_some_and(|s| s.contains(c.point));
                let found = matches.iter().find(|m| m.contains(&c.point)).map(|m| {
                    let current = content
                        .selection
                        .is_some_and(|s| s.start == *m.start() && s.end == *m.end());
                    if current {
                        Match::Current
                    } else {
                        Match::Other
                    }
                });
                let blank = c.c == ' ' || c.c == '\t' || c.flags.contains(Flags::HIDDEN);
                if blank
                    && background == palette.background()
                    && !underline
                    && !strikeout
                    && !selected
                    && found.is_none()
                {
                    return None;
                }
                let mut text = String::from(if blank { ' ' } else { c.c });
                if !blank {
                    text.extend(c.zerowidth().into_iter().flatten());
                }
                Some(Cell {
                    row,
                    column,
                    text,
                    wide: c.flags.contains(Flags::WIDE_CHAR),
                    foreground,
                    background,
                    bold: c.flags.contains(Flags::BOLD),
                    dim: c.flags.contains(Flags::DIM),
                    italic: c.flags.contains(Flags::ITALIC),
                    underline,
                    strikeout,
                    selected,
                    found,
                })
            })
            .collect();

        Self {
            pictures,
            cells,
            cursor,
            shape: match term.cursor_style().shape {
                CursorShape::Beam => Cursor::Bar,
                CursorShape::Underline => Cursor::Underline,
                // A program cannot ask for the others.
                _ => Cursor::Block,
            },
            blinks: term.cursor_style().blinking,
            history: term.grid().history_size(),
            offset: content.display_offset,
        }
    }

    /// The text of one row, without the trailing blanks.
    #[must_use]
    pub fn row_text(&self, row: u16) -> String {
        let mut text = String::new();
        let mut next = 0;
        for cell in self.cells.iter().filter(|c| c.row == row) {
            text.extend(std::iter::repeat_n(' ', usize::from(cell.column - next)));
            text.push_str(&cell.text);
            next = cell.column + if cell.wide { 2 } else { 1 };
        }
        text.trim_end().to_owned()
    }
}
