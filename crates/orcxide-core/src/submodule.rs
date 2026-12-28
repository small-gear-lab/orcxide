// How a submodule's changes are read and compared follows Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/main/git/source-control/submodules/submodule-status.ts
//   src/main/git/source-control/submodules/submodule-diff.ts
//   src/shared/git/status/git-status-porcelain-parser.ts
//   src/shared/source-control/listing/source-control-discard-all-sequence.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is changed inside a submodule, as seen from the workspace that holds it. It is only looked at: `git` of the
//! workspace cannot stage or discard what is inside.

use std::path::{Path, PathBuf};

use crate::diff::{ChangedFile, EMPTY_TREE, differing, unknown};
use crate::git::{Error, Git, Local};

/// A submodule that `git status` lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    /// From the top of the workspace.
    pub path: String,
    /// The `S<c><m><u>` of the status: it has another commit, tracked changes, files that are not tracked.
    field: [bool; 3],
    /// What the status says of what is staged and of what is not.
    x: u8,
    y: u8,
}

impl Submodule {
    /// Of `XY` and `S<c><m><u>` of `git status --porcelain=v2`; none for what is no submodule.
    pub(crate) fn of(path: &str, xy: &str, sub: &str) -> Option<Self> {
        let sub = sub.as_bytes();
        (sub.len() == 4 && sub[0] == b'S' && xy.len() == 2).then(|| Self {
            path: path.to_owned(),
            field: [sub[1] == b'C', sub[2] == b'M', sub[3] == b'U'],
            x: xy.as_bytes()[0],
            y: xy.as_bytes()[1],
        })
    }

    /// Whether the row of what is staged, or of what is not, is of another commit.
    #[must_use]
    pub const fn commit_changed(&self, staged: bool) -> bool {
        let status = if staged { self.x } else { self.y };
        let [commit, tracked, untracked] = self.field;
        commit || (!tracked && !untracked && status == b'M')
    }

    /// Whether there is something inside to list.
    #[must_use]
    pub const fn expandable(&self, staged: bool) -> bool {
        self.commit_changed(staged) || self.field[1] || self.field[2]
    }

    /// Whether only what is inside is not staged, which the workspace cannot stage.
    #[must_use]
    pub const fn worktree_only(&self) -> bool {
        self.y != b'.' && self.y != b'D' && !self.commit_changed(false)
    }

    /// Whether the directory of the submodule is gone, which restoring brings back.
    #[must_use]
    pub const fn removed(&self) -> bool {
        self.y == b'D'
    }
}

/// What is listed under the row of a submodule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmoduleChanges {
    /// Their paths start at the top of the workspace.
    pub files: Vec<ChangedFile>,
    /// Why the commits could not be compared, when what is in the files is listed all the same.
    pub problem: Option<String>,
}

/// The submodule that the workspace at `top` has on the way to `path`, and the path within it.
fn holding<'a>(git: &dyn Git, top: &Path, path: &'a str) -> Result<(String, &'a str), Error> {
    for (at, _) in path.match_indices('/') {
        let root = &path[..at];
        if gitlink(git, top, None, root)?.is_some()
            || gitlink(git, top, Some("HEAD"), root)?.is_some()
        {
            return Ok((root.to_owned(), &path[at + 1..]));
        }
    }
    Err(Error::Invalid(crate::words::said(
        "{} is not in a submodule",
        &[path],
    )))
}

/// The commit that the workspace records for the submodule at `path`, in `commit` or else in the index.
fn gitlink(
    git: &dyn Git,
    top: &Path,
    commit: Option<&str>,
    wanted: &str,
) -> Result<Option<String>, Error> {
    let path = format!(":(literal){wanted}");
    let listed = match commit {
        Some(commit) => {
            // There is no commit yet in a new repository.
            if git
                .run(top, &["rev-parse", "--verify", "--quiet", commit])
                .is_err()
            {
                return Ok(None);
            }
            git.run_lossy(top, &["ls-tree", "-z", commit, "--", &path])?
        }
        None => git.run_lossy(top, &["ls-files", "--stage", "-z", "--", &path])?,
    };
    // `160000 commit <name>` of a tree, `160000 <name> <stage>` of the index.
    Ok(listed.split('\0').find_map(|record| {
        // A directory that has a submodule in it lists that one, which is not the one asked for.
        let (entry, listed) = record.split_once('\t')?;
        if listed != wanted {
            return None;
        }
        let mut words = entry.strip_prefix("160000 ")?.split_whitespace();
        let first = words.next()?;
        match commit {
            Some(_) => words.next(),
            None => (words.next() == Some("0")).then_some(first),
        }
        .map(str::to_owned)
    }))
}

/// The directory of the submodule, checked out: `git` in one that is not would speak of the workspace.
fn checkout(git: &dyn Git, top: &Path, root: &str) -> Result<PathBuf, Error> {
    let directory = top.join(root);
    let prefix = git.run(&directory, &["rev-parse", "--show-prefix"])?;
    if !prefix.trim().is_empty() {
        return Err(Error::Invalid(crate::words::said(
            "the submodule {} is not checked out",
            &[root],
        )));
    }
    Ok(directory)
}

