// Removing a task folder follows Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/runtime/workspaces/task-folder/project-worktree-companion-cleanup.ts
//   src/main/runtime/workspaces/task-folder/companion-removal-preflight.ts
//   src/main/runtime/workspaces/task-folder/companion-checkout-removal.ts
//   src/main/runtime/workspaces/task-folder/task-folder-symlink.ts
//   src/main/git/worktrees/removal/detached-worktree-head-preservation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Removing a task folder. What someone else put there stays.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use super::{MANIFEST, MemberCheckout, TaskFolder};
use crate::git::{Error, Git, Local};
use crate::worktree::{self, Changes, Loss, Removal};

const fn invalid(said: String) -> Error {
    Error::Invalid(said)
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The repositories of a task folder other than the workspace at `workspace`, which is removed as any worktree is.
fn others<'a>(
    folder: &'a TaskFolder,
    workspace: &'a Path,
) -> impl Iterator<Item = &'a MemberCheckout> {
    folder
        .repositories()
        .filter(move |member| member.checkout != workspace)
}

/// What removing would throw away in each of the other repositories; `None` where `git` cannot say.
#[must_use]
pub fn losses(folder: &TaskFolder, workspace: &Path) -> Vec<(String, Option<Loss>)> {
    others(folder, workspace)
        .map(|member| (member.name.clone(), worktree::loss(&member.checkout).ok()))
        .collect()
}

/// Everything that removing the workspace at `workspace` would throw away, for a question that has one list.
///
/// What is lost in the other repositories of its task folder is named by their folders in it. `None` where `git`
/// cannot say for one of them.
#[must_use]
pub fn whole_loss(folder: Option<&TaskFolder>, workspace: &Path) -> Option<Loss> {
    let Some(folder) = folder else {
        return worktree::loss(workspace).ok();
    };
    // The root of a folder project is no repository: only those in it are looked at.
    let repository = folder.repositories().any(|m| m.checkout == workspace);
    let mut whole = if repository {
        worktree::loss(workspace).ok()?
    } else {
        Loss::default()
    };
    for (name, lost) in losses(folder, workspace) {
        let lost = lost?;
        let named = |files: Vec<String>| files.into_iter().map(|file| format!("{name}/{file}"));
        whole.changed.extend(named(lost.changed));
        whole.untracked.extend(named(lost.untracked));
        whole.ignored.extend(named(lost.ignored));
        // Commits that are on no branch are given one before the checkout goes.
    }
    Some(whole)
}

/// Refuse, before anything is removed, what cannot be removed as `how` asks.
///
/// # Errors
///
/// When a repository has changes that were not to be thrown away, or cannot be looked at.
pub fn check(folder: &TaskFolder, workspace: &Path, how: Removal) -> Result<(), Error> {
    let mut dirty = Vec::new();
    let mut unreadable = Vec::new();
    for member in folder.repositories() {
        // Changes that a question named are those of the workspace's own checkout; the others stay unless forced.
        let discarded =
            how.force || how.changes == Changes::Discard && member.checkout == workspace;
        if !exists(&member.checkout) {
            if !how.force {
                unreadable.push(member.name.as_str());
            }
            continue;
        }
        let listed = worktree::list(&member.source).unwrap_or_default();
        if listed.iter().any(|w| w.path == member.checkout && w.locked) {
            return Err(invalid(format!(
                "The checkout of \"{}\" is locked. Unlock it first.",
                member.name
            )));
        }
        if discarded {
            continue;
        }
        match worktree::loss(&member.checkout) {
            Ok(loss) if loss.changed.is_empty() && loss.untracked.is_empty() => {}
            Ok(_) => dirty.push(member.name.as_str()),
            Err(_) => unreadable.push(member.name.as_str()),
        }
    }
    if !dirty.is_empty() {
        return Err(invalid(format!(
            "Companion repositories have uncommitted changes: {}. Commit or stash changes, or force-remove the workspace.",
            dirty.join(", ")
        )));
    }
    if !unreadable.is_empty() {
        return Err(invalid(format!(
            "Could not verify git status for companion repositories: {}. Check repository health or force-remove the workspace.",
            unreadable.join(", ")
        )));
    }
    Ok(())
}

