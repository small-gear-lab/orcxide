//! The worktrees of a repository.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::base_fetch::{self, BaseNotice};
use crate::branch_prefix::{BranchPrefix, prefixed};
use crate::creation::{self, Before};
use crate::git::{self, Error, Git, Local};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    /// Absent when a commit is checked out rather than a branch.
    pub branch: Option<String>,
    /// The repository itself, without a checkout.
    pub bare: bool,
    pub locked: bool,
    /// Its directory is gone.
    pub missing: bool,
}

/// The worktrees of the repository that `directory` is in; the primary one is first.
///
/// # Errors
///
/// When `git` fails, as outside a repository.
pub fn list(directory: &Path) -> Result<Vec<Worktree>, Error> {
    list_with(&Local, directory)
}

/// [`list`], asked of `git`.
///
/// # Errors
///
/// As [`list`].
pub fn list_with(git: &dyn Git, directory: &Path) -> Result<Vec<Worktree>, Error> {
    let output = git.run(directory, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(parse(&output))
}

fn parse(output: &str) -> Vec<Worktree> {
    let mut worktrees: Vec<Worktree> = Vec::new();
    for line in output.split('\0') {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            worktrees.push(Worktree {
                path: PathBuf::from(value),
                branch: None,
                bare: false,
                locked: false,
                missing: false,
            });
        } else if let Some(current) = worktrees.last_mut() {
            match key {
                "branch" => {
                    current.branch = Some(
                        value
                            .strip_prefix("refs/heads/")
                            .unwrap_or(value)
                            .to_owned(),
                    );
                }
                "bare" => current.bare = true,
                "locked" => current.locked = true,
                "prunable" => current.missing = true,
                _ => {}
            }
        }
    }
    worktrees
}

/// What new work starts from: the default branch of `origin`, else what is checked out.
///
/// # Errors
///
/// When `git` fails.
pub fn base_ref(repository: &Path) -> Result<String, Error> {
    base_ref_with(&Local, repository)
}

/// [`base_ref`], asked of `git`.
///
/// # Errors
///
/// As [`base_ref`].
pub fn base_ref_with(git: &dyn Git, repository: &Path) -> Result<String, Error> {
    if let Some(chosen) = chosen_with(git, repository) {
        return Ok(chosen);
    }
    let remote = git.run(
        repository,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    );
    let found = remote.or_else(|_| git.run(repository, &["rev-parse", "--abbrev-ref", "HEAD"]))?;
    Ok(found.trim().to_owned())
}

/// Where the choice of the user is kept: in the configuration of the repository itself.
const CHOSEN_BASE: &str = "orcxide.baseRef";

fn chosen_with(git: &dyn Git, repository: &Path) -> Option<String> {
    let chosen = git
        .run(repository, &["config", "--get", CHOSEN_BASE])
        .ok()?;
    Some(chosen.trim().to_owned()).filter(|chosen| !chosen.is_empty())
}

/// What the user chose with [`choose_base_ref`].
#[must_use]
pub fn chosen_base_ref(repository: &Path) -> Option<String> {
    chosen_with(&Local, repository)
}

/// Have new work of this repository start from `base`.
///
/// # Errors
///
/// When there is no commit of that name, or `git` fails.
pub fn choose_base_ref(repository: &Path, base: &str) -> Result<(), Error> {
    let commit = format!("{base}^{{commit}}");
    git::run(
        repository,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &commit,
        ],
    )
    .map_err(|_| Error::Invalid(crate::words::said("there is no commit named {}", &[base])))?;
    git::run(repository, &["config", CHOSEN_BASE, base]).map(drop)
}

/// A branch that work can start from or go on in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// As `git` takes it: `fix`, or `origin/fix` for one of a remote.
    pub name: String,
    /// For one of a remote, the name without the remote.
    pub of_remote: Option<String>,
    /// A worktree holds it, so that no other can check it out.
    pub checked_out: bool,
}

/// The local and the remote-tracking branches, the last committed to first.
///
/// # Errors
///
/// When `git` fails.
pub fn branches(repository: &Path) -> Result<Vec<Branch>, Error> {
    branches_with(&Local, repository)
}

