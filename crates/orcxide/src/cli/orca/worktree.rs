//! `orcxide worktree ...`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/core.ts`,
//! `src/cli/specs/worktree-create.ts`, `src/cli/specs/worktree-set.ts`, `src/cli/workspaces/worktree.ts`,
//! `src/cli/workspaces/workspace-format.ts`, `src/cli/workspaces/worktree-removal-current-refusal.ts` and
//! `src/cli/workspaces/worktree-removal-warnings.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{Details, NewWorktree, Project, Removal, Status, Worktree};
use serde_json::{Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, confirmed, repo};
use crate::backend::{Change, Repositories};
use crate::cli::{agent, repositories};
use crate::requests::Asked;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "worktree list",
        summary: "List orcxide-managed worktrees",
        usage: "worktree list [--repo <selector>] [--limit <n>] [--json]",
        flags: "repo limit",
        run: list,
        ..SPEC
    },
    Spec {
        path: "worktree show",
        summary: "Show one worktree",
        usage: "worktree show --worktree <selector> [--json]",
        flags: "worktree",
        run: show,
        ..SPEC
    },
    Spec {
        path: "worktree ps",
        summary: "Show a compact orchestration summary across worktrees",
        usage: "worktree ps [--limit <n>] [--json]",
        flags: "limit",
        notes: &[
            "Each workspace shows its project, its links and the terminals open in it, with the agent of each that orcxide started and what it is doing.",
        ],
        run: ps,
        ..SPEC
    },
    Spec {
        path: "worktree activate",
        summary: "Ask the window to open a worktree",
        usage: "worktree activate --worktree <selector> [--json]",
        flags: "worktree",
        examples: &["orcxide worktree activate --worktree branch:fix-login"],
        run: activate,
        ..SPEC
    },
    Spec {
        path: "worktree current",
        summary: "Show the orcxide-managed worktree for the current directory",
        usage: "worktree current [--json]",
        notes: &[
            "Resolves the current shell directory to a path: selector so agents can target the enclosing worktree without spelling out $PWD.",
        ],
        examples: &[
            "orcxide worktree current",
            "orcxide worktree current --json",
        ],
        run: current,
        ..SPEC
    },
    Spec {
        path: "worktree create",
        summary: "Create a new orcxide-managed worktree",
        usage: "worktree create --name <name> [--repo <selector>] [--base-branch <ref>] [--branch <name>] [--comment <text>] [--json]",
        flags: "name repo base-branch branch comment",
        notes: &[
            "If --repo is omitted, orcxide infers the repo from the current worktree.",
            "Pass --branch to name the Git branch; --base-branch selects the starting ref instead.",
        ],
        run: create,
        ..SPEC
    },
    Spec {
        path: "worktree set",
        summary: "Update orcxide metadata for a worktree",
        usage: "worktree set --worktree <selector> [--display-name <name>] [--comment <text>] [--workspace-status <id>] [--force] [--json]",
        flags: "worktree display-name comment workspace-status force",
        switches: "force",
        notes: &[
            "Workspace status ids match the board columns: todo, in-progress, in-review, completed.",
            "Pass --comment \"\" (or --comment=) to clear the comment.",
            "A comment or a display name that there already is is replaced or cleared only with --force.",
            "Pass --display-name \"\" (or --display-name=) to return a worktree's name to automatic, following its branch.",
        ],
        examples: &[
            "orcxide worktree set --worktree active --comment \"\" --force --json",
            "orcxide worktree set --worktree active --workspace-status in-review --json",
        ],
        run: set,
        ..SPEC
    },
    Spec {
        path: "worktree rm",
        aliases: &["worktree remove", "worktree delete"],
        summary: "Remove a Git worktree from orcxide",
        usage: "worktree rm --worktree <selector> --force [--delete-branch] [--run-hooks] [--json]",
        flags: "worktree force delete-branch run-hooks",
        switches: "force delete-branch run-hooks",
        notes: &[
            "Needs an explicit workspace: --worktree current and active are refused.",
            "Removal is refused without --force; the refusal names the files that would be lost, the ignored ones too.",
            "The local branch is kept, including with --force. Pass --delete-branch to delete it when it is merged.",
            "Repo-defined orca.yaml archive hooks are skipped unless --run-hooks is passed.",
        ],
        run: remove,
        ..SPEC
    },
];

