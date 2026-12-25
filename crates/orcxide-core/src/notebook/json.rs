// Editing JSON text in place follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/notebook/document/ipynb-json-edit.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Changes to the text of JSON that was found valid, which leave every other byte as it was. Writing an untouched
//! number again could round it, and an unknown member could be lost.

use std::ops::Range;

use serde::Serialize as _;
use serde_json::Value;
use serde_json::ser::{PrettyFormatter, Serializer};

/// The line ends and the indent of one level of the text.
#[derive(Debug, Default)]
pub(super) struct Layout {
    end: String,
    indent: String,
}

impl Layout {
    fn of(text: &str) -> Self {
        let Some(rest) = text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .strip_prefix('{')
        else {
            return Self::default();
        };
        let end = if rest.starts_with("\r\n") {
            "\r\n"
        } else if rest.starts_with('\n') {
            "\n"
        } else {
            return Self::default();
        };
        let after = &rest[end.len()..];
        let indent = &after[..after.len() - after.trim_start_matches([' ', '\t']).len()];
        Self {
            end: end.to_owned(),
            indent: indent.to_owned(),
        }
    }

    fn line(&self, depth: usize) -> String {
        format!("{}{}", self.end, self.indent.repeat(depth))
    }

    /// A value as it is written `depth` levels in.
    pub(super) fn format(&self, value: &Value, depth: usize) -> String {
        if self.end.is_empty() {
            return value.to_string();
        }
        let mut written = Vec::new();
        let formatter = PrettyFormatter::with_indent(self.indent.as_bytes());
        let mut serializer = Serializer::with_formatter(&mut written, formatter);
        if value.serialize(&mut serializer).is_err() {
            return value.to_string();
        }
        String::from_utf8_lossy(&written).replace('\n', &self.line(depth))
    }
}

pub(super) enum Change {
    Set(Value),
    /// Set it only where there is none.
    Add(Value),
    Remove,
}

fn skip_space(text: &str, from: usize) -> usize {
    from + text[from..]
        .bytes()
        .take_while(u8::is_ascii_whitespace)
        .count()
}

/// Where the string that starts at `from` ends.
const fn after_string(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut at = from + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

fn after_value(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    match bytes.get(from) {
        Some(b'"') => after_string(text, from),
        Some(b'{' | b'[') => {
            let (mut at, mut depth) = (from, 0_usize);
            while at < bytes.len() {
                match bytes[at] {
                    b'"' => {
                        at = after_string(text, at);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return at + 1;
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            bytes.len()
        }
        _ => {
            from + text[from..]
                .bytes()
                .take_while(|&b| !matches!(b, b',' | b'}' | b']') && !b.is_ascii_whitespace())
                .count()
        }
    }
}

struct Member {
    key: String,
    /// Where its key starts, and where its value is.
    start: usize,
    value: Range<usize>,
}

/// The members of the object that starts at `from`, and where its `}` is.
fn members(text: &str, from: usize) -> Option<(Vec<Member>, usize)> {
    let mut at = skip_space(text, from);
    if text.as_bytes().get(at) != Some(&b'{') {
        return None;
    }
    at = skip_space(text, at + 1);
    let mut found = Vec::new();
    while text.as_bytes().get(at) == Some(&b'"') {
        let start = at;
        let key_end = after_string(text, at);
        let key = serde_json::from_str(&text[start..key_end]).ok()?;
        let colon = skip_space(text, key_end);
        let value = skip_space(text, colon + 1);
        let end = after_value(text, value);
        found.push(Member {
            key,
            start,
            value: value..end,
        });
        at = skip_space(text, end);
        if text.as_bytes().get(at) == Some(&b',') {
            at = skip_space(text, at + 1);
        }
    }
    (text.as_bytes().get(at) == Some(&b'}')).then_some((found, at))
}

/// The object with its members changed.
pub(super) fn edit_object(
    object: &str,
    changes: &[(&str, Change)],
    layout: &Layout,
    depth: usize,
) -> Option<String> {
    let mut text = object.to_owned();
    for (key, change) in changes {
        let (found, end) = members(&text, 0)?;
        // The last of two with one name is the one that is read.
        let at = found.iter().rposition(|member| member.key == *key);
        match (change, at) {
            (Change::Set(value), Some(at)) => {
                let written = layout.format(value, depth + 1);
                text.replace_range(found[at].value.clone(), &written);
            }
            (Change::Set(value) | Change::Add(value), None) => {
                let written = format!("\"{key}\": {}", layout.format(value, depth + 1));
                let line = layout.line(depth + 1);
                if let Some(last) = found.last() {
                    text.insert_str(last.value.end, &format!(",{line}{written}"));
                } else {
                    let open = text.find('{')?;
                    let close = layout.line(depth);
                    text.replace_range(open + 1..end, &format!("{line}{written}{close}"));
                }
            }
            (Change::Remove, Some(at)) => {
                let range = if let Some(next) = found.get(at + 1) {
                    found[at].start..next.start
                } else if let Some(before) = at.checked_sub(1) {
                    found[before].value.end..found[at].value.end
                } else {
                    text.find('{')? + 1..end
                };
                text.replace_range(range, "");
            }
            (Change::Add(_), Some(_)) | (Change::Remove, None) => {}
        }
    }
    Some(text)
}

/// The text with members of its root object changed.
pub(super) fn edit_root(text: &str, changes: &[(&str, Change)]) -> Option<String> {
    let start = text.find('{')?;
    let end = after_value(text, start);
    let root = edit_object(&text[start..end], changes, &Layout::of(text), 0)?;
    Some(format!("{}{root}{}", &text[..start], &text[end..]))
}

/// The text with the array under `name` of the root object as `edit` leaves the texts of its elements. The space
/// around an element that stays where it is stays with its place.
pub(super) fn edit_array(
    text: &str,
    name: &str,
    edit: impl FnOnce(&Layout, &mut Vec<String>),
) -> Option<String> {
    let layout = Layout::of(text);
    let (found, _) = members(text, text.find('{')?)?;
    let array = found
        .iter()
        .rfind(|member| member.key == name)?
        .value
        .clone();
    let mut at = skip_space(text, array.start + 1);
    let mut elements = Vec::new();
    while at < array.end - 1 {
        let end = after_value(text, at);
        elements.push(at..end);
        at = skip_space(text, end);
        if text.as_bytes().get(at) == Some(&b',') {
            at = skip_space(text, at + 1);
        }
    }
    let before: Vec<String> = elements
        .iter()
        .map(|e| text[e.clone()].to_owned())
        .collect();
    let mut after = before.clone();
    edit(&layout, &mut after);
    let written = if after.len() == before.len() {
        // Only what changed is written; the commas and the space between stay.
        let mut written = String::new();
        let mut from = array.start;
        for (element, new) in elements.iter().zip(&after) {
            written.push_str(&text[from..element.start]);
            written.push_str(new);
            from = element.end;
        }
        written.push_str(&text[from..array.end]);
        written
    } else if after.is_empty() {
        "[]".to_owned()
    } else {
        let line = layout.line(2);
        format!(
            "[{line}{}{}]",
            after.join(&format!(",{line}")),
            layout.line(1)
        )
    };
    Some(format!(
        "{}{written}{}",
        &text[..array.start],
        &text[array.end..]
    ))
}
