//! `orcxide file open|diff`: a file, or what changed in it, as a tab of its worktree.
//!
//! The commands, their flags and what they say follow Orca (<https://github.com/stablyai/orca>) at commit
//! 9e2ada721b08: `src/cli/specs/file.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::{Path, PathBuf};

use orcxide_core::{Project, Scope, TaskFolder, changed_files};
use serde_json::json;

use super::orca::{Call, Failure, Reply, SPEC, Spec, worktree_path};
use crate::requests::{self, Asked};

pub const SPECS: &[Spec] = &[
    Spec {
        path: "file open",
        summary: "Open a file as a tab in its worktree without changing your view; --focus brings you to it",
        usage: "file open <path> [--line <n> [--column <n>]] [--worktree <selector>] [--focus] [--json]",
        flags: "path line column worktree focus",
        switches: "focus",
        positional: &["path"],
        notes: &[
            "--line and --column use 1-based positions; --column requires --line. Without --focus, the position is applied when you select the file. Markdown opens in source view for positioning.",
            "The file opens as a tab in that worktree without changing what you are looking at. --focus brings you to it; agents should pass --focus only when the user asked to see the file.",
            "The path may be relative to the selected worktree or an absolute path inside that worktree. A leading ./ or ../ resolves from the current directory.",
        ],
        examples: &[
            "orcxide file open src/main.rs",
            "orcxide file open src/main.rs --line 42 --column 7 --focus",
        ],
        run: |call| open(call, &projects()?, socket()?.as_path()),
        ..SPEC
    },
    Spec {
        path: "file diff",
        summary: "Open a file diff as a tab in its worktree without changing your view; --focus brings you to it",
        usage: "file diff <path> [--worktree <selector>] [--focus] [--json]",
        flags: "path worktree focus",
        switches: "focus",
        positional: &["path"],
        notes: &[
            "The diff is of what is not committed, staged or not.",
            "The path may be relative to the selected worktree or an absolute path inside that worktree. A leading ./ or ../ resolves from the current directory.",
        ],
        examples: &["orcxide file diff src/main.rs --focus"],
        run: |call| diff(call, &projects()?, socket()?.as_path()),
        ..SPEC
    },
];

fn projects() -> Result<Vec<Project>, Failure> {
    Ok(crate::cli::repositories().map_err(Failure::runtime)?.list())
}

fn socket() -> Result<PathBuf, Failure> {
    requests::socket().ok_or_else(|| Failure::runtime("there is no runtime directory"))
}

/// The worktree that `--worktree` names, or else the one the command is given in.
pub(super) fn worktree_of(call: &Call, projects: &[Project]) -> Result<Option<PathBuf>, Failure> {
    if let Some(selector) = call.optional("worktree") {
        let found = worktree_path(call.here, selector)?;
        return Ok(Some(found));
    }
    let here = call.here.canonicalize().map_err(Failure::runtime)?;
    Ok(projects
        .iter()
        .flat_map(|project| project.worktrees.iter())
        .map(|worktree| (root_of(projects, &worktree.path), &worktree.path))
        .filter(|(root, _)| here.starts_with(root))
        .max_by_key(|(root, _)| root.as_os_str().len())
        .map(|(_, path)| path.clone()))
}

fn task_folder<'a>(projects: &'a [Project], workspace: &Path) -> Option<&'a TaskFolder> {
    let mut folders = projects.iter().map(|project| &project.task_folders);
    folders.find_map(|folders| folders.get(workspace))
}

/// The directory that the paths of the workspace start at.
fn root_of(projects: &[Project], workspace: &Path) -> PathBuf {
    let folder = task_folder(projects, workspace);
    folder.map_or_else(|| workspace.to_owned(), |folder| folder.root.clone())
}

/// The file that `path` names, which is inside `worktree` when there is one.
fn file_in(here: &Path, worktree: Option<&Path>, path: &str) -> Result<PathBuf, Failure> {
    let from_here = path.starts_with("./") || path.starts_with("../");
    let base = worktree.filter(|_| !from_here).unwrap_or(here);
    let file = base
        .join(path)
        .canonicalize()
        .map_err(|error| Failure::argument(format!("{path}: {error}")))?;
    if let Some(worktree) = worktree
        && !file.starts_with(worktree)
    {
        return Err(Failure::argument(format!(
            "{path} is outside the worktree {}.",
            worktree.display()
        )));
    }
    if !file.is_file() {
        return Err(Failure::argument(format!("{path}: not a file")));
    }
    Ok(file)
}

