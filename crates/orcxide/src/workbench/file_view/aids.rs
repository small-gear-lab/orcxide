//! What helps with a file that is edited: a picture of all of it beside the editor.

/// The rows of the picture; a longer file has several lines in each.
const ROWS: usize = 240;
/// The columns that fill the width of the picture.
const COLUMNS: usize = 100;

/// One row of the picture: the first line in it, and where its longest line starts and ends, in parts of the width.
#[derive(Debug, PartialEq)]
pub(super) struct Row {
    pub line: usize,
    pub from: f32,
    pub to: f32,
}

pub(super) fn picture(text: &str) -> Vec<Row> {
    let lines: Vec<&str> = text.lines().collect();
    let each = lines.len().div_ceil(ROWS).max(1);
    let share =
        |columns: usize| f32::from(u16::try_from(columns.min(COLUMNS)).unwrap_or(0)) / 100.0;
    lines
        .chunks(each)
        .enumerate()
        .map(|(row, lines)| {
            let spans = lines
                .iter()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    let indent = line.chars().take_while(|c| c.is_whitespace()).count();
                    (indent, line.trim_end().chars().count())
                });
            let (from, to) = spans
                .max_by_key(|&(from, to)| to - from)
                .unwrap_or_default();
            Row {
                line: row * each,
                from: share(from),
                to: share(to),
            }
        })
        .collect()
}

/// Where the line `line` of `text` starts, in bytes.
pub(super) fn start_of(text: &str, line: usize) -> usize {
    text.split_inclusive('\n').take(line).map(str::len).sum()
}

#[cfg(test)]
mod tests {
    use super::{Row, picture, start_of};

    #[test]
    fn the_picture_has_the_indent_and_the_length_of_the_lines() {
        let rows = picture("fn a() {\n    b();\n\n}\n");
        assert_eq!(
            rows[1],
            Row {
                line: 1,
                from: 0.04,
                to: 0.08
            }
        );
        assert_eq!(rows.len(), 4);
        assert!(picture(&"x\n".repeat(1000)).len() <= 240);
        assert_eq!(start_of("ab\ncd\nef", 2), 6);
    }
}
