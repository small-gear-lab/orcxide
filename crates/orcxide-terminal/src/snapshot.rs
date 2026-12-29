//! What is on the screen at one moment.

use std::ops::RangeInclusive;

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell as Grid, Flags};
use alacritty_terminal::vte::ansi::CursorShape;

use crate::layers;
use crate::palette::{self, Palette, Rgb};
use crate::placeholders::{self, Placeholder};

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
    /// Which row of the picture it is, and the column of the screen where the picture starts, which is left of the
    /// screen where the cells that stand for it were moved there.
    pub line: u16,
    pub start: i32,
    /// Below the text when negative; the greater is on top.
    pub z: i32,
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

/// Add a cell to what the cell left of it showed of the same, or start anew.
fn add_cell(slices: &mut Vec<Slice>, new: Slice) {
    let same = slices
        .iter_mut()
        .rev()
        .take_while(|old| old.row == new.row)
        .find(|old| {
            (old.id, old.line, old.start, old.column + old.width)
                == (new.id, new.line, new.start, new.column)
        });
    match same {
        Some(old) => old.width += 1,
        None => slices.push(new),
    }
}

/// Note that the cell at `at` shows pictures, when its link says so.
fn add_slices(slices: &mut Vec<Slice>, (row, column): (u16, u16), uri: &str) {
    for layer in layers::read(uri) {
        add_cell(
            slices,
            Slice {
                id: layer.id,
                row,
                column,
                width: 1,
                line: layer.line,
                start: i32::from(layer.start),
                z: layer.z.unwrap_or(0),
            },
        );
    }
}

/// What a picture and a placement stand for: the number of the picture here, and the columns and rows of its box.
pub type Boxes<'a> = dyn Fn(u32, u32) -> Option<(u32, u16, u16)> + 'a;

/// Note the part of a box that the cell at `at` stands for, when it is a placeholder.
fn add_box(
    slices: &mut Vec<Slice>,
    previous: &mut Option<Placeholder>,
    at: (u16, u16),
    cell: &Grid,
    boxes: &Boxes<'_>,
) {
    if cell.c != placeholders::CHARACTER {
        return;
    }
    let marks = cell.zerowidth().unwrap_or_default();
    let read = Placeholder::read(at, marks, cell.fg, cell.underline_color());
    let Some(mut said) = read else {
        *previous = None;
        return;
    };
    said.follow(previous.as_ref());
    *previous = Some(said);
    let (line, column) = said.tile();
    if let Some((id, columns, rows)) = boxes(said.image(), said.placement)
        && line < rows
        && column < columns
    {
        add_cell(
            slices,
            Slice {
                id,
                row: at.0,
                column: at.1,
                width: 1,
                line,
                start: i32::from(at.1) - i32::from(column),
                z: 0,
            },
        );
    }
}

impl Snapshot {
    pub(crate) fn of<T: EventListener>(
        term: &Term<T>,
        palette: &Palette,
        matches: &[RangeInclusive<Point>],
        boxes: &Boxes<'_>,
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
        let mut previous: Option<Placeholder> = None;
        let cells = content
            .display_iter
            .inspect(|c| {
                let Some(at) = position(c.point.line.0, c.point.column.0) else {
                    return;
                };
                if let Some(link) = c.hyperlink() {
                    add_slices(&mut pictures, at, link.uri());
                }
                add_box(&mut pictures, &mut previous, at, c.cell, boxes);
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
                // The cells that stand for a picture are never drawn as characters.
                let blank = matches!(c.c, ' ' | '\t' | placeholders::CHARACTER)
                    || c.flags.contains(Flags::HIDDEN);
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