/// [`branches`], asked of `git`.
///
/// # Errors
///
/// As [`branches`].
pub fn branches_with(git: &dyn Git, repository: &Path) -> Result<Vec<Branch>, Error> {
    let output = git.run(
        repository,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            // A name of a ref holds no tab.
            "--format=%(refname)%09%(symref)%09%(refname:lstrip=3)%09%(worktreepath)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let branches = output.lines().filter_map(|line| {
        let mut fields = line.splitn(4, '\t');
        let (full, symref, short, worktree) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        // `origin/HEAD` only names another one.
        if !symref.is_empty() {
            return None;
        }
        let (name, of_remote) = match full.strip_prefix("refs/heads/") {
            Some(name) => (name, None),
            None => (full.strip_prefix("refs/remotes/")?, Some(short.to_owned())),
        };
        Some(Branch {
            name: name.to_owned(),
            of_remote,
            checked_out: !worktree.is_empty(),
        })
    });
    Ok(branches.collect())
}

/// A worktree to make.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWorktree {
    /// What the user calls the work.
    pub name: String,
    /// The branch or commit to start from; [`base_ref`] when absent.
    pub start: Option<String>,
    /// The branch to make or to check out; made from the name when absent.
    pub branch: Option<String>,
    /// Directories to check out, with the files at the root; everything when empty.
    #[serde(default)]
    pub sparse: Vec<String>,
    /// Put before a branch that is made from the name.
    #[serde(default)]
    pub prefix: BranchPrefix,
    /// Fast-forward the local branch of the one of `origin` that the work starts from.
    #[serde(default)]
    pub update_base: bool,
    /// The workspace directory of the user; the one of orcxide when absent.
    #[serde(default)]
    pub directory: Option<PathBuf>,
    /// Make it in the shared directory itself, not in one of it that is named after the repository.
    pub flat: bool,
    /// Of a project with several repositories: those that are to be in the workspace, all when absent.
    #[serde(default)]
    pub members: Option<Vec<PathBuf>>,
    /// The bases that were chosen for some of them.
    #[serde(default)]
    pub member_bases: BTreeMap<PathBuf, String>,
}

