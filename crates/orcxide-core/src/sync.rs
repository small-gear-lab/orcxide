// Pulling as configured with a merge as the way out, what a rebase onto the base takes along, and pushing with a
// lease follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/git/remotes/remote.ts
//   src/shared/git/remotes/git-remote-error.ts
//   src/shared/source-control/dropdown/source-control-dropdown-remote-items.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Bringing a branch and its remote back together. What rewrites commits, or removes them from the remote, is planned
//! first, so that it can be asked about with what it takes named; and it is done only while that still holds.

use std::path::Path;

use crate::git::{self, Error};
use crate::source::{push, source};
use crate::worktree::base_ref;

fn line(directory: &Path, arguments: &[&str]) -> Result<String, Error> {
    Ok(git::run_lossy(directory, arguments)?.trim().to_owned())
}

/// A setting of git, when it is made.
fn setting(directory: &Path, name: &str) -> Option<String> {
    line(directory, &["config", "--get", name]).ok()
}

/// The commits of `range`, newest first, each with its short id, subject and author.
fn commits(directory: &Path, range: &[&str]) -> Result<Vec<String>, Error> {
    let mut arguments = vec!["log", "--format=%h %s (%an)"];
    arguments.extend(range);
    arguments.push("--");
    let log = git::run_lossy(directory, &arguments)?;
    Ok(log.lines().map(str::to_owned).collect())
}

fn branch(directory: &Path) -> Result<String, Error> {
    line(directory, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map_err(|_| Error::Invalid("check out a branch first".to_owned()))
}

/// Whether a pull of this branch rebases it, as `pull.rebase` or `branch.<name>.rebase` say.
fn pull_rebases(directory: &Path) -> bool {
    let of_branch = branch(directory)
        .ok()
        .and_then(|branch| setting(directory, &format!("branch.{branch}.rebase")));
    of_branch
        .or_else(|| setting(directory, "pull.rebase"))
        .is_some_and(|value| !matches!(value.as_str(), "false" | "no" | "off" | "0" | ""))
}

/// Take what is new on the upstream. Branches that have parted are merged, unless the repository says to rebase or
/// to take only what needs neither.
///
/// # Errors
///
/// When `git` fails, as it does when a merge or a rebase stops at a conflict.
pub fn pull(directory: &Path) -> Result<(), Error> {
    let mut arguments = vec!["pull", "-q", "--no-edit"];
    // Git refuses to choose by itself; a merge loses nothing.
    if !pull_rebases(directory) && setting(directory, "pull.ff").is_none() {
        arguments.push("--no-rebase");
    }
    git::run(directory, &arguments).map(drop)
}

/// Pull with a merge commit, also where the settings allow only a fast-forward: for when that was agreed to.
///
/// # Errors
///
/// As [`pull`].
pub fn pull_merging(directory: &Path) -> Result<(), Error> {
    let arguments = ["pull", "-q", "--no-edit", "--no-rebase", "--no-ff"];
    git::run(directory, &arguments).map(drop)
}

/// What a pull would do now to a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pulling {
    /// Nothing that needs to be asked about.
    Freely,
    /// The branches have parted and it is pulled with a rebase, which rewrites these commits.
    Rewriting(Vec<String>),
    /// The branches have parted and the settings allow only a fast-forward: these commits of the remote need a merge.
    Parted(Vec<String>),
}

/// The remote is asked first.
///
/// # Errors
///
/// When `git` fails.
pub fn pull_plan(directory: &Path) -> Result<Pulling, Error> {
    git::run(directory, &["fetch", "-q"])?;
    let parted = source(directory)?
        .apart
        .is_some_and(|(ahead, behind)| ahead > 0 && behind > 0);
    if !parted {
        return Ok(Pulling::Freely);
    }
    if pull_rebases(directory) {
        return commits(directory, &["@{upstream}..HEAD"]).map(Pulling::Rewriting);
    }
    if setting(directory, "pull.ff").is_some_and(|value| value == "only") {
        return commits(directory, &["HEAD..@{upstream}"]).map(Pulling::Parted);
    }
    Ok(Pulling::Freely)
}

/// Pull what is on the remote, and push what is only here; with `merging`, as [`pull_merging`] does.
///
/// # Errors
///
/// When `git` fails; nothing is pushed when the pull does not go through.
pub fn sync(directory: &Path, merging: bool) -> Result<(), Error> {
    git::run(directory, &["fetch", "-q"])?;
    let apart = source(directory)?.apart;
    let Some((_, behind)) = apart else {
        return Err(Error::Invalid("publish the branch first".to_owned()));
    };
    if behind > 0 && merging {
        pull_merging(directory)?;
    } else if behind > 0 {
        pull(directory)?;
    }
    if source(directory)?.apart.is_some_and(|(ahead, _)| ahead > 0) {
        push(directory)?;
    }
    Ok(())
}

/// A push that replaces what the remote has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overwrite {
    pub branch: String,
    /// The branch on the remote, as `origin/topic`.
    pub upstream: String,
    remote: String,
    there: String,
    /// What the remote is to have still when it is overwritten.
    expected: String,
    /// The commits of the remote that are not in this branch.
    pub lost: Vec<String>,
}

