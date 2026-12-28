// The order of the steps of a force delete and what refuses it follow Orca (https://github.com/stablyai/orca),
// commit 544803b9c:
//   src/main/git/worktrees/removal/worktree-branch-removal.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A branch that was kept when its worktree was removed, because it is not merged, and deleting it after all.

use std::path::Path;

use crate::git::{self, Error, Git, Local};
use crate::worktree::list_with;

/// Why a kept branch is not force-deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    CheckedOut,
    /// It is not where it was when it was kept.
    Moved,
    /// What `git` said.
    Failed(String),
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self::Failed(error.to_string())
    }
}

fn checked_out(git: &dyn Git, repository: &Path, branch: &str) -> Result<bool, Error> {
    Ok(list_with(git, repository)?
        .iter()
        .any(|worktree| worktree.branch.as_deref() == Some(branch)))
}

fn full(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

/// The commit of `branch`, when it is still there and no worktree has it: it was kept.
#[must_use]
pub fn kept_branch(repository: &Path, branch: &str) -> Option<String> {
    let commit = format!("{}^{{commit}}", full(branch));
    let head = git::run(repository, &["rev-parse", "--verify", "--quiet", &commit]).ok()?;
    let head = head.trim().to_owned();
    let free = !checked_out(&Local, repository, branch).unwrap_or(true);
    (free && !head.is_empty()).then_some(head)
}

/// The commits that only `branch` has, as `abc1234 subject`, the newest first: what deleting it loses.
///
/// # Errors
///
/// When `git` fails.
pub fn commits_only_in(repository: &Path, branch: &str) -> Result<Vec<String>, Error> {
    let exclude = format!("--exclude={}", full(branch));
    let said = git::run(
        repository,
        &[
            "log",
            "--format=%h %s",
            &full(branch),
            "--not",
            // `--exclude` takes the name below `refs/heads/` for `--branches`.
            &exclude.replace("refs/heads/", ""),
            "--branches",
            "--remotes",
            "--tags",
            "--",
        ],
    )?;
    Ok(said.lines().map(str::to_owned).collect())
}

/// Delete `branch` although it is not merged, when it is still at `head`.
///
/// # Errors
///
/// When a worktree has it, when it moved, or when `git` fails.
pub fn force_delete_branch(repository: &Path, branch: &str, head: &str) -> Result<(), Refusal> {
    if branch.is_empty() || head.is_empty() {
        return Err(Refusal::Failed(crate::words::said(
            "Invalid branch name",
            &[],
        )));
    }
    if checked_out(&Local, repository, branch)? {
        return Err(Refusal::CheckedOut);
    }
    let name = full(branch);
    // Compare and delete: a branch that moved since the question stays. `--no-deref` never deletes another ref
    // through a symbolic one.
    git::run(repository, &["update-ref", "--no-deref", "-d", &name, head])
        .map_err(|_| Refusal::Moved)?;
    // A worktree may have taken it up meanwhile.
    if !matches!(checked_out(&Local, repository, branch), Ok(false)) {
        git::run(repository, &["update-ref", "--no-deref", &name, head, ""])?;
        return Err(Refusal::CheckedOut);
    }
    // There may be nothing to remove.
    let _ = git::run(
        repository,
        &["config", "--remove-section", &format!("branch.{branch}")],
    );
    Ok(())
}
