// The actions on the rows and columns of a table, and what Tab does in one, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/editor/rich-markdown/tables/RichMarkdownTableControls.tsx
//   src/renderer/src/components/editor/rich-markdown/tables/rich-markdown-table-actions.ts
//   src/renderer/src/components/editor/rich-markdown/tables/rich-markdown-table-tab.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A table of Markdown, changed in its source: only the lines and cells that the action is about are touched.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    RowAbove,
    RowBelow,
    DeleteRow,
    ColumnLeft,
    ColumnRight,
    DeleteColumn,
    Delete,
    NextCell,
    PreviousCell,
}

/// A line of a table: what is before its first `|`, what is between them, and what closes it.
struct Line {
    indent: String,
    cells: Vec<String>,
    /// The last `|` and what follows it; none for a line that ends in a cell.
    end: Option<String>,
}

impl Line {
    /// Where the `|` of `text` are that no backslash escapes.
    fn pipes(text: &str) -> impl Iterator<Item = usize> + '_ {
        let mut escaped = false;
        text.char_indices().filter_map(move |(at, c)| {
            let pipe = c == '|' && !escaped;
            escaped = c == '\\' && !escaped;
            pipe.then_some(at)
        })
    }

    fn read(line: &str) -> Option<Self> {
        let body = line.trim_start();
        let indent = line[..line.len() - body.len()].to_owned();
        let mut from = 1;
        let mut cells = Vec::new();
        if !body.starts_with('|') {
            return None;
        }
        for at in Self::pipes(body).skip(1) {
            cells.push(body[from..at].to_owned());
            from = at + 1;
        }
        let rest = &body[from..];
        let end = if rest.trim().is_empty() && !cells.is_empty() {
            Some(format!("|{rest}"))
        } else {
            cells.push(rest.to_owned());
            None
        };
        Some(Self { indent, cells, end })
    }

    fn write(&self) -> String {
        let end = self.end.as_deref().unwrap_or_default();
        format!("{}|{}{end}", self.indent, self.cells.join("|"))
    }

    /// Where what cell `at` says is in the written line; for an empty one, the place to type at.
    fn said(&self, at: usize) -> Range<usize> {
        let at = at.min(self.cells.len().saturating_sub(1));
        let before: usize = self.cells.iter().take(at).map(|c| c.len() + 1).sum();
        let start = self.indent.len() + 1 + before;
        let cell = self.cells.get(at).map_or("", String::as_str);
        let words = cell.trim();
        let lead = if words.is_empty() {
            usize::from(cell.starts_with(' '))
        } else {
            cell.len() - cell.trim_start().len()
        };
        start + lead..start + lead + words.len()
    }

    /// Put an empty cell of a row, or one of the line under the header, so that it is column `at`.
    fn insert(&mut self, at: usize, delimiter: bool) {
        while self.cells.len() < at {
            self.cells.push("  ".to_owned());
        }
        let cell = if delimiter { " --- " } else { "  " };
        self.cells.insert(at, cell.to_owned());
        // A line that ended in a cell ends in one still, which has to be seen.
        if self.end.is_none() && self.cells.last().is_some_and(|c| c.trim().is_empty()) {
            self.end = Some("|".to_owned());
        }
    }
}

