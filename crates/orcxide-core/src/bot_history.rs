// The history of a bot's memory follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/bots/bot-memory-history.ts
//   src/main/bots/bot-memory-history.ts
// and src/shared/bots/bot-memory-updated-note.ts (how a line that was redacted is told).
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What changed in the `MEMORY.md` of a bot, and undoing a change. A bot writes its memory with its own tools, so a
//! change is found by comparing the file with what it said when it was last looked at. The record is kept outside the
//! home, where the bot does not rewrite it. It keeps nothing that looks like a secret.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::redaction::redact_lines;

/// How long a change is kept.
const DAYS: i64 = 90;
/// And at most this many, the newest.
const MOST: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryLine {
    pub line: String,
    /// The line above it, to put it back where it was; none for the first.
    pub after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryAuthor {
    /// Added, corrected or forgotten on the memory page.
    Owner,
    /// Found in the file: a chat of the bot wrote it, or it was edited as a file.
    Elsewhere,
    Undo,
    /// Written by a tidy-up.
    TidyUp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryChange {
    pub id: u64,
    pub at: i64,
    pub by: MemoryAuthor,
    pub added: Vec<MemoryLine>,
    pub removed: Vec<MemoryLine>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    /// The file as it was last looked at.
    seen: Option<String>,
    /// Newest first.
    changes: Vec<MemoryChange>,
    next: u64,
}

impl MemoryChange {
    /// False when a line held something that looks like a secret: only the redaction was kept, so taking the change
    /// back would write that.
    #[must_use]
    pub fn undoable(&self) -> bool {
        let lines = self.added.iter().chain(&self.removed);
        !lines
            .flat_map(|line| [Some(&line.line), line.after.as_ref()])
            .flatten()
            .any(|line| line.to_ascii_lowercase().contains("[redacted"))
    }
}

/// The lines of `from` that `other` has less of, each with the line above it. Blank ones say nothing.
fn missing(from: &str, other: &str) -> Vec<MemoryLine> {
    let mut there: HashMap<&str, usize> = HashMap::new();
    for line in other.lines() {
        *there.entry(line).or_default() += 1;
    }
    let mut above = None;
    let mut found = Vec::new();
    for line in from.lines() {
        match there.get_mut(line).filter(|left| **left > 0) {
            Some(left) => *left -= 1,
            None if !line.trim().is_empty() => found.push(MemoryLine {
                line: line.to_owned(),
                after: above.map(str::to_owned),
            }),
            None => {}
        }
        above = Some(line);
    }
    found
}

/// `text` with `change` taken back; none when a line it added is no longer there, or a secret was in it.
#[must_use]
pub fn undo_memory_change(text: &str, change: &MemoryChange) -> Option<String> {
    if !change.undoable() {
        return None;
    }
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let bare = |line: &str| line.trim_end_matches(['\r', '\n']).to_owned();
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // Where the first of what it added was: what it removed goes back there when its neighbour is gone.
    let mut place = None;
    for added in &change.added {
        let at = lines.iter().position(|line| bare(line) == added.line)?;
        lines.remove(at);
        place = place.or(Some(at));
    }
    for removed in &change.removed {
        let at = removed.after.as_ref().map_or(0, |above| {
            lines
                .iter()
                .position(|line| bare(line) == *above)
                .map_or_else(|| place.unwrap_or(lines.len()), |at| at + 1)
        });
        if let Some(last) = lines.get_mut(at.wrapping_sub(1))
            && !last.ends_with('\n')
        {
            last.push_str(eol);
        }
        lines.insert(at.min(lines.len()), format!("{}{eol}", removed.line));
    }
    Some(lines.concat())
}

/// The record of one bot.
#[derive(Debug, Clone)]
pub struct MemoryHistory {
    file: PathBuf,
}

impl MemoryHistory {
    pub(crate) const fn new(file: PathBuf) -> Self {
        Self { file }
    }

    fn read(&self) -> io::Result<Record> {
        match fs::read(&self.file) {
            // One that cannot be read is not written over.
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Record::default()),
            Err(error) => Err(error),
        }
    }

    fn write(&self, record: &Record) -> io::Result<()> {
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let beside = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut opened = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            // It holds what the memory held, which is the owner's alone.
            .mode(0o600)
            .open(&beside)?;
        opened.write_all(&serde_json::to_vec(record)?)?;
        opened.sync_all()?;
        fs::rename(beside, &self.file)
    }

    /// Note what the memory says now; a difference from what it said is a change by `by`.
    ///
    /// # Errors
    ///
    /// When the record cannot be read or written.
    pub fn observe(&self, text: &str, by: MemoryAuthor, at: i64) -> io::Result<()> {
        let mut record = self.read()?;
        // What was forgotten must not stay readable here: only the redacted text is kept, and compared.
        let text = redact_lines(text);
        let Some(seen) = record.seen.replace(text.clone()) else {
            return self.write(&record);
        };
        if seen == text {
            return Ok(());
        }
        let (added, removed) = (missing(&text, &seen), missing(&seen, &text));
        if !added.is_empty() || !removed.is_empty() {
            record.next += 1;
            let change = MemoryChange {
                id: record.next,
                at,
                by,
                added,
                removed,
            };
            record.changes.insert(0, change);
        }
        record.changes.retain(|c| c.at >= at - DAYS * 24 * 60 * 60);
        record.changes.truncate(MOST);
        self.write(&record)
    }

    /// The changes, newest first.
    ///
    /// # Errors
    ///
    /// When the record cannot be read.
    pub fn changes(&self) -> io::Result<Vec<MemoryChange>> {
        Ok(self.read()?.changes)
    }

    /// Drop the record.
    ///
    /// # Errors
    ///
    /// When it cannot be removed.
    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 60 * 60;

    #[test]
    fn a_change_is_found_and_taken_back() {
        let file =
            std::env::temp_dir().join(format!("orcxide-memory-history-{}", std::process::id()));
        drop(fs::remove_file(&file));
        let history = MemoryHistory::new(file);
        let before = "# Memory\n\n- a\n- b\n- c\n";
        history
            .observe(before, MemoryAuthor::Owner, 0)
            .expect("seen");
        assert_eq!(history.changes().expect("read"), []);
        let after = "# Memory\n\n- new\n- a\n- B\n- c\n";
        history
            .observe(after, MemoryAuthor::Elsewhere, 1)
            .expect("seen");
        let changes = history.changes().expect("read");
        assert_eq!(changes.len(), 1);
        assert_eq!(
            undo_memory_change(after, &changes[0]).as_deref(),
            Some(before)
        );
        // What has changed since is not overwritten.
        assert_eq!(undo_memory_change("- a\n- B\n", &changes[0]), None);
        // Old ones are dropped.
        history
            .observe(before, MemoryAuthor::Undo, 91 * DAY)
            .expect("seen");
        let changes = history.changes().expect("read");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].by, MemoryAuthor::Undo);
        history.remove().expect("removed");
        history.remove().expect("gone already");
    }

    #[test]
    fn a_secret_is_not_kept_and_its_change_stays() {
        let file =
            std::env::temp_dir().join(format!("orcxide-memory-secrets-{}", std::process::id()));
        drop(fs::remove_file(&file));
        let history = MemoryHistory::new(file.clone());
        history
            .observe("- a\n", MemoryAuthor::Owner, 0)
            .expect("seen");
        let secret = "- a\n- staging password=hunter2\n- below\n";
        history
            .observe(secret, MemoryAuthor::Elsewhere, 1)
            .expect("seen");
        // Forgotten, with a token in a new line.
        history
            .observe(
                "- a\n- deploy ghp_abcdefghijklmnopqrstuvwxyz0123\n- below\n",
                MemoryAuthor::Owner,
                2,
            )
            .expect("seen");
        let kept = fs::read_to_string(&file).expect("record");
        assert!(
            !kept.contains("hunter2") && !kept.contains("ghp_"),
            "{kept}"
        );
        let changes = history.changes().expect("read");
        assert_eq!(changes[0].removed[0].line, "- staging password=[redacted]");
        assert!(!changes[0].undoable() && !changes[1].undoable());
        assert_eq!(undo_memory_change(secret, &changes[1]), None);
        history.remove().expect("removed");
    }

    #[test]
    fn a_forgotten_line_goes_back_without_an_end_of_line() {
        let change = MemoryChange {
            id: 1,
            at: 0,
            by: MemoryAuthor::Owner,
            added: Vec::new(),
            removed: vec![MemoryLine {
                line: "- b".to_owned(),
                after: Some("- a".to_owned()),
            }],
        };
        assert_eq!(
            undo_memory_change("- a", &change).as_deref(),
            Some("- a\n- b\n")
        );
    }
}
