// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/main/github/pull-requests/conflicts/conflict-summary.ts
//   src/main/github/pull-requests/conflicts/conflict-summary-cache.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which files of a branch conflict with the base of its pull request, found without touching the work tree.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{git, remote_url};

/// How long a fetched base is taken for fresh.
const FETCH_AGAIN: Duration = Duration::from_secs(60);

/// What has the host look again at whether a branch merges, for when `git` here finds no conflict.
pub const RECALCULATE: &str = "git fetch origin\n\
     git commit --allow-empty --only -m \"chore: refresh PR mergeability\"\n\
     git push";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflicts {
    pub base_ref: String,
    pub remote: String,
    /// The tip of the base, shortened.
    pub base_commit: String,
    pub behind: u64,
    /// Empty when `git` here finds no conflict where the host reports one.
    pub files: Vec<String>,
}

/// The remote of the repository `owner/name` on `host` at `directory`, `origin` when none says so: from a fork,
/// `origin` is the copy of the contributor, whose base branch can be far behind.
#[must_use]
pub fn remote_of(directory: &Path, host: &str, repository: &str) -> String {
    let listed = run(directory, &["remote"]).unwrap_or_default();
    listed
        .lines()
        .find(|name| {
            run(directory, &["remote", "get-url", name]).is_some_and(|address| {
                remote_url::parts(&address).is_some_and(|(at, path)| {
                    let path = path.trim().trim_matches('/');
                    let path = path.strip_suffix(".git").unwrap_or(path);
                    at.eq_ignore_ascii_case(host) && path.eq_ignore_ascii_case(repository)
                })
            })
        })
        .unwrap_or("origin")
        .to_owned()
}