/// The name of the work as it can be part of a branch and a directory.
#[must_use]
pub fn slug(name: &str) -> String {
    let mut slug = String::new();
    for character in name.trim().chars() {
        if character.is_alphanumeric() || matches!(character, '_' | '.') {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    // Git allows no `..`, and no name that starts with a dot.
    while slug.contains("..") {
        slug = slug.replace("..", ".");
    }
    slug.trim_matches(['-', '.']).to_owned()
}

/// Make a worktree under `root`, in a directory named after the repository and the work.
///
/// A branch that exists is checked out as it is. A new branch that starts from the branch of a remote of the same name
/// follows it.
///
/// # Errors
///
/// When the names cannot be used, the directory is taken, or `git` refuses.
pub fn create(repository: &Path, wanted: &NewWorktree, root: &Path) -> Result<Worktree, Error> {
    let repository_name = repository.file_name().unwrap_or_default();
    create_in(repository, wanted, &root.join(repository_name))
}

/// As [`create`], in `directory` itself.
///
/// # Errors
///
/// As [`create`].
pub fn create_in(
    repository: &Path,
    wanted: &NewWorktree,
    directory: &Path,
) -> Result<Worktree, Error> {
    create_in_noting(repository, wanted, directory, &[]).map(|(made, _)| made)
}

/// [`create_in`], with the paths the project shares with it, and what is to be said of the base it started from.
/// # Errors
///
/// As [`create`].
pub fn create_in_noting(
    repository: &Path,
    wanted: &NewWorktree,
    directory: &Path,
    shared: &[String],
) -> Result<(Worktree, Option<BaseNotice>), Error> {
    create_in_with(&Local, repository, wanted, directory, shared)
}

/// [`create_in_noting`], made with `git`, which may give it up.
pub fn create_in_with(
    git: &dyn Git,
    repository: &Path,
    wanted: &NewWorktree,
    directory: &Path,
    shared: &[String],
) -> Result<(Worktree, Option<BaseNotice>), Error> {
    let path = directory.join(named(wanted)?);
    if path.exists() {
        return Err(Error::Invalid(crate::words::said(
            "{} exists already",
            &[&path.display().to_string()],
        )));
    }
    let (branch, notice, before) = add(git, repository, wanted, &path)?;
    // The worktree is made; what could not be carried into it does not undo that.
    for problem in crate::config::carry_over(repository, &path, shared) {
        eprintln!("orcxide: {problem}");
    }
    give_up(git, before.as_ref())?;
    Ok((of_branch(&Local, repository, &branch)?, notice))
}

/// As [`create_in`], at `path` itself, made with `git`, which may give it up.
///
/// # Errors
///
/// As [`create`].
pub fn create_at(
    git: &dyn Git,
    repository: &Path,
    wanted: &NewWorktree,
    path: &Path,
) -> Result<Worktree, Error> {
    if path.exists() {
        return Err(Error::Invalid(format!("{} exists already", path.display())));
    }
    let (branch, _, before) = add(git, repository, wanted, path)?;
    for problem in crate::config::carry_over(repository, path, &[]) {
        eprintln!("orcxide: {problem}");
    }
    give_up(git, before.as_ref())?;
    of_branch(&Local, repository, &branch)
}

/// Take back what was just made when it is no longer wanted.
fn give_up(git: &dyn Git, before: Option<&Before>) -> Result<(), Error> {
    if !git.cancelled() {
        return Ok(());
    }
    if let Some(before) = before {
        before.take_back();
    }
    Err(creation::stopped())
}

/// The directory name of the work.
fn named(wanted: &NewWorktree) -> Result<String, Error> {
    let name = slug(&wanted.name);
    if name.is_empty() {
        return Err(Error::Invalid(crate::words::said(
            "the name has no letter or digit",
            &[],
        )));
    }
    Ok(name)
}

fn of_branch(git: &dyn Git, repository: &Path, branch: &str) -> Result<Worktree, Error> {
    list_with(git, repository)?
        .into_iter()
        .find(|w| w.branch.as_deref() == Some(branch))
        .ok_or_else(|| Error::Invalid(crate::words::said("git made no worktree", &[])))
}

/// Make a worktree of a repository that is where `git` runs, on a host.
///
/// It is put beside the repository, in a directory named after both, as Orca puts it (`computeRemoteWorktreePath`
/// of `src/main/ipc/worktrees/paths/worktree-logic.ts`, commit 5958ef38f8c1, Copyright (c) 2026 Lovecast Inc., MIT
/// License: see `licenses/orca-MIT.txt`).
///
/// # Errors
///
/// As [`create`].
pub fn create_beside(
    git: &dyn Git,
    repository: &Path,
    wanted: &NewWorktree,
) -> Result<Worktree, Error> {
    create_beside_noting(git, repository, wanted).map(|(made, _)| made)
}

/// [`create_beside`], with what is to be said of the base it started from.
///
/// # Errors
///
/// As [`create`].
pub fn create_beside_noting(
    git: &dyn Git,
    repository: &Path,
    wanted: &NewWorktree,
) -> Result<(Worktree, Option<BaseNotice>), Error> {
    let name = repository.file_name().unwrap_or_default().to_string_lossy();
    let name = name.strip_suffix(".git").unwrap_or(&name);
    let beside = repository.parent().unwrap_or(repository);
    let path = beside.join(format!("{name}-{}", named(wanted)?));
    let (branch, notice, _) = add(git, repository, wanted, &path)?;
    Ok((of_branch(git, repository, &branch)?, notice))
}

/// Fetch the remote branch `name` that a workspace starts from, and bring the local one up to it when `update`.
fn before_start(
    git: &dyn Git,
    repository: &Path,
    name: &str,
    update: bool,
) -> Result<Option<BaseNotice>, Error> {
    let mut notice = base_fetch::before_start(git, repository, name)?;
    // A fetch that failed is what there is to say: the history could not be had then either.
    if update {
        let left = update_local_base(git, repository, name);
        notice = notice.or(left);
    }
    Ok(notice)
}

/// Refuse a directory of a sparse checkout that is not inside the repository.
fn check_sparse(directories: &[String]) -> Result<(), Error> {
    let outside = |d: &&String| d.starts_with(['-', '/']) || d.split('/').any(|part| part == "..");
    let Some(bad) = directories.iter().find(outside) else {
        return Ok(());
    };
    Err(Error::Invalid(crate::words::said(
        "{} is not a directory of the repository",
        &[&format!("{bad:?}")],
    )))
}

/// `git worktree add` for `wanted` at `path`; the branch it is on, what is to be said of its base, and what was
/// there before, on this machine.
fn add(
    git: &dyn Git,
    repository: &Path,
    wanted: &NewWorktree,
    path: &Path,
) -> Result<(String, Option<BaseNotice>, Option<Before>), Error> {
    let directory_name = named(wanted)?;
    let mut notice = None;
    let branch = match &wanted.branch {
        Some(branch) => branch.clone(),
        None => prefixed(
            git,
            repository,
            &wanted.prefix,
            git.is_local(),
            &directory_name,
        )?,
    };
    // It is an argument of commands below, and `@{-1}` would stand for another branch.
    if branch.starts_with('-') || branch.contains("@{") {
        return Err(Error::Invalid(crate::words::said(
            "{} is not a branch",
            &[&format!("{branch:?}")],
        )));
    }
    git.run(repository, &["check-ref-format", "--branch", &branch])?;

    let Some(path_text) = path.to_str() else {
        return Err(Error::Invalid(crate::words::said(
            "the path is not UTF-8",
            &[],
        )));
    };

    check_sparse(&wanted.sparse)?;
    // Nothing is checked out before it is known what should be.
    let checkout: &[&str] = if wanted.sparse.is_empty() {
        &[]
    } else {
        &["--no-checkout"]
    };
    let exists = format!("refs/heads/{branch}");
    let before;
    let added = if git
        .run(repository, &["show-ref", "--verify", "--quiet", &exists])
        .is_ok()
    {
        before = git
            .is_local()
            .then(|| Before::see(repository, path, &branch, None));
        let add = [&["worktree", "add"], checkout, &["--", path_text, &branch]].concat();
        git.run(repository, &add).map(drop)
    } else {
        let mut start = match &wanted.start {
            Some(start) => start.clone(),
            None => base_ref_with(git, repository)?,
        };
        if start.starts_with('-') {
            return Err(Error::Invalid(crate::words::said(
                "{} is not a start",
                &[&format!("{start:?}")],
            )));
        }
        // The newest of a remote branch, when it can be had.
        if let Some(("origin", name)) = start.split_once('/') {
            notice = before_start(git, repository, name, wanted.update_base)?;
        }
        // Which "Try again" moves the workspace to, while it has no work of its own.
        let based = start
            .starts_with("origin/")
            .then(|| format!("refs/remotes/{start}"));
        if let Some(BaseNotice::Local { local, .. }) = &notice {
            start.clone_from(local);
        }
        let tracked = format!("refs/remotes/{start}");
        let follows = start.ends_with(&format!("/{branch}"))
            && git
                .run(repository, &["show-ref", "--verify", "--quiet", &tracked])
                .is_ok();
        let track = if follows { "--track" } else { "--no-track" };
        let add = [
            &["worktree", "add", track, "-b", &branch],
            checkout,
            &["--", path_text, &start],
        ]
        .concat();
        before = git
            .is_local()
            .then(|| Before::see(repository, path, &branch, Some(&start)));
        let added = git.run(repository, &add).map(drop);
        if added.is_ok()
            && let Some(based) = based
        {
            let key = format!("branch.{branch}.base");
            // Without it "Try again" only fetches.
            let _ = git.run(repository, &["config", &key, &based]);
        }
        added
    };
    give_up(git, before.as_ref())?;
    added?;
    if !wanted.sparse.is_empty()
        && let Err(error) = check_out(git, path, &wanted.sparse)
    {
        give_up(git, before.as_ref())?;
        let _ = git.run(
            repository,
            &["worktree", "remove", "--force", "--", path_text],
        );
        return Err(error);
    }
    Ok((branch, notice, before))
}

/// Bring the local branch `name` up to that of `origin`, as `refreshLocalBaseRefForWorktreeCreate` of Orca does
/// (`src/main/git/worktrees/creation/worktree-base-refresh.ts`, commit 482c3f7633df, Copyright (c) 2026 Lovecast
/// Inc., MIT License: see `licenses/orca-MIT.txt`).
///
/// A branch with local work stays as it is: one with commits of its own, or checked out where something is not
/// committed. What is said of it: that only part of the history is here to tell by
/// (`local-base-branch-fast-forward.ts`), or that it has commits of its own.
fn update_local_base(git: &dyn Git, repository: &Path, name: &str) -> Option<BaseNotice> {
    let local = format!("refs/heads/{name}");
    let there = format!("refs/remotes/origin/{name}");
    let behind = ["merge-base", "--is-ancestor", &local, &there];
    if git.run(repository, &behind).is_err() {
        let exists = ["show-ref", "--verify", "--quiet", &local];
        let shallow = ["rev-parse", "--is-shallow-repository"];
        git.run(repository, &exists).ok()?;
        if git
            .run(repository, &shallow)
            .is_ok_and(|said| said.trim() == "true")
        {
            return Some(BaseNotice::Shallow {
                branch: name.to_owned(),
            });
        }
        return crate::local_base::ahead(git, repository, name).map(BaseNotice::LocalOnly);
    }
    let worktrees = list_with(git, repository).ok()?;
    let held = worktrees.iter().find(|w| w.branch.as_deref() == Some(name));
    let Some(held) = held else {
        // Refused by git when the branch is checked out or being rebased after all, or has moved apart.
        let ahead = format!("{there}:{local}");
        let _ = git.run(repository, &["fetch", "--quiet", ".", &ahead]);
        return None;
    };
    let status = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=normal",
    ];
    if git
        .run(&held.path, &status)
        .is_ok_and(|s| s.trim().is_empty())
    {
        // An ignored file is not to be written over either.
        let merge = [
            "merge",
            "--quiet",
            "--ff-only",
            "--no-overwrite-ignore",
            &there,
        ];
        let _ = git.run(&held.path, &merge);
    }
    None
}

/// Fill a worktree with the files at the root and the given directories.
fn check_out(git: &dyn Git, worktree: &Path, directories: &[String]) -> Result<(), Error> {
    let mut set = vec!["sparse-checkout", "set", "--cone", "--"];
    set.extend(directories.iter().map(String::as_str));
    git.run(worktree, &set)?;
    git.run(worktree, &["checkout", "--quiet"])?;
    Ok(())
}

/// What removing a worktree would throw away, by the paths inside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loss {
    /// Files that git follows, with changes that are not committed.
    pub changed: Vec<String>,
    /// Files that git does not know; a directory of only such files is named once.
    pub untracked: Vec<String>,
    /// Files that git was told to leave out, which `git worktree remove` deletes without a word.
    pub ignored: Vec<String>,
    /// Commits that no branch or tag holds, as on a detached `HEAD`.
    pub commits: usize,
}