const fn status_id(status: Status) -> &'static str {
    match status {
        Status::Todo => "todo",
        Status::InProgress => "in-progress",
        Status::InReview => "in-review",
        Status::Done => "completed",
    }
}

fn status_of(id: &str) -> Option<Status> {
    Status::ALL
        .into_iter()
        .find(|&status| status_id(status) == id)
}

/// A worktree with the project it is of.
struct Found {
    repository: PathBuf,
    worktree: Worktree,
    details: Details,
    main: bool,
}

impl Found {
    fn id(&self) -> String {
        format!(
            "{}::{}",
            repo::id(&self.repository),
            self.worktree.path.display()
        )
    }

    fn name(&self) -> String {
        let automatic = || {
            self.worktree.branch.clone().unwrap_or_else(|| {
                let name = self.worktree.path.file_name().unwrap_or_default();
                name.to_string_lossy().into_owned()
            })
        };
        self.details.name.clone().unwrap_or_else(automatic)
    }

    fn record(&self) -> Value {
        let head = Command::new("git")
            .arg("-C")
            .arg(&self.worktree.path)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()
            .map_or_default(|done| String::from_utf8_lossy(&done.stdout).trim().to_owned());
        let branch = self.worktree.branch.as_ref();
        json!({
            "id": self.id(),
            "repoId": repo::id(&self.repository),
            "path": self.worktree.path,
            "branch": branch.map(|name| format!("refs/heads/{name}")),
            "head": head,
            "isBare": self.worktree.bare,
            "isMainWorktree": self.main,
            "displayName": self.name(),
            "comment": self.details.comment.clone().unwrap_or_default(),
            "workspaceStatus": status_id(self.details.status),
            "isPinned": self.details.pinned,
            "linkedIssue": null,
            "parentWorktreeId": null,
            "childWorktreeIds": [],
            "hostId": "local",
        })
    }
}

fn of(project: Project) -> impl Iterator<Item = Found> {
    let repository = project.repository.path;
    let details = project.details;
    project
        .worktrees
        .into_iter()
        .enumerate()
        .map(move |(at, worktree)| Found {
            repository: repository.clone(),
            details: details.get(&worktree.path).cloned().unwrap_or_default(),
            main: at == 0,
            worktree,
        })
}

/// The worktree that `here` is in, the innermost one.
fn around(found: impl Iterator<Item = Found>, here: &Path) -> Option<Found> {
    let here = here.canonicalize().ok()?;
    found
        .filter(|found| here.starts_with(&found.worktree.path))
        .max_by_key(|found| found.worktree.path.as_os_str().len())
}

fn select(repositories: &Repositories, here: &Path, selector: &str) -> Result<Found, Failure> {
    let all = repositories.list().into_iter().flat_map(of);
    let missing = || {
        Failure::new(
            "selector_not_found",
            format!("No worktree matches --worktree \"{selector}\"."),
        )
        .next("Run `orcxide worktree list` to see the worktrees.")
    };
    if selector == "active" || selector == "current" {
        return around(all, here).ok_or_else(missing);
    }
    let (form, value) = selector
        .split_once(':')
        .filter(|(form, _)| ["id", "path", "branch", "name"].contains(form))
        .unwrap_or(("path", selector));
    let path = here.join(value).canonicalize().ok();
    let branch = value.strip_prefix("refs/heads/").unwrap_or(value);
    let mut matching = all.filter(|found| match form {
        "id" => found.id() == value,
        "branch" => found.worktree.branch.as_deref() == Some(branch),
        "name" => found.name() == value,
        _ => path.as_ref() == Some(&found.worktree.path),
    });
    let first = matching.next().ok_or_else(missing)?;
    if matching.next().is_some() {
        return Err(Failure::new(
            "selector_ambiguous",
            format!("More than one worktree matches --worktree \"{selector}\"."),
        )
        .next("Run `orcxide worktree list` and pass id:<id> or path:<path>."));
    }
    Ok(first)
}

/// The directory of the worktree that `selector` names.
pub fn path_of(
    repositories: &Repositories,
    here: &Path,
    selector: &str,
) -> Result<PathBuf, Failure> {
    select(repositories, here, selector).map(|found| found.worktree.path)
}

