// What a review note keeps, how notes are written into a prompt and which of them a removal takes are ported from
// Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/file-review/diff-comment-types.ts
//   src/shared/file-review/diff-comments-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The notes on the changes of the workspaces, which stay until they are sent, deleted or their worktree is removed.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::Error;

/// Something to say about one or more lines of a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewNote {
    /// Tells it from the others of its workspace.
    pub id: u64,
    pub path: String,
    /// The first line, when it is about several.
    #[serde(default)]
    pub start_line: Option<u32>,
    /// The last line, in the new file unless it was removed.
    pub line: u32,
    #[serde(default)]
    pub removed: bool,
    pub body: String,
    /// Of a note on a Markdown preview: the lines it was made on, quoted. Absent on a note on a change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
}

impl ReviewNote {
    /// As `3`, or `3-5` for several lines.
    #[must_use]
    pub fn lines(&self) -> String {
        self.start_line
            .filter(|&start| start != self.line)
            .map_or_else(
                || self.line.to_string(),
                |start| format!("{start}-{}", self.line),
            )
    }
}

/// The notes as they are put into a prompt, which is quote-safe.
#[must_use]
pub fn format_review_notes(notes: &[ReviewNote]) -> String {
    let changes = format_change_notes(notes.iter().filter(|note| note.markdown.is_none()));
    let mut markdown: BTreeMap<&str, Vec<&ReviewNote>> = BTreeMap::new();
    for note in notes.iter().filter(|note| note.markdown.is_some()) {
        markdown.entry(&note.path).or_default().push(note);
    }
    let files = markdown.into_iter().map(|(path, mut notes)| {
        notes.sort_by_key(|note| (note.start_line.unwrap_or(note.line), note.line, note.id));
        let details = notes.iter().map(|note| {
            let label = if note.start_line.is_some() {
                "Lines"
            } else {
                "Line"
            };
            let excerpt = note
                .markdown
                .as_deref()
                .filter(|excerpt| !excerpt.is_empty());
            let excerpt = excerpt.map_or_default(|excerpt| format!("Excerpt:\n{excerpt}\n"));
            format!(
                "{label} {}\n{excerpt}User comment: \"{}\"",
                note.lines(),
                escaped(&note.body)
            )
        });
        let details: Vec<String> = details.collect();
        format!("File: {path}\nSource: markdown\n\n{}", details.join("\n\n"))
    });
    let all = std::iter::once(changes)
        .filter(|changes| !changes.is_empty())
        .chain(files);
    all.collect::<Vec<_>>().join("\n\n")
}

/// The lines `start` to `end` of `text`, counted from 1, as a quotation: of a long one its beginning and its end.
#[must_use]
pub fn markdown_excerpt(text: &str, start: u32, end: u32) -> String {
    const MOST: usize = 8;
    let lines: Vec<&str> = text
        .lines()
        .skip(start.saturating_sub(1) as usize)
        .take((end.saturating_sub(start) + 1) as usize)
        .collect();
    let kept: Vec<&str> = if lines.len() <= MOST {
        lines
    } else {
        let tail = &lines[lines.len() - MOST / 2..];
        lines[..MOST / 2]
            .iter()
            .copied()
            .chain(["..."])
            .chain(tail.iter().copied())
            .collect()
    };
    let quoted = kept.iter().map(|line| format!("> {line}"));
    quoted.collect::<Vec<_>>().join("\n")
}

/// A comment on one line, as Orca writes it between quotes.
fn escaped(body: &str) -> String {
    body.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn format_change_notes<'a>(notes: impl Iterator<Item = &'a ReviewNote>) -> String {
    let notes = notes.map(|note| {
        let escaped = escaped(&note.body);
        let label = if note.start_line.is_some_and(|start| start != note.line) {
            "Lines"
        } else {
            "Line"
        };
        let mut shown = format!("File: {}\n{label}: {}", note.path, note.lines());
        if note.removed {
            shown.push_str(" (removed)");
        }
        let _ = write!(shown, "\nUser comment: \"{escaped}\"");
        shown
    });
    notes.collect::<Vec<_>>().join("\n\n")
}

/// The notes of each workspace, by its directory.
pub type NotesByWorkspace = BTreeMap<PathBuf, Vec<ReviewNote>>;

/// The file that keeps the notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewNotes {
    file: PathBuf,
}

impl ReviewNotes {
    /// The file beside that of the registry of repositories.
    #[must_use]
    pub fn beside(registry: &Path) -> Self {
        Self {
            file: registry.with_file_name("review-notes.json"),
        }
    }