/// What removing the worktree at `path` would throw away.
///
/// # Errors
///
/// When `git` cannot say, as for a directory that is gone.
pub fn loss(path: &Path) -> Result<Loss, Error> {
    let mut loss = loss_with(&Local, path)?;
    // A link to the same path of another checkout loses nothing but itself: it is how a path is shared.
    loss.ignored.retain(|entry| {
        let entry = entry.trim_end_matches('/');
        !std::fs::read_link(path.join(entry))
            .is_ok_and(|target| target.ends_with(entry) && !target.starts_with(path))
    });
    Ok(loss)
}

/// [`loss`], asked of `git`.
///
/// # Errors
///
/// As [`loss`].
pub fn loss_with(git: &dyn Git, path: &Path) -> Result<Loss, Error> {
    let status = git.run_lossy(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--ignored=traditional",
        ],
    )?;
    let mut loss = parse_status(&status);
    let alone = git.run(
        path,
        &[
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--branches",
            "--tags",
            "--remotes",
        ],
    )?;
    loss.commits = alone.trim().parse().unwrap_or_default();
    Ok(loss)
}

/// Read `git status --porcelain=v1 -z`.
fn parse_status(output: &str) -> Loss {
    let mut loss = Loss::default();
    let mut entries = output.split('\0');
    while let Some(entry) = entries.next() {
        let Some((code, path)) = entry.split_at_checked(3) else {
            continue;
        };
        match code.trim_end() {
            "??" => loss.untracked.push(path.to_owned()),
            "!!" => loss.ignored.push(path.to_owned()),
            _ => {
                loss.changed.push(path.to_owned());
                // Where a renamed or copied file was comes next.
                if code.contains(['R', 'C']) {
                    entries.next();
                }
            }
        }
    }
    loss
}

