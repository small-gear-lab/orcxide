// What a row of a tool says of the call and how the edits of one are read follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/native-chat/tools/native-chat-diff.ts
//   src/shared/native-chat/tools/native-chat-tool-identity.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A call of a tool in a conversation: what it was asked, what it changes and what came of it.

use serde_json::Value;

/// The most of an output that is kept, in characters.
const OUTPUT: usize = 64_000;
/// The most lines of the changes of one file that are kept.
const LINES: usize = 400;

/// A line of the changes of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Same(String),
    Added(String),
    Removed(String),
    /// Lines that are not shown.
    Gap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Edited,
    Deleted,
}

/// What a call changes in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub path: String,
    pub change: Change,
    pub lines: Vec<Line>,
    /// There is more than is kept.
    pub cut: bool,
}

impl FileEdit {
    fn new(path: &str, change: Change) -> Self {
        Self {
            path: path.to_owned(),
            change,
            lines: Vec::new(),
            cut: false,
        }
    }

    fn push(&mut self, line: Line) {
        if self.lines.len() < LINES {
            self.lines.push(line);
        } else {
            self.cut = true;
        }
    }

    /// The lines added and removed, as far as they are kept.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let count = |wanted: fn(&Line) -> bool| self.lines.iter().filter(|l| wanted(l)).count();
        (
            count(|line| matches!(line, Line::Added(_))),
            count(|line| matches!(line, Line::Removed(_))),
        )
    }

    /// One text in place of another: what both begin and end with stays.
    fn replaced(&mut self, old: &str, new: &str) {
        let (old, new): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
        let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let end = old[start..]
            .iter()
            .rev()
            .zip(new[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        for line in &old[..start] {
            self.push(Line::Same((*line).to_owned()));
        }
        for line in &old[start..old.len() - end] {
            self.push(Line::Removed((*line).to_owned()));
        }
        for line in &new[start..new.len() - end] {
            self.push(Line::Added((*line).to_owned()));
        }
        for line in &old[old.len() - end..] {
            self.push(Line::Same((*line).to_owned()));
        }
    }
}

/// One call of a tool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// The command that was run.
    pub command: Option<String>,
    pub files: Vec<FileEdit>,
    /// Absent until the call has answered.
    pub output: Option<String>,
    /// How many bytes the whole output had, when not all of it is kept.
    pub output_bytes: Option<usize>,
    pub failed: bool,
    /// The task list as this call left it, when it changed the list.
    pub plan: Option<Box<super::Plan>>,
    /// The sub-agent this call started.
    pub subagent: Option<Box<super::Subagent>>,
    /// What it asked without waiting for the answer.
    pub asks: Vec<crate::ask::Question>,
}

impl Call {
    /// From the name of a tool and its input, a JSON object or the text of a patch.
    #[must_use]
    pub fn new(id: &str, name: &str, input: &Value) -> Self {
        let text = |key| input.get(key).and_then(Value::as_str);
        let command = ["command", "cmd"].into_iter().find_map(|key| {
            let value = input.get(key)?;
            value.as_str().map(str::to_owned).or_else(|| {
                let words: Vec<&str> = value.as_array()?.iter().filter_map(Value::as_str).collect();
                Some(words.join(" "))
            })
        });
        let patched = input
            .as_str()
            .or_else(|| text("input"))
            .or_else(|| text("patch"))
            // What the hooks of Codex are given of a patch.
            .or_else(|| text("command"))
            .filter(|_| name == "apply_patch");
        let files = patched.map_or_else(
            || {
                // `OpenCode` names the file and the texts in its own way.
                let path = text("file_path").or_else(|| text("filePath"));
                path.map_or_default(|path| edits_of(name, path, input))
            },
            read_patch,
        );
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            command,
            files,
            output: None,
            output_bytes: None,
            failed: false,
            plan: None,
            subagent: None,
            asks: if name == crate::ask::ASYNC_QUESTION_TOOL {
                crate::ask::async_questions_of(input)
            } else {
                Vec::new()
            },
        }
    }

    /// What came of the call.
    pub fn answered(&mut self, output: &str, failed: bool) {
        let mut kept: String = output.chars().take(OUTPUT).collect();
        self.output_bytes = (kept.len() < output.len()).then_some(output.len());
        if self.output_bytes.is_some() {
            kept.push('…');
        }
        self.output = Some(crate::notebook::without_ansi(&kept));
        self.failed = failed;
    }
}