fn open(call: &Call, projects: &[Project], socket: &Path) -> Result<Reply, Failure> {
    let path = call.required("path")?;
    let line = call.positive("line")?;
    let column = call.positive("column")?;
    if column.is_some() && line.is_none() {
        return Err(Failure::argument("--column requires --line"));
    }
    let number = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    let workspace = worktree_of(call, projects)?;
    let root = workspace.as_deref().map(|path| root_of(projects, path));
    let file = file_in(call.here, root.as_deref(), path)?;
    let focus = call.has("focus");
    let asked = Asked::Open {
        workspace: workspace.clone(),
        path: file.clone(),
        line: line.map(number),
        column: column.map(number),
        focus,
    };
    requests::tell(socket, &asked).map_err(|why| Failure::new("no_window", why))?;
    Ok(Reply {
        result: json!({"opened": {"path": file, "worktree": workspace, "line": line,
            "column": column, "focus": focus}}),
        text: format!("Opened {}.", file.display()),
    })
}

fn diff(call: &Call, projects: &[Project], socket: &Path) -> Result<Reply, Failure> {
    let path = call.required("path")?;
    let workspace = worktree_of(call, projects)?
        .ok_or_else(|| Failure::argument("This is no worktree of a listed repository."))?;
    // A file that was deleted is not there to be found: its name is taken as given.
    let file = if path.starts_with("./") || path.starts_with("../") {
        call.here
            .canonicalize()
            .map_err(Failure::runtime)?
            .join(path)
    } else {
        root_of(projects, &workspace).join(path)
    };
    let file = resolved(&file);
    // In a task folder, the changes are those of the repository that holds the file.
    let workspace = task_folder(projects, &workspace)
        .and_then(|folder| {
            let mut repositories = folder.repositories();
            repositories.find(|member| file.starts_with(&member.checkout))
        })
        .map_or(workspace, |member| member.checkout.clone());
    let within = file
        .strip_prefix(&workspace)
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| Failure::argument(format!("{path} is outside the worktree.")))?;
    let changed = changed_files(&workspace, Scope::Uncommitted).map_err(Failure::runtime)?;
    if !changed.iter().any(|changed| changed.path == within) {
        return Err(Failure::argument(format!("{within} has not changed.")));
    }
    let focus = call.has("focus");
    let asked = Asked::Diff {
        workspace: workspace.clone(),
        path: within.to_owned(),
        focus,
    };
    requests::tell(socket, &asked).map_err(|why| Failure::new("no_window", why))?;
    Ok(Reply {
        result: json!({"opened": {"path": within, "worktree": workspace, "diff": true,
            "focus": focus}}),
        text: format!("Opened the diff of {within}."),
    })
}

/// `path` without its `.` and `..`, whether or not the file is there.
fn resolved(path: &Path) -> PathBuf {
    let mut kept = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                kept.pop();
            }
            other => kept.push(other),
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use orcxide_core::{Places, Projects};

    use super::*;
    use crate::cli::orca::test_call;

    #[test]
    fn a_file_and_its_diff_are_asked_of_the_window() {
        let root = std::env::temp_dir().join(format!("orcxide-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = root.join("repo");
        std::fs::create_dir_all(repository.join("src")).expect("directory");
        let git = |words: &[&str]| {
            let done = Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(words)
                .env_remove("GIT_DIR")
                .status();
            assert!(done.is_ok_and(|status| status.success()), "{words:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(repository.join("src/a"), "one\n").expect("write");
        std::fs::write(repository.join("src/kept"), "one\n").expect("write");
        std::fs::write(root.join("outside"), "x").expect("write");
        git(&["add", "-A"]);
        git(&["commit", "-qm", "start"]);
        std::fs::remove_file(repository.join("src/a")).expect("remove");
        let projects = Projects::open(Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        })
        .expect("projects");
        projects.add(&repository).expect("add");
        let projects = projects.list();
        let socket = root.join("window.sock");
        let window = requests::listen(&socket).expect("listen");
        let repository = repository.canonicalize().expect("canonical");
        let inside = repository.join("src");

        let call = |command, words: &[&'static str]| test_call(command, &inside, words);
        let words = ["src/kept", "--line", "3", "--column", "2", "--focus"];
        open(&call("file open", &words), &projects, &socket).expect("open");
        open(&call("file open", &["./kept"]), &projects, &socket).expect("from here");
        for refused in [
            &["src/kept", "--column", "2"][..],
            &["../../outside"],
            &["src/none"],
            &["src"],
        ] {
            assert!(
                open(&call("file open", refused), &projects, &socket).is_err(),
                "{refused:?}"
            );
        }
        diff(&call("file diff", &["src/a"]), &projects, &socket).expect("deleted");
        assert!(diff(&call("file diff", &["src/kept"]), &projects, &socket).is_err());

        let kept = |line, column, focus| Asked::Open {
            workspace: Some(repository.clone()),
            path: repository.join("src/kept"),
            line,
            column,
            focus,
        };
        assert_eq!(
            requests::take(&window),
            [
                kept(Some(3), Some(2), true),
                kept(None, None, false),
                Asked::Diff {
                    workspace: repository.clone(),
                    path: "src/a".to_owned(),
                    focus: false,
                },
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
