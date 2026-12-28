// What is thrown away and what is left follows Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/main/git/source-control/mutations/discard-changes.ts
//   src/shared/source-control/listing/source-control-discard-all-sequence.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Throwing uncommitted changes away.
//!
//! What would be lost is found first, to be named in a question; then exactly that is thrown away.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::git::{self, Error};
use crate::submodule::submodule_changes;

/// How many paths are given to one `git`.
const AT_ONCE: usize = 500;

/// What discarding would do, by paths from the top of the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discard {
    /// The top of the workspace.
    pub top: PathBuf,
    /// Whether what is staged stays: then only what is not staged is thrown away.
    pub keeps_staged: bool,
    /// Brought back to the last commit, staged and unstaged changes alike, or to what is staged.
    pub restored: Vec<String>,
    /// Added since the last commit: deleted, and taken out of what is staged.
    pub added: Vec<String>,
    /// Unknown to git: deleted.
    pub untracked: Vec<String>,
    /// Left as they are: conflicts, submodules and repositories inside this one.
    pub kept: Vec<String>,
    /// The files inside the submodules of `restored` whose changes are lost with them.
    pub inside: Vec<String>,
    /// Those of `restored` that are submodules, whose directory is where it belongs.
    pub submodules: Vec<String>,
}

impl Discard {
    /// Whether there is nothing to throw away.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.restored.is_empty() && self.added.is_empty() && self.untracked.is_empty()
    }

    /// Every path that is thrown away.
    pub fn paths(&self) -> impl Iterator<Item = &String> {
        self.restored
            .iter()
            .chain(&self.added)
            .chain(&self.untracked)
    }
}

fn top(directory: &Path) -> Result<PathBuf, Error> {
    let top = git::run(directory, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(top.trim_end_matches('\n')))
}

/// As in Orca, a submodule is restored only when that brings something back: its directory is gone, or
/// `submodule.recurse` has `git restore` reset its checkout too.
fn read(status: &str, only: Option<&[String]>, keeps_staged: bool, recurse: bool) -> Discard {
    let mut found = Discard {
        keeps_staged,
        ..Discard::default()
    };
    for record in status.split('\0') {
        let Some((kind, rest)) = record.split_once(' ') else {
            continue;
        };
        // `1 XY sub mH mI mW hH hI path`, `u XY sub m1 m2 m3 mW h1 h2 h3 path` and `? path`.
        let (fields, list) = match kind {
            "1" => {
                let mut words = rest.split(' ');
                let change = words.next().unwrap_or_default();
                let submodule = words.next().is_some_and(|sub| sub.starts_with('S'));
                if keeps_staged && change.ends_with('.') {
                    continue;
                }
                let added = change.ends_with('A') || change.starts_with('A') && !keeps_staged;
                let worktree = change.chars().nth(1).unwrap_or('.');
                let restorable = worktree == 'D' || recurse && worktree != '.';
                let list = if submodule && !restorable {
                    &mut found.kept
                } else if added {
                    // `.A` is a file that was added with `git add -N`.
                    &mut found.added
                } else {
                    &mut found.restored
                };
                (8, list)
            }
            "u" => (10, &mut found.kept),
            // A directory is listed only when it is a repository of its own.
            "?" if rest.ends_with('/') => (1, &mut found.kept),
            "?" => (1, &mut found.untracked),
            _ => continue,
        };
        let path = rest.splitn(fields, ' ').last().unwrap_or_default();
        if only.is_none_or(|only| only.iter().any(|only| only == path)) {
            list.push(path.to_owned());
        }
    }
    found
}

/// What discarding the changes of the files of `only`, or of every file, would do.
///
/// # Errors
///
/// When `git` fails.
pub fn discard_plan(directory: &Path, only: Option<&[String]>) -> Result<Discard, Error> {
    plan(directory, only, false)
}

/// The same for what is not staged alone, which is what a row under "Changes" shows.
///
/// # Errors
///
/// When `git` fails.
pub fn discard_unstaged_plan(directory: &Path, only: &[String]) -> Result<Discard, Error> {
    plan(directory, Some(only), true)
}

/// Whether `git restore` resets the checkout of a submodule too.
#[must_use]
pub fn restores_submodules(directory: &Path) -> bool {
    let config = ["config", "--bool", "--get", "submodule.recurse"];
    // Unset is what exits with 1.
    git::run(directory, &config).is_ok_and(|set| set.trim() == "true")
}

fn plan(directory: &Path, only: Option<&[String]>, keeps_staged: bool) -> Result<Discard, Error> {
    let status = git::run(
        directory,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )?;
    let mut plan = read(&status, only, keeps_staged, restores_submodules(directory));
    plan.top = top(directory)?;
    for path in &plan.restored {
        let gitlink = status.split('\0').any(|record| {
            let mut words = record.splitn(9, ' ');
            words.next() == Some("1")
                && words.nth(1).is_some_and(|sub| sub.starts_with('S'))
                && words.last() == Some(path)
        });
        if !gitlink {
            continue;
        }
        plan.submodules.push(path.clone());
        if plan.top.join(path).join(".git").exists() {
            let changes = submodule_changes(directory, path, false)?;
            let tracked = changes.files.into_iter().filter(|file| file.status != '?');
            plan.inside.extend(tracked.map(|file| file.path));
        }
    }
    Ok(plan)
}

