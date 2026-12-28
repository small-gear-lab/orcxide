//! `--member` of `orcxide worktree create`: which repositories of a project with several are in the workspace.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/cli/workspaces/worktree-project-members.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::{Component, Path, PathBuf};

use orcxide_core::{ProjectMember, Repository};
use serde_json::json;

use super::Failure;

fn typed(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The path of a member from the folder it is under, when it is under it.
fn relative(member: &ProjectMember, project: &Path) -> Option<PathBuf> {
    let relative = member.path.strip_prefix(project).ok()?;
    (!relative.as_os_str().is_empty()).then(|| relative.to_owned())
}

fn hint(member: &ProjectMember, project: &Path) -> String {
    let (name, id) = (&member.name, member.path.display());
    match relative(member, project) {
        Some(at) if typed(&at.to_string_lossy()) != typed(name) => {
            format!("{name} ({}, id: {id})", at.display())
        }
        _ => format!("{name} ({id})"),
    }
}

fn matches(member: &ProjectMember, selector: &str, project: &Path) -> bool {
    if typed(&member.name) == typed(selector) || member.path == Path::new(selector) {
        return true;
    }
    let wanted: PathBuf = Path::new(selector)
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    relative(member, project).is_some_and(|at| at == wanted)
}

fn one<'a>(
    raw: &str,
    project: &Repository,
    members: &'a [ProjectMember],
) -> Result<&'a ProjectMember, Failure> {
    let selector = raw.trim().trim_matches(['"', '\'']).trim();
    // An explicit member ID is the escape hatch when another repository has the same name.
    let id = selector.strip_prefix("id:").map(str::trim);
    let key = id.unwrap_or(selector);
    if key.is_empty() {
        return Err(Failure::argument("Missing value for --member"));
    }
    let found: Vec<&ProjectMember> = members
        .iter()
        .filter(|member| {
            member.path == Path::new(key) || id.is_none() && matches(member, key, &project.path)
        })
        .collect();
    let known = || {
        let git = members.iter().filter(|member| !member.folder);
        let hints: Vec<String> = git.map(|member| hint(member, &project.path)).collect();
        hints.join(", ")
    };
    // As Orca's `knownMembers`: the path is the id.
    let summaries = |of: &mut dyn Iterator<Item = &ProjectMember>| {
        of.map(|member| {
            let kind = if member.folder { "folder" } else { "git" };
            let mut summary = json!({"id": member.path, "name": member.name, "kind": kind});
            if let Some(relative) = relative(member, &project.path) {
                summary["relativePath"] = json!(relative);
            }
            summary
        })
        .collect()
    };
    match found[..] {
        [] => {
            let mut failure = Failure::argument(format!(
                "Unknown --member \"{selector}\" in project \"{}\". Available Git repositories: {}.",
                project.name,
                known()
            ));
            failure.known_members = summaries(&mut members.iter().filter(|member| !member.folder));
            Err(failure)
        }
        [member] if member.folder => Err(Failure::argument(format!(
            "Member \"{}\" is a shared folder. --member only selects Git repositories.",
            member.name
        ))),
        [member] => Ok(member),
        _ => {
            let mut failure = Failure::argument(format!(
                "Ambiguous --member \"{selector}\" in project \"{}\". Use an explicit member ID.",
                project.name
            ));
            failure.known_members = summaries(&mut found.iter().copied());
            for member in found.iter().filter(|member| !member.folder) {
                failure = failure.next(format!(
                    "Use --member id:{} for {}.",
                    member.path.display(),
                    member.name
                ));
            }
            Err(failure)
        }
    }
}

/// The repositories that `selectors` name, the one that is required first.
pub fn selected(project: &Repository, selectors: &[&str]) -> Result<Vec<PathBuf>, Failure> {
    let listed = &project.settings.members;
    let mut members: Vec<ProjectMember> = listed.clone();
    // A project that is a repository is a member of itself, listed or not.
    if !project.folder {
        let own = members.iter().position(|m| m.path == project.path);
        let own = own.map_or_else(
            || ProjectMember {
                path: project.path.clone(),
                name: project.name.clone(),
                ..ProjectMember::default()
            },
            |at| members.remove(at),
        );
        members.insert(0, own);
    }
    let git = members.iter().any(|member| !member.folder);
    if !git || !project.folder && members.len() <= 1 {
        return Err(Failure::argument(format!(
            "Project \"{}\" ({}) does not have selectable Multi-Repo Project repositories for --member.",
            project.name,
            project.path.display()
        )));
    }
    let mut chosen = Vec::new();
    for selector in selectors {
        chosen.push(one(selector, project, &members)?.path.clone());
    }
    if !project.folder && !chosen.contains(&project.path) {
        return Err(Failure::argument(format!(
            "Repository \"{}\" ({}) is the required Git root of project \"{}\" and must be included when passing --member.",
            members[0].name,
            project.path.display(),
            project.name
        )));
    }
    Ok(members
        .into_iter()
        .filter(|member| !member.folder && chosen.contains(&member.path))
        .map(|member| member.path)
        .collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use std::path::PathBuf;

    use orcxide_core::{ProjectMember, Repository, RepositorySettings};

    use super::selected;

    fn member(path: &str, name: &str, folder: bool) -> ProjectMember {
        ProjectMember {
            path: PathBuf::from(path),
            name: name.to_owned(),
            folder,
            ..ProjectMember::default()
        }
    }

    #[test]
    fn repositories_are_named_by_name_or_path_and_the_root_is_required() {
        let project = Repository {
            path: PathBuf::from("/code/web"),
            name: "web".to_owned(),
            folder: false,
            settings: RepositorySettings {
                members: vec![
                    member("/code/api", "API", false),
                    member("/code/docs", "docs", true),
                    member("/other/api", "api", false),
                ],
                ..RepositorySettings::default()
            },
        };
        let paths = |selectors: &[&str]| selected(&project, selectors).map_err(|f| f.message);
        assert_eq!(
            paths(&["id:/code/api", "Web"]),
            Ok(vec!["/code/web".into(), "/code/api".into()])
        );
        let refused = |selectors: &[&str]| paths(selectors).expect_err("refused");
        assert!(refused(&["web", "api"]).starts_with("Ambiguous --member \"api\""));
        assert!(refused(&["web", "docs"]).contains("is a shared folder"));
        assert!(refused(&["web", "cli"]).starts_with("Unknown --member \"cli\""));
        assert!(refused(&["/code/api"]).contains("is the required Git root"));
        assert_eq!(refused(&[" "]), "Missing value for --member");
        let known = |selectors: &[&str]| {
            let failure = selected(&project, selectors).expect_err("refused");
            failure.known_members
        };
        let summaries = known(&["web", "cli"]);
        assert_eq!(summaries.len(), 3, "the folder is not offered");
        assert_eq!(
            summaries[1],
            json!({"id": "/code/api", "name": "API", "kind": "git"})
        );
        assert_eq!(known(&["web", "api"]).len(), 2);
    }
}
