//! The conversations of agents that the Threads section of the sidebar keeps, also after their terminals are gone.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7: the records and their rules in
//! `src/renderer/src/components/sidebar/threads/thread-record.ts`, `thread-history.ts`, `use-closed-threads.ts` and
//! `use-delete-thread.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A thread that nothing happens to for this long is moved to Done, in milliseconds.
pub const THREAD_DONE_AFTER: u64 = 7 * 24 * 60 * 60 * 1000;

/// Where a thread is listed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadPlace {
    #[default]
    Open,
    Done,
    /// Nowhere, though its terminal may still be heard of.
    Deleted,
}

/// What is kept of one thread. Times are in milliseconds since 1970, 0 for none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedThread {
    pub key: String,
    pub workspace: PathBuf,
    pub agent: String,
    pub title: String,
    /// The title only stands in for a name it does not have.
    pub untitled: bool,
    /// What the agent calls the conversation, with which it is continued.
    pub session: Option<String>,
    /// Where the terminal that had it reported.
    pub pane: String,
    pub directory: Option<PathBuf>,
    /// When something last happened in it.
    pub at: u64,
    /// When its last turn started.
    pub turn: u64,
    pub place: ThreadPlace,
    /// When it was last moved to Done or back.
    pub completion_at: u64,
    pub reopened_at: u64,
    /// Its agent runs, or what it said was not read: it is not moved to Done by itself.
    pub protected: bool,
    /// Until when its notifications are kept quiet, and since when; 0 when they are not.
    pub snoozed_until: u64,
    pub snoozed_at: u64,
    /// It came back from a snooze, and was not looked at since.
    pub woke: bool,
}

/// A conversation as a terminal that is open shows it now.
#[derive(Debug, Clone, Default)]
pub struct SeenThread {
    pub workspace: PathBuf,
    pub agent: String,
    pub title: String,
    pub untitled: bool,
    /// The user gave it this title.
    pub named: bool,
    pub session: Option<String>,
    pub pane: String,
    pub directory: Option<PathBuf>,
    pub at: Option<u64>,
    /// When the turn it works on started, while it works on one.
    pub turn: Option<u64>,
    pub protected: bool,
}

fn key_of(workspace: &Path, agent: &str, conversation: &str) -> String {
    // None of the three can hold a newline.
    format!("{}\n{agent}\n{conversation}", workspace.display())
}

impl SeenThread {
    #[must_use]
    pub fn key(&self) -> String {
        let conversation = self.session.as_deref().unwrap_or(&self.pane);
        key_of(&self.workspace, &self.agent, conversation)
    }
}

impl SavedThread {
    #[must_use]
    pub fn done(&self) -> bool {
        self.place == ThreadPlace::Done
    }

    fn deleted(&self) -> bool {
        self.place == ThreadPlace::Deleted
    }

    /// When it is moved to Done if nothing more happens.
    fn deadline(&self, protected: bool) -> Option<u64> {
        let held = self.place != ThreadPlace::Open || protected || self.at == 0;
        (!held).then(|| self.at.max(self.reopened_at) + THREAD_DONE_AFTER)
    }

    fn settled(mut self, now: u64) -> Self {
        if self.deadline(self.protected).is_some_and(|at| now >= at) {
            self.place = ThreadPlace::Done;
            self.completion_at = now;
        }
        self
    }

    /// The later of the two times a conversation started a turn or was heard of.
    const fn since(&self) -> u64 {
        if self.turn > 0 { self.turn } else { self.at }
    }
}

/// Two records of one conversation: the one that was kept under its terminal before its ID was known, and the other.
fn reconciled(row: &SavedThread, other: &SavedThread) -> SavedThread {
    let renamed = || SavedThread {
        key: row.key.clone(),
        ..other.clone()
    };
    if other.turn > 0 && other.turn > row.since() {
        return renamed();
    }
    if row.turn > 0 && row.turn > other.since() {
        return row.clone();
    }
    if row.deleted() || other.deleted() {
        return if row.deleted() {
            row.clone()
        } else {
            renamed()
        };
    }
    let latest = if other.at > row.at { other } else { row };
    let choice = if other.completion_at > row.completion_at {
        other
    } else {
        row
    };
    SavedThread {
        key: row.key.clone(),
        turn: row.turn.max(other.turn),
        completion_at: choice.completion_at,
        place: choice.place,
        reopened_at: choice.reopened_at,
        ..latest.clone()
    }
}

