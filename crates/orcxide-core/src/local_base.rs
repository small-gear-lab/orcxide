// Ported from Orca (https://github.com/stablyai/orca), commit 1cabaf6c6:
//   src/shared/worktree/base-refs/local-base-branch-sync.ts
//   src/shared/worktree/base-refs/local-base-branch-sync-checks.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A local base branch with commits of its own, which is left behind when a workspace is made: "Sync" saves them on
//! a new branch and moves it to where `origin` has it, and "Undo" moves it back. Nothing is ever lost or deleted.

use std::path::Path;

use crate::git::{Git, Local};

/// The move never runs code of the repository.
const NO_HOOKS: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];

/// The commits that only the local branch has, as they were counted.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ahead {
    pub branch: String,
    pub commits: usize,
    /// Where the local branch and that of `origin` were then: nothing is moved that has moved since.
    pub local: String,
    pub remote: String,
}

/// Why a branch was not moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotMoved {
    /// It is not where it was.
    Changed,
    /// A checkout or a rebase has it.
    CheckedOut,
    /// What `git` said.
    Git(String),
}

fn tip(git: &dyn Git, repository: &Path, reference: &str) -> Option<String> {
    let commit = format!("{reference}^{{commit}}");
    let said = git
        .run(repository, &["rev-parse", "--verify", "--quiet", &commit])
        .ok()?;
    Some(said.trim().to_owned())
}

/// The commits of the local branch `name` that `origin` does not have, when there are some.
pub fn ahead(git: &dyn Git, repository: &Path, name: &str) -> Option<Ahead> {
    let local = tip(git, repository, &format!("refs/heads/{name}"))?;
    let remote = tip(git, repository, &format!("refs/remotes/origin/{name}"))?;
    let range = format!("{remote}..{local}");
    let count = git.run(repository, &["rev-list", "--count", &range]).ok()?;
    let commits = count.trim().parse().ok().filter(|&n| n > 0)?;
    Some(Ahead {
        branch: name.to_owned(),
        commits,
        local,
        remote,
    })
}

/// A local base that is only behind that of `origin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    pub branch: String,
    pub commits: usize,
}

