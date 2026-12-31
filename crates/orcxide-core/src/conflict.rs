// What can be done about a conflict and a paused operation follows Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/shared/source-control/listing/source-control-entry-actions.ts
//   src/shared/git/status/git-status-conflict-entries.ts
//   src/main/git/source-control/mutations/git-conflict-operation.ts
//   src/main/git/source-control/mutations/staging.ts
//   src/main/git/source-control/mutations/commit-changes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Conflicts, and the merge, rebase, cherry-pick or revert that stopped on them.

use std::fs;
use std::path::{Path, PathBuf};

use crate::git::{self, Error};

mod prompt;
pub use prompt::{conflict_prompt, review_conflict_prompt};

/// How the two sides disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    BothModified,
    BothAdded,
    DeletedByUs,
    DeletedByThem,
    AddedByUs,
    AddedByThem,
    BothDeleted,
}

impl ConflictKind {
    /// Of the two letters of `git status`.
    pub(crate) fn of(letters: &str) -> Option<Self> {
        Some(match letters {
            "UU" => Self::BothModified,
            "AA" => Self::BothAdded,
            "DU" => Self::DeletedByUs,
            "UD" => Self::DeletedByThem,
            "AU" => Self::AddedByUs,
            "UA" => Self::AddedByThem,
            "DD" => Self::BothDeleted,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// From the top of the workspace.
    pub path: String,
    pub kind: ConflictKind,
    /// The file is in the workspace.
    pub there: bool,
}

/// How a conflict is told to `git` to be solved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Take the file as it is now.
    MarkResolved,
    /// The same, where the other choice is to delete it.
    KeepFile,
    /// Delete the file.
    KeepDeletion,
}

impl Conflict {
    /// A file that is not there can only stay deleted.
    #[must_use]
    pub const fn resolutions(&self) -> &'static [Resolution] {
        match self.kind {
            _ if !self.there => &[Resolution::KeepDeletion],
            ConflictKind::DeletedByUs | ConflictKind::DeletedByThem => {
                &[Resolution::KeepFile, Resolution::KeepDeletion]
            }
            _ => &[Resolution::MarkResolved],
        }
    }
}

fn literal(path: &str) -> String {
    format!(":(top,literal){path}")
}

/// # Errors
///
/// When `git` fails, or `path` is no longer in a conflict that can be solved so.
pub fn resolve(directory: &Path, path: &str, resolution: Resolution) -> Result<(), Error> {
    // Read again: what was shown may be old.
    let found = crate::source::source(directory)?;
    let conflict = found.conflicts.iter().find(|c| c.path == path);
    if !conflict.is_some_and(|c| c.resolutions().contains(&resolution)) {
        return Err(Error::Invalid(crate::words::said(
            "{} has changed since this list was read",
            &[path],
        )));
    }
    let path = literal(path);
    let arguments: &[&str] = match resolution {
        Resolution::KeepDeletion => &["rm", "--force", "--quiet", "--", &path],
        Resolution::MarkResolved | Resolution::KeepFile => &["add", "--", &path],
    };
    git::run(directory, arguments).map(drop)
}

/// What `git` stopped in the middle of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl Operation {
    /// The command of `git` that goes on with it or aborts it.
    #[must_use]
    pub const fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paused {
    pub operation: Operation,
    /// The branch being changed, when it is not the one checked out, as in a rebase.
    pub branch: Option<String>,
}

fn git_directory(directory: &Path) -> Result<PathBuf, Error> {
    let found = git::run(directory, &["rev-parse", "--absolute-git-dir"])?;
    Ok(PathBuf::from(found.trim_end_matches('\n')))
}

fn line(file: &Path) -> Option<String> {
    let read = fs::read_to_string(file).ok()?;
    Some(read.trim().to_owned())
}

/// The first word of what is left of a series of picks or reverts.
fn series(git_directory: &Path) -> Option<Operation> {
    let todo = line(&git_directory.join("sequencer/todo"))?;
    match todo.split_whitespace().next()? {
        "pick" | "p" => Some(Operation::CherryPick),
        "revert" => Some(Operation::Revert),
        _ => None,
    }
}

/// The operation that is paused; `git am` is none that is known here.
///
/// # Errors
///
/// When `git` fails.
pub fn paused(directory: &Path) -> Result<Option<Paused>, Error> {
    let git = git_directory(directory)?;
    let there = |name: &str| git.join(name).exists();
    let operation = if there("MERGE_HEAD") {
        Some(Operation::Merge)
    } else if there("rebase-merge") || (there("rebase-apply") && !there("rebase-apply/applying")) {
        Some(Operation::Rebase)
    } else if there("rebase-apply") {
        None
    } else if there("CHERRY_PICK_HEAD") {
        Some(Operation::CherryPick)
    } else if there("REVERT_HEAD") {
        Some(Operation::Revert)
    } else {
        series(&git)
    };
    Ok(operation.map(|operation| {
        let branch = ["rebase-merge/head-name", "rebase-apply/head-name"]
            .iter()
            .find_map(|name| line(&git.join(name)))
            .and_then(|name| name.strip_prefix("refs/heads/").map(str::to_owned));
        Paused { operation, branch }
    }))
}

/// What aborting would throw away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Abort {
    pub operation: Operation,
    pub top: PathBuf,
    /// Files whose uncommitted content is lost.
    pub files: Vec<String>,
    /// The subjects of the commits made since the operation started, which the branch loses.
    pub commits: Vec<String>,
    /// Tells this run of the operation and its step apart from another.
    run: String,
}