/// The directory of the worktree that `selector` names, among those of the user.
pub fn path_of_user(here: &Path, selector: &str) -> Result<PathBuf, Failure> {
    path_of(&repositories().map_err(Failure::runtime)?, here, selector)
}

fn shown(found: &Found) -> Reply {
    let record = found.record();
    let text = record
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            format!("{key}: {value}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    Reply {
        result: json!({ "worktree": record }),
        text,
    }
}

fn list(call: &Call) -> Result<Reply, Failure> {
    let repositories = repositories().map_err(Failure::runtime)?;
    let projects = match call.optional("repo") {
        Some(selector) => vec![repo::selected(&repositories, call.here, selector)?],
        None => repositories.list(),
    };
    let mut found: Vec<Found> = projects.into_iter().flat_map(of).collect();
    let total = found.len();
    if let Some(limit) = call.positive("limit")? {
        found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    let truncated = found.len() < total;
    let records: Vec<Value> = found.iter().map(Found::record).collect();
    let mut text = records
        .iter()
        .map(|r| {
            let field = |name: &str| r[name].as_str().unwrap_or("null").to_owned();
            format!(
                "{}  {}  host=local  {}\ndisplayName: {}\nparentWorktreeId: null\nchildWorktreeIds: []\nlinkedIssue: null\ncomment: {}",
                field("id"),
                field("branch"),
                field("path"),
                field("displayName"),
                field("comment"),
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if records.is_empty() {
        "No worktrees found.".clone_into(&mut text);
    } else if truncated {
        let _ = write!(text, "\n\ntruncated: showing {} of {total}", records.len());
    }
    Ok(Reply {
        result: json!({"worktrees": records, "totalCount": total, "truncated": truncated}),
        text,
    })
}

fn show(call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("worktree")?;
    let repositories = repositories().map_err(Failure::runtime)?;
    Ok(shown(&select(&repositories, call.here, selector)?))
}

fn current(call: &Call) -> Result<Reply, Failure> {
    let repositories = repositories().map_err(Failure::runtime)?;
    Ok(shown(&select(&repositories, call.here, "current")?))
}

fn activate(call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("worktree")?;
    let repositories = repositories().map_err(Failure::runtime)?;
    let found = select(&repositories, call.here, selector)?;
    activate_in(crate::requests::socket().as_deref(), found.worktree.path)
}

fn activate_in(socket: Option<&Path>, path: PathBuf) -> Result<Reply, Failure> {
    let text = format!("Asked the window to open {}.", path.display());
    let result = json!({"activate": {"worktreePath": path}});
    socket
        .ok_or_else(|| "there is no runtime directory".to_owned())
        .and_then(|socket| crate::requests::tell(socket, &Asked::Activate(path)))
        .map_err(Failure::runtime)?;
    Ok(Reply { result, text })
}

/// A terminal that is open, and the agent orcxide started in it.
struct Open {
    handle: String,
    directory: PathBuf,
    agent: Option<(String, String)>,
}

fn ps(call: &Call) -> Result<Reply, Failure> {
    let repositories = repositories().map_err(Failure::runtime)?;
    // With no daemon there is no terminal to tell of.
    let open: Vec<Open> = agent::Context::of_user().ok().map_or_default(|context| {
        let all = context.client.terminals().unwrap_or_default();
        all.into_iter()
            .filter_map(|terminal| {
                Some(Open {
                    handle: format!("term_{}", terminal.session),
                    directory: terminal.working_directory?,
                    agent: agent::reported(&context, terminal.session),
                })
            })
            .collect()
    });
    summary(&repositories, call, &open)
}

fn summary(repositories: &Repositories, call: &Call, open: &[Open]) -> Result<Reply, Failure> {
    let mut found: Vec<Found> = repositories.list().into_iter().flat_map(of).collect();
    let total = found.len();
    if let Some(limit) = call.positive("limit")? {
        found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    let paths: Vec<PathBuf> = found.iter().map(|f| f.worktree.path.clone()).collect();
    // A terminal is of the innermost worktree it is in.
    let of_worktree = |path: &Path| -> Vec<&Open> {
        open.iter()
            .filter(|terminal| {
                let around = paths.iter().filter(|p| terminal.directory.starts_with(p));
                around
                    .max_by_key(|p| p.as_os_str().len())
                    .map(PathBuf::as_path)
                    == Some(path)
            })
            .collect()
    };
    let mut records = Vec::new();
    let mut lines = Vec::new();
    for one in &found {
        let project = one
            .repository
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let branch = one.worktree.branch.as_deref().unwrap_or("(detached)");
        let urls: Vec<&str> = one.details.links.iter().map(|l| l.url.as_str()).collect();
        let mut line = format!("{project}  {}  {branch}", one.name());
        for link in &urls {
            let _ = write!(line, "\n  link: {link}");
        }
        let terminals: Vec<Value> = of_worktree(&one.worktree.path)
            .into_iter()
            .map(|terminal| {
                let (name, state) = terminal.agent.clone().unzip();
                let _ = write!(line, "\n  {}", terminal.handle);
                if let Some((name, state)) = &terminal.agent {
                    let _ = write!(line, "  {name}  {state}");
                }
                json!({"handle": terminal.handle, "agent": name, "state": state})
            })
            .collect();
        records.push(json!({"path": one.worktree.path, "project": project,
            "branch": one.worktree.branch, "displayName": one.name(), "links": urls,
            "terminals": terminals}));
        lines.push(line);
    }
    let truncated = found.len() < total;
    let mut text = lines.join("\n");
    if found.is_empty() {
        "No worktrees found.".clone_into(&mut text);
    } else if truncated {
        let _ = write!(text, "\n\ntruncated: showing {} of {total}", found.len());
    }
    Ok(Reply {
        result: json!({"worktrees": records, "totalCount": total, "truncated": truncated}),
        text,
    })
}

fn create(call: &Call) -> Result<Reply, Failure> {
    let name = call.required("name")?;
    let repositories = repositories().map_err(Failure::runtime)?;
    let project = if let Some(selector) = call.optional("repo") {
        repo::selected(&repositories, call.here, selector)?
    } else {
        let here = select(&repositories, call.here, "current").map_err(|_| {
            Failure::argument("Missing required --repo").next(
                "Pass --repo <selector>, or run this inside a worktree. `orcxide repo list` shows the repositories.",
            )
        })?;
        repo::selected(
            &repositories,
            call.here,
            &format!("id:{}", repo::id(&here.repository)),
        )?
    };
    let mut wanted = NewWorktree {
        name: name.to_owned(),
        start: call.optional("base-branch").map(str::to_owned),
        branch: call.optional("branch").map(str::to_owned),
        ..NewWorktree::default()
    };
    crate::config::Config::load()
        .map_err(Failure::runtime)?
        .workspaces
        .place(&mut wanted);
    let repository = project.repository.path;
    let path = repositories
        .change(Change::Create { repository, wanted })
        .map_err(Failure::runtime)?;
    let details = Details {
        name: Some(name.to_owned()),
        comment: call.optional("comment").map(str::to_owned),
        from_cli: true,
        ..Details::default()
    };
    repositories
        .change(Change::Details {
            path: path.clone(),
            details,
        })
        .map_err(Failure::runtime)?;
    let made = format!("path:{}", path.display());
    Ok(shown(&select(&repositories, call.here, &made)?))
}

fn set(call: &Call) -> Result<Reply, Failure> {
    set_in(&repositories().map_err(Failure::runtime)?, call)
}

fn set_in(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("worktree")?;
    let status = call
        .optional("workspace-status")
        .map(|id| {
            status_of(id).ok_or_else(|| {
                Failure::argument(format!(
                    "Unknown workspace status {id}: use todo, in-progress, in-review or completed."
                ))
            })
        })
        .transpose()?;
    let found = select(repositories, call.here, selector)?;
    let text = |value: &str| Some(value.trim().to_owned()).filter(|value| !value.is_empty());
    let mut details = found.details.clone();
    if let Some(name) = call.allowing_empty("display-name") {
        details.name = text(name);
    }
    if let Some(comment) = call.allowing_empty("comment") {
        details.comment = text(comment);
    }
    details.status = status.unwrap_or(details.status);
    let replaced = replaced(&found.details, &details);
    if !replaced.is_empty() {
        confirmed(call, &replaced.join(", "))?;
    }
    let path = found.worktree.path.clone();
    let details_status = details.status;
    repositories
        .change(Change::Details { path, details })
        .map_err(Failure::runtime)?;
    let id = format!("id:{}", found.id());
    let mut reply = shown(&select(repositories, call.here, &id)?);
    if details_status != found.details.status {
        let before = status_id(found.details.status);
        let _ = write!(reply.text, "\nworkspaceStatus was: {before}");
    }
    if !replaced.is_empty() {
        let _ = write!(reply.text, "\nreplaced: {}", replaced.join(", "));
    }
    Ok(reply)
}

/// What `after` takes away of what is said in `before`.
pub fn replaced(before: &Details, after: &Details) -> Vec<String> {
    [
        ("display name", &before.name, &after.name),
        ("comment", &before.comment, &after.comment),
    ]
    .into_iter()
    .filter(|(_, before, after)| before != after)
    .filter_map(|(what, before, _)| Some(format!("the {what} \"{}\"", before.as_ref()?)))
    .collect()
}

/// Refuse to remove the worktree at `path` unless `--force` is given. Gives the files that go with it.
pub fn keep_worktree(call: &Call, path: &Path) -> Result<Vec<String>, Failure> {
    let lost = lost(path);
    let mut all = vec![format!("the worktree {}", path.display())];
    all.extend(lost.iter().cloned());
    confirmed(call, &all.join(", "))?;
    Ok(lost)
}

/// Removal needs an explicit workspace, as `git worktree remove` needs a path.
fn refuse_current(repositories: &Repositories, here: &Path, selector: &str) -> Result<(), Failure> {
    if selector != "current" && selector != "active" {
        return Ok(());
    }
    let resolved = select(repositories, here, selector)
        .ok()
        .map(|found| format!("--worktree path:{}", found.worktree.path.display()));
    let named = resolved.as_ref().map_or_else(String::new, |flag| {
        format!(" Here, {selector} is {flag}; pass that instead.")
    });
    let failure = Failure::argument(format!(
        "orcxide worktree rm needs an explicit workspace; --worktree {selector} is not accepted for removal.{named}"
    ));
    Err(match resolved {
        Some(flag) => failure.next(format!("orcxide worktree rm {flag}")),
        None => failure.next("Find the workspace with `orcxide worktree list`."),
    })
}

/// The files that would go, by what git says of them.
fn lost(path: &Path) -> Vec<String> {
    let Ok(loss) = orcxide_core::loss(path) else {
        return Vec::new();
    };
    [
        ("changed", loss.changed),
        ("untracked", loss.untracked),
        ("ignored", loss.ignored),
    ]
    .into_iter()
    .flat_map(|(kind, files)| files.into_iter().map(move |file| format!("{kind}: {file}")))
    .collect()
}

fn remove(call: &Call) -> Result<Reply, Failure> {
    remove_in(&repositories().map_err(Failure::runtime)?, call)
}

fn remove_in(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("worktree")?;
    refuse_current(repositories, call.here, selector)?;
    let found = select(repositories, call.here, selector)?;
    let how = Removal {
        force: call.has("force"),
        delete_branch: call.has("delete-branch"),
        skip_archive: !call.has("run-hooks"),
        ..Removal::default()
    };
    let path = found.worktree.path.clone();
    let lost = keep_worktree(call, &path)?;
    let change = Change::Remove {
        repository: found.repository.clone(),
        path,
        how,
    };
    repositories.change(change).map_err(Failure::runtime)?;
    let mut text = "removed: true".to_owned();
    if !lost.is_empty() {
        let _ = write!(text, "\nlost: {}", lost.join(", "));
    }
    let kept = found.worktree.branch.as_ref().filter(|name| {
        how.delete_branch
            && orcxide_core::branches(&found.repository)
                .is_ok_and(|all| all.iter().any(|branch| branch.name == **name))
    });
    if let Some(name) = kept {
        let _ = write!(
            text,
            "\nwarning: local branch \"{name}\" was kept because Git could not safely delete it"
        );
    }
    Ok(Reply {
        result: json!({"removed": true, "lost": lost}),
        text,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use orcxide_core::{Places, Projects};

    use super::super::test_call;
    use super::*;

    fn git(directory: &Path, words: &[&str]) {
        let done = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(words)
            .env_remove("GIT_DIR")
            .output()
            .expect("git");
        assert!(done.status.success(), "{words:?}");
    }

    #[test]
    fn nothing_is_removed_or_written_over_without_force() {
        let root = std::env::temp_dir().join(format!("orcxide-orca-wt-{}", std::process::id()));
        let repository = root.join("repo");
        std::fs::create_dir_all(&repository).expect("directory");
        git(&repository, &["init", "-q"]);
        git(
            &repository,
            &["commit", "-q", "--allow-empty", "-m", "start"],
        );
        let other = root.join("other");
        let target = other.to_string_lossy().into_owned();
        git(&repository, &["worktree", "add", "-q", &target]);
        std::fs::write(other.join("draft"), "unsaved").expect("write");
        let places = Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = Arc::new(Projects::open(places).expect("projects"));
        projects.add(&repository).expect("add");
        let repositories = Repositories::Local(Some(projects));
        let selector = format!("path:{target}");
        let message = |done: Result<Reply, Failure>| done.map(|r| r.text).map_err(|f| f.message);

        let set = |words: &[&str]| {
            let words = [&["--worktree", selector.as_str()], words].concat();
            message(set_in(
                &repositories,
                &test_call("worktree set", &root, &words),
            ))
        };
        set(&["--comment", "half done"]).expect("nothing was there");
        let refused = set(&["--comment", "done"]).expect_err("refused");
        assert!(refused.contains("the comment \"half done\""), "{refused}");
        let replaced = set(&["--comment", "done", "--force"]).expect("forced");
        assert!(
            replaced.contains("replaced: the comment \"half done\""),
            "{replaced}"
        );

        let remove = |words: &[&str]| {
            let words = [&["--worktree", selector.as_str()], words].concat();
            message(remove_in(
                &repositories,
                &test_call("worktree rm", &root, &words),
            ))
        };
        let refused = remove(&[]).expect_err("refused");
        assert!(refused.contains("untracked: draft"), "{refused}");
        assert!(other.join("draft").exists());
        remove(&["--force"]).expect("removed");
        assert!(!other.exists());

        git(&repository, &["branch", "next"]);
        let base = |words: &[&str]| {
            let name = format!("path:{}", repository.display());
            let words = [&["--repo", name.as_str()], words].concat();
            let call = test_call("repo set-base-ref", &root, &words);
            message(repo::set_base_ref_in(&repositories, &call))
        };
        base(&["--ref", "next"]).expect("nothing was chosen");
        let refused = base(&["--ref", "HEAD"]).expect_err("refused");
        assert!(refused.contains("the base ref next"), "{refused}");
        base(&["--ref", "HEAD", "--force"]).expect("forced");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_worktrees_are_summed_up_and_one_is_asked_to_open() {
        let root = std::env::temp_dir().join(format!("orcxide-ps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = root.join("repo");
        std::fs::create_dir_all(&repository).expect("directory");
        let made = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repository)
            .env_remove("GIT_DIR")
            .status();
        assert!(made.is_ok_and(|status| status.success()));
        let places = orcxide_core::Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = std::sync::Arc::new(orcxide_core::Projects::open(places).expect("open"));
        projects.add(&repository).expect("add");
        let repositories = Repositories::Local(Some(projects));
        let repository = repository.canonicalize().expect("path");
        let open = [Open {
            handle: "term_3".to_owned(),
            directory: repository.join("src"),
            agent: Some(("Claude".to_owned(), "working".to_owned())),
        }];
        let call = test_call("worktree ps", &root, &[]);
        let said = summary(&repositories, &call, &open).expect("summary");
        assert_eq!(
            said.result["worktrees"][0]["terminals"][0]["agent"],
            "Claude"
        );
        assert!(
            said.text.contains("term_3  Claude  working"),
            "{}",
            said.text
        );

        let socket = root.join("window.sock");
        assert!(activate_in(Some(&socket), repository.clone()).is_err());
        let listener = crate::requests::listen(&socket).expect("listen");
        activate_in(Some(&socket), repository.clone()).expect("asked");
        assert_eq!(
            crate::requests::take(&listener),
            [Asked::Activate(repository)]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
