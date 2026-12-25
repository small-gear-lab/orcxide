//! Which lines of two texts differ, and the blank rows that start the equal lines level.

use std::ops::Range;

use similar::{DiffOp, TextDiff};

/// Blank rows above a zero-based line; the number of lines of the text stands for below the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub line: usize,
    pub rows: usize,
}

/// One side of the two.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Side {
    pub changed: Vec<Range<usize>>,
    pub gaps: Vec<Gap>,
}

/// The sides of the old and the new text, where each line takes one row.
#[must_use]
pub fn side_by_side(old: &str, new: &str) -> (Side, Side) {
    let (mut left, mut right) = (Side::default(), Side::default());
    for op in TextDiff::from_lines(old, new).ops() {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (was, is) = (op.old_range(), op.new_range());
        let rows = was.len().abs_diff(is.len());
        if rows > 0 {
            let (side, short) = if was.len() < is.len() {
                (&mut left, &was)
            } else {
                (&mut right, &is)
            };
            side.gaps.push(Gap {
                line: short.end,
                rows,
            });
        }
        if !was.is_empty() {
            left.changed.push(was);
        }
        if !is.is_empty() {
            right.changed.push(is);
        }
    }
    (left, right)
}

#[cfg(test)]
mod tests {
    use super::{Gap, side_by_side};

    #[test]
    fn equal_lines_start_level() {
        let (left, right) = side_by_side("a\nb\nc\n", "a\nB\nB2\nc\nd\n");
        assert_eq!(left.changed.as_slice(), std::slice::from_ref(&(1..2)));
        assert_eq!(right.changed, [1..3, 4..5]);
        assert_eq!(
            left.gaps,
            [Gap { line: 2, rows: 1 }, Gap { line: 3, rows: 1 }]
        );
        assert_eq!(right.gaps, []);
        let (left, right) = side_by_side("a\nb\n", "b\n");
        assert_eq!(
            (left.changed.len(), right.gaps[0]),
            (1, Gap { line: 0, rows: 1 })
        );
    }
}
