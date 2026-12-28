//! Staging, committing and exchanging with the remote. Nothing here rewrites what was pushed; `sync` has that.

use std::path::Path;

use crate::conflict::{Conflict, ConflictKind, Paused, paused};
use crate::git::{self, Error};
use crate::submodule::Submodule;
use crate::sync::rebase_base;

/// Where a workspace stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    /// Absent when no branch is checked out.
    pub branch: Option<String>,
    /// Commits here and not there, and there and not here; absent without an upstream.
    pub apart: Option<(u32, u32)>,
    /// Paths with something staged.
    pub staged: Vec<String>,
    /// Paths of which something is not staged, those that git does not know left out.
    pub unstaged: Vec<String>,
    pub conflicts: Vec<Conflict>,
    pub submodules: Vec<Submodule>,
    /// The merge, rebase, cherry-pick or revert that stopped.
    pub paused: Option<Paused>,
    /// The local branches.
    pub branches: Vec<String>,
    /// The branch of a remote that this one can be rebased onto.
    pub base: Option<String>,
}

fn read(status: &str) -> Source {
    let mut source = Source::default();
    let mut records = status.split('\0');
    while let Some(record) = records.next() {
        let mut words = record.splitn(2, ' ');
        let (kind, rest) = (
            words.next().unwrap_or_default(),
            words.next().unwrap_or_default(),
        );
        match kind {
            "#" => {
                if let Some(branch) = rest.strip_prefix("branch.head ") {
                    source.branch = (branch != "(detached)").then(|| branch.to_owned());
                } else if let Some(apart) = rest.strip_prefix("branch.ab ") {
                    let mut counts = apart.split(' ').filter_map(|c| c.get(1..)?.parse().ok());
                    source.apart = counts.next().zip(counts.next());
                }
            }
            // `XY sub mH mI mW hH hI path`, and for a rename the score before the path and the old path after it.
            "1" | "2" => {
                let fields = if kind == "1" { 8 } else { 9 };
                let path = rest.splitn(fields, ' ').last().unwrap_or_default();
                if !rest.starts_with('.') {
                    source.staged.push(path.to_owned());
                }
                if rest.get(1..2) != Some(".") {
                    source.unstaged.push(path.to_owned());
                }
                let mut words = rest.split(' ');
                if let (Some(xy), Some(sub)) = (words.next(), words.next()) {
                    source.submodules.extend(Submodule::of(path, xy, sub));
                }
                if kind == "2" {
                    records.next();
                }
            }
            "u" => {
                let path = rest.splitn(10, ' ').last().unwrap_or_default();
                if let Some(kind) = rest.get(..2).and_then(ConflictKind::of) {
                    source.conflicts.push(Conflict {
                        path: path.to_owned(),
                        kind,
                        there: true,
                    });
                }
            }
            _ => {}
        }
    }
    source
}

/// # Errors
///
/// When `git` fails.
pub fn source(directory: &Path) -> Result<Source, Error> {
    let status = git::run_lossy(
        directory,
        // It is asked again and again: the index is not to be locked against whoever else works here.
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--no-renames",
        ],
    )?;
    let mut source = read(&status);
    if !source.conflicts.is_empty() {
        let top = git::run(directory, &["rev-parse", "--show-toplevel"])?;
        let top = Path::new(top.trim_end_matches('\n'));
        for conflict in &mut source.conflicts {
            conflict.there = top.join(&conflict.path).symlink_metadata().is_ok();
        }
    }
    source.paused = paused(directory)?;
    source.base = source.branch.as_ref().and_then(|_| rebase_base(directory));
    let branches = git::run(directory, &["branch", "--format=%(refname:short)"])?;
    source.branches = branches
        .lines()
        .filter(|b| !b.starts_with('('))
        .map(str::to_owned)
        .collect();
    Ok(source)
}

/// The most of a change that is handed to whoever writes about it, in bytes.
const CHANGE: usize = 100 * 1024;