    /// # Errors
    ///
    /// When there is a file and it cannot be read.
    pub fn read(&self) -> Result<NotesByWorkspace, Error> {
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(error) => return Err(error.into()),
        };
        serde_json::from_slice(&bytes)
            .map_err(|error| Error::Invalid(format!("{}: {error}", self.file.display())))
    }

    /// Read the notes, change them and write them back; what another window or command wrote stays.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, which leaves it as it is, or cannot be written.
    pub fn change(
        &self,
        change: impl FnOnce(&mut NotesByWorkspace),
    ) -> Result<NotesByWorkspace, Error> {
        let mut notes = self.read()?;
        let before = notes.clone();
        change(&mut notes);
        notes.retain(|_, notes| !notes.is_empty());
        if notes == before {
            return Ok(notes);
        }
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        // Written beside and renamed, so that a crash leaves the old file or the new one. Only its owner reads it.
        let beside = self.file.with_extension("new");
        let bytes =
            serde_json::to_vec_pretty(&notes).map_err(|error| Error::Invalid(error.to_string()))?;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&beside)?
            .write_all(&bytes)?;
        fs::rename(&beside, &self.file)?;
        Ok(notes)
    }

    /// Drop the notes of a worktree that is removed, and of the directories in it.
    ///
    /// # Errors
    ///
    /// As [`Self::change`].
    pub fn forget(&self, worktree: &Path) -> Result<(), Error> {
        self.change(|notes| notes.retain(|directory, _| !directory.starts_with(worktree)))
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{ReviewNote, ReviewNotes, format_review_notes, markdown_excerpt};

    fn note(id: u64, body: &str) -> ReviewNote {
        ReviewNote {
            id,
            path: "src/a.rs".to_owned(),
            start_line: None,
            line: 7,
            removed: false,
            body: body.to_owned(),
            markdown: None,
        }
    }

    #[test]
    fn notes_on_a_document_are_grouped_by_file_with_what_they_are_on() {
        let text = (1..=20)
            .map(|n| format!("l{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(markdown_excerpt(&text, 2, 3), "> l2\n> l3");
        assert_eq!(
            markdown_excerpt(&text, 1, 20),
            "> l1\n> l2\n> l3\n> l4\n> ...\n> l17\n> l18\n> l19\n> l20"
        );
        let on = |id, line, body: &str| ReviewNote {
            path: "a.md".to_owned(),
            line,
            markdown: Some(format!("> l{line}")),
            ..note(id, body)
        };
        assert_eq!(
            format_review_notes(&[on(2, 9, "b"), note(3, "change"), on(1, 4, "a")]),
            "File: src/a.rs\nLine: 7\nUser comment: \"change\"\n\n\
             File: a.md\nSource: markdown\n\nLine 4\nExcerpt:\n> l4\nUser comment: \"a\"\n\n\
             Line 9\nExcerpt:\n> l9\nUser comment: \"b\""
        );
    }

    #[test]
    fn notes_are_written_as_orca_writes_them() {
        let range = ReviewNote {
            start_line: Some(5),
            removed: true,
            ..note(2, "gone")
        };
        assert_eq!(
            format_review_notes(&[note(1, "say \"why\"\nhere \\ there"), range]),
            "File: src/a.rs\nLine: 7\nUser comment: \"say \\\"why\\\"\\nhere \\\\ there\"\n\n\
             File: src/a.rs\nLines: 5-7 (removed)\nUser comment: \"gone\""
        );
    }

    #[test]
    fn notes_are_kept_and_go_with_their_worktree_only() {
        let root = std::env::temp_dir().join(format!("orcxide-notes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let kept = ReviewNotes::beside(&root.join("data/registry.json"));
        assert!(kept.read().expect("no file yet").is_empty());
        let (one, two) = (PathBuf::from("/w/one"), PathBuf::from("/w/one-two"));
        kept.change(|notes| {
            notes.entry(one.clone()).or_default().push(note(1, "a"));
            notes.entry(one.join("sub")).or_default().push(note(2, "b"));
            notes.entry(two.clone()).or_default().push(note(3, "c"));
        })
        .expect("written");
        assert_eq!(kept.read().expect("read").len(), 3);
        kept.forget(Path::new("/w/one")).expect("forgotten");
        let left = kept.read().expect("read");
        assert_eq!(left.keys().collect::<Vec<_>>(), [&two]);

        // A file that cannot be understood is not written over.
        let file = root.join("data/review-notes.json");
        fs::write(&file, "not notes").expect("spoiled");
        assert!(kept.change(std::collections::BTreeMap::clear).is_err());
        assert_eq!(fs::read_to_string(&file).expect("there"), "not notes");
        let _ = fs::remove_dir_all(&root);
    }
}
