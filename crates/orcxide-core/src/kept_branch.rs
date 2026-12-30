// The order of the steps of a force delete and what refuses it follow Orca (https://github.com/stablyai/orca),
// commits 544803b9c and ff0a65441:
//   src/main/git/worktrees/removal/worktree-branch-removal.ts
//   src/main/git/worktrees/removal/verified-merged-branch-guard.ts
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
    /// It is a default branch, which is kept.
    Protected,
    /// Whether it is a default branch could not be told.
    Unverified,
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

/// What keeps `branch` from being deleted: `Protected` when it is `main`, `master`, `init.defaultBranch`, what the
/// main checkout has, or the default of a remote; `Unverified` when `git` could not say.
#[must_use]
pub fn protection(git: &dyn Git, repository: &Path, branch: &str) -> Option<Refusal> {
    if branch.eq_ignore_ascii_case("main") || branch.eq_ignore_ascii_case("master") {
        return Some(Refusal::Protected);
    }
    match is_a_default(git, repository, branch) {
        Ok(true) => Some(Refusal::Protected),
        Ok(false) => None,
        Err(_) => Some(Refusal::Unverified),
    }
}

fn is_a_default(git: &dyn Git, repository: &Path, branch: &str) -> Result<bool, Error> {
    let same = |said: &str, expected: &str| said.trim().eq_ignore_ascii_case(expected);
    let configured = git.run(
        repository,
        &["config", "--get", "--default", "", "init.defaultBranch"],
    )?;
    if same(&configured, branch) {
        return Ok(true);
    }
    // The first of the list is the main checkout, also when this is another or the repository is bare.
    let worktrees = list_with(git, repository)?;
    let main = worktrees.first().and_then(|w| w.branch.as_deref());
    if main.is_some_and(|main| main.eq_ignore_ascii_case(branch)) {
        return Ok(true);
    }
    let remotes = git.run(repository, &["remote"])?;
    // `origin` also when it is not configured: its refs may still be there.
    for remote in remotes.lines().chain(["origin"]) {
        let prefix = format!("refs/remotes/{remote}/");
        // Also one that points at a ref that is gone. With `--quiet` a ref that is no symbolic one, or none, is said
        // by failing without a word.
        let asked = git.run(
            repository,
            &["symbolic-ref", "--quiet", &format!("{prefix}HEAD")],
        );
        let head = match asked {
            Ok(head) => head,
            Err(Error::Git(said)) if said.is_empty() => continue,
            Err(error) => return Err(error),
        };
        if same(&head, &format!("{prefix}{branch}")) {
            return Ok(true);
        }
    }
    Ok(false)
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
    if let Some(refusal) = protection(&Local, repository, branch) {
        return Err(refusal);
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