fn shortened(mut text: String) -> String {
    if text.len() > CHANGE {
        let mut end = CHANGE;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[the rest is left out]\n");
    }
    text
}

/// What is staged, as a patch.
///
/// # Errors
///
/// When `git` fails, or nothing is staged.
pub fn staged_change(directory: &Path) -> Result<String, Error> {
    let arguments = [
        "diff",
        "--cached",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
    ];
    let change = git::run_lossy(directory, &arguments)?;
    if change.is_empty() {
        return Err(Error::Invalid(crate::words::said(
            "stage something first",
            &[],
        )));
    }
    Ok(shortened(change))
}

/// The commits of the branch since it left `base`, and their patch.
///
/// # Errors
///
/// When `git` fails, or the branch has no commit of its own.
pub fn branch_change(directory: &Path, base: &str) -> Result<String, Error> {
    if base.starts_with('-') {
        return Err(Error::Invalid(crate::words::said(
            "{} is not a branch name",
            &[&format!("{base:?}")],
        )));
    }
    let range = format!("{base}..HEAD");
    let log = git::run_lossy(directory, &["log", "--format=%s%n%n%b", &range, "--"])?;
    if log.trim().is_empty() {
        return Err(Error::Invalid(crate::words::said(
            "there is no commit since {}",
            &[base],
        )));
    }
    let since = format!("{base}...HEAD");
    let arguments = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        &since,
        "--",
    ];
    let change = git::run_lossy(directory, &arguments)?;
    Ok(shortened(format!("Commits:\n{log}\nChange:\n{change}")))
}

/// A path as git reports it: from the top, and nothing in it is a pattern.
fn literal(path: &str) -> String {
    format!(":(top,literal){path}")
}

/// # Errors
///
/// When `git` fails.
pub fn stage(directory: &Path, path: &str) -> Result<(), Error> {
    git::run(directory, &["add", "--all", "--", &literal(path)]).map(drop)
}

/// Stage every change of the checkout of `directory`, new files too, but not a conflict: that is solved one by one.
///
/// # Errors
///
/// When `git` fails.
pub fn stage_all(directory: &Path) -> Result<(), Error> {
    if source(directory)?.conflicts.is_empty() {
        return git::run(directory, &["add", "--all"]).map(drop);
    }
    // `git add` takes an unmerged file even when a pathspec leaves it out, so what is to be staged is named.
    add(directory, &unstaged(directory)?)
}

/// The paths of which something is not staged yet, conflicts left out.
fn unstaged(directory: &Path) -> Result<Vec<String>, Error> {
    let status = git::run_lossy(
        directory,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )?;
    Ok(status
        .split('\0')
        .filter_map(|record| match record.split_once(' ')? {
            // `XY ...`: something of it is not staged yet.
            ("1", rest) if rest.get(1..2) != Some(".") => rest.splitn(8, ' ').last(),
            ("?", path) => Some(path),
            _ => None,
        })
        .map(str::to_owned)
        .collect())
}

fn add(directory: &Path, paths: &[String]) -> Result<(), Error> {
    let paths: Vec<String> = paths.iter().map(|path| literal(path)).collect();
    // So many at a time that the command line stays short enough.
    for paths in paths.chunks(200) {
        let mut arguments = vec!["add", "--all", "--"];
        arguments.extend(paths.iter().map(String::as_str));
        git::run(directory, &arguments)?;
    }
    Ok(())
}

/// Stage what is not staged yet of each of `paths`, conflicts left out.
///
/// # Errors
///
/// When `git` fails.
pub fn stage_paths(directory: &Path, paths: &[String]) -> Result<(), Error> {
    // What is staged whole is not to be named again: of a staged removal nothing is left to add.
    let mut there = unstaged(directory)?;
    there.retain(|path| paths.contains(path));
    add(directory, &there)
}

/// # Errors
///
/// When `git` fails.
pub fn unstage(directory: &Path, path: &str) -> Result<(), Error> {
    // Before the first commit there is nothing to restore from.
    if git::run(directory, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return git::run(directory, &["rm", "--cached", "-q", "--", &literal(path)]).map(drop);
    }
    git::run(directory, &["reset", "-q", "HEAD", "--", &literal(path)]).map(drop)
}

