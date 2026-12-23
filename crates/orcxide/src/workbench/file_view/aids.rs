//! What helps with a file that is edited: a picture of all of it beside the editor, and the check of a JSON file
//! against the schema it names.

use std::fs;
use std::path::Path;

/// The rows of the picture; a longer file has several lines in each.
const ROWS: usize = 240;
/// The columns that fill the width of the picture.
const COLUMNS: usize = 100;
/// The problems of a schema that are said.
const PROBLEMS: usize = 5;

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

/// What is wrong with the JSON of `file` by the schema that its `$schema` names, when that is a file here. Schemas on
/// the network are not fetched.
pub(super) fn problems(file: &Path, text: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(named) = value.get("$schema").and_then(serde_json::Value::as_str) else {
        return Vec::new();
    };
    if named.contains("://") && !named.starts_with("file://") {
        return Vec::new();
    }
    let named = named.strip_prefix("file://").unwrap_or(named);
    let schema = file.parent().unwrap_or(file).join(named);
    let read = || -> Result<Vec<String>, String> {
        let schema = fs::read_to_string(&schema).map_err(|error| error.to_string())?;
        let schema = serde_json::from_str(&schema).map_err(|error| error.to_string())?;
        let validator = jsonschema::validator_for(&schema).map_err(|error| error.to_string())?;
        Ok(validator
            .iter_errors(&value)
            .take(PROBLEMS)
            .map(|error| format!("{}: {error}", error.instance_path()))
            .collect())
    };
    read().unwrap_or_else(|error| vec![format!("{}: {error}", schema.display())])
}

#[cfg(test)]
mod tests {
    use super::{Row, picture, problems, start_of};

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

    #[test]
    fn json_is_checked_against_the_schema_beside_it() {
        let root = std::env::temp_dir().join(format!("orcxide-schema-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("s.json"),
            r#"{"type":"object","properties":{"port":{"type":"integer"}}}"#,
        )
        .unwrap();
        let file = root.join("a.json");
        let found = problems(&file, r#"{"$schema":"./s.json","port":"eighty"}"#);
        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with("/port: "), "{}", found[0]);
        let none: [String; 0] = [];
        assert_eq!(problems(&file, r#"{"$schema":"s.json","port":80}"#), none);
        assert_eq!(problems(&file, r#"{"$schema":"https://x/s.json"}"#), none);
        assert_eq!(problems(&file, "not json"), none);
        assert_eq!(problems(&file, r#"{"$schema":"missing.json"}"#).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
