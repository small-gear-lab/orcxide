// Ported from Orca (https://github.com/stablyai/orca), commit 1cabaf6c6:
//   src/main/git/worktrees/removal/detached-worktree-head-preservation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A removed worktree that had a commit checked out rather than a branch: the commits that nothing else holds are
//! put on a new branch, `detached-<folder>-<commit>`.

use std::path::Path;

use crate::git::Git;

/// Where the snapshots of rewinding are: they are children of `HEAD` and go with the chats of the workspace.
const SNAPSHOTS: [&str; 2] = [
    "--exclude=refs/orcxide/rewind/*",
    "--exclude=refs/orcxide/rewind-backup/*",
];

/// The `HEAD` of a worktree before it is removed.
pub struct Detached {
    head: String,
    /// The newest commit of it that is not the copy a paused rebase made.
    own: String,
}

/// What the worktree at `path` has checked out. Nothing when `git` cannot say, as for a directory that is gone.
#[must_use]
pub fn detached_head(git: &dyn Git, path: &Path) -> Option<Detached> {
    let said = git
        .run(path, &["rev-parse", "--show-prefix", "HEAD"])
        .ok()?;
    let mut lines = said.lines();
    // A prefix means that `git` found a repository above a directory that is no longer a checkout.
    if !lines.next()?.is_empty() {
        return None;
    }
    let head = lines.next().filter(|head| !head.is_empty())?.to_owned();
    let own = without_rebase_copies(git, path, &head);
    Some(Detached { head, own })
}

/// A branch that is paused in a rebase still holds what was copied from it, so the copies need no branch.
fn without_rebase_copies(git: &dyn Git, path: &Path, head: &str) -> String {
    let of_a_branch = git
        .run(path, &["rev-parse", "--git-path", "rebase-merge/head-name"])
        .ok()
        .and_then(|file| std::fs::read_to_string(path.join(file.trim())).ok())
        .is_some_and(|name| name.starts_with("refs/heads/"));
    if !of_a_branch {
        return head.to_owned();
    }
    let log = git.run(
        path,
        &[
            "reflog",
            "show",
            "--max-count=256",
            "--no-show-signature",
            "--format=%H%x09%P%x09%gs",
            "HEAD",
            "--",
        ],
    );
    let mut commit = head.to_owned();
    for line in log.unwrap_or_default().lines() {
        let mut fields = line.splitn(3, '\t');
        let (logged, parent, action) = (fields.next(), fields.next(), fields.next());
        let (Some(logged), Some(parent), Some(action)) = (logged, parent, action) else {
            break;
        };
        if logged != commit || parent.is_empty() || !is_copy(action) {
            break;
        }
        parent.clone_into(&mut commit);
    }
    commit
}

/// Whether a line of the reflog tells of a commit that a rebase copied.
fn is_copy(action: &str) -> bool {
    (action.starts_with("rebase") || action.starts_with("pull"))
        && action
            .split_once(": ")
            .is_some_and(|(did, _)| did.ends_with("(pick)") || did.ends_with("(edit)"))
}

/// The start of the name of the branch that keeps the commits of the worktree at `path`.
#[must_use]
pub fn saved_prefix(path: &Path) -> String {
    let folder = path.file_name().unwrap_or_default().to_string_lossy();
    let words: String = folder
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = words
        .split('-')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(40).collect();
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "workspace" } else { slug };
    format!("detached-{slug}-")
}

/// The branches of `repository` that kept the commits of the worktree at `path`.
#[must_use]
pub fn saved_branches(git: &dyn Git, repository: &Path, path: &Path) -> Vec<String> {
    let pattern = format!("refs/heads/{}*", saved_prefix(path));
    git.run(
        repository,
        &["for-each-ref", "--format=%(refname:short)", &pattern],
    )
    .unwrap_or_default()
    .lines()
    .map(str::to_owned)
    .collect()
}

/// Put the commits of a removed worktree on a new branch, unless a branch, a tag or another checkout holds them.
/// Asked once the checkout is gone, so that its own `HEAD` does not count.
///
/// # Errors
///
/// The command that keeps them, when no branch could be made.
pub fn keep_detached_head(
    git: &dyn Git,
    repository: &Path,
    path: &Path,
    detached: &Detached,
) -> Result<(), String> {
    if held(git, repository, &detached.own) {
        return Ok(());
    }
    let short: String = detached.head.chars().take(7).collect();
    let base = format!("{}{short}", saved_prefix(path));
    let names = std::iter::once(base.clone()).chain((2..100).map(|n| format!("{base}-{n}")));
    for name in names {
        let full = format!("refs/heads/{name}");
        // The empty old value makes git refuse to move a branch that is already there.
        if git
            .run(repository, &["update-ref", &full, &detached.head, ""])
            .is_ok()
        {
            return Ok(());
        }
    }
    Err(format!("git branch <name> {}", detached.head))
}

fn held(git: &dyn Git, repository: &Path, commit: &str) -> bool {
    let mut arguments = vec!["rev-list", "--max-count=1", commit, "--not"];
    arguments.extend(SNAPSHOTS);
    arguments.push("--all");
    // A broken ref fails the walk: an extra branch beats losing the commits.
    git.run(repository, &arguments)
        .is_ok_and(|alone| alone.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commits_of_a_removed_detached_worktree_are_kept_on_a_branch() {
        let root = std::env::temp_dir().join(format!("orcxide-detached-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = root.join("repo");
        std::fs::create_dir_all(&repository).expect("directory");
        let git =
            |at: &Path, arguments: &[&str]| crate::git::Local.run(at, arguments).expect("git");
        let commit = |at: &Path, said: &str| {
            let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            git(
                at,
                &[
                    &identity[..],
                    &["commit", "-q", "--allow-empty", "-m", said],
                ]
                .concat(),
            );
        };
        git(&repository, &["init", "-q", "-b", "main"]);
        commit(&repository, "first");
        let repository = repository.canonicalize().expect("canonical");
        let remove = |name: &str, more: bool| {
            let path = root.join(name);
            let at = path.to_str().expect("UTF-8");
            git(&repository, &["worktree", "add", "-q", "--detach", at]);
            if more {
                commit(&path, "only here");
            }
            let path = path.canonicalize().expect("canonical");
            crate::worktree::remove(&repository, &path, crate::worktree::Removal::default())
                .expect("removed");
            saved_branches(&crate::git::Local, &repository, &path)
        };
        assert_eq!(remove("held", false), Vec::<String>::new());
        let saved = remove("alone", true);
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert!(saved[0].starts_with("detached-alone-"), "{saved:?}");
        let said = git(&repository, &["log", "-1", "--format=%s", &saved[0]]);
        assert_eq!(said.trim(), "only here");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_name_of_the_branch_and_the_copies_of_a_rebase_are_told() {
        let prefix = saved_prefix(Path::new("/w/Fix the Bug!"));
        assert_eq!(prefix, "detached-fix-the-bug-");
        assert_eq!(
            saved_prefix(Path::new("/w/ログイン")),
            "detached-workspace-"
        );
        assert!(is_copy("rebase (pick): a change"));
        assert!(is_copy("pull --rebase (edit): a change"));
        assert!(!is_copy("commit: resolved (pick): not one"));
        assert!(!is_copy("rebase (start): checkout main"));
    }
}