/// Whether the local branch of what the checkout at `worktree` was just made from is behind that of `origin`, with no
/// commit of its own. What it was made from is what the reflog of its branch says.
#[must_use]
pub fn behind(worktree: &Path) -> Option<Behind> {
    let head = Local
        .run(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()?;
    let reference = format!("refs/heads/{}", head.trim());
    let log = Local
        .run(worktree, &["reflog", "show", "--format=%gs", &reference])
        .ok()?;
    let from = log.lines().last()?.strip_prefix("branch: Created from ")?;
    let from = from.strip_prefix("refs/remotes/").unwrap_or(from);
    let name = from.strip_prefix("origin/")?;
    let local = tip(&Local, worktree, &format!("refs/heads/{name}"))?;
    let remote = tip(&Local, worktree, &format!("refs/remotes/origin/{name}"))?;
    let ancestor = ["merge-base", "--is-ancestor", &local, &remote];
    Local.run(worktree, &ancestor).ok()?;
    let range = format!("{local}..{remote}");
    let count = Local.run(worktree, &["rev-list", "--count", &range]).ok()?;
    let commits = count.trim().parse().ok().filter(|&n| n > 0)?;
    Some(Behind {
        branch: name.to_owned(),
        commits,
    })
}

/// `git branch -f`, which refuses a branch that is checked out or being rebased.
fn move_branch(repository: &Path, branch: &str, from: &str, to: &str) -> Result<(), NotMoved> {
    let reference = format!("refs/heads/{branch}");
    if tip(&Local, repository, &reference).as_deref() != Some(from) {
        return Err(NotMoved::Changed);
    }
    let arguments = [&NO_HOOKS[..], &["branch", "-f", "--no-track", branch, to]].concat();
    Local
        .run(repository, &arguments)
        .map(drop)
        .map_err(|error| {
            let said = error.to_string();
            if said.contains("used by worktree") || said.contains("checked out") {
                NotMoved::CheckedOut
            } else {
                NotMoved::Git(said)
            }
        })
}

/// Save the commits of `ahead` on a new branch, `<branch>-backup`, and move the branch to where `origin` had it.
///
/// # Errors
///
/// When the branch moved since, is checked out, or `git` fails; it is then as it was.
pub fn sync_local_base(repository: &Path, ahead: &Ahead) -> Result<String, NotMoved> {
    let Ahead {
        branch,
        local,
        remote,
        ..
    } = ahead;
    if tip(&Local, repository, &format!("refs/remotes/origin/{branch}")).as_deref() != Some(remote)
    {
        return Err(NotMoved::Changed);
    }
    let held = crate::worktree::list_with(&Local, repository)
        .map_err(|error| NotMoved::Git(error.to_string()))?;
    if held.iter().any(|w| w.branch.as_deref() == Some(branch)) {
        return Err(NotMoved::CheckedOut);
    }
    let base = format!("{branch}-backup");
    let mut names = std::iter::once(base.clone()).chain((2..100).map(|n| format!("{base}-{n}")));
    // The empty old value makes git refuse a name that is taken.
    let backup = names
        .find(|name| {
            let full = format!("refs/heads/{name}");
            let arguments = [&NO_HOOKS[..], &["update-ref", &full, local, ""]].concat();
            Local.run(repository, &arguments).is_ok()
        })
        .ok_or_else(|| NotMoved::Git(format!("no free name starting with {base}")))?;
    move_branch(repository, branch, local, remote)?;
    Ok(backup)
}

/// Move the branch back to its own commits, if nothing moved it since [`sync_local_base`]. The backup stays.
///
/// # Errors
///
/// As [`sync_local_base`].
pub fn undo_local_base_sync(repository: &Path, ahead: &Ahead) -> Result<(), NotMoved> {
    move_branch(repository, &ahead.branch, &ahead.remote, &ahead.local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commits_of_a_local_base_are_saved_on_a_new_branch_and_can_be_put_back() {
        let repository =
            std::env::temp_dir().join(format!("orcxide-local-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repository);
        std::fs::create_dir_all(&repository).expect("directory");
        let git = |arguments: &[&str]| {
            let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            let arguments = [&identity[..], arguments].concat();
            Local.run(&repository, &arguments).expect("git")
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(ahead(&Local, &repository, "main"), None);
        git(&["commit", "-q", "--allow-empty", "-m", "only here"]);
        let found = ahead(&Local, &repository, "main").expect("ahead");
        assert_eq!(found.commits, 1);
        assert_eq!(
            sync_local_base(&repository, &found),
            Err(NotMoved::CheckedOut)
        );
        git(&["switch", "-q", "-c", "other"]);
        let at = |name: &str| tip(&Local, &repository, name).expect("tip");
        let backup = sync_local_base(&repository, &found).expect("synced");
        assert_eq!(backup, "main-backup");
        assert_eq!(at("main"), found.remote);
        assert_eq!(at(&backup), found.local);
        assert_eq!(sync_local_base(&repository, &found), Err(NotMoved::Changed));
        undo_local_base_sync(&repository, &found).expect("undone");
        assert_eq!(at("main"), found.local);
        assert_eq!(at(&backup), found.local);
        let _ = std::fs::remove_dir_all(&repository);
    }
}

#[cfg(test)]
mod behind_tests {
    use super::{Behind, Git as _, Local, behind};

    #[test]
    fn a_local_base_that_is_only_behind_is_found_from_the_new_checkout() {
        let root = std::env::temp_dir().join(format!("orcxide-behind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let git = |at: &std::path::Path, arguments: &[&str]| {
            let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            Local
                .run(at, &[&identity[..], arguments].concat())
                .expect("git");
        };
        let (origin, clone) = (root.join("origin"), root.join("clone"));
        git(&root, &["init", "-q", "-b", "main", "origin"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&root, &["clone", "-q", "origin", "clone"]);
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "two"]);
        git(&clone, &["fetch", "-q", "origin"]);
        let made = root.join("made");
        let path = made.to_str().expect("UTF-8");
        git(
            &clone,
            &["worktree", "add", "-q", "-b", "topic", path, "origin/main"],
        );
        let expected = Behind {
            branch: "main".to_owned(),
            commits: 1,
        };
        assert_eq!(behind(&made), Some(expected));
        git(&clone, &["merge", "-q", "--ff-only", "origin/main"]);
        assert_eq!(behind(&made), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