/// Run `git` with the paths after `arguments`, each taken as it is.
fn with_paths(top: &Path, arguments: &[&str], paths: &[String]) -> Result<(), Error> {
    for some in paths.chunks(AT_ONCE) {
        let specs: Vec<String> = some
            .iter()
            .map(|path| format!(":(top,literal){path}"))
            .collect();
        let mut all = arguments.to_vec();
        all.push("--");
        all.extend(specs.iter().map(String::as_str));
        git::run(top, &all)?;
    }
    Ok(())
}

/// Whether a directory has no file or link anywhere in it.
fn hollow(directory: &Path) -> bool {
    fs::read_dir(directory).is_ok_and(|entries| {
        entries
            .flatten()
            .all(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()) && hollow(&entry.path()))
    })
}

/// Restoring would replace what stands where a directory of the path, or the file itself, has to be.
fn blocked(top: &Path, path: &str) -> Result<(), Error> {
    let in_the_way = |what: &str| {
        Err(Error::Invalid(crate::words::said(
            "{} is in the way: move it first",
            &[what],
        )))
    };
    let mut above = top.to_path_buf();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        above.push(part);
        let found = match fs::symlink_metadata(&above) {
            Ok(found) => found,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let last = parts.peek().is_none();
        if !last && !found.is_dir() || last && found.is_dir() && !hollow(&above) {
            return in_the_way(&above.display().to_string());
        }
    }
    Ok(())
}

