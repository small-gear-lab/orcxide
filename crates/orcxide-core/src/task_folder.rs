// Task folders follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/project/task-folder/task-folder-layout-plan.ts
//   src/shared/project/task-folder/task-folder-types.ts
//   src/main/runtime/workspaces/task-folder/select-task-members.ts
//   src/main/runtime/workspaces/task-folder/member-folder-names.ts
//   src/main/runtime/workspaces/task-folder/project-worktree-companion-members.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A workspace of a project with several repositories: one folder with a checkout of each.
//!
//! The project is one of them, or a plain folder that holds them; it says which others belong to it. What is planned is
//! here; [`create`] makes it and [`remove`] takes it away again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::Error;
use crate::registry::Repository;

pub mod create;
mod loose;
pub mod remove;

/// What is written at the root of a task folder, as Orca writes it.
pub const MANIFEST: &str = ".orca-task-folder.json";

/// A repository or folder that belongs to a project, besides the project itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectMember {
    /// Its primary checkout, or the folder. It names the member.
    pub path: PathBuf,
    pub name: String,
    /// A plain directory: it is linked into a task folder, not checked out.
    pub folder: bool,
    /// The remote its base is on; `origin` when absent.
    pub remote: Option<String>,
    /// The branch its new worktrees start from.
    pub base: Option<String>,
}

/// One member as it is in a task folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberCheckout {
    pub name: String,
    pub folder: bool,
    /// The repository or folder it is of.
    pub source: PathBuf,
    /// Where it is for the workspace.
    pub checkout: PathBuf,
    /// The same from the root of the task folder.
    pub relative: PathBuf,
    pub branch: Option<String>,
    /// What the branch was made from, when that was named.
    pub base: Option<String>,
    /// The administrative directory of git for it, and the inode of its `.git`, as they were made: a checkout that
    /// was put there later is not removed.
    pub git_directory: Option<PathBuf>,
    pub marker_inode: Option<u64>,
    /// The branch was made for this checkout, so it may go with it when its commits are elsewhere.
    pub branch_created: bool,
}

/// A task folder, kept under the path of the workspace it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskFolder {
    pub root: PathBuf,
    /// The project it was made from.
    pub project: PathBuf,
    pub branch: String,
    /// For a project that is a repository, its own checkout is the first of them.
    pub members: Vec<MemberCheckout>,
    /// Files of a plain folder that are linked in, from the root.
    pub linked: Vec<PathBuf>,
    /// What could not be done when it was made.
    pub warning: Option<String>,
}

impl TaskFolder {
    /// The repositories that are checked out, the one the workspace is named by first.
    pub fn repositories(&self) -> impl Iterator<Item = &MemberCheckout> {
        self.members.iter().filter(|member| !member.folder)
    }
}

/// A member that a task folder is to have, with the name of its directory there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub name: String,
    pub folder: bool,
    pub source: PathBuf,
    pub remote: Option<String>,
    pub base: Option<String>,
    pub segment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The project itself.
    pub anchor: Planned,
    pub companions: Vec<Planned>,
}

/// The members that a new workspace of `project` is made of; `None` where an ordinary workspace is to be made.
/// `chosen` names the repositories that the user left in, by their paths.
///
/// # Errors
///
/// When the choice is not one of the members, or a member is gone.
pub fn plan(
    project: &Repository,
    repositories: &[Repository],
    chosen: Option<&[PathBuf]>,
) -> Result<Option<Plan>, Error> {
    let members = &project.settings.members;
    let selected = select(project, members, chosen)?;
    if selected.is_empty() || (!project.folder && members.len() <= 1 && chosen.is_none()) {
        // One member that is not the project itself is one more repository already.
        let another = selected.iter().any(|member| member.path != project.path);
        if !another {
            return Ok(None);
        }
    }
    if project.folder && !selected.iter().any(|member| !member.folder) {
        return Ok(None);
    }
    let mut resolved: Vec<Planned> = Vec::new();
    let mut anchor = None;
    for member in selected {
        let listed = repositories.iter().find(|r| r.path == member.path);
        if member.path == project.path {
            anchor.get_or_insert(resolved.len());
        } else if !member.path.is_dir() {
            return Err(Error::Invalid(format!(
                "Project member \"{}\" could not be resolved on this host",
                member.name
            )));
        }
        let base = member
            .base
            .clone()
            .or_else(|| listed.and_then(|r| r.settings.base.clone()));
        resolved.push(Planned {
            name: member.name,
            folder: member.folder,
            source: member.path,
            remote: member.remote,
            base,
            segment: String::new(),
        });
    }
    let anchor = anchor.unwrap_or_else(|| {
        resolved.insert(
            0,
            Planned {
                name: project.name.clone(),
                folder: project.folder,
                source: project.path.clone(),
                remote: None,
                base: project.settings.base.clone(),
                segment: String::new(),
            },
        );
        0
    });
    assign_segments(&mut resolved);
    let anchor = resolved.remove(anchor);
    let companions = resolved;
    if companions.is_empty() && chosen.is_none() {
        return Ok(None);
    }
    if project.folder && !companions.iter().any(|member| !member.folder) {
        return Ok(None);
    }
    Ok(Some(Plan { anchor, companions }))
}

