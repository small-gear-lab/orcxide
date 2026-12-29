// The results of a bot's automation runs in its Home Chat follow Orca (https://github.com/stablyai/orca),
// commit 1809e79ac12c:
//   src/shared/bots/automations/bot-automation-result-note.ts (the note, its limits and what the agent reads)
//   src/shared/bots/automations/bot-automation-result-marks.ts (what a cleared chat leaves out)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is for a bot's Home Chat and is no part of its conversation yet: the notes of automation results, which the
//! agent reads with the next thing it is told, and the words that orcxide has still to type there. One file in the
//! bot's home, written by the daemon, the window and the agent's hook, each under a lock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = ".chat-results.json";
/// Only a run's last message is kept; a longer one ends with "…".
pub const RESULT_NOTE_MAX: usize = 8_000;
/// How much of the notes the agent reads: of each, how many, and in all.
const PER_RESULT: usize = 400;
const RESULTS: usize = 10;
const TOTAL: usize = 4_000;
/// As many notes as are kept, and as many words that wait.
const NOTES: usize = 100;
const WORDS: usize = 50;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultNote {
    /// The run, by which a note is left only once.
    pub run: String,
    pub automation: String,
    /// Something happened started it, not the time.
    pub event: bool,
    pub finished: bool,
    pub result: String,
    pub at: i64,
    pub seen: NoteSeen,
}

/// Whether the agent has read a note.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteSeen {
    #[default]
    Unread,
    /// The agent read it with something it was told.
    Read,
    /// The chat was cleared before that: it is never read.
    Cleared,
}

impl ResultNote {
    #[must_use]
    pub const fn unread(&self) -> bool {
        matches!(self.seen, NoteSeen::Unread)
    }

    const fn verb(&self) -> &'static str {
        if self.finished {
            "finished"
        } else {
            "couldn't finish"
        }
    }
}

/// Words that are to be typed into the Home Chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owed {
    /// A later entry with the same key takes its place.
    pub key: String,
    pub words: String,
    /// The chat that takes them; without one, the Home Chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<OwedChat>,
}

/// A chat of a bot, other than its Home Chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OwedChat {
    /// That of this conversation.
    Session(String),
    /// The one that reports in this file, as the chat of an item does.
    Status(PathBuf),
    /// One that is started for them, with this name.
    New(String),
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Content {
    notes: Vec<ResultNote>,
    owed: Vec<Owed>,
}

