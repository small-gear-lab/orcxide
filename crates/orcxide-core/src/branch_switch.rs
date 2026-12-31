// The list of the branch picker and the guarded switch are ported from Orca (https://github.com/stablyai/orca),
// commit 2f0351315a:
//   src/shared/git/branch-switch-target.ts
//   src/renderer/src/components/right-sidebar/source-control/branches/branch-picker-rows.ts
//   src/main/git/worktrees/checkout/branch-switch.ts
//   src/main/git/worktrees/checkout/branch-switch-target.ts
//   src/shared/host-copy/branch-switch-host-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The branches that a checkout can be switched to, and the switch, which refuses where it would lose something.

use std::path::{Path, PathBuf};

use crate::git::{self, Error};
use crate::words::said;

const LOCAL_BRANCH_WINDOW: usize = 50;
const ROW_LIMIT: usize = 100;

/// Whether git takes `name` for a new branch, as far as can be told without asking it.
#[must_use]
pub fn valid_branch_name(name: &str) -> bool {
    !(name.is_empty()
        || name == "@"
        || name == "HEAD"
        || name.starts_with('-')
        || name.ends_with('.')
        || name.contains("..")
        || name.contains("@{")
        || name
            .chars()
            .any(|c| c.is_ascii_control() || " ~^:?*[\\".contains(c))
        || name.split('/').any(|part| {
            part.is_empty()
                || part != part.trim()
                || part.starts_with('.')
                || part.as_bytes().ends_with(b".lock")
        }))
}

/// A local branch as the picker knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBranch {
    pub name: String,
    /// When it was last committed to, in seconds since 1970.
    pub committed_at: u64,
    /// The worktree that holds it.
    pub worktree: Option<PathBuf>,
    /// Whether it is the one of the checkout that was asked about.
    pub current: bool,
}

/// A branch of a remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteBranch {
    /// With the remote: `origin/main`.
    pub name: String,
    /// Without it.
    pub local_name: String,
}

/// # Errors
///
/// When `git` fails.
pub fn local_branches(directory: &Path) -> Result<Vec<LocalBranch>, Error> {
    let output = git::run(
        directory,
        &[
            "for-each-ref",
            "--format=%(refname:lstrip=2)%09%(committerdate:unix)%09%(HEAD)%09%(worktreepath)",
            "refs/heads",
        ],
    )?;
    Ok(output
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            Some(LocalBranch {
                name: fields.next()?.to_owned(),
                committed_at: fields.next()?.parse().unwrap_or_default(),
                current: fields.next()? == "*",
                worktree: fields.next().filter(|p| !p.is_empty()).map(PathBuf::from),
            })
        })
        .collect())
}

fn remotes(directory: &Path) -> Result<Vec<String>, Error> {
    let mut remotes: Vec<String> = git::run(directory, &["remote"])?
        .lines()
        .map(str::to_owned)
        .collect();
    // The longest first: `a/b` is a remote of its own beside `a`.
    remotes.sort_by_key(|remote| std::cmp::Reverse(remote.len()));
    Ok(remotes)
}

/// The branches of the remotes whose name holds `query`, the last committed to first.
///
/// # Errors
///
/// When `git` fails.
pub fn remote_branches(directory: &Path, query: &str) -> Result<Vec<RemoteBranch>, Error> {
    let remotes = remotes(directory)?;
    let output = git::run(
        directory,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:lstrip=2)%09%(symref)",
            "refs/remotes",
        ],
    )?;
    let query = query.to_lowercase();
    Ok(output
        .lines()
        .filter_map(|line| {
            // `origin/HEAD` only names another one.
            let (name, symref) = line.split_once('\t')?;
            if !symref.is_empty() || !name.to_lowercase().contains(&query) {
                return None;
            }
            let local = remotes
                .iter()
                .find_map(|remote| name.strip_prefix(remote)?.strip_prefix('/'))?;
            Some(RemoteBranch {
                name: name.to_owned(),
                local_name: local.to_owned(),
            })
        })
        .take(ROW_LIMIT)
        .collect())
}

/// What a row of the picker switches to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchTarget {
    Local(String),
    /// With the remote: `origin/main`.
    Remote(String),
    New(String),
}