fn has_commit(git: &dyn Git, directory: &Path, commit: &str) -> Result<(), Error> {
    let name = format!("{commit}^{{commit}}");
    git.run(directory, &["cat-file", "-e", &name]).map(drop)
}

/// What is compared for the submodule: one commit with its files, or two commits.
struct Compared {
    directory: PathBuf,
    ends: Vec<String>,
    problem: Option<String>,
}

fn ends(git: &dyn Git, top: &Path, root: &str, staged: bool) -> Result<Compared, Error> {
    let directory = checkout(git, top, root)?;
    let index = gitlink(git, top, None, root)?;
    let head = gitlink(git, top, Some("HEAD"), root)?;
    let mut problem = None;
    let ends = if staged {
        let empty = || EMPTY_TREE.to_owned();
        let ends = vec![head.unwrap_or_else(empty), index.unwrap_or_else(empty)];
        for end in ends.iter().filter(|end| *end != EMPTY_TREE) {
            has_commit(git, &directory, end)?;
        }
        ends
    } else {
        // A commit that was not fetched yet cannot be compared with; what is in the files still counts.
        let base = index.or(head).filter(|base| {
            has_commit(git, &directory, base)
                .map_err(|error| problem = Some(error.to_string()))
                .is_ok()
        });
        let own = || {
            git.run(&directory, &["rev-parse", "--verify", "--quiet", "HEAD"])
                .map_or_else(|_| EMPTY_TREE.to_owned(), |head| head.trim().to_owned())
        };
        vec![base.unwrap_or_else(own)]
    };
    Ok(Compared {
        directory,
        ends,
        problem,
    })
}

/// Where the file at `path` of the workspace, which is in a submodule, is compared.
pub struct Place {
    pub top: PathBuf,
    pub ends: Vec<String>,
    /// From the top of the submodule.
    pub path: String,
    /// What stands before it in the workspace, with its `/`.
    pub prefix: String,
}

pub fn place(git: &dyn Git, top: &Path, path: &str, staged: bool) -> Result<Place, Error> {
    let (root, inner) = holding(git, top, path)?;
    let found = ends(git, top, &root, staged)?;
    Ok(Place {
        top: found.directory,
        ends: found.ends,
        path: inner.to_owned(),
        prefix: format!("{root}/"),
    })
}