fn run(directory: &Path, arguments: &[&str]) -> Option<String> {
    let output = git::command(directory)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(arguments)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Whether `key` was not fetched a moment ago, noting that it is now.
fn due(fetched: &mut HashMap<(PathBuf, String), Instant>, key: (PathBuf, String)) -> bool {
    fetched.retain(|_, when| when.elapsed() < FETCH_AGAIN);
    if fetched.contains_key(&key) {
        return false;
    }
    fetched.insert(key, Instant::now());
    true
}

/// Fetch the base of `remote`, unless that was done a moment ago.
fn refresh(directory: &Path, remote: &str, base: &str) {
    static FETCHED: Mutex<Option<HashMap<(PathBuf, String), Instant>>> = Mutex::new(None);
    let key = (directory.to_path_buf(), format!("{remote}/{base}"));
    if !due(
        FETCHED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert_default(),
        key,
    ) {
        return;
    }
    let spec = format!("+refs/heads/{base}:refs/remotes/{remote}/{base}");
    // A fetch that fails leaves what is here, or the commit the host named.
    let _ = git::command(directory)
        .args(["fetch", "--no-tags", "--quiet", "--", remote, &spec])
        .output();
}

/// The files `merge-tree` names when `head` is merged with `base`; nothing when it cannot tell.
fn conflicting(directory: &Path, merge_base: &str, head: &str, base: &str) -> Option<Vec<String>> {
    // The merged tree is of no use, and is written where it is thrown away.
    let objects = PathBuf::from(run(
        directory,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
    )?);
    let scratch = scratch()?;
    let merged = |arguments: &[&str]| {
        git::command(directory)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_OBJECT_DIRECTORY", &scratch)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &objects)
            .args([
                "merge-tree",
                "--write-tree",
                "--name-only",
                "-z",
                "--no-messages",
            ])
            .args(arguments)
            .output()
            .ok()
    };
    let listed = |output: std::process::Output| {
        // 1 is a list of conflicts; a run that was cut off must not read as a clean one.
        matches!(output.status.code(), Some(0 | 1)).then(|| {
            let said = String::from_utf8_lossy(&output.stdout);
            said.split('\0')
                .filter(|part| !part.is_empty())
                .skip(1)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    };
    // Older `git` takes no `--merge-base`.
    let found = merged(&["--merge-base", merge_base, head, base])
        .and_then(listed)
        .or_else(|| merged(&[head, base]).and_then(listed));
    let _ = std::fs::remove_dir_all(&scratch);
    found
}

/// A new directory of this process.
fn scratch() -> Option<PathBuf> {
    static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let number = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "orcxide-merge-preview-{}-{number}",
        std::process::id()
    ));
    std::fs::create_dir(&path).ok()?;
    Some(path)
}

/// What conflicts between `head_oid` and the branch `base_ref` of `remote`. `base_oid` is what the host says the base
/// is, for when it cannot be fetched. Nothing when a commit is not here or `git` is too old.
#[must_use]
pub fn conflicts(
    directory: &Path,
    remote: &str,
    base_ref: &str,
    base_oid: &str,
    head_oid: &str,
) -> Option<Conflicts> {
    // What the host said is never taken for an option.
    if [remote, base_ref, base_oid, head_oid]
        .iter()
        .any(|word| word.is_empty() || word.starts_with('-') || word.contains(':'))
    {
        return None;
    }
    refresh(directory, remote, base_ref);
    let tracked = format!("refs/remotes/{remote}/{base_ref}");
    let base = run(directory, &["rev-parse", "--verify", "--quiet", &tracked])
        .unwrap_or_else(|| base_oid.to_owned());
    let merge_base = run(directory, &["merge-base", head_oid, &base])?;
    let behind = run(
        directory,
        &["rev-list", "--count", &format!("{head_oid}..{base}")],
    )?
    .parse()
    .unwrap_or_default();
    let files = conflicting(directory, &merge_base, head_oid, &base)?;
    Some(Conflicts {
        base_ref: base_ref.to_owned(),
        remote: remote.to_owned(),
        base_commit: base.chars().take(7).collect(),
        behind,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_at(directory: &Path, arguments: &[&str]) -> String {
        let done = git::command(directory)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(arguments)
            .output()
            .expect("git");
        assert!(done.status.success(), "{done:?}");
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    }

    #[test]
    fn conflicting_files_are_named_and_the_work_tree_is_left_alone() {
        let root = std::env::temp_dir().join(format!("orcxide-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("file");
        git_at(&root, &["init", "-q", "-b", "main"]);
        write("both", "one\n");
        write("mine", "one\n");
        git_at(&root, &["add", "."]);
        git_at(&root, &["commit", "-q", "-m", "start"]);
        git_at(&root, &["checkout", "-q", "-b", "topic"]);
        write("both", "topic\n");
        write("mine", "topic\n");
        git_at(&root, &["commit", "-q", "-am", "topic"]);
        let head = git_at(&root, &["rev-parse", "HEAD"]);
        git_at(&root, &["checkout", "-q", "main"]);
        write("both", "main\n");
        git_at(&root, &["commit", "-q", "-am", "main"]);
        let base = git_at(&root, &["rev-parse", "HEAD"]);
        git_at(&root, &["checkout", "-q", "topic"]);
        // What is fetched from the remote is ahead of what the host named.
        let remote = root.with_extension("git");
        let remote = remote.to_string_lossy().into_owned();
        let _ = std::fs::remove_dir_all(&remote);
        git_at(&root, &["init", "-q", "--bare", &remote]);
        git_at(&root, &["push", "-q", &remote, "main:main"]);
        git_at(&root, &["remote", "add", "origin", &remote]);
        let count = git_at(&root, &["count-objects"]);

        let found = conflicts(&root, "origin", "main", &head, &head).expect("a summary");
        assert_eq!(found.files, ["both"]);
        assert_eq!(found.behind, 1);
        assert!(base.starts_with(&found.base_commit));
        assert_eq!(git_at(&root, &["status", "--porcelain"]), "");
        assert_eq!(git_at(&root, &["count-objects"]), count);

        assert_eq!(conflicts(&root, "origin", "-x", &base, &head), None);
        std::fs::remove_dir_all(&root).expect("remove");
        std::fs::remove_dir_all(&remote).expect("remove");
    }
}