/// `text` with at most `most` characters; a cut one ends with "…".
fn clip(text: &str, most: usize) -> String {
    if text.char_indices().nth(most).is_none() {
        return text.to_owned();
    }
    let kept: String = text.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// What the agent reads ahead of what it is told: the unread results, oldest first; past ten the oldest are only
/// counted.
#[must_use]
pub fn result_preamble(notes: &[ResultNote], time: impl Fn(i64) -> String) -> String {
    let mut ordered: Vec<&ResultNote> = notes.iter().collect();
    ordered.sort_by_key(|note| note.at);
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let head = format!(
        "[Since your last message: {} automation result{} arrived in this chat. You haven't seen them; the user saw \
         them as notes.",
        ordered.len(),
        plural(ordered.len())
    );
    let mut lines: Vec<String> = ordered[ordered.len().saturating_sub(RESULTS)..]
        .iter()
        .map(|note| {
            let words = note.result.split_whitespace().collect::<Vec<_>>().join(" ");
            format!(
                "- {}, {}, {}: {}",
                time(note.at),
                note.automation,
                note.verb(),
                clip(&words, PER_RESULT)
            )
        })
        .collect();
    let compose = |lines: &[String]| {
        let earlier = ordered.len() - lines.len();
        let earlier =
            (earlier > 0).then(|| format!("+{earlier} earlier result{}", plural(earlier)));
        let all = std::iter::once(head.clone())
            .chain(earlier)
            .chain(lines.iter().cloned());
        all.collect::<Vec<_>>().join("\n")
    };
    // Past the total, the oldest shown results are only counted, so no line is cut twice.
    while compose(&lines).chars().count() + 1 > TOTAL && lines.len() > 1 {
        lines.remove(0);
    }
    format!("{}]", clip(&compose(&lines), TOTAL - 1))
}

/// The file of one bot.
#[derive(Debug, Clone)]
pub struct ChatResults {
    file: PathBuf,
}

impl ChatResults {
    /// That of the bot whose home this is.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        Self {
            file: home.join(FILE),
        }
    }

    fn read(&self) -> io::Result<Content> {
        match fs::read(&self.file) {
            // One that cannot be read is not written over.
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Content::default()),
            Err(error) => Err(error),
        }
    }

    fn change<T>(&self, act: impl FnOnce(&mut Content) -> T) -> io::Result<T> {
        let held = File::create(self.file.with_extension("lock"))?;
        held.lock()?;
        let mut content = self.read()?;
        let answer = act(&mut content);
        let beside = self.file.with_extension("next");
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            // It holds what an agent said: only the user reads it.
            .mode(0o600)
            .open(&beside)?
            .write_all(&serde_json::to_vec(&content)?)?;
        fs::rename(beside, &self.file)?;
        Ok(answer)
    }

    /// The notes, the oldest first; none when there are none or they cannot be read.
    #[must_use]
    pub fn notes(&self) -> Vec<ResultNote> {
        self.read()
            .map_or_else(|_| Vec::new(), |content| content.notes)
    }

    /// The words that wait to be typed.
    #[must_use]
    pub fn owed(&self) -> Vec<Owed> {
        self.read()
            .map_or_else(|_| Vec::new(), |content| content.owed)
    }

    /// Leave a note; a run has one. The result is trimmed and cut at 8,000 characters.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn leave(&self, mut note: ResultNote) -> io::Result<()> {
        note.result = clip(note.result.trim(), RESULT_NOTE_MAX);
        self.change(|content| {
            if content.notes.iter().any(|n| n.run == note.run) {
                return;
            }
            content.notes.push(note);
            let extra = content.notes.len().saturating_sub(NOTES);
            content.notes.drain(..extra);
        })
    }

    /// Have `words` typed into the Home Chat; they take the place of others with this key.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn owe(&self, key: &str, words: &str) -> io::Result<()> {
        self.owe_to(Owed {
            key: key.to_owned(),
            words: words.to_owned(),
            chat: None,
        })
    }

    /// [`Self::owe`], for the chat that `owed` names.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn owe_to(&self, owed: Owed) -> io::Result<()> {
        self.change(|content| {
            content.owed.retain(|o| o.key != owed.key);
            content.owed.push(owed);
            let extra = content.owed.len().saturating_sub(WORDS);
            content.owed.drain(..extra);
        })
    }

    /// Take what waits under `key`, to type it; whoever asks first gets it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn take(&self, key: &str) -> io::Result<Option<String>> {
        self.change(|content| {
            let at = content.owed.iter().position(|o| o.key == key)?;
            Some(content.owed.remove(at).words)
        })
    }

    /// The unread notes, which are read from now on.
    ///
    /// # Errors
    ///
    /// When the file cannot be written; they stay unread then.
    pub fn read_now(&self) -> io::Result<Vec<ResultNote>> {
        // Nothing is made for a bot that has no notes.
        if !self.notes().iter().any(ResultNote::unread) {
            return Ok(Vec::new());
        }
        self.change(|content| {
            let unread = content.notes.iter_mut().filter(|n| n.unread());
            unread
                .map(|note| {
                    note.seen = NoteSeen::Read;
                    note.clone()
                })
                .collect()
        })
    }

    /// The chat was cleared: what is unread is never read.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn clear(&self) -> io::Result<()> {
        if !self.notes().iter().any(ResultNote::unread) {
            return Ok(());
        }
        self.change(|content| {
            for note in content.notes.iter_mut().filter(|n| n.unread()) {
                note.seen = NoteSeen::Cleared;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(run: &str, at: i64, result: &str) -> ResultNote {
        ResultNote {
            run: run.to_owned(),
            automation: "nightly".to_owned(),
            finished: true,
            result: result.to_owned(),
            at,
            ..ResultNote::default()
        }
    }

    #[test]
    fn a_note_is_left_once_read_once_and_cleared_ones_never() {
        let home = std::env::temp_dir().join(format!("orcxide-results-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).expect("home");
        let results = ChatResults::new(&home);
        assert_eq!(results.read_now().expect("none"), []);
        assert!(!home.join(FILE).exists());
        results.leave(note("a", 1, "  done\n")).expect("left");
        results.leave(note("a", 2, "again")).expect("ignored");
        let long = "x".repeat(RESULT_NOTE_MAX + 5);
        results.leave(note("b", 3, &long)).expect("left");
        let notes = results.notes();
        assert_eq!(notes[0].result, "done");
        assert_eq!(notes[1].result.chars().count(), RESULT_NOTE_MAX);
        assert_eq!(results.read_now().expect("read").len(), 2);
        assert_eq!(results.read_now().expect("read"), []);
        results.leave(note("c", 4, "c")).expect("left");
        results.clear().expect("cleared");
        assert_eq!(results.read_now().expect("read"), []);
        assert_eq!(results.notes()[2].seen, NoteSeen::Cleared);

        results.owe("k", "one").expect("owed");
        results.owe("k", "two").expect("owed");
        assert_eq!(results.owed().len(), 1);
        assert_eq!(results.take("k").expect("taken").as_deref(), Some("two"));
        assert_eq!(results.take("k").expect("taken"), None);
        for at in 0..i64::try_from(NOTES).expect("small") {
            results
                .leave(note(&format!("n{at}"), at, "r"))
                .expect("left");
        }
        assert_eq!(results.notes().len(), NOTES);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn the_agent_reads_the_newest_ten_and_counts_the_rest() {
        let time = |at: i64| format!("t{at}");
        let one = result_preamble(&[note("a", 1, "all\n  is well")], time);
        assert_eq!(
            one,
            "[Since your last message: 1 automation result arrived in this chat. You haven't seen them; the user saw \
             them as notes.\n- t1, nightly, finished: all is well]"
        );
        let many: Vec<ResultNote> = (0..12).rev().map(|n| note("r", n, "ok")).collect();
        let said = result_preamble(&many, time);
        assert!(said.contains("12 automation results"));
        assert!(said.contains("\n+2 earlier results\n- t2, "), "{said}");
        let long: Vec<ResultNote> = (0..12).map(|n| note("r", n, &"w ".repeat(400))).collect();
        let said = result_preamble(&long, time);
        assert!(said.chars().count() <= TOTAL && said.ends_with(']'));
        assert!(said.contains("earlier results"));
    }
}