/// The files that differ inside the submodule at `root`: of what is staged in the workspace, the files between the two
/// commits; else those between the commit the workspace records and what is on the disk.
///
/// # Errors
///
/// When `git` fails, or the submodule is not checked out.
pub fn submodule_changes(
    directory: &Path,
    root: &str,
    staged: bool,
) -> Result<SubmoduleChanges, Error> {
    let git = &Local;
    let top = crate::diff::top_of(directory)?;
    let found = ends(git, &top, root, staged)?;
    let mut files = differing(git, &found.directory, &found.ends)?;
    if !staged {
        files.extend(unknown(git, &found.directory)?);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    for file in &mut files {
        file.path = format!("{root}/{}", file.path);
    }
    Ok(SubmoduleChanges {
        files,
        problem: found.problem,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::diff::{Scope, file_patches, old_text};
    use crate::discard::{discard, discard_plan};
    use crate::git;
    use crate::source::source;
    use crate::text_encoding::Reading;

    fn run(directory: &Path, arguments: &[&str]) -> String {
        let fixed = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "core.hooksPath=none",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ];
        git::run(directory, &[&fixed, arguments].concat()).expect("git")
    }

    /// A repository with the submodule `lib`, which holds `a` and `b`.
    fn repository(name: &str) -> (PathBuf, PathBuf) {
        let top =
            std::env::temp_dir().join(format!("orcxide-submodule-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let (origin, root) = (top.join("origin"), top.join("work"));
        for directory in [&origin, &root] {
            fs::create_dir_all(directory).expect("directory");
            run(directory, &["init", "-q", "-b", "main"]);
        }
        fs::write(origin.join("a"), "one\n").expect("write");
        fs::write(origin.join("b"), "one\n").expect("write");
        run(&origin, &["add", "-A"]);
        run(&origin, &["commit", "-qm", "one"]);
        let url = origin.to_str().expect("path");
        run(&root, &["submodule", "add", "-q", url, "lib"]);
        run(&root, &["commit", "-qm", "one"]);
        (top, root)
    }

    fn listed(root: &Path, staged: bool) -> Vec<(String, char)> {
        let found = submodule_changes(root, "lib", staged).expect("changes");
        assert_eq!(found.problem, None);
        (found.files.into_iter())
            .map(|file| (file.path, file.status))
            .collect()
    }

    #[test]
    fn what_is_changed_inside_is_listed_and_compared() {
        let (top, root) = repository("inside");
        let lib = root.join("lib");
        fs::write(lib.join("a"), "two\n").expect("write");
        fs::write(lib.join("new"), "new\n").expect("write");
        let found = source(&root).expect("source");
        let [sub] = found.submodules.as_slice() else {
            panic!("{:?}", found.submodules);
        };
        assert!(sub.expandable(false) && sub.worktree_only() && !sub.commit_changed(false));
        let at = |path: &str, status| (path.to_owned(), status);
        assert_eq!(listed(&root, false), [at("lib/a", 'M'), at("lib/new", '?')]);
        // The patch names the file as the workspace does.
        let scope = Scope::Inside { staged: false };
        let files = submodule_changes(&root, "lib", false)
            .expect("changes")
            .files;
        let patches =
            file_patches(&root, scope, &files, true, Reading::default()).expect("patches");
        assert!(
            patches[0].starts_with("diff --git a/lib/a b/lib/a\n"),
            "{}",
            patches[0]
        );
        assert!(patches[0].contains("-one") && patches[0].contains("+two"));
        assert!(patches[1].contains("+++ b/lib/new"), "{}", patches[1]);
        let old = old_text(&root, scope, "lib/a", Reading::default()).expect("old");
        assert_eq!(old, "one\n");

        // Committed inside, the workspace can stage the new commit, and what it brings is still listed.
        run(&lib, &["add", "-A"]);
        run(&lib, &["commit", "-qm", "two"]);
        let found = source(&root).expect("source");
        assert!(found.submodules[0].commit_changed(false) && !found.submodules[0].worktree_only());
        assert_eq!(listed(&root, false), [at("lib/a", 'M'), at("lib/new", 'A')]);
        assert_eq!(listed(&root, true), []);
        run(&root, &["add", "lib"]);
        assert_eq!(listed(&root, true), [at("lib/a", 'M'), at("lib/new", 'A')]);
        assert_eq!(listed(&root, false), []);
        let staged = Scope::Inside { staged: true };
        let files = submodule_changes(&root, "lib", true)
            .expect("changes")
            .files;
        fs::write(lib.join("a"), "three\n").expect("write");
        let patches =
            file_patches(&root, staged, &files, true, Reading::default()).expect("patches");
        assert!(patches[0].contains("+two") && !patches[0].contains("+three"));
        let _ = fs::remove_dir_all(&top);
    }

    #[test]
    fn a_submodule_that_is_not_checked_out_is_not_read_as_the_workspace() {
        let (top, root) = repository("absent");
        fs::write(root.join("own"), "x\n").expect("write");
        fs::remove_dir_all(root.join("lib")).expect("remove");
        fs::create_dir(root.join("lib")).expect("directory");
        let error = submodule_changes(&root, "lib", false).expect_err("refused");
        assert!(error.to_string().contains("not checked out"), "{error}");
        let _ = fs::remove_dir_all(&top);
    }

    #[test]
    fn a_submodule_is_discarded_only_when_restoring_brings_something_back() {
        let (top, root) = repository("discard");
        let lib = root.join("lib");
        fs::write(lib.join("a"), "two\n").expect("write");
        fs::write(lib.join("new"), "new\n").expect("write");
        let plan = discard_plan(&root, None).expect("plan");
        assert!(plan.is_empty() && plan.kept == ["lib"], "{plan:?}");
        // With `submodule.recurse`, `git restore` resets the checkout: what is lost there is named.
        run(&root, &["config", "submodule.recurse", "true"]);
        let plan = discard_plan(&root, None).expect("plan");
        assert_eq!(plan.restored, ["lib"]);
        assert_eq!(plan.inside, ["lib/a"]);
        discard(&plan).expect("discard");
        assert_eq!(fs::read_to_string(lib.join("a")).expect("read"), "one\n");
        assert!(lib.join("new").exists());

        run(&root, &["config", "submodule.recurse", "false"]);
        fs::remove_file(lib.join("new")).expect("remove");
        fs::remove_dir_all(&lib).expect("remove");
        let plan = discard_plan(&root, None).expect("plan");
        assert_eq!(plan.restored, ["lib"]);
        discard(&plan).expect("discard");
        assert!(lib.is_dir());
        let _ = fs::remove_dir_all(&top);
    }

    #[test]
    fn a_submodule_in_a_directory_is_found_from_its_files() {
        let (top, root) = repository("nested");
        run(&root, &["mv", "lib", "vendor-lib"]);
        fs::create_dir(root.join("vendor")).expect("directory");
        run(&root, &["mv", "vendor-lib", "vendor/lib"]);
        run(&root, &["commit", "-qm", "moved"]);
        fs::write(root.join("vendor/lib/a"), "two\n").expect("write");
        let files = submodule_changes(&root, "vendor/lib", false)
            .expect("changes")
            .files;
        let scope = Scope::Inside { staged: false };
        let patches =
            file_patches(&root, scope, &files, true, Reading::default()).expect("patches");
        assert!(patches[0].contains("+two"), "{}", patches[0]);
        let old = old_text(&root, scope, "vendor/lib/a", Reading::default()).expect("old");
        assert_eq!(old, "one\n");
        let _ = fs::remove_dir_all(&top);
    }
}