/// The paths of `git status` that the abort puts back.
fn put_back(top: &Path, operation: Operation) -> Result<Vec<String>, Error> {
    let status = git::run_lossy(
        top,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--no-renames",
            "--untracked-files=no",
        ],
    )?;
    let files = status.split('\0').filter_map(|record| {
        let (kind, rest) = record.split_once(' ')?;
        match kind {
            // A rebase is aborted by resetting everything; the others keep what was not staged.
            "1" if operation == Operation::Rebase || !rest.starts_with('.') => {
                rest.splitn(8, ' ').last()
            }
            "u" => rest.splitn(10, ' ').last(),
            _ => None,
        }
    });
    Ok(files.map(str::to_owned).collect())
}

/// Files `git` does not know that are where the start of a rebase has one.
fn in_the_way(top: &Path, start: &str) -> Result<Vec<String>, Error> {
    let changed = git::run_lossy(
        top,
        &["diff", "--name-only", "-z", "--no-renames", "HEAD", start],
    )?;
    let changed: Vec<String> = changed
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(literal)
        .collect();
    let mut found = Vec::new();
    // So many at a time that the command line stays short enough.
    for paths in changed.chunks(200) {
        let mut arguments = vec!["ls-files", "--others", "--full-name", "-z", "--"];
        arguments.extend(paths.iter().map(String::as_str));
        let others = git::run_lossy(top, &arguments)?;
        let others = others.split('\0').filter(|path| !path.is_empty());
        found.extend(others.map(str::to_owned));
    }
    Ok(found)
}

/// # Errors
///
/// When `git` fails, or nothing is paused.
pub fn abort_plan(directory: &Path) -> Result<Abort, Error> {
    let top = git::run(directory, &["rev-parse", "--show-toplevel"])?;
    let top = PathBuf::from(top.trim_end_matches('\n'));
    let paused = paused(&top)?
        .ok_or_else(|| Error::Invalid(crate::words::said("nothing is paused", &[])))?;
    let operation = paused.operation;
    let git_directory = git_directory(&top)?;
    let read = |name: &str| line(&git_directory.join(name));
    // Where the commits of the operation start, and what tells its step.
    let (start, step) = match operation {
        Operation::Merge => (None, read("MERGE_HEAD")),
        Operation::Rebase => (
            read("rebase-merge/onto").or_else(|| read("rebase-apply/onto")),
            read("rebase-merge/msgnum").or_else(|| read("rebase-apply/next")),
        ),
        Operation::CherryPick => (read("sequencer/head"), read("CHERRY_PICK_HEAD")),
        Operation::Revert => (read("sequencer/head"), read("REVERT_HEAD")),
    };
    let commits = match &start {
        Some(start) => {
            let range = format!("{start}..HEAD");
            let log = git::run_lossy(&top, &["log", "--format=%s", &range, "--"])?;
            log.lines().map(str::to_owned).collect()
        }
        None => Vec::new(),
    };
    let mut files = put_back(&top, operation)?;
    let original = read("rebase-merge/orig-head").or_else(|| read("rebase-apply/orig-head"));
    if let Some(original) = &original {
        files.extend(in_the_way(&top, original)?);
    }
    files.sort();
    files.dedup();
    let head = git::run(&top, &["rev-parse", "HEAD"])?;
    let run = format!("{} {start:?} {step:?} {original:?}", head.trim());
    Ok(Abort {
        operation,
        top,
        files,
        commits,
        run,
    })
}

/// Abort what `plan` was made of; nothing when it would now lose something else.
///
/// # Errors
///
/// When it has changed, or `git` fails.
pub fn abort(plan: &Abort) -> Result<(), Error> {
    if abort_plan(&plan.top)? != *plan {
        return Err(Error::Invalid(crate::words::said(
            "it has changed since you were asked: look again",
            &[],
        )));
    }
    git::run(&plan.top, &[plan.operation.command(), "--abort"]).map(drop)
}

/// Go on with the operation, with the message `git` prepared.
///
/// # Errors
///
/// When `git` refuses, as it does while there are conflicts.
pub fn proceed(directory: &Path, operation: Operation) -> Result<(), Error> {
    if paused(directory)?.map(|p| p.operation) != Some(operation) {
        return Err(Error::Invalid(crate::words::said(
            "it is no longer paused",
            &[],
        )));
    }
    let arguments: &[&str] = match operation {
        // `strip` drops the comments that name the conflicts, as an editor would.
        Operation::Merge => &["commit", "--no-edit", "--cleanup=strip"],
        Operation::Rebase => &["rebase", "--continue"],
        Operation::CherryPick => &["cherry-pick", "--continue"],
        Operation::Revert => &["revert", "--continue"],
    };
    // Nobody is there to edit a message.
    let output = git::command(directory)
        .env("GIT_EDITOR", "true")
        .args(arguments)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let said = [output.stderr, output.stdout].concat();
    Err(Error::Git(String::from_utf8_lossy(&said).trim().to_owned()))
}

#[cfg(test)]
mod tests;