/// Put the commits of a detached `HEAD` on a branch of their own, when no branch or tag holds them.
fn keep_detached(member: &MemberCheckout) -> Result<(), Error> {
    let head = Local.run(
        &member.checkout,
        &["rev-parse", "--verify", "HEAD^{commit}"],
    )?;
    let head = head.trim();
    let outside = [
        "rev-list",
        "--max-count=1",
        head,
        "--not",
        "--branches",
        "--tags",
        "--remotes",
    ];
    if Local.run(&member.source, &outside)?.trim().is_empty() {
        return Ok(());
    }
    let folder = member.checkout.file_name().unwrap_or_default();
    let folder = worktree::slug(&folder.to_string_lossy());
    let folder = if folder.is_empty() {
        "workspace"
    } else {
        &folder
    };
    let base = format!("detached-{folder}-{}", head.get(..7).unwrap_or(head));
    let mut name = base.clone();
    for suffix in 2..100 {
        let full = format!("refs/heads/{name}");
        // The empty old value makes git refuse to move a branch that is there.
        if Local
            .run(&member.source, &["update-ref", &full, head, ""])
            .is_ok()
        {
            return Ok(());
        }
        name = format!("{base}-{suffix}");
    }
    Err(invalid(format!(
        "Orca couldn't keep its commits on a branch. Save them with: git branch <name> {head}"
    )))
}

fn has_branch(source: &Path, branch: &str) -> bool {
    let full = format!("refs/heads/{branch}");
    Local
        .run(source, &["show-ref", "--verify", "--quiet", &full])
        .is_ok()
}

/// Whether what is at the checkout is what was made there.
fn verify(member: &MemberCheckout) -> Result<(), Error> {
    let real = fs::symlink_metadata(&member.checkout).is_ok_and(|f| f.is_dir());
    let found = Local.run(&member.checkout, &["rev-parse", "--absolute-git-dir"]);
    let directory = found.ok().map(|d| PathBuf::from(d.trim_end_matches('\n')));
    let inode = fs::symlink_metadata(member.checkout.join(".git"))
        .ok()
        .map(|f| f.ino());
    if real && inode.is_some() && inode == member.marker_inode && directory == member.git_directory
    {
        return Ok(());
    }
    Err(invalid(format!(
        "Checkout identity mismatch for companion \"{}\"; preserving replacement checkout",
        member.name
    )))
}

/// `renamed` is the branch of the workspace, which this member's branch is named after when it was renamed along.
fn remove_member(
    member: &MemberCheckout,
    how: Removal,
    renamed: Option<&str>,
) -> Result<(), Error> {
    if member.folder {
        // Only the link goes, never what it leads to.
        let linked = fs::symlink_metadata(&member.checkout).is_ok_and(|f| f.is_symlink());
        if linked && member.checkout != member.source {
            fs::remove_file(&member.checkout)?;
        }
        return Ok(());
    }
    let Some(path) = member.checkout.to_str() else {
        return Err(invalid("the path is not UTF-8".to_owned()));
    };
    let force = how.force;
    let mut on = None;
    if exists(&member.checkout) {
        verify(member)?;
        let current = ["symbolic-ref", "--quiet", "--short", "HEAD"];
        match Local.run(&member.checkout, &current) {
            Ok(branch) => on = Some(branch.trim().to_owned()),
            Err(_) => keep_detached(member)?,
        }
    } else if !force {
        return Err(invalid("Missing companion checkout".to_owned()));
    }
    let mut remove = vec!["worktree", "remove"];
    if force {
        remove.push("--force");
    }
    remove.extend(["--", path]);
    Local.run(&member.source, &remove)?;
    if how.delete_branch
        && member.branch_created
        && let Some(branch) = &member.branch
        && let Some(on) = &on
        && (on == branch || Some(on.as_str()) == renamed && !has_branch(&member.source, branch))
    {
        // `-d`, never `-D`: commits are not thrown away here.
        let _ = Local.run(&member.source, &["branch", "-d", "--", on]);
    }
    Ok(())
}