impl SwitchTarget {
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Local(name) | Self::Remote(name) | Self::New(name) => name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRow {
    pub target: SwitchTarget,
    pub current: bool,
    pub committed_at: Option<u64>,
    /// Names exactly what was typed, directly or as its remote branch.
    pub exact: bool,
}

/// The rows for what was typed.
///
/// The current branch, the one so named, those that start with it, the rest, then those of the remotes, and the
/// offer to make it. Branches held by other worktrees are left out. `remote` must be what was found for this very
/// query.
#[must_use]
pub fn picker_rows(local: &[LocalBranch], remote: &[RemoteBranch], query: &str) -> Vec<PickerRow> {
    let name = query.trim();
    let lower = name.to_lowercase();
    let is_local = |name: &str| local.iter().any(|branch| branch.name == name);
    let typed_remote = (!is_local(name))
        .then(|| remote.iter().find(|r| r.name == name))
        .flatten();

    let mut listed: Vec<&LocalBranch> = local
        .iter()
        .filter(|b| b.current || b.worktree.is_none())
        .collect();
    listed.sort_by_key(|b| (!b.current, std::cmp::Reverse(b.committed_at)));

    let mut groups: [Vec<PickerRow>; 4] = Default::default();
    for branch in listed {
        let label = branch.name.to_lowercase();
        let exact = !branch.current
            && (branch.name == name || typed_remote.is_some_and(|r| r.local_name == branch.name));
        let group = if branch.current {
            0
        } else if exact {
            1
        } else if label.starts_with(&lower) {
            2
        } else if label.contains(&lower) {
            3
        } else {
            continue;
        };
        groups[group].push(PickerRow {
            target: SwitchTarget::Local(branch.name.clone()),
            current: branch.current,
            committed_at: Some(branch.committed_at),
            exact,
        });
    }
    let mut rows: Vec<PickerRow> = groups.into_iter().flatten().collect();
    rows.truncate(LOCAL_BRANCH_WINDOW);

    let named = |r: &RemoteBranch| r.local_name == name || r.name == name;
    let can_create = valid_branch_name(name) && !is_local(name) && !remote.iter().any(named);
    for branch in remote.iter().filter(|r| !is_local(&r.local_name)) {
        if rows.len() >= ROW_LIMIT - usize::from(can_create) {
            break;
        }
        rows.push(PickerRow {
            target: SwitchTarget::Remote(branch.name.clone()),
            current: false,
            committed_at: None,
            exact: named(branch),
        });
    }
    if can_create {
        rows.push(PickerRow {
            target: SwitchTarget::New(name.to_owned()),
            current: false,
            committed_at: None,
            exact: true,
        });
    }
    rows
}

/// How a switch went that did not go as asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchFailure {
    /// Nothing changed. The second is the local branch that already has the name, which can be switched to instead.
    Refused(String, Option<String>),
    /// The checkout is on the branch, and git still reported something.
    Landed(String),
}

const fn refused(reason: String) -> SwitchFailure {
    SwitchFailure::Refused(reason, None)
}

fn failed(error: &Error) -> SwitchFailure {
    refused(error.to_string())
}

/// What `git status` says of the files that are in the way of a switch.
#[derive(Default)]
struct Changes {
    head: String,
    branch: Option<String>,
    /// Each changed or unknown file once.
    paths: Vec<String>,
    submodule: Option<String>,
}

fn changes(directory: &Path) -> Result<Changes, Error> {
    let status = git::run_lossy(
        directory,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            // What a submodule's `ignore` setting hides would be overwritten all the same.
            "--ignore-submodules=none",
        ],
    )?;
    let mut changes = Changes::default();
    for record in status.split('\0') {
        let Some((kind, rest)) = record.split_once(' ') else {
            continue;
        };
        match kind {
            "#" => match rest.split_once(' ') {
                Some(("branch.oid", oid)) => oid.clone_into(&mut changes.head),
                Some(("branch.head", head)) if head != "(detached)" => {
                    changes.branch = Some(head.to_owned());
                }
                _ => {}
            },
            "1" | "u" => {
                let fields = if kind == "1" { 8 } else { 10 };
                let Some(path) = rest.splitn(fields, ' ').last() else {
                    continue;
                };
                // `S<c><m><u>`: a submodule, with a new commit, changed files or unknown files.
                let sub = rest.split(' ').nth(1).unwrap_or_default();
                if let Some(flags) = sub.strip_prefix('S') {
                    // Unknown files alone are left where they are.
                    if flags == "..U" {
                        continue;
                    }
                    changes.submodule.get_or_insert_with(|| path.to_owned());
                }
                changes.paths.push(path.to_owned());
            }
            "?" => changes.paths.push(rest.to_owned()),
            _ => {}
        }
    }
    Ok(changes)
}