/// Commit what is staged, or change the last commit.
///
/// # Errors
///
/// When there is no message, or `git` refuses, as a hook of the repository may make it.
pub fn commit(directory: &Path, message: &str, amend: bool) -> Result<(), Error> {
    let message = message.trim();
    if message.is_empty() && !amend {
        return Err(Error::Invalid(crate::words::said(
            "write a commit message",
            &[],
        )));
    }
    let mut arguments = vec!["commit", "-q"];
    if amend {
        arguments.push("--amend");
    }
    if message.is_empty() {
        arguments.push("--no-edit");
    } else {
        arguments.extend(["-m", message]);
    }
    git::run_telling(directory, &arguments)
}

/// Push the branch; one without an upstream gets it on `origin`. Never forced.
///
/// # Errors
///
/// When `git` fails.
pub fn push(directory: &Path) -> Result<(), Error> {
    // Ahead and behind are told only of a branch whose upstream is there.
    if source(directory)?.apart.is_some() {
        git::run_telling(directory, &["push", "-q"])
    } else {
        git::run_telling(
            directory,
            &["push", "-q", "--set-upstream", "origin", "HEAD"],
        )
    }
}

/// Ask the remote what it has, and forget the branches it no longer has. Nothing of the checkout changes.
///
/// # Errors
///
/// When `git` fails.
pub fn fetch(directory: &Path) -> Result<(), Error> {
    git::run(directory, &["fetch", "-q", "--prune"]).map(drop)
}

