//! Comma or tab separated values, as rows and columns.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// More than this is not laid out.
const ROWS: usize = 500;
const COLUMNS: usize = 40;

/// The rows of `text`. A field in quotes holds separators and line ends, and `""` in it is one quote.
pub fn rows(text: &str, separator: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if chars.next_if_eq(&'"').is_some() {
                field.push('"');
            } else {
                quoted = false;
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == separator {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            if rows.len() == ROWS {
                return rows;
            }
        } else if c != '\r' {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// The rows as a grid, the first one as the heading.
pub fn view(text: &str, separator: char) -> Div {
    let lines = rows(text, separator)
        .into_iter()
        .enumerate()
        .map(|(at, row)| {
            let cells = row.into_iter().take(COLUMNS).map(|field| {
                div()
                    .w(px(160.0))
                    .flex_shrink_0()
                    .px_2()
                    .truncate()
                    .child(field.replace('\n', " "))
            });
            div()
                .flex()
                .children(cells)
                .when(at == 0, |line| line.font_weight(FontWeight::BOLD))
        });
    div().flex().flex_col().children(lines)
}

#[cfg(test)]
mod tests {
    use super::{ROWS, rows};

    #[test]
    fn quotes_keep_separators_and_line_ends() {
        let text = "a,b\r\n\"1,2\",\"say \"\"hi\"\"\nthere\"\n,\n";
        assert_eq!(
            rows(text, ','),
            [
                vec!["a", "b"],
                vec!["1,2", "say \"hi\"\nthere"],
                vec!["", ""]
            ]
        );
        assert_eq!(rows("x\ty", '\t'), [["x", "y"]]);
        assert_eq!(rows(&"1\n".repeat(900), ',').len(), ROWS);
    }
}