/// What is kept after `seen`, given what was kept of it.
fn merged(
    seen: &SeenThread,
    old: Option<&SavedThread>,
    provisional: Option<&SavedThread>,
    now: u64,
) -> SavedThread {
    let prior = match (old, provisional) {
        (Some(old), Some(provisional)) => Some(reconciled(old, provisional)),
        (old, provisional) => old.or(provisional).cloned(),
    };
    let prior = prior.as_ref();
    let turn = seen.turn.unwrap_or(0);
    let new_turn = prior.is_some_and(|prior| turn > 0 && turn > prior.since());
    // A message that is sent to it ends a snooze.
    let snooze = prior.filter(|p| p.snoozed_until > 0 && turn <= p.snoozed_at);
    let kept = prior.filter(|_| !new_turn);
    let seen_at = seen.at.or_else(|| prior.map(|p| p.at)).unwrap_or(now);
    let at = seen_at
        .max(old.map_or(0, |o| o.at))
        .max(prior.map_or(0, |p| p.at));
    let keeps_title = prior.is_some_and(|prior| {
        (seen.untitled && !prior.untitled) || (prior.at > seen_at && !new_turn && !seen.named)
    });
    let named_before = prior.filter(|p| keeps_title && !p.title.is_empty());
    let (title, untitled) = named_before.map_or_else(
        || (seen.title.clone(), seen.untitled),
        |prior| (prior.title.clone(), prior.untitled),
    );
    SavedThread {
        key: seen.key(),
        workspace: seen.workspace.clone(),
        agent: seen.agent.clone(),
        title,
        untitled,
        session: seen
            .session
            .clone()
            .or_else(|| kept.and_then(|_| old.and_then(|o| o.session.clone()))),
        pane: seen.pane.clone(),
        directory: seen
            .directory
            .clone()
            .or_else(|| kept.and_then(|p| p.directory.clone())),
        at,
        turn: turn.max(prior.map_or(0, |p| p.turn)),
        place: kept.map_or_default(|p| p.place),
        completion_at: kept.map_or(0, |p| p.completion_at),
        reopened_at: if new_turn {
            now
        } else {
            prior.map_or(0, |p| p.reopened_at)
        },
        protected: seen.protected,
        snoozed_until: snooze.map_or(0, |p| p.snoozed_until),
        snoozed_at: snooze.map_or(0, |p| p.snoozed_at),
        woke: kept.is_some_and(|p| p.woke),
    }
    .settled(now)
}

/// The kept threads.
#[derive(Debug, Default)]
pub struct Threads {
    rows: BTreeMap<String, SavedThread>,
    /// Something is to be written.
    changed: bool,
}

