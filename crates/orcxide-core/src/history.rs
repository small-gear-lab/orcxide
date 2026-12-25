// Which commits are listed follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/git/history/git-history-execution.ts
//   src/shared/git/history/git-history-branch-range.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The commits of a workspace: those of its branch, or the latest ones where there is no branch to tell apart.

use std::path::Path;

use crate::diff::comparison_base;
use crate::git::{self, Error};

/// The most commits that are listed.
pub const HISTORY_LIMIT: usize = 50;

/// The name of a commit in full: what is made of it can be handed to `git`, as it holds only hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitId {
    digits: [u8; 64],
    length: u8,
}

impl CommitId {
    #[must_use]
    pub fn new(name: &str) -> Option<Self> {
        let right = matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit());
        let length = u8::try_from(name.len()).ok()?;
        let mut digits = [0; 64];
        right.then(|| {
            digits[..name.len()].copy_from_slice(name.as_bytes());
            Self { digits, length }
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        // Only ASCII went in.
        std::str::from_utf8(&self.digits[..usize::from(self.length)]).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub id: CommitId,
    pub short: String,
    pub subject: String,
    pub author: String,
    /// Seconds since 1970.
    pub when: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// The newest first.
    pub commits: Vec<Commit>,
    /// Only the commits that the base does not have.
    pub of_branch: bool,
}

/// The base to cut the list at; none when the base is the branch itself or its copy on a remote.
fn cut_at(directory: &Path) -> Option<String> {
    let base = comparison_base(directory).ok()?;
    if base.starts_with('-') {
        return None;
    }
    let full = |name: &str| {
        let arguments = ["rev-parse", "--symbolic-full-name", name];
        git::run(directory, &arguments)
            .map(|found| found.trim().to_owned())
            .ok()
    };
    let current = full("HEAD")?;
    let found = full(&base)?;
    if let Some(branch) = current.strip_prefix("refs/heads/") {
        let remotes = git::run(directory, &["remote"]).unwrap_or_default();
        let copy = remotes
            .lines()
            .any(|remote| found == format!("refs/remotes/{remote}/{branch}"));
        if found == current || copy {
            return None;
        }
    }
    Some(base)
}

/// # Errors
///
/// When `git` fails.
pub fn history(directory: &Path) -> Result<History, Error> {
    let head = ["rev-parse", "--verify", "--quiet", "HEAD"];
    if git::run(directory, &head).is_err() {
        // Before the first commit there is nothing to list; outside of a repository this says so.
        git::run(directory, &["rev-parse", "--git-dir"])?;
        return Ok(History::default());
    }
    let base = cut_at(directory).map(|base| format!("^{base}"));
    let limit = format!("-n{HISTORY_LIMIT}");
    let mut arguments = vec![
        "log",
        "--no-show-signature",
        "--no-color",
        "--encoding=UTF-8",
        "-z",
        "--topo-order",
        "--format=%H%x1f%h%x1f%an%x1f%at%x1f%s",
        &limit,
        "HEAD",
    ];
    arguments.extend(base.as_deref());
    arguments.push("--");
    let log = git::run_lossy(directory, &arguments)?;
    let commits = log
        .split('\0')
        .filter_map(|record| {
            let mut fields = record.splitn(5, '\u{1f}');
            Some(Commit {
                id: CommitId::new(fields.next()?)?,
                short: fields.next()?.to_owned(),
                author: fields.next()?.to_owned(),
                when: fields.next()?.parse().unwrap_or_default(),
                subject: fields.next()?.to_owned(),
            })
        })
        .collect();
    Ok(History {
        commits,
        of_branch: base.is_some(),
    })
}

/// The whole message of a commit: its subject, and what follows it.
///
/// # Errors
///
/// When `git` fails.
pub fn commit_message(directory: &Path, id: CommitId) -> Result<String, Error> {
    let arguments = [
        "show",
        "--no-patch",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%B",
        id.as_str(),
    ];
    let said = git::run_lossy(directory, &arguments)?;
    Ok(said.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::diff::{Scope, changed_files, file_patches};

    #[test]
    fn the_commits_of_a_branch_are_listed_and_their_changes_read() {
        let root = std::env::temp_dir().join(format!("orcxide-history-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let git = |arguments: &[&str]| git::run(&root, arguments).expect("git");
        git(&["init", "-q", "-b", "main"]);
        assert_eq!(history(&root).expect("history"), History::default());
        for [name, value] in [
            ["user.name", "t"],
            ["user.email", "t@example.com"],
            ["core.hooksPath", "none"],
            ["commit.gpgsign", "false"],
        ] {
            git(&["config", name, value]);
        }
        let commit = |name: &str, content: &str, subject: &str| {
            fs::write(root.join(name), content).expect("write");
            git(&["add", "-A"]);
            git(&["commit", "-qm", subject]);
        };
        commit("a", "1\n", "first");
        commit("a", "2\n", "second");
        let listed = history(&root).expect("history");
        let subjects = |history: &History| -> Vec<String> {
            history.commits.iter().map(|c| c.subject.clone()).collect()
        };
        // The base is the branch itself: the latest commits.
        assert!(!listed.of_branch);
        assert_eq!(subjects(&listed), ["second", "first"]);

        // The first commit has nothing before it.
        let first = Scope::Commit(listed.commits[1].id);
        let files = changed_files(&root, first).expect("files");
        assert_eq!((files[0].path.as_str(), files[0].status), ("a", 'A'));

        git(&["switch", "-q", "-c", "work"]);
        commit("b", "new\n", "mine");
        let listed = history(&root).expect("history");
        assert!(listed.of_branch);
        assert_eq!(subjects(&listed), ["mine"]);
        assert_eq!(listed.commits[0].author, "t");

        // What is in the files now is not part of a commit.
        fs::write(root.join("b"), "changed since\n").expect("write");
        fs::write(root.join("untracked"), "x\n").expect("write");
        let mine = Scope::Commit(listed.commits[0].id);
        let files = changed_files(&root, mine).expect("files");
        assert_eq!(files.len(), 1);
        assert_eq!((files[0].path.as_str(), files[0].status), ("b", 'A'));
        let patches = file_patches(
            &root,
            mine,
            &files,
            true,
            crate::text_encoding::Reading::default(),
        )
        .expect("patches");
        assert!(patches[0].contains("+new"), "{}", patches[0]);
        assert!(CommitId::new("--output=x").is_none());
        git(&["commit", "-qam", "subject\n\nbody"]);
        let newest = history(&root).expect("history").commits[0].id;
        let message = commit_message(&root, newest).expect("message");
        assert_eq!(message, "subject\n\nbody");
        let _ = fs::remove_dir_all(&root);
    }
}