/// Check out a branch, made from where one is when `new`.
///
/// # Errors
///
/// When the name is not one of a branch, or `git` fails.
pub fn switch(directory: &Path, branch: &str, new: bool) -> Result<(), Error> {
    if branch.starts_with('-') {
        return Err(Error::Invalid(crate::words::said(
            "{} is not a branch name",
            &[&format!("{branch:?}")],
        )));
    }
    let arguments: &[&str] = if new {
        &["switch", "-q", "-c", branch]
    } else {
        &["switch", "-q", branch]
    };
    git::run(directory, arguments).map(drop)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_change_is_staged_committed_and_pushed() {
        let root = std::env::temp_dir().join(format!("orcxide-source-{}", std::process::id()));
        let (work, remote) = (root.join("work"), root.join("remote.git"));
        fs::create_dir_all(&work).expect("directory");
        fs::create_dir_all(&remote).expect("directory");
        git::run(&remote, &["init", "-q", "--bare"]).expect("git");
        git::run(&work, &["init", "-q", "-b", "main"]).expect("git");
        for [name, value] in [
            ["user.name", "t"],
            ["user.email", "t@example.com"],
            ["core.hooksPath", "none"],
            ["commit.gpgsign", "false"],
        ] {
            git::run(&work, &["config", name, value]).expect("config");
        }
        git::run(
            &work,
            &["remote", "add", "origin", remote.to_str().expect("path")],
        )
        .expect("remote");

        fs::write(work.join("a b*"), "1\n").expect("write");
        fs::write(work.join("other"), "1\n").expect("write");
        stage(&work, "a b*").expect("stage");
        assert_eq!(source(&work).expect("source").staged, ["a b*"]);
        unstage(&work, "a b*").expect("unstage");
        assert_eq!(source(&work).expect("source").staged, [] as [String; 0]);
        stage(&work, "a b*").expect("stage");
        assert!(commit(&work, " ", false).is_err());
        commit(&work, "one", false).expect("commit");
        push(&work).expect("first push");
        commit(&work, "", true).expect("amend without a new message");
        // What was pushed is not overwritten by what was rewritten here.
        commit(&work, "one again", true).expect("amend");
        assert!(push(&work).is_err());
        assert_eq!(source(&work).expect("source").apart, Some((1, 1)));

        switch(&work, "next", true).expect("new branch");
        assert!(staged_change(&work).is_err());
        assert!(branch_change(&work, "main").is_err());
        fs::write(work.join("other"), "2\n").expect("write");
        stage(&work, "other").expect("stage");
        assert!(staged_change(&work).expect("change").contains("+2"));
        commit(&work, "two", false).expect("commit");
        let change = branch_change(&work, "main").expect("change");
        assert!(change.contains("two") && change.contains("+2"), "{change}");
        let found = source(&work).expect("source");
        assert_eq!(found.branch.as_deref(), Some("next"));
        assert_eq!(found.branches, ["main", "next"]);
        assert_eq!(found.apart, None);
        assert!(switch(&work, "--force", false).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fetching_learns_what_the_remote_has_and_changes_no_file() {
        let root = std::env::temp_dir().join(format!("orcxide-fetch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (other, work) = (root.join("other"), root.join("work"));
        fs::create_dir_all(&other).expect("directory");
        let identity = |directory: &Path| {
            for [name, value] in [
                ["user.name", "t"],
                ["user.email", "t@example.com"],
                ["core.hooksPath", "none"],
                ["commit.gpgsign", "false"],
            ] {
                git::run(directory, &["config", name, value]).expect("config");
            }
        };
        git::run(&other, &["init", "-q", "-b", "main"]).expect("git");
        identity(&other);
        fs::write(other.join("a"), "1\n").expect("write");
        stage_all(&other).expect("stage");
        commit(&other, "one", false).expect("commit");
        git::run(&other, &["branch", "gone"]).expect("branch");
        git::run(&root, &["clone", "-q", "other", "work"]).expect("clone");

        fs::write(other.join("a"), "2\n").expect("write");
        stage_all(&other).expect("stage");
        commit(&other, "two", false).expect("commit");
        git::run(&other, &["branch", "-D", "gone"]).expect("branch");
        assert_eq!(source(&work).expect("source").apart, Some((0, 0)));
        fetch(&work).expect("fetch");
        assert_eq!(source(&work).expect("source").apart, Some((0, 1)));
        assert_eq!(fs::read_to_string(work.join("a")).expect("read"), "1\n");
        let known = git::run(&work, &["branch", "-r"]).expect("branches");
        assert!(!known.contains("gone"), "{known}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn several_files_are_staged_with_what_is_staged_whole_among_them() {
        let root = std::env::temp_dir().join(format!("orcxide-several-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        git::run(&root, &["init", "-q", "-b", "main"]).expect("git");
        for name in ["a", "b", "c"] {
            fs::write(root.join(name), "1\n").expect("write");
        }
        stage_all(&root).expect("stage");
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let quiet = ["-c", "core.hooksPath=none", "-c", "commit.gpgsign=false"];
        let arguments = [&identity[..], &quiet, &["commit", "-qm", "one"]].concat();
        git::run(&root, &arguments).expect("commit");
        git::run(&root, &["rm", "-q", "a"]).expect("removed");
        fs::write(root.join("b"), "2\n").expect("write");
        fs::write(root.join("c"), "2\n").expect("write");
        stage_paths(&root, &["a".to_owned(), "b".to_owned()]).expect("stage");
        assert_eq!(source(&root).expect("source").staged, ["a", "b"]);
        // `c` is not staged, and `b` only in part once it is changed again.
        assert_eq!(source(&root).expect("source").unstaged, ["c"]);
        fs::write(root.join("b"), "3\n").expect("write");
        let found = source(&root).expect("source");
        assert_eq!(found.staged, ["a", "b"]);
        assert_eq!(found.unstaged, ["b", "c"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_conflict_is_told_apart_from_what_is_staged() {
        let status = "# branch.head (detached)\0u UU N... 100644 100644 100644 100644 a b c x y\0";
        let found = read(status);
        assert_eq!(found.branch, None);
        assert_eq!(found.conflicts[0].path, "x y");
        assert_eq!(found.conflicts[0].kind, ConflictKind::BothModified);
        assert_eq!(found.staged, [] as [String; 0]);
    }
}
