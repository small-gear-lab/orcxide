//! Where on the screen a selection is made.

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::SelectionType;

/// A place on the screen as it is shown, scrolled or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub row: u16,
    pub column: u16,
    /// In the right half of the cell, so that a selection takes in the cell it starts or ends on.
    pub right_half: bool,
}

impl Position {
    /// The point in the grid, where lines of the history are negative.
    pub(crate) fn in_grid<T>(self, term: &Term<T>) -> (Point, Side) {
        let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
        let row = usize::from(self.row).min(term.screen_lines().saturating_sub(1));
        let column = usize::from(self.column).min(term.columns().saturating_sub(1));
        let line = i32::try_from(row).unwrap_or(0) - offset;
        let side = if self.right_half {
            Side::Right
        } else {
            Side::Left
        };
        (Point::new(Line(line), Column(column)), side)
    }
}

/// What a drag selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Characters,
    Words,
    Lines,
}

impl From<SelectionKind> for SelectionType {
    fn from(kind: SelectionKind) -> Self {
        match kind {
            SelectionKind::Characters => Self::Simple,
            SelectionKind::Words => Self::Semantic,
            SelectionKind::Lines => Self::Lines,
        }
    }
}