/// How to remove a worktree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
// Each is a choice of its own.
#[allow(clippy::struct_excessive_bools)]
pub struct Removal {
    /// Also when it holds changes that are not committed: they are lost.
    pub force: bool,
    /// Also delete its branch, if all its commits are merged.
    pub delete_branch: bool,
    /// Do not run the archive script.
    pub skip_archive: bool,
    /// Keep the worktree when the archive script fails, also with `force`.
    #[serde(default)]
    pub archive_must_succeed: bool,
    #[serde(default)]
    pub changes: Changes,
}

/// What a removal does with changes that are not committed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Changes {
    #[default]
    Keep,
    /// Throw them away: the user was told of them. Unlike `force`, the archive script still has to succeed.
    Discard,
}

/// What became of the branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Removed {
    AndBranch,
    /// The branch is kept, because that was asked for or because it has commits that are nowhere else.
    BranchKept(Option<String>),
}

/// Remove a worktree. The primary one stays.
///
/// # Errors
///
/// When there is no such worktree, or `git` refuses, as for changes that are not committed.
pub fn remove(repository: &Path, path: &Path, how: Removal) -> Result<Removed, Error> {
    remove_with(&Local, repository, path, how)
}

/// [`remove`], asked of `git`.
///
/// # Errors
///
/// As [`remove`].
pub fn remove_with(
    git: &dyn Git,
    repository: &Path,
    path: &Path,
    how: Removal,
) -> Result<Removed, Error> {
    let worktrees = list_with(git, repository)?;
    let at = worktrees
        .iter()
        .position(|w| w.path == path)
        .ok_or_else(|| Error::Invalid(crate::words::said("there is no such worktree", &[])))?;
    if at == 0 {
        return Err(Error::Invalid(crate::words::said(
            "the primary checkout cannot be removed",
            &[],
        )));
    }
    let Some(path_text) = path.to_str() else {
        return Err(Error::Invalid(crate::words::said(
            "the path is not UTF-8",
            &[],
        )));
    };
    let mut arguments = vec!["worktree", "remove"];
    if how.force || how.changes == Changes::Discard {
        arguments.push("--force");
    }
    arguments.extend(["--", path_text]);
    // Read just before: an archive script may have committed since the list was read.
    let detached = match worktrees[at].branch {
        None => crate::detached::detached_head(git, path),
        Some(_) => None,
    };
    git.run(repository, &arguments)?;
    if let Some(detached) = detached
        && let Err(command) = crate::detached::keep_detached_head(git, repository, path, &detached)
    {
        return Err(Error::Invalid(crate::words::said(
            "the workspace was deleted, but its commits could not be kept on a branch; recover them with: {}",
            &[&command],
        )));
    }

    let branch = worktrees[at].branch.clone();
    if how.delete_branch
        && let Some(name) = &branch
        && crate::kept_branch::protection(git, repository, name).is_none()
        // `-d`, never `-D`: commits are not thrown away here.
        && git.run(repository, &["branch", "-d", "--", name]).is_ok()
    {
        return Ok(Removed::AndBranch);
    }
    Ok(Removed::BranchKept(branch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_something_git_and_the_disk_take() {
        assert_eq!(slug("  Fix the login bug! "), "Fix-the-login-bug");
        assert_eq!(slug("../..//etc"), "etc");
        assert_eq!(slug("ログイン 修正"), "ログイン-修正");
        assert_eq!(slug("-v2.0"), "v2.0");
        assert_eq!(slug("!!!"), "");
    }

    #[test]
    fn the_listing_of_git_is_read() {
        let output = "worktree /r\0HEAD 1\0branch refs/heads/main\0\0worktree /w\0HEAD 2\0detached\0locked why\0prunable gone\0\0";
        let worktrees = parse(output);
        assert_eq!(worktrees.len(), 2);
        assert_eq!(worktrees[0].branch.as_deref(), Some("main"));
        assert_eq!(worktrees[1].branch, None);
        assert!(worktrees[1].locked && worktrees[1].missing);
    }
}