/// Why the changes of the checkout keep it from being switched.
fn changed_files_reason(changes: &Changes) -> Option<String> {
    if let Some(submodule) = &changes.submodule {
        return Some(said(
            "Commit, stash or clean the changes inside submodule {} before switching branches.",
            &[submodule],
        ));
    }
    let first = changes.paths.first()?;
    Some(if changes.paths.len() == 1 {
        said(
            "Commit or discard 1 changed file ({}) before switching branches.",
            &[first],
        )
    } else {
        said(
            "Commit or discard {} changed files before switching branches.",
            &[&changes.paths.len().to_string()],
        )
    })
}

/// How many files are changed, for the line that the picker shows before anything is chosen.
///
/// # Errors
///
/// When `git` fails.
pub fn changed_count(directory: &Path) -> Result<usize, Error> {
    Ok(changes(directory)?.paths.len())
}

/// The branch to end on, and the remote branch it is to be made to follow.
struct Resolved {
    branch: String,
    start: Option<String>,
}

fn resolve(directory: &Path, target: &SwitchTarget) -> Result<Resolved, SwitchFailure> {
    let invalid = || {
        refused(said(
            "This branch name is invalid. Choose a different name.",
            &[],
        ))
    };
    let name = target.name();
    if !valid_branch_name(name) {
        return Err(invalid());
    }
    let gone = || {
        refused(said(
            "This branch is no longer available. Refresh the branch list and choose another branch.",
            &[],
        ))
    };
    let there = |full: &str| git::run(directory, &["rev-parse", "--verify", "-q", full]).is_ok();
    let plain = |branch: &str| Resolved {
        branch: branch.to_owned(),
        start: None,
    };
    match target {
        SwitchTarget::New(_) => {
            git::run(directory, &["check-ref-format", "--branch", name]).map_err(|_| invalid())?;
            Ok(plain(name))
        }
        SwitchTarget::Local(_) => {
            if !there(&format!("refs/heads/{name}")) {
                return Err(gone());
            }
            Ok(plain(name))
        }
        SwitchTarget::Remote(_) => {
            let full = format!("refs/remotes/{name}");
            if !there(&full) {
                return Err(gone());
            }
            let tracking = git::run(
                directory,
                &[
                    "for-each-ref",
                    "--format=%(refname:lstrip=2)%09%(upstream)%09%(upstream:remoteref)",
                    "refs/heads",
                ],
            )
            .map_err(|e| failed(&e))?;
            let trackers: Vec<(&str, &str)> = tracking
                .lines()
                .filter_map(|line| {
                    let (local, rest) = line.split_once('\t')?;
                    let (upstream, there) = rest.split_once('\t')?;
                    (upstream == full).then_some((local, there))
                })
                .collect();
            // The one of the same name, when several follow it.
            let tracker = trackers
                .iter()
                .find(|(local, there)| there.strip_prefix("refs/heads/") == Some(local))
                .or_else(|| trackers.first());
            if let Some((local, _)) = tracker {
                return Ok(plain(local));
            }
            let remotes = remotes(directory).map_err(|_| {
                refused(said(
                    "orcxide couldn't read this repository's remotes. Check its remote settings in a terminal, then try again.",
                    &[],
                ))
            })?;
            let local = remotes
                .iter()
                .find_map(|remote| name.strip_prefix(remote)?.strip_prefix('/'))
                .ok_or_else(|| {
                    refused(said(
                        "This remote is no longer configured. Fetch from a configured remote, then try again.",
                        &[],
                    ))
                })?;
            if there(&format!("refs/heads/{local}")) {
                return Err(collision(local));
            }
            Ok(Resolved {
                branch: local.to_owned(),
                start: Some(full),
            })
        }
    }
}

fn collision(branch: &str) -> SwitchFailure {
    SwitchFailure::Refused(
        said(
            "A local branch named {} already exists. Switch to that branch instead.",
            &[branch],
        ),
        Some(branch.to_owned()),
    )
}