/// Throw away what `plan` names, and nothing else.
///
/// # Errors
///
/// When `git` fails, or something the plan does not name stands where a file has to come back.
pub fn discard(plan: &Discard) -> Result<(), Error> {
    let top = &plan.top;
    // What is unknown to git goes first: it may stand where a file has to come back.
    with_paths(top, &["clean", "-f", "-q"], &plan.untracked)?;
    with_paths(top, &["rm", "-f", "-q"], &plan.added)?;
    for path in &plan.restored {
        if !plan.submodules.contains(path) {
            blocked(top, path)?;
        }
    }
    let restore: &[&str] = if plan.keeps_staged {
        &["restore", "--worktree"]
    } else {
        &["restore", "--source=HEAD", "--staged", "--worktree"]
    };
    with_paths(top, restore, &plan.restored)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn repository(name: &str) -> (PathBuf, PathBuf) {
        let top =
            std::env::temp_dir().join(format!("orcxide-discard-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let root = top.join("repository");
        fs::create_dir_all(&root).expect("directory");
        run(&root, &["init", "-q", "-b", "main"]);
        for [name, value] in [
            ["user.name", "t"],
            ["user.email", "t@example.com"],
            ["core.hooksPath", "none"],
            ["commit.gpgsign", "false"],
        ] {
            run(&root, &["config", name, value]);
        }
        (top, root)
    }

    fn run(directory: &Path, arguments: &[&str]) -> String {
        git::run(directory, arguments).expect("git")
    }

    fn write(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, text).expect("write");
    }

    fn status(root: &Path) -> String {
        run(root, &["status", "--porcelain", "--untracked-files=all"])
    }

    #[test]
    fn every_change_is_named_and_thrown_away() {
        let (top, root) = repository("all");
        for name in [
            "modified", "both", "staged", "deleted", "removed", "d/f", "a b*",
        ] {
            write(&root, name, "1\n");
        }
        write(&root, ".gitignore", "ignored\n");
        run(&root, &["add", "-A"]);
        run(&root, &["commit", "-qm", "one"]);
        write(&root, "modified", "2\n");
        write(&root, "staged", "2\n");
        write(&root, "both", "2\n");
        write(&root, "added", "new\n");
        write(&root, "meant", "new\n");
        run(&root, &["add", "staged", "both", "added"]);
        run(&root, &["add", "-N", "meant"]);
        write(&root, "both", "3\n");
        write(&root, "a b*", "2\n");
        fs::remove_file(root.join("deleted")).expect("remove");
        run(&root, &["rm", "-q", "removed"]);
        // A directory in place of a file, and the other way round, with files git does not know.
        fs::remove_file(root.join("d/f")).expect("remove");
        write(&root, "d/f/inside", "new\n");
        write(&root, "new/deep/file", "new\n");
        write(&root, "ignored", "kept\n");
        let outside = top.join("outside");
        write(&outside, "kept", "kept\n");
        symlink(&outside, root.join("link")).expect("link");

        let plan = discard_plan(&root, None).expect("plan");
        let mut restored = plan.restored.clone();
        restored.sort_unstable();
        assert_eq!(
            restored,
            [
                "a b*", "both", "d/f", "deleted", "modified", "removed", "staged"
            ]
        );
        assert_eq!(plan.added, ["added", "meant"]);
        assert_eq!(plan.untracked, ["d/f/inside", "link", "new/deep/file"]);
        assert_eq!(plan.kept, [] as [String; 0]);
        discard(&plan).expect("discard");
        assert_eq!(status(&root), "");
        assert_eq!(fs::read_to_string(root.join("both")).expect("read"), "1\n");
        assert!(!root.join("added").exists() && !root.join("meant").exists());
        assert_eq!(
            fs::read_to_string(root.join("ignored")).expect("read"),
            "kept\n"
        );
        assert!(outside.join("kept").exists());
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn only_the_chosen_file_is_thrown_away() {
        let (top, root) = repository("one");
        write(&root, "d/a", "1\n");
        write(&root, "b", "1\n");
        run(&root, &["add", "-A"]);
        run(&root, &["commit", "-qm", "one"]);
        write(&root, "d/a", "2\n");
        write(&root, "b", "2\n");
        write(&root, "d/*", "new\n");
        write(&root, "d/c", "new\n");
        // From a directory below the top, by the path git reports.
        let below = root.join("d");
        for only in ["d/a", "d/*"] {
            let plan = discard_plan(&below, Some(&[only.to_owned()])).expect("plan");
            assert_eq!(plan.paths().collect::<Vec<_>>(), [only]);
            discard(&plan).expect("discard");
        }
        assert_eq!(status(&root), " M b\n?? d/c\n");
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn what_is_staged_stays_when_only_the_rest_is_thrown_away() {
        let (top, root) = repository("unstaged");
        write(&root, "a", "1\n");
        write(&root, "b", "1\n");
        run(&root, &["add", "-A"]);
        run(&root, &["commit", "-qm", "one"]);
        write(&root, "a", "2\n");
        write(&root, "b", "2\n");
        write(&root, "new", "1\n");
        run(&root, &["add", "a", "b", "new"]);
        write(&root, "a", "3\n");
        write(&root, "new", "2\n");
        write(&root, "intended", "1\n");
        run(&root, &["add", "-N", "intended"]);
        let only = ["a", "b", "new", "intended"].map(str::to_owned);
        let plan = discard_unstaged_plan(&root, &only).expect("plan");
        // `b` has nothing that is not staged.
        assert_eq!(plan.paths().collect::<Vec<_>>(), ["a", "new", "intended"]);
        discard(&plan).expect("discard");
        assert_eq!(status(&root), "M  a\nM  b\nA  new\n");
        assert_eq!(fs::read_to_string(root.join("a")).expect("read"), "2\n");
        assert_eq!(fs::read_to_string(root.join("new")).expect("read"), "1\n");
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn what_the_question_cannot_name_is_left() {
        let (top, root) = repository("kept");
        write(&root, "f", "1\n");
        write(&root, "g", "1\n");
        run(&root, &["add", "-A"]);
        run(&root, &["commit", "-qm", "one"]);
        run(&root, &["switch", "-qc", "other"]);
        write(&root, "f", "other\n");
        run(&root, &["commit", "-qam", "other"]);
        run(&root, &["switch", "-q", "main"]);
        write(&root, "f", "main\n");
        run(&root, &["commit", "-qam", "main"]);
        assert!(git::run(&root, &["merge", "-q", "other"]).is_err());
        let inner = root.join("inner");
        fs::create_dir(&inner).expect("directory");
        run(&inner, &["init", "-q"]);
        write(&inner, "kept", "kept\n");
        let plan = discard_plan(&root, None).expect("plan");
        assert_eq!(plan.kept, ["f", "inner/"]);
        assert!(plan.is_empty(), "{plan:?}");

        // A file that is not named is not replaced by a directory that comes back.
        run(&root, &["merge", "--abort"]);
        write(&root, "d/a", "1\n");
        run(&root, &["add", "d"]);
        run(&root, &["commit", "-qm", "two"]);
        fs::remove_dir_all(root.join("d")).expect("remove");
        write(&root, "d", "new\n");
        let plan = discard_plan(&root, Some(&["d/a".to_owned()])).expect("plan");
        assert!(discard(&plan).is_err());
        assert_eq!(fs::read_to_string(root.join("d")).expect("read"), "new\n");
        let plan = discard_plan(&root, None).expect("plan");
        discard(&plan).expect("discard");
        assert_eq!(fs::read_to_string(root.join("d/a")).expect("read"), "1\n");
        assert!(inner.join("kept").exists());
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn before_the_first_commit_everything_is_new() {
        let (top, root) = repository("first");
        write(&root, "a", "1\n");
        write(&root, "b", "1\n");
        run(&root, &["add", "a"]);
        write(&root, "a", "2\n");
        let plan = discard_plan(&root, None).expect("plan");
        assert_eq!((plan.added.len(), plan.untracked.len()), (1, 1));
        discard(&plan).expect("discard");
        assert_eq!(status(&root), "");
        let _ = fs::remove_dir_all(top);
    }
}