fn edits_of(name: &str, path: &str, input: &Value) -> Vec<FileEdit> {
    let mut file = FileEdit::new(path, Change::Edited);
    let text = |of: &Value, key| of.get(key).and_then(Value::as_str).map(str::to_owned);
    match name {
        "Edit" | "MultiEdit" | "edit" | "str_replace" => {
            let several = input.get("edits").and_then(Value::as_array);
            let edits = several.map_or_else(|| vec![input], |edits| edits.iter().collect());
            for (at, edit) in edits.into_iter().enumerate() {
                if at > 0 {
                    file.push(Line::Gap);
                }
                let either = |a, b| text(edit, a).or_else(|| text(edit, b));
                let old = either("old_string", "oldString").unwrap_or_default();
                let new = either("new_string", "newString").unwrap_or_default();
                file.replaced(&old, &new);
            }
        }
        "Write" | "write" => {
            file.change = Change::Added;
            file.replaced("", &text(input, "content").unwrap_or_default());
        }
        _ => return Vec::new(),
    }
    vec![file]
}

/// The files of a patch in the form of `apply_patch` of Codex.
fn read_patch(patch: &str) -> Vec<FileEdit> {
    let mut files: Vec<FileEdit> = Vec::new();
    for line in patch.lines() {
        let head = [
            ("*** Add File: ", Change::Added),
            ("*** Update File: ", Change::Edited),
            ("*** Delete File: ", Change::Deleted),
        ]
        .into_iter()
        .find_map(|(head, change)| Some(FileEdit::new(line.strip_prefix(head)?, change)));
        if let Some(file) = head {
            files.push(file);
        } else if let Some(file) = files.last_mut() {
            if line.starts_with("@@") {
                if !file.lines.is_empty() {
                    file.push(Line::Gap);
                }
            } else if let Some(added) = line.strip_prefix('+') {
                file.push(Line::Added(added.to_owned()));
            } else if let Some(removed) = line.strip_prefix('-') {
                file.push(Line::Removed(removed.to_owned()));
            } else if let Some(same) = line.strip_prefix(' ') {
                file.push(Line::Same(same.to_owned()));
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Call, Change, Line};

    #[test]
    fn an_edit_keeps_what_both_texts_begin_and_end_with() {
        let call = Call::new(
            "1",
            "Edit",
            &json!({"file_path": "a.rs", "old_string": "a\nb\nc", "new_string": "a\nB\nc"}),
        );
        let (same, gone, new) = (
            |t: &str| Line::Same(t.into()),
            Line::Removed("b".into()),
            Line::Added("B".into()),
        );
        assert_eq!(call.files[0].lines, [same("a"), gone, new, same("c")]);
        assert_eq!(call.files[0].counts(), (1, 1));
    }

    #[test]
    fn a_patch_is_read_by_its_files_and_long_output_is_cut() {
        let patch = "*** Begin Patch\n*** Update File: a\n@@\n x\n-y\n+z\n*** Add File: b\n+new\n*** End Patch";
        let mut call = Call::new("1", "apply_patch", &json!(patch));
        assert_eq!(call.files.len(), 2);
        assert_eq!(call.files[0].counts(), (1, 1));
        assert_eq!(call.files[1].change, Change::Added);
        call.answered(&"é".repeat(70_000), true);
        assert_eq!(call.output.map(|o| o.chars().count()), Some(64_001));
        assert_eq!(call.output_bytes, Some(140_000));
    }
}