/// Why nothing is to be done to the checkout as it is. `creating` keeps the changes, as a new branch starts here.
fn refusal(directory: &Path, changes: &Changes, creating: bool) -> Result<(), SwitchFailure> {
    if changes.head == "(initial)" {
        return Err(refused(said(
            "Make a first commit on this branch before switching branches.",
            &[],
        )));
    }
    if changes.branch.is_none() {
        let only_here = git::run(
            directory,
            &[
                "rev-list",
                "-n1",
                "HEAD",
                "--not",
                "--branches",
                "--remotes",
                "--tags",
            ],
        )
        .map_err(|e| failed(&e))?;
        if !only_here.trim().is_empty() {
            return Err(refused(said(
                "This checkout is on a detached commit. Switch branches from a terminal so commits made here are not lost.",
                &[],
            )));
        }
    }
    if let Some(paused) = crate::paused(directory).map_err(|e| failed(&e))? {
        return Err(refused(said(
            "Finish or abort the {} in progress before switching branches.",
            &[paused.operation.command()],
        )));
    }
    let lock =
        git::run(directory, &["rev-parse", "--git-path", "index.lock"]).map_err(|e| failed(&e))?;
    if directory.join(lock.trim_end_matches('\n')).exists() {
        return Err(refused(said(
            "Another git action is still running in this checkout. Try again when it finishes.",
            &[],
        )));
    }
    if !creating && let Some(reason) = changed_files_reason(changes) {
        return Err(refused(reason));
    }
    Ok(())
}

/// Git's own error line; else the last one that is not its progress, such as what a hook printed.
fn failure_line(said: &str) -> Option<&str> {
    let lines: Vec<&str> = said
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && ![
                    "Switched to ",
                    "Already on",
                    "Your branch",
                    "Previous HEAD position",
                    "HEAD is now at",
                    "branch '",
                ]
                .iter()
                .any(|progress| line.starts_with(progress))
        })
        .collect();
    lines
        .iter()
        .find(|line| line.starts_with("error:") || line.starts_with("fatal:"))
        .or_else(|| lines.last())
        .copied()
}

/// What to tell of a switch that git refused.
fn git_refusal(stderr: &str, branch: &str) -> SwitchFailure {
    if stderr.contains("already exists") && !stderr.contains("exists; cannot create") {
        return collision(branch);
    }
    for marker in ["already checked out at '", "already used by worktree at '"] {
        if let Some((_, rest)) = stderr.split_once(marker) {
            let line = rest.lines().next().unwrap_or_default();
            let path = line.rsplit_once('\'').map_or(line, |(path, _)| path);
            return refused(said(
                "Checked out in {}. Open that workspace or switch its branch in a terminal, then try again.",
                &[path],
            ));
        }
    }
    // What git says of files that a checkout would overwrite is clear as it is.
    if stderr.contains("would be overwritten by") {
        return refused(stderr.to_owned());
    }
    let reason = failure_line(stderr).map(str::to_owned);
    refused(reason.unwrap_or_else(|| {
        said(
            "orcxide couldn't switch branches. Check this repository in a terminal, then try again.",
            &[],
        )
    }))
}

/// Switch the checkout of `directory`, or make a branch there, refusing where that is not safe.
///
/// # Errors
///
/// What kept it from switching, or what git reported although it switched.
pub fn switch_guarded(directory: &Path, target: &SwitchTarget) -> Result<(), SwitchFailure> {
    let resolved = resolve(directory, target)?;
    let branch = resolved.branch.as_str();
    let creating = matches!(target, SwitchTarget::New(_));
    let changes = changes(directory).map_err(|error| {
        refused(said(
            "orcxide couldn't read this checkout's changes, so it didn't switch branches. {}",
            &[&error.to_string()],
        ))
    })?;
    if !creating && changes.branch.as_deref() == Some(branch) {
        return Ok(());
    }
    refusal(directory, &changes, creating)?;
    let mut arguments = vec!["switch"];
    match &resolved.start {
        Some(start) => arguments.extend(["-c", branch, "--track", start]),
        None if creating => arguments.extend(["-c", branch]),
        None => arguments.extend(["--no-guess", branch]),
    }
    let Err(error) = git::run_telling(directory, &arguments) else {
        return Ok(());
    };
    let stderr = match &error {
        Error::Git(said) => said.clone(),
        other => other.to_string(),
    };
    // Git can fail after `HEAD` has moved, as when a hook fails afterwards: then the switch did happen.
    let now = git::run(directory, &["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default();
    if now.trim_end() != branch || changes.branch.as_deref() == Some(branch) {
        return Err(git_refusal(&stderr, branch));
    }
    Err(SwitchFailure::Landed(match failure_line(&stderr) {
        Some(line) if line.starts_with("error:") || line.starts_with("fatal:") => {
            said("Switched to {}, but git reported: {}", &[branch, line])
        }
        Some(line) => said(
            "Switched to {}. A git hook in this repository failed afterwards and said: {}. The switch itself worked.",
            &[branch, line],
        ),
        None => said(
            "Switched to {}. A git hook or git step in this repository failed afterwards. The switch itself worked.",
            &[branch],
        ),
    }))
}

#[cfg(test)]
mod tests;