/// Remove the checkouts and links beside the workspace at `workspace`, the deepest first.
///
/// # Errors
///
/// When some could not be removed: they are returned, to be kept for another try.
pub fn beside(
    folder: &TaskFolder,
    workspace: &Path,
    how: Removal,
) -> Result<(), (Vec<MemberCheckout>, Error)> {
    let mut members: Vec<&MemberCheckout> = folder
        .members
        .iter()
        .filter(|member| member.checkout != workspace)
        .collect();
    members.sort_by_key(|member| std::cmp::Reverse(member.checkout.components().count()));
    let current = ["symbolic-ref", "--quiet", "--short", "HEAD"];
    // The root of a folder of repositories has no branch: what they were renamed to is then unknown.
    let renamed = Local.run(workspace, &current).ok();
    let renamed = renamed.as_deref().map(str::trim);
    let mut failed = Vec::new();
    let mut said = Vec::new();
    for member in members {
        if let Err(error) = remove_member(member, how, renamed) {
            said.push(format!("{} ({error})", member.name));
            failed.push(member.clone());
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    // The workspace stays, to try again from.
    let mut remaining: Vec<MemberCheckout> = folder
        .members
        .iter()
        .filter(|member| member.checkout == workspace)
        .cloned()
        .collect();
    remaining.extend(failed);
    Err((
        remaining,
        invalid(format!(
            "Failed to remove companion checkouts: {}. Retry removal to clean up remaining members.",
            said.join(", ")
        )),
    ))
}

/// A directory that is the root of a task folder: a real one, and not one that holds everything.
fn is_root(root: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    root.parent().is_some()
        && Some(root) != home.as_deref()
        && fs::symlink_metadata(root).is_ok_and(|found| found.is_dir())
}

/// Whether every directory between `root` and `path` is a real one.
fn reached(root: &Path, path: &Path) -> bool {
    let Ok(below) = path.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_owned();
    let parents = below.parent().into_iter().flat_map(Path::components);
    for part in parents {
        if !matches!(part, Component::Normal(_)) {
            return false;
        }
        at.push(part);
        if !fs::symlink_metadata(&at).is_ok_and(|found| found.is_dir()) {
            return false;
        }
    }
    true
}

/// Take away the links to loose files, the directories that are empty, and what was written at the root. A file
/// that was put there since stays, and the root with it.
pub fn finish(folder: &TaskFolder) {
    let root = &folder.root;
    if !is_root(root) {
        return;
    }
    let mut parents = BTreeSet::new();
    let members = folder.members.iter().map(|m| root.join(&m.relative));
    let linked: Vec<PathBuf> = folder.linked.iter().map(|path| root.join(path)).collect();
    for path in members.chain(linked.iter().cloned()) {
        if reached(root, &path) {
            let mut at = path.parent();
            while let Some(parent) = at.filter(|p| p.starts_with(root) && *p != root.as_path()) {
                parents.insert(parent.to_owned());
                at = parent.parent();
            }
        }
    }
    for link in &linked {
        if reached(root, link) && fs::symlink_metadata(link).is_ok_and(|f| f.is_symlink()) {
            let _ = fs::remove_file(link);
        }
    }
    // The deepest first; one that holds something stays.
    for directory in parents.iter().rev() {
        let _ = fs::remove_dir(directory);
    }
    let manifest = root.join(MANIFEST);
    if fs::symlink_metadata(&manifest).is_ok_and(|found| found.is_file()) {
        let _ = fs::remove_file(manifest);
    }
    let _ = fs::remove_dir(root.join(".orca"));
    let _ = fs::remove_dir(root);
}