impl Threads {
    /// Those of `file`; none when there is no such file.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not what was written: it is then left as it is.
    pub fn load(file: &Path) -> io::Result<Self> {
        let rows: Vec<SavedThread> = match fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            rows: rows.into_iter().map(|row| (row.key.clone(), row)).collect(),
            changed: false,
        })
    }

    /// Write `file`, when something changed since it was read or written.
    ///
    /// # Errors
    ///
    /// When it cannot be written.
    pub fn save(&mut self, file: &Path) -> io::Result<()> {
        if !self.changed {
            return Ok(());
        }
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        let rows: Vec<&SavedThread> = self.rows.values().collect();
        // Written beside and renamed, so that a crash leaves the old file or the new one. It names what was asked of
        // agents: for its owner alone.
        let beside = file.with_extension("new");
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&beside)?;
        out.write_all(&serde_json::to_vec_pretty(&rows)?)?;
        fs::rename(beside, file)?;
        self.changed = false;
        Ok(())
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&SavedThread> {
        self.rows.get(key).filter(|row| !row.deleted())
    }

    fn keep(&mut self, row: SavedThread) {
        if self.rows.get(&row.key) != Some(&row) {
            self.rows.insert(row.key.clone(), row);
            self.changed = true;
        }
    }

    fn drop_row(&mut self, key: &str) {
        self.changed |= self.rows.remove(key).is_some();
    }

    /// Note what a terminal shows, and give what is kept of it; nothing for a thread that was deleted and has not
    /// been taken up again since.
    pub fn observe(&mut self, seen: &SeenThread, now: u64) -> Option<SavedThread> {
        let key = seen.key();
        let provisional = key_of(&seen.workspace, &seen.agent, &seen.pane);
        let mut old = self.rows.get(&key).cloned();
        let mut prior = (provisional != key)
            .then(|| self.rows.get(&provisional).cloned())
            .flatten();
        let deleted = old
            .as_ref()
            .filter(|row| row.deleted())
            .or_else(|| prior.as_ref().filter(|row| row.deleted()));
        if let Some(deleted) = deleted.cloned() {
            let taken_up =
                seen.pane != deleted.pane || seen.turn.is_some_and(|turn| turn > deleted.since());
            if !taken_up {
                if deleted.key != key {
                    self.drop_row(&deleted.key);
                    self.keep(SavedThread {
                        key,
                        session: seen.session.clone(),
                        ..deleted
                    });
                }
                return None;
            }
            old = old.filter(|row| !row.deleted());
            prior = prior.filter(|row| !row.deleted());
        }
        let row = merged(seen, old.as_ref(), prior.as_ref(), now);
        if provisional != key {
            self.drop_row(&provisional);
        }
        self.keep(row.clone());
        Some(row)
    }

    /// Those that no terminal has, the ones in `open` being shown by theirs. What was left alone for long enough is
    /// given as done; it is kept so only when its agent was not running.
    pub fn closed(&mut self, open: &BTreeSet<String>, now: u64) -> Vec<SavedThread> {
        let mut closed = Vec::new();
        let mut settled = Vec::new();
        for row in self.rows.values() {
            if row.deleted() || open.contains(&row.key) {
                continue;
            }
            let mut row = row.clone();
            if row.deadline(false).is_some_and(|at| now >= at) {
                let kept = !row.protected;
                row.place = ThreadPlace::Done;
                row.completion_at = now;
                if kept {
                    settled.push(row.clone());
                }
            }
            closed.push(row);
        }
        for row in settled {
            self.keep(row);
        }
        closed
    }

    /// Move to Done, or back.
    pub fn set_done(&mut self, key: &str, done: bool, now: u64) {
        let Some(mut row) = self.get(key).cloned() else {
            return;
        };
        row.completion_at = now.max(row.completion_at + 1);
        row.place = if done {
            ThreadPlace::Done
        } else {
            ThreadPlace::Open
        };
        row.reopened_at = if done { 0 } else { row.completion_at };
        self.keep(row);
    }

    /// Keep the notifications of a thread quiet until `until`, or end that without one.
    pub fn snooze(&mut self, key: &str, until: Option<u64>, now: u64) {
        let Some(mut row) = self.get(key).cloned() else {
            return;
        };
        row.snoozed_until = until.unwrap_or(0);
        row.snoozed_at = until.map_or(0, |_| now);
        row.woke = false;
        self.keep(row);
    }

    /// The thread of the terminal that reports in `pane`, when its snooze is not over at `now`.
    #[must_use]
    pub fn snoozed_in(&self, pane: &str, now: u64) -> Option<&str> {
        self.rows
            .values()
            .find(|row| row.pane == pane && row.snoozed_until > now && !row.deleted())
            .map(|row| row.key.as_str())
    }

    /// Those whose snooze is over at `now`, which are marked as back.
    pub fn wake_due(&mut self, now: u64) -> Vec<SavedThread> {
        let due: Vec<SavedThread> = self
            .rows
            .values()
            .filter(|row| row.snoozed_until > 0 && row.snoozed_until <= now && !row.deleted())
            .map(|row| SavedThread {
                snoozed_until: 0,
                snoozed_at: 0,
                woke: true,
                ..row.clone()
            })
            .collect();
        for row in &due {
            self.keep(row.clone());
        }
        due
    }

    /// A thread that came back was looked at.
    pub fn looked_at(&mut self, key: &str) {
        if let Some(row) = self.get(key).filter(|row| row.woke).cloned() {
            self.keep(SavedThread { woke: false, ..row });
        }
    }

    /// Take a thread from the list. One whose terminal was `open` leaves a mark, so that what is still heard of it
    /// does not bring it back.
    pub fn delete(&mut self, key: &str, open: bool) {
        match self.rows.get(key).cloned() {
            Some(row) if open => self.keep(SavedThread {
                place: ThreadPlace::Deleted,
                title: String::new(),
                ..row
            }),
            Some(_) => self.drop_row(key),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests;