/// The members with those repositories left out that are not chosen. A changed project never silently widens it.
fn select(
    project: &Repository,
    members: &[ProjectMember],
    chosen: Option<&[PathBuf]>,
) -> Result<Vec<ProjectMember>, Error> {
    let Some(chosen) = chosen else {
        return Ok(members.to_vec());
    };
    if chosen.is_empty() {
        return Err(Error::Invalid(
            "Select at least one repository for this workspace.".to_owned(),
        ));
    }
    let wanted: BTreeSet<&PathBuf> = chosen.iter().collect();
    let known = |path: &PathBuf| {
        // The project is a member of itself, listed or not.
        *path == project.path && !project.folder
            || members.iter().any(|m| !m.folder && m.path == *path)
    };
    if wanted.len() != chosen.len() || !chosen.iter().all(known) {
        return Err(Error::Invalid(
            "The repository selection changed. Reopen the workspace dialog and choose repositories again."
                .to_owned(),
        ));
    }
    let mut kept = Vec::new();
    for member in members {
        if member.folder || wanted.contains(&member.path) {
            kept.push(member.clone());
        } else if member.path == project.path {
            return Err(Error::Invalid(
                "The initial repository is required for this workspace.".to_owned(),
            ));
        }
    }
    Ok(kept)
}

fn sanitized(name: &str) -> String {
    let flat = name.trim().replace(['/', '\\'], "-");
    let mut cleaned = String::new();
    for character in flat.chars() {
        let kept = character.is_alphanumeric() || matches!(character, '.' | '_' | '-');
        if kept {
            cleaned.push(character);
        } else if !cleaned.ends_with('-') {
            cleaned.push('-');
        }
    }
    cleaned.trim_start_matches('.').trim_matches('-').to_owned()
}

/// Name each member's directory after it, unique among them.
fn assign_segments(members: &mut [Planned]) {
    let mut used = BTreeSet::new();
    for (index, member) in members.iter_mut().enumerate() {
        let mut base = sanitized(&member.name);
        if base.is_empty() || base == ".git" {
            base = format!("member-{}", index + 1);
        }
        let mut candidate = base.clone();
        let mut suffix = 2;
        while !used.insert(candidate.to_lowercase()) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        member.segment = candidate;
    }
}

/// The task folders by the workspaces they are.
pub type TaskFolders = BTreeMap<PathBuf, TaskFolder>;

/// The checkouts that belong to the workspace at another path, which are not workspaces of their own.
#[must_use]
pub fn companions(folders: &TaskFolders) -> BTreeSet<&Path> {
    folders
        .iter()
        .flat_map(|(workspace, folder)| {
            folder
                .repositories()
                .filter(move |member| member.checkout != *workspace)
                .map(|member| member.checkout.as_path())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::RepositorySettings;

    fn member(path: &str, folder: bool) -> ProjectMember {
        ProjectMember {
            path: path.into(),
            name: Path::new(path)
                .file_name()
                .expect("a name")
                .to_string_lossy()
                .into_owned(),
            folder,
            ..ProjectMember::default()
        }
    }

    fn project(folder: bool, members: Vec<ProjectMember>) -> Repository {
        Repository {
            path: "/".into(),
            name: "all".to_owned(),
            folder,
            settings: RepositorySettings {
                members,
                ..RepositorySettings::default()
            },
        }
    }

    fn segments(plan: &Plan) -> Vec<&str> {
        plan.companions.iter().map(|m| m.segment.as_str()).collect()
    }

    #[test]
    fn a_project_alone_has_no_task_folder() {
        for folder in [false, true] {
            let alone = project(folder, Vec::new());
            assert_eq!(plan(&alone, &[], None).expect("planned"), None);
        }
        // A folder with folders alone checks nothing out.
        let folders = project(true, vec![member("/tmp", true)]);
        assert_eq!(plan(&folders, &[], None).expect("planned"), None);
    }

    #[test]
    fn members_get_a_directory_each_and_can_be_left_out() {
        let project = project(true, vec![member("/usr", false), member("/var", false)]);
        let made = plan(&project, &[], None).expect("planned").expect("some");
        assert_eq!(made.anchor.segment, "all");
        assert_eq!(segments(&made), ["usr", "var"]);
        let chosen = ["/var".into()];
        let made = plan(&project, &[], Some(&chosen))
            .expect("planned")
            .expect("some");
        assert_eq!(segments(&made), ["var"]);
        assert!(plan(&project, &[], Some(&[])).is_err());
        assert!(plan(&project, &[], Some(&["/etc".into()])).is_err());
    }

    #[test]
    fn names_that_are_taken_or_unusable_are_changed() {
        let mut members = vec![member("/usr", false), member("/var", false)];
        members[0].name = "a/b c".to_owned();
        members[1].name = "A-B-c".to_owned();
        let made = plan(&project(true, members), &[], None)
            .expect("planned")
            .expect("some");
        assert_eq!(segments(&made), ["a-b-c", "A-B-c-2"]);
    }
}
