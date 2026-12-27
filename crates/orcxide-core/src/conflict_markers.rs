// Finding the parts between the markers follows Orca (https://github.com/stablyai/orca), commit 482c3f76:
// src/renderer/src/components/editor/monaco/monaco-conflict-decorations.ts.
// Copyright (c) 2026 Lovecast Inc., MIT license: see licenses/orca-MIT.txt.

//! The conflicts git leaves in a file, between `<<<<<<<` and `>>>>>>>`.

/// One conflict, by the zero-based lines its markers stand on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conflict {
    pub start: usize,
    /// Where the common ancestor starts, in the `diff3` style.
    pub base: Option<usize>,
    pub separator: usize,
    pub end: usize,
}

struct Open {
    size: usize,
    start: usize,
    base: Option<usize>,
    separator: Option<usize>,
}

fn run(line: &str, marker: char) -> usize {
    line.chars().take_while(|&c| c == marker).count()
}

/// The conflicts of `text`, from the top.
#[must_use]
pub fn conflicts(text: &str) -> Vec<Conflict> {
    let mut found = Vec::new();
    let mut open: Option<Open> = None;
    for (number, line) in text.lines().enumerate() {
        // Git widens the markers for some paths and for nested merges; wider runs inside a conflict are its content.
        let opening = run(line, '<');
        if opening >= 7 && open.as_ref().is_none_or(|open| opening <= open.size) {
            open = Some(Open {
                size: opening,
                start: number,
                base: None,
                separator: None,
            });
            continue;
        }
        let Some(inside) = &mut open else {
            continue;
        };
        if run(line, '|') == inside.size {
            inside.base = Some(number);
        } else if line.len() == inside.size && run(line, '=') == inside.size {
            inside.separator = Some(number);
        } else if run(line, '>') == inside.size {
            if let Some(separator) = inside.separator {
                found.push(Conflict {
                    start: inside.start,
                    base: inside.base,
                    separator,
                    end: number,
                });
            }
            open = None;
        }
    }
    found
}

/// The conflict the cursor on `line` stands for: the one it is in or before, or the last one.
#[must_use]
pub fn at_line(conflicts: &[Conflict], line: usize) -> Option<usize> {
    let ahead = conflicts.iter().position(|conflict| line <= conflict.end);
    ahead.or_else(|| conflicts.len().checked_sub(1))
}

/// The conflict after or before the cursor on `line`, going around at the ends.
#[must_use]
pub fn neighbour(conflicts: &[Conflict], line: usize, forward: bool) -> Option<usize> {
    if forward {
        let next = conflicts.iter().position(|conflict| conflict.start > line);
        next.or_else(|| (!conflicts.is_empty()).then_some(0))
    } else {
        let previous = conflicts.iter().rposition(|conflict| conflict.end < line);
        previous.or_else(|| conflicts.len().checked_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::{at_line, conflicts, neighbour};

    const TEXT: &str = "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> other\nb\n\
<<<<<<< HEAD\n1\n||||||| base\n0\n=======\n2\n>>>>>>> other\n";

    #[test]
    fn conflicts_are_found() {
        let found = conflicts(TEXT);
        assert_eq!(
            (found.len(), found[0].base, found[1].base),
            (2, None, Some(9))
        );
    }

    #[test]
    fn markers_that_are_no_conflict_are_left_alone() {
        assert_eq!(conflicts("<<<<<<< a\nx\n>>>>>>> b\n"), []);
        assert_eq!(conflicts("=======\n<<<<<< a\n=======\n>>>>>> b\n"), []);
        let inner = "<<<<<<< a\n<<<<<<<<< wide\n=========\n=======\n>>>>>>> b\n";
        assert_eq!(conflicts(inner).len(), 1);
    }

    #[test]
    fn the_cursor_goes_around() {
        let found = conflicts(TEXT);
        assert_eq!(
            (at_line(&found, 0), at_line(&found, 6), at_line(&found, 99)),
            (Some(0), Some(1), Some(1))
        );
        assert_eq!(
            (neighbour(&found, 1, true), neighbour(&found, 7, true)),
            (Some(1), Some(0))
        );
        assert_eq!(
            (neighbour(&found, 7, false), neighbour(&found, 1, false)),
            (Some(0), Some(1))
        );
        assert_eq!(neighbour(&[], 0, true), None);
    }
}
