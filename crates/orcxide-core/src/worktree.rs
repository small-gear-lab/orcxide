//! The worktrees of a repository.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::{self, Error};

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
    let output = git::run(directory, &["worktree", "list", "--porcelain", "-z"])?;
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
    let remote = git::run(
        repository,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    );
    let found = remote.or_else(|_| git::run(repository, &["rev-parse", "--abbrev-ref", "HEAD"]))?;
    Ok(found.trim().to_owned())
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
}

/// The name of the work as it can be part of a branch and a directory.
fn slug(name: &str) -> String {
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

/// Make a worktree under `root`, in a directory named after the repository and the work. A branch that exists is
/// checked out as it is.
///
/// # Errors
///
/// When the names cannot be used, the directory is taken, or `git` refuses.
pub fn create(repository: &Path, wanted: &NewWorktree, root: &Path) -> Result<Worktree, Error> {
    let directory_name = slug(&wanted.name);
    if directory_name.is_empty() {
        return Err(Error::Invalid("the name has no letter or digit".to_owned()));
    }
    let branch = wanted
        .branch
        .clone()
        .unwrap_or_else(|| directory_name.clone());
    git::run(repository, &["check-ref-format", "--branch", &branch])?;

    let repository_name = repository.file_name().unwrap_or_default();
    let path = root.join(repository_name).join(&directory_name);
    if path.exists() {
        return Err(Error::Invalid(format!("{} exists already", path.display())));
    }
    let Some(path_text) = path.to_str() else {
        return Err(Error::Invalid("the path is not UTF-8".to_owned()));
    };

    if let Some(bad) = wanted
        .sparse
        .iter()
        .find(|d| d.starts_with(['-', '/']) || d.split('/').any(|part| part == ".."))
    {
        return Err(Error::Invalid(format!(
            "{bad:?} is not a directory of the repository"
        )));
    }
    // Nothing is checked out before it is known what should be.
    let checkout: &[&str] = if wanted.sparse.is_empty() {
        &[]
    } else {
        &["--no-checkout"]
    };
    let exists = format!("refs/heads/{branch}");
    if git::run(repository, &["show-ref", "--verify", "--quiet", &exists]).is_ok() {
        let add = [&["worktree", "add"], checkout, &["--", path_text, &branch]].concat();
        git::run(repository, &add)?;
    } else {
        let start = match &wanted.start {
            Some(start) => start.clone(),
            None => base_ref(repository)?,
        };
        if start.starts_with('-') {
            return Err(Error::Invalid(format!("{start:?} is not a start")));
        }
        // The newest of a remote branch, when it can be had.
        if let Some(("origin", name)) = start.split_once('/') {
            let _ = git::run(repository, &["fetch", "--quiet", "origin", "--", name]);
        }
        let add = [
            &["worktree", "add", "--no-track", "-b", &branch],
            checkout,
            &["--", path_text, &start],
        ]
        .concat();
        git::run(repository, &add)?;
    }
    if !wanted.sparse.is_empty()
        && let Err(error) = check_out(&path, &wanted.sparse)
    {
        let _ = git::run(
            repository,
            &["worktree", "remove", "--force", "--", path_text],
        );
        return Err(error);
    }
    // The worktree is made; what could not be carried into it does not undo that.
    for problem in crate::config::carry_over(repository, &path) {
        eprintln!("orcxide: {problem}");
    }
    list(repository)?
        .into_iter()
        .find(|w| w.branch.as_deref() == Some(branch.as_str()))
        .ok_or_else(|| Error::Invalid("git made no worktree".to_owned()))
}

/// Fill a worktree with the files at the root and the given directories.
fn check_out(worktree: &Path, directories: &[String]) -> Result<(), Error> {
    let mut set = vec!["sparse-checkout", "set", "--cone", "--"];
    set.extend(directories.iter().map(String::as_str));
    git::run(worktree, &set)?;
    git::run(worktree, &["checkout", "--quiet"])?;
    Ok(())
}

/// How to remove a worktree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    /// Also when it holds changes that are not committed: they are lost.
    pub force: bool,
    /// Also delete its branch, if all its commits are merged.
    pub delete_branch: bool,
    /// Do not run the archive script.
    pub skip_archive: bool,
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
    let worktrees = list(repository)?;
    let at = worktrees
        .iter()
        .position(|w| w.path == path)
        .ok_or_else(|| Error::Invalid("there is no such worktree".to_owned()))?;
    if at == 0 {
        return Err(Error::Invalid(
            "the primary checkout cannot be removed".to_owned(),
        ));
    }
    let Some(path_text) = path.to_str() else {
        return Err(Error::Invalid("the path is not UTF-8".to_owned()));
    };
    let mut arguments = vec!["worktree", "remove"];
    if how.force {
        arguments.push("--force");
    }
    arguments.extend(["--", path_text]);
    git::run(repository, &arguments)?;

    let branch = worktrees[at].branch.clone();
    if how.delete_branch
        && let Some(name) = &branch
        // `-d`, never `-D`: commits are not thrown away here.
        && git::run(repository, &["branch", "-d", "--", name]).is_ok()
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
