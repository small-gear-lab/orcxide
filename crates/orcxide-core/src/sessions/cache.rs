//! What was read of each transcript, so that a list does not read every file again.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::{Session, databases};

/// Raised when what is read of a transcript changes.
const VERSION: u32 = 3;

/// What tells that a file is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    modified: u128,
    size: u64,
}

impl Stamp {
    /// Of `file` together with the files `beside` it, which may be missing.
    pub fn of(file: &Path, beside: &[PathBuf]) -> Option<Self> {
        let metadata = fs::metadata(file).ok()?;
        let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let first = Self {
            modified: modified.as_nanos(),
            size: metadata.len(),
        };
        Some(first.with(beside))
    }

    /// Of a row that was changed at `millis` since 1970; `revision` stands for what it holds.
    pub fn of_row(millis: u64, revision: u64) -> Self {
        Self {
            modified: u128::from(millis) * 1_000_000,
            size: revision,
        }
    }

    /// Together with `files` too.
    pub fn with(self, files: &[PathBuf]) -> Self {
        files
            .iter()
            .filter_map(|file| Self::of(file, &[]))
            .fold(self, |all, next| Self {
                modified: all.modified.max(next.modified),
                size: all.size.saturating_add(next.size),
            })
    }

    /// Seconds since 1970 of the newest change.
    pub fn seconds(self) -> u64 {
        u64::try_from(self.modified / 1_000_000_000).unwrap_or(u64::MAX)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    id: String,
    directory: Option<PathBuf>,
    title: String,
    text: String,
    preview: String,
    branch: Option<String>,
    model: Option<String>,
    empty: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    stamp: Stamp,
    /// Absent for a transcript without anything to list.
    session: Option<Kept>,
}

/// What a transcript was found to hold.
pub enum Known {
    /// Nothing to list.
    Nothing,
    Listed(Box<Session>),
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    version: u32,
    files: BTreeMap<PathBuf, Entry>,
    #[serde(skip)]
    changed: bool,
}

impl Cache {
    /// What is in `file`; empty when there is none, or it is of another version of this program.
    pub fn read(file: &Path) -> Self {
        fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|cache| cache.version == VERSION)
            .unwrap_or_else(|| Self {
                version: VERSION,
                ..Self::default()
            })
    }

    /// What was read of `transcript` when it was as it is now; absent when it has to be read.
    pub fn get(
        &self,
        agent: &'static str,
        transcript: &Path,
        stamp: Stamp,
        modified: u64,
    ) -> Option<Known> {
        let entry = self.files.get(transcript).filter(|e| e.stamp == stamp)?;
        let listed = |kept: &Kept| {
            Known::Listed(Box::new(Session {
                agent,
                id: kept.id.clone(),
                directory: kept.directory.clone(),
                title: kept.title.clone(),
                modified,
                created: modified,
                file: PathBuf::new(),
                text: kept.text.clone(),
                preview: kept.preview.clone(),
                branch: kept.branch.clone(),
                model: kept.model.clone(),
                empty: kept.empty,
            }))
        };
        Some(entry.session.as_ref().map_or(Known::Nothing, listed))
    }

    pub fn put(&mut self, transcript: PathBuf, stamp: Stamp, session: Option<&Session>) {
        let session = session.map(|s| Kept {
            id: s.id.clone(),
            directory: s.directory.clone(),
            title: s.title.clone(),
            text: s.text.clone(),
            preview: s.preview.clone(),
            branch: s.branch.clone(),
            model: s.model.clone(),
            empty: s.empty,
        });
        self.files.insert(transcript, Entry { stamp, session });
        self.changed = true;
    }

    /// Forget the rows of the databases that were just listed which are not among `alive`: what was deleted there
    /// does not stay behind here.
    pub fn forget_rows<'a>(&mut self, listed: &[PathBuf], alive: impl Iterator<Item = &'a Path>) {
        let alive: HashSet<&Path> = alive.collect();
        let before = self.files.len();
        self.files.retain(|key, _| {
            alive.contains(key.as_path())
                || databases::split(key).is_none_or(|(file, _)| !listed.iter().any(|l| l == file))
        });
        self.changed |= self.files.len() != before;
    }

    /// Write it when it has more than before, without the files that are gone. Only the user can read it, as it
    /// holds what was said.
    pub fn write(mut self, file: &Path) {
        if !self.changed {
            return;
        }
        self.files.retain(|transcript, _| {
            databases::split(transcript)
                .map_or(transcript.as_path(), |(file, _)| file)
                .exists()
        });
        let Ok(bytes) = serde_json::to_vec(&self) else {
            return;
        };
        let next = file.with_extension(format!("next-{}", std::process::id()));
        let written = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| {
                OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&next)
            })
            .and_then(|mut open| open.write_all(&bytes))
            .and_then(|()| fs::rename(&next, file));
        // Without it the next list only takes longer.
        drop(written);
    }
}
