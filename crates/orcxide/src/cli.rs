//! The commands that are run in a terminal, by a person or an agent.

use std::path::Path;

use orcxide_core::{Places, Projects, Status};
use orcxide_protocol::{ConnectError, runtime_directory};

use crate::backend::{Change, Client, Repositories};

pub const WORKTREE_USAGE: &str = "usage: orcxide worktree set [--comment TEXT] [--name TEXT] [--status todo|in-progress|in-review|done]";

/// The repositories as the window has them: of the daemon when one runs, which keeps them in memory, or else of the
/// files.
pub fn repositories() -> Result<Repositories, String> {
    let connected = runtime_directory().map(|directory| Client::connect(&directory));
    match connected {
        Some(Ok(client)) => Ok(Repositories::Daemon(std::sync::Arc::new(client))),
        Some(Err(ConnectError::Absent(_))) | None => {
            let places = Places::of_user().ok_or("there is no home directory")?;
            let projects = Projects::open(places).map_err(|error| error.to_string())?;
            Ok(Repositories::Local(Some(std::sync::Arc::new(projects))))
        }
        Some(Err(error)) => Err(error.to_string()),
    }
}

fn status(word: &str) -> Option<Status> {
    Some(match word {
        "todo" => Status::Todo,
        "in-progress" => Status::InProgress,
        "in-review" => Status::InReview,
        "done" => Status::Done,
        _ => return None,
    })
}

/// `orcxide worktree set ...`: write what is said about the workspace that holds `directory`. An empty text takes
/// back what was said before.
pub fn worktree(
    repositories: &Repositories,
    directory: &Path,
    words: &[String],
) -> Result<(), String> {
    let [command, options @ ..] = words else {
        return Err(WORKTREE_USAGE.to_owned());
    };
    if command != "set" || options.is_empty() || options.len() % 2 != 0 {
        return Err(WORKTREE_USAGE.to_owned());
    }
    let directory = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let (path, mut details) = repositories
        .list()
        .into_iter()
        .flat_map(|project| {
            let details = project.details;
            project.worktrees.into_iter().map(move |worktree| {
                let said = details.iter().find(|(path, _)| **path == worktree.path);
                let said = said.map_or_default(|(_, d)| d.clone());
                (worktree.path, said)
            })
        })
        .filter(|(path, _)| directory.starts_with(path))
        .max_by_key(|(path, _)| path.as_os_str().len())
        .ok_or("this directory is in no workspace of orcxide")?;
    for [option, value] in options.as_chunks::<2>().0 {
        let text = (!value.trim().is_empty()).then(|| value.trim().to_owned());
        match option.as_str() {
            "--comment" => details.comment = text,
            "--name" => details.name = text,
            "--status" => details.status = status(value).ok_or(WORKTREE_USAGE)?,
            _ => return Err(WORKTREE_USAGE.to_owned()),
        }
    }
    repositories
        .change(Change::Details { path, details })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::Arc;

    use super::*;

    #[test]
    fn a_comment_is_written_on_the_workspace_one_is_in() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-{}", std::process::id()));
        let repository = root.join("repo");
        std::fs::create_dir_all(repository.join("inside")).expect("directory");
        let made = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repository)
            .env_remove("GIT_DIR")
            .status();
        assert!(made.is_ok_and(|status| status.success()));
        let places = Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = Arc::new(Projects::open(places).expect("projects"));
        projects.add(&repository).expect("add");
        let repositories = Repositories::Local(Some(projects.clone()));
        let words = |words: &[&str]| words.iter().map(|&w| w.to_owned()).collect::<Vec<_>>();

        let inside = repository.join("inside");
        let set = words(&["set", "--comment", "tests pass", "--status", "in-review"]);
        worktree(&repositories, &inside, &set).expect("set");
        worktree(&repositories, &inside, &words(&["set", "--name", "login"])).expect("name");
        let details = projects.list().remove(0).details;
        let said = details.values().next().expect("details");
        assert_eq!(said.comment.as_deref(), Some("tests pass"));
        assert_eq!(
            (said.name.as_deref(), said.status),
            (Some("login"), Status::InReview)
        );

        assert!(worktree(&repositories, &root, &set).is_err());
        assert!(worktree(&repositories, &inside, &words(&["set", "--status", "soon"])).is_err());
        assert!(worktree(&repositories, &inside, &words(&["set", "--comment"])).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