/// `text` after `action` at what is selected, with what is then selected; none where it does nothing.
///
/// The first line is the header and the second the one under it, which stand together as the first row.
pub(super) fn act(
    action: Action,
    text: &str,
    selected: &Range<usize>,
) -> Option<(String, Range<usize>)> {
    let body = text.trim_end_matches('\n');
    let mut lines = body
        .split('\n')
        .map(Line::read)
        .collect::<Option<Vec<_>>>()?;
    if lines.len() < 2 {
        return None;
    }
    let before = &text[..selected.start.min(body.len())];
    let mut line = before.matches('\n').count();
    let in_line = &before[before.rfind('\n').map_or(0, |at| at + 1)..];
    let width = lines[0].cells.len();
    let mut column = Line::pipes(in_line)
        .count()
        .saturating_sub(1)
        .min(width.saturating_sub(1));
    let header = line < 2;
    // Whether the cursor goes into a cell, or its words are selected.
    let mut select = false;
    let blank = |indent: &str| Line {
        indent: indent.to_owned(),
        cells: vec!["  ".to_owned(); width],
        end: Some("|".to_owned()),
    };
    match action {
        Action::RowAbove => {
            if header {
                return None;
            }
            let row = blank(&lines[line].indent);
            lines.insert(line, row);
        }
        Action::RowBelow => {
            line = line.max(1) + 1;
            let row = blank(&lines[0].indent);
            lines.insert(line, row);
        }
        Action::DeleteRow => {
            if header {
                return None;
            }
            lines.remove(line);
            line = line.min(lines.len() - 1);
            if line == 1 {
                line = 0;
            }
        }
        Action::ColumnLeft | Action::ColumnRight => {
            column += usize::from(action == Action::ColumnRight);
            for (at, one) in lines.iter_mut().enumerate() {
                one.insert(column, at == 1);
            }
        }
        Action::DeleteColumn => {
            if width <= 1 {
                return Some((String::new(), 0..0));
            }
            for one in &mut lines {
                if column < one.cells.len() {
                    one.cells.remove(column);
                }
            }
            column = column.min(width - 2);
        }
        Action::Delete => return Some((String::new(), 0..0)),
        Action::NextCell => {
            select = true;
            if column + 1 < width {
                column += 1;
            } else {
                column = 0;
                line = if header { 2 } else { line + 1 };
                if line >= lines.len() {
                    let row = blank(&lines[0].indent);
                    lines.push(row);
                }
            }
        }
        Action::PreviousCell => {
            select = true;
            if column > 0 {
                column -= 1;
            } else if !header {
                line = if line == 2 { 0 } else { line - 1 };
                column = width - 1;
            }
        }
    }
    // The line under the header is not a place to type in.
    if line == 1 {
        line = 0;
    }
    let start: usize = lines.iter().take(line).map(|l| l.write().len() + 1).sum();
    let said = lines[line].said(column);
    let end = if select { said.end } else { said.start };
    let mut new = lines.iter().map(Line::write).collect::<Vec<_>>().join("\n");
    new.push_str(&text[body.len()..]);
    Some((new, start + said.start..start + end))
}

#[cfg(test)]
mod tests {
    use super::{Action, act};

    const TABLE: &str = "| a | b |\n| --- | --- |\n| 1 | 2\\|3 |\n";

    /// What is there after `action` with the cursor before the first `at`.
    fn run(action: Action, text: &str, at: &str) -> Option<String> {
        let at = text.find(at).expect("there");
        act(action, text, &(at..at)).map(|(new, selected)| {
            let mut new = new;
            if !new.is_empty() {
                new.insert(selected.end, ']');
                new.insert(selected.start, '[');
            }
            new
        })
    }

    #[test]
    fn rows_are_put_in_and_taken_out_under_the_header() {
        assert_eq!(run(Action::RowAbove, TABLE, "a"), None);
        assert_eq!(run(Action::DeleteRow, TABLE, "b"), None);
        assert_eq!(
            run(Action::RowBelow, TABLE, "a").as_deref(),
            Some("| a | b |\n| --- | --- |\n| [] |  |\n| 1 | 2\\|3 |\n")
        );
        assert_eq!(
            run(Action::RowAbove, TABLE, "2").as_deref(),
            Some("| a | b |\n| --- | --- |\n|  | [] |\n| 1 | 2\\|3 |\n")
        );
        assert_eq!(
            run(Action::DeleteRow, TABLE, "1").as_deref(),
            Some("| []a | b |\n| --- | --- |\n")
        );
    }

    #[test]
    fn columns_are_put_in_and_taken_out_of_every_line() {
        assert_eq!(
            run(Action::ColumnRight, TABLE, "a").as_deref(),
            Some("| a | [] | b |\n| --- | --- | --- |\n| 1 |  | 2\\|3 |\n")
        );
        assert_eq!(
            run(Action::DeleteColumn, TABLE, "a").as_deref(),
            Some("| []b |\n| --- |\n| 2\\|3 |\n")
        );
        assert_eq!(
            run(Action::DeleteColumn, "| a |\n| - |\n", "a").as_deref(),
            Some("")
        );
        // Without the last `|`.
        assert_eq!(
            run(Action::ColumnRight, "|a\n|-", "a").as_deref(),
            Some("|a| [] |\n|-| --- ")
        );
    }

    #[test]
    fn tab_goes_from_cell_to_cell_and_adds_a_row_after_the_last() {
        assert_eq!(
            run(Action::NextCell, TABLE, "b").as_deref(),
            Some("| a | b |\n| --- | --- |\n| [1] | 2\\|3 |\n")
        );
        assert_eq!(
            run(Action::NextCell, TABLE, "2").as_deref(),
            Some("| a | b |\n| --- | --- |\n| 1 | 2\\|3 |\n| [] |  |\n")
        );
        assert_eq!(
            run(Action::PreviousCell, TABLE, "1").as_deref(),
            Some("| a | [b] |\n| --- | --- |\n| 1 | 2\\|3 |\n")
        );
        assert_eq!(run(Action::NextCell, "words", "w"), None);
    }
}