/// What a push with `--force-with-lease` would replace now. The remote is asked first.
///
/// # Errors
///
/// When the branch has no upstream, or `git` fails.
pub fn overwrite_plan(directory: &Path) -> Result<Overwrite, Error> {
    let branch = branch(directory)?;
    let unpublished = || Error::Invalid("publish the branch first".to_owned());
    let remote = setting(directory, &format!("branch.{branch}.remote")).ok_or_else(unpublished)?;
    let there = setting(directory, &format!("branch.{branch}.merge")).ok_or_else(unpublished)?;
    if remote.starts_with('-') {
        return Err(unpublished());
    }
    git::run(directory, &["fetch", "-q", &remote])?;
    let followed = line(directory, &["rev-parse", "--abbrev-ref", "@{upstream}"])?;
    let expected = line(directory, &["rev-parse", "--verify", "@{upstream}"])?;
    let lost = commits(directory, &[&format!("HEAD..{expected}")])?;
    Ok(Overwrite {
        branch,
        upstream: followed,
        remote,
        there,
        expected,
        lost,
    })
}

/// Push over what was planned. The remote refuses when it has something else by now.
///
/// # Errors
///
/// When another branch is checked out by now, or `git` fails.
pub fn force_push(directory: &Path, plan: &Overwrite) -> Result<(), Error> {
    if branch(directory)? != plan.branch {
        return Err(changed());
    }
    let lease = format!("--force-with-lease={}:{}", plan.there, plan.expected);
    let what = format!("HEAD:{}", plan.there);
    git::run(directory, &["push", "-q", &lease, &plan.remote, &what]).map(drop)
}

fn changed() -> Error {
    Error::Invalid("the branch changed meanwhile: nothing was done, try again".to_owned())
}

/// The branch of a remote that this one is rebased onto, as `origin/main`: the base of the repository, when that is
/// one and not the branch that is followed.
#[must_use]
pub fn rebase_base(directory: &Path) -> Option<String> {
    let base = base_ref(directory).ok()?;
    let remote = format!("refs/remotes/{base}");
    git::run(directory, &["rev-parse", "--verify", "--quiet", &remote])
        .is_ok()
        .then_some(base)
}

/// A rebase onto the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebase {
    pub base: String,
    head: String,
    /// The commits of the branch, which get new ids.
    pub rewritten: Vec<String>,
    /// How many of them are on the upstream already, so that a push has to overwrite them there.
    pub pushed: usize,
}

/// What rebasing onto the base would rewrite now. The base is fetched first.
///
/// # Errors
///
/// When there is no base on a remote, changes are not committed, there is nothing new in the base, or `git` fails.
pub fn rebase_plan(directory: &Path) -> Result<Rebase, Error> {
    branch(directory)?;
    let base = rebase_base(directory)
        .ok_or_else(|| Error::Invalid("choose a remote base branch to rebase from".to_owned()))?;
    let (remote, there) = base.split_once('/').unwrap_or((&base, ""));
    if remote.starts_with('-') || there.starts_with('-') {
        return Err(Error::Invalid(format!("{base:?} is not a branch name")));
    }
    git::run(directory, &["fetch", "-q", remote, there])?;
    let changes = ["status", "--porcelain", "--untracked-files=no"];
    if !line(directory, &changes)?.is_empty() {
        return Err(Error::Invalid("commit or stash changes first".to_owned()));
    }
    let behind = commits(directory, &[&format!("HEAD..{base}")])?;
    if behind.is_empty() {
        return Err(Error::Invalid(format!("there is nothing new in {base}")));
    }
    let own = format!("{base}..HEAD");
    let rewritten = commits(directory, &[&own])?;
    let unpushed = commits(directory, &[&own, "--not", "@{upstream}"]);
    let pushed = unpushed.map_or(0, |unpushed| rewritten.len() - unpushed.len());
    Ok(Rebase {
        head: line(directory, &["rev-parse", "HEAD"])?,
        base,
        rewritten,
        pushed,
    })
}

/// Rebase as planned. A conflict leaves the rebase paused.
///
/// # Errors
///
/// When the branch changed since, or `git` fails or stops.
pub fn rebase(directory: &Path, plan: &Rebase) -> Result<(), Error> {
    if line(directory, &["rev-parse", "HEAD"])? != plan.head {
        return Err(changed());
    }
    // Other branches that point into the range are not to be moved along.
    let arguments = ["rebase", "-q", "--no-update-refs", &plan.base];
    git::run(directory, &arguments).map(drop)
}

/// The commit that amending replaces, and whether the upstream has it.
///
/// # Errors
///
/// When there is no commit, or `git` fails.
pub fn amend_plan(directory: &Path) -> Result<(String, bool), Error> {
    let last = commits(directory, &["-1", "HEAD"])?;
    let last = last.into_iter().next();
    let last = last.ok_or_else(|| Error::Invalid("there is no commit to amend".to_owned()))?;
    let there = ["merge-base", "--is-ancestor", "HEAD", "@{upstream}"];
    Ok((last, git::run(directory, &there).is_ok()))
}

#[cfg(test)]
mod tests;
