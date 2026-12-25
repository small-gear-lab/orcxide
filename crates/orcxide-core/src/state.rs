//! What would be left behind if a worktree went.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::git::{self, Error};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// It holds changes or files that are not committed.
    pub changed: bool,
    /// Commits that the base does not have.
    pub ahead: u64,
    /// Since the last commit or the last change to the index.
    pub idle_seconds: u64,
}

/// # Errors
///
/// When `git` fails, as for a worktree that is gone.
pub fn state(worktree: &Path, base: &str) -> Result<State, Error> {
    // Without the lock, `status` does not write the index, whose time says when the worktree was last worked in.
    let status = git::run(worktree, &["--no-optional-locks", "status", "--porcelain"])?;
    let changed = !status.is_empty();
    let range = format!("{base}..HEAD");
    let ahead = git::run(worktree, &["rev-list", "--count", &range, "--"])?;
    let committed = git::run(worktree, &["log", "-1", "--format=%ct"])?;
    let committed: u64 = committed.trim().parse().unwrap_or_default();
    // Git writes the index of a worktree as it is worked in.
    let index = git::run(worktree, &["rev-parse", "--git-path", "index"])?;
    let touched = worktree
        .join(index.trim())
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    Ok(State {
        changed,
        ahead: ahead.trim().parse().unwrap_or_default(),
        idle_seconds: now.saturating_sub(committed.max(touched)),
    })
}

/// Whether merging the worktree's `HEAD` into `base` would change nothing: its commits are there already, as after a
/// squash or a rebase. A merge that conflicts is no proof.
#[must_use]
pub fn landed(worktree: &Path, base: &str) -> bool {
    let merged = git::run(worktree, &["merge-tree", "--write-tree", base, "HEAD"]);
    let tree = format!("{base}^{{tree}}");
    let there = git::run(worktree, &["rev-parse", "--verify", "--quiet", &tree]);
    matches!((merged, there), (Ok(merged), Ok(there)) if merged.trim() == there.trim())
}
