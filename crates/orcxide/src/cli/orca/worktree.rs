//! `orcxide worktree ...`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/core.ts`,
//! `src/cli/specs/worktree-create.ts`, `src/cli/specs/worktree-set.ts`, `src/cli/workspaces/worktree.ts`,
//! `src/cli/workspaces/workspace-format.ts`, `src/cli/workspaces/worktree-removal-current-refusal.ts` and
//! `src/cli/workspaces/worktree-removal-warnings.ts`; how a parent is named and inferred, at commit 544803b9c3fb, from
//! `src/cli/workspaces/worktree-create-parent-selector.ts` and
//! `src/main/runtime/workspaces/lineage/runtime-worktree-lineage-resolution.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{
    Details, LinkSource, NewWorktree, Project, Removal, Status, TaskFolder, Worktree,
    member_losses, resolved_parents,
};
use serde_json::{Value, json};

use super::links;
use super::{Call, Failure, Reply, SPEC, Spec, confirmed, members, repo};
use crate::backend::{Change, Repositories};
use crate::cli::orchestration::{set_up_new, setup_wanted};
use crate::cli::{agent, repositories};
use crate::requests::Asked;
use crate::saved::Saved;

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
        usage: "worktree ps [--since <age>] [--limit <n>] [--agent-wait] [--json]",
        flags: "since limit agent-wait",
        switches: "agent-wait",
        notes: &[
            "JSON omits agentWait by default; pass --agent-wait to add the wait verdict to each agent row.",
            "Each workspace shows its project, its links and the terminals open in it, with the agent of each that orcxide started and what it is doing.",
            "--since 7d (or 30m, 12h, 2w) lists only workspaces active in that time, most recent first.",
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
        usage: "worktree create --name <name> [--repo <selector>|--project <id-or-name> [--host <host>]] [--member <id-or-name>...] [--agent <id>] [--prompt <text>] [--model <id>] [--effort <level>] [--surface terminal] [--setup run|skip|inherit] [--base-branch <ref>] [--branch <name>] [--reference <url-or-jira-key>...] [--reference-site <url>] [--issue <number>] [--pr <number>] [--linear-issue <identifier-or-url>] [--gitlab-issue <number-or-url>] [--gitlab-mr <number-or-url>] [--comment <text>] [--parent-worktree <selector>] [--no-parent] [--run-hooks] [--activate] [--json]",
        flags: "name repo project host member agent prompt model effort surface setup base-branch branch reference reference-site issue pr linear-issue gitlab-issue gitlab-mr comment parent-worktree no-parent run-hooks activate",
        switches: "no-parent run-hooks activate",
        notes: &[
            "Repeat --reference to attach full issue or review URLs, or Jira issue keys, before setup or agent startup. Use --reference-site to choose the Jira site for keys. Other providers require full URLs. Cannot combine with legacy link flags.",
            "This creates a new checkout. For a fresh agent in an existing worktree, use `orcxide agent launch` instead.",
            "If --repo is omitted, orcxide infers the repo from the current worktree.",
            "--host takes local, ssh:<name> or the name of an SSH host, and needs --project. On an SSH host the worktree is made beside the clone that is listed there; --name, --branch, --base-branch and --setup skip|inherit apply, and the setup script does not run.",
            "Pass --branch to name the Git branch; --base-branch selects the starting ref instead.",
            "Run inside a worktree, the new one is nested under it. Pass --no-parent for unrelated work, or --parent-worktree <selector> to name another parent.",
            "--no-parent only affects the nesting, not the starting ref.",
            "Repeat --member to include only specific Git repositories of a Multi-Repo Project in the new workspace without changing project defaults. Git-rooted projects require their root repository; omit --member to include all repositories.",
            "Pass --agent to start an agent with the worktree, in a terminal of the daemon; --prompt sends initial work to it. --model and --effort pick its model and reasoning effort.",
            "Repo-defined setup hooks follow the repository setup policy; pass --setup run to force them.",
            "Pass --activate when the CLI caller intentionally wants to reveal the new worktree in the app.",
            "The setup runs in a terminal of the worktree and the command does not wait for it, unless --agent follows and the project has agents wait.",
            "Passing --run-hooks is kept as a legacy alias for --setup run and reveals the worktree; agents should pass --setup run instead unless the user asked to switch to it.",
            "Use --pr for GitHub pull requests; --gitlab-issue and --gitlab-mr write separate GitLab links.",
        ],
        examples: &[
            "orcxide worktree create --name agent-task --agent codex --prompt \"hi\" --json",
            "orcxide worktree create --repo name:api --name related-task --issue 12 --json",
        ],
        run: create,
        ..SPEC
    },
    Spec {
        path: "worktree set",
        summary: "Update orcxide metadata for a worktree",
        usage: "worktree set --worktree <selector> [--display-name <name>] [--issue <number|null>] [--pr <number|null>] [--linear-issue <identifier-or-url|null>] [--gitlab-issue <number-or-url|null>] [--gitlab-mr <number-or-url|null>] [--comment <text>] [--workspace-status <id>] [--unread|--read] [--parent-worktree <selector>|--no-parent] [--force] [--json]",
        flags: "worktree display-name comment workspace-status unread read parent-worktree no-parent force issue pr linear-issue gitlab-issue gitlab-mr",
        switches: "force no-parent unread read",
        notes: &[
            "Workspace status ids match the board columns: todo, in-progress, in-review, completed.",
            "Pass --linear-issue null to clear the Linear issue link.",
            "Pass --issue null, --pr null, --gitlab-issue null, or --gitlab-mr null to clear only the matching link.",
            "Each link flag updates its own field and leaves unrelated links unchanged. A link that there already is is replaced or cleared only with --force.",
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
        usage: "worktree rm --worktree <selector> --force [--delete-branch] [--run-hooks] [--allow-failed-archive-hook] [--json]",
        flags: "worktree force delete-branch run-hooks allow-failed-archive-hook",
        switches: "force delete-branch run-hooks allow-failed-archive-hook",
        notes: &[
            "Needs an explicit workspace: --worktree current and active are refused.",
            "Removal is refused without --force; the refusal names the files that would be lost, the ignored ones too.",
            "The local branch is kept, including with --force. Pass --delete-branch to delete it when it is merged.",
            "Repo-defined orca.yaml archive hooks are skipped unless --run-hooks is passed.",
            "With --run-hooks, a failed archive hook blocks the removal: nothing is deleted, and the command fails with error code worktree_archive_hook_failed. --force does not waive this.",
            "Pass --allow-failed-archive-hook to delete anyway after the hook has run and failed; the waived failure is reported back on result.archiveHookOverride. It requires --run-hooks and is rejected without it, because with no hook running there is no failure to waive.",
        ],
        run: remove,
        ..SPEC
    },
];

fn status_of(id: &str) -> Option<Status> {
    let mut statuses = crate::cli::board().statuses.into_iter();
    statuses.find(|s| s.id.id() == id).map(|s| s.id)
}

/// A worktree with the project it is of.
pub(super) struct Found {
    repository: PathBuf,
    worktree: Worktree,
    details: Details,
    main: bool,
    /// What else it is made of, when it is a task folder.
    folder: Option<TaskFolder>,
    /// The ids of the workspace it is nested under and of those nested under it.
    parent: Option<String>,
    children: Vec<String>,
}

impl Found {
    pub(super) fn id(&self) -> String {
        format!(
            "{}::{}",
            repo::id(&self.repository),
            self.worktree.path.display()
        )
    }

    pub(super) fn name(&self) -> String {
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
        let mut record = json!({
            "id": self.id(),
            "repoId": repo::id(&self.repository),
            "path": self.worktree.path,
            "branch": branch.map(|name| format!("refs/heads/{name}")),
            "head": head,
            "isBare": self.worktree.bare,
            "isMainWorktree": self.main,
            "displayName": self.name(),
            "comment": self.details.comment.clone().unwrap_or_default(),
            "workspaceStatus": self.details.status.id(),
            "isPinned": self.details.pinned,
            "linkedIssue": self.linked("issue"),
            "linkedPR": self.linked("pr"),
            "parentWorktreeId": self.parent,
            "childWorktreeIds": self.children,
            "hostId": "local",
        });
        if let Some(folder) = &self.folder {
            record["taskFolderRoot"] = json!(folder.root);
            record["taskFolderMembers"] = folder
                .members
                .iter()
                .map(|member| {
                    json!({
                        "displayName": member.name,
                        "kind": if member.folder { "folder" } else { "git" },
                        "sourcePath": member.source,
                        "checkoutPath": member.checkout,
                        "relativePath": member.relative,
                        "branch": member.branch,
                        "baseRef": member.base,
                    })
                })
                .collect();
        }
        record
    }

    /// The number of the link that `--<flag>` names.
    fn linked(&self, flag: &str) -> Option<u64> {
        let mut links = self.details.links.iter();
        let link = links.rfind(|link| links::flag_of(link) == Some(flag))?;
        link.key.trim_start_matches(['#', '!']).parse().ok()
    }

    /// The directory that holds all of it.
    fn root(&self) -> &Path {
        let folder = self.folder.as_ref();
        folder.map_or(&self.worktree.path, |folder| &folder.root)
    }
}

fn of(project: Project) -> impl Iterator<Item = Found> {
    let repository = project.repository.path;
    let details = project.details;
    let mut folders = project.task_folders;
    project
        .worktrees
        .into_iter()
        .enumerate()
        .map(move |(at, worktree)| Found {
            repository: repository.clone(),
            details: details.get(&worktree.path).cloned().unwrap_or_default(),
            folder: folders.remove(&worktree.path),
            main: at == 0,
            worktree,
            parent: None,
            children: Vec::new(),
        })
}

/// Every worktree of every project, with how they are nested.
pub(super) fn listed(repositories: &Repositories) -> Vec<Found> {
    let mut found: Vec<Found> = repositories.list().into_iter().flat_map(of).collect();
    let said = found
        .iter()
        .filter_map(|f| Some((f.worktree.path.clone(), f.details.parent.clone()?)))
        .collect();
    let paths = found.iter().map(|f| f.worktree.path.clone()).collect();
    let parents = resolved_parents(&said, &paths);
    let ids: BTreeMap<PathBuf, String> = found
        .iter()
        .map(|f| (f.worktree.path.clone(), f.id()))
        .collect();
    for one in &mut found {
        let path = &one.worktree.path;
        one.parent = parents.get(path).and_then(|p| ids.get(p)).cloned();
        let children = parents.iter().filter(|(_, parent)| *parent == path);
        one.children = children
            .filter_map(|(child, _)| ids.get(child))
            .cloned()
            .collect();
    }
    found
}

/// The parent that `--parent-worktree` names. `None` when it is not given.
fn named_parent(repositories: &Repositories, call: &Call) -> Result<Option<PathBuf>, Failure> {
    if !call.has("parent-worktree") {
        return Ok(None);
    }
    let selector = call.allowing_empty("parent-worktree").unwrap_or_default();
    if call.has("no-parent") {
        return Err(Failure::argument(
            "Choose either one parent selector or --no-parent.",
        ));
    }
    if selector.is_empty() {
        return Err(Failure::argument("Missing required --parent-worktree"));
    }
    let found = select(repositories, call.here, selector)
        .map_err(|failure| failure.next("Retry with --no-parent for no parent."))?;
    Ok(Some(found.worktree.path))
}

/// The worktree that `here` is in, the innermost one.
fn around(found: impl Iterator<Item = Found>, here: &Path) -> Option<Found> {
    let here = here.canonicalize().ok()?;
    found
        .filter(|found| here.starts_with(found.root()))
        .max_by_key(|found| found.root().as_os_str().len())
}

impl Found {
    pub(super) fn path(&self) -> &Path {
        &self.worktree.path
    }

    pub(super) fn repository(&self) -> &Path {
        &self.repository
    }

    /// Whether this is the primary checkout of its project.
    pub(super) const fn is_main(&self) -> bool {
        self.main
    }

    /// Whether `selector` names this worktree: by `id:`, `path:`, `branch:` or `name:`, or by any of them without a
    /// prefix.
    pub(super) fn answers_to(&self, here: &Path, selector: &str) -> bool {
        let (form, value) = selector
            .split_once(':')
            .filter(|(form, _)| ["id", "path", "branch", "name"].contains(form))
            .unwrap_or(("", selector));
        let by_path = || here.join(value).canonicalize().ok().as_ref() == Some(&self.worktree.path);
        let by_branch = || self.worktree.branch.as_deref() == Some(value);
        match form {
            "id" => self.id() == value,
            "path" => by_path(),
            "branch" => by_branch(),
            "name" => self.name() == value,
            _ => self.id() == value || self.name() == value || by_branch() || by_path(),
        }
    }
}

/// The Linear issue that the workspace here is linked to, for `--current`.
pub(super) fn linked_linear(here: &Path) -> Result<String, Failure> {
    let repositories = repositories().map_err(Failure::runtime)?;
    let found = select(&repositories, here, "current")?;
    let links = found.details.links.iter();
    let mut linear = links.filter(|link| link.source == LinkSource::Linear);
    linear
        .next_back()
        .map(|link| link.key.clone())
        .ok_or_else(|| Failure::argument("This workspace has no linked Linear issue: give its id."))
}

pub(super) fn select(
    repositories: &Repositories,
    here: &Path,
    selector: &str,
) -> Result<Found, Failure> {
    let all = listed(repositories).into_iter();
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
        .filter(|(form, _)| ["id", "path", "branch", "name", "issue"].contains(form))
        .unwrap_or(("path", selector));
    let path = here.join(value).canonicalize().ok();
    let branch = value.strip_prefix("refs/heads/").unwrap_or(value);
    let mut matching = all.filter(|found| match form {
        "id" => found.id() == value,
        "branch" => found.worktree.branch.as_deref() == Some(branch),
        "name" => found.name() == value,
        "issue" => found
            .linked("issue")
            .is_some_and(|n| n.to_string() == value),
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

/// The workspace that a proposed bot is to take over, by its name, its id or another selector.
pub fn offered(here: &Path, selector: &str) -> Result<orcxide_core::OfferedWorktree, String> {
    let repositories = repositories()?;
    offered_of(&repositories, here, selector).map_err(|failure| {
        if failure.code == "selector_ambiguous" {
            let name = selector.strip_prefix("name:").unwrap_or(selector);
            format!(
                "More than one workspace is named \"{name}\". No bot was proposed. Pass id:<id> of the one you mean, \
                 as `orcxide worktree list --json` shows it."
            )
        } else {
            format!("{} No bot was proposed.", failure.message)
        }
    })
}

fn offered_of(
    repositories: &Repositories,
    here: &Path,
    selector: &str,
) -> Result<orcxide_core::OfferedWorktree, Failure> {
    // A bare value is a name or an id before it is a path.
    let bare = !selector
        .split_once(':')
        .is_some_and(|(form, _)| ["id", "path", "branch", "name"].contains(&form));
    let mut found = None;
    if bare {
        for form in ["name", "id"] {
            match select(repositories, here, &format!("{form}:{selector}")) {
                Err(failure) if failure.code == "selector_not_found" => {}
                other => {
                    found = Some(other?);
                    break;
                }
            }
        }
    }
    let found = match found {
        Some(found) => found,
        None => select(repositories, here, selector)?,
    };
    Ok(orcxide_core::OfferedWorktree {
        name: found.name(),
        path: found.worktree.path,
    })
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
    // Nesting crosses projects, so it is worked out before the other projects are left out.
    let of_these: Vec<String> = projects
        .iter()
        .map(|p| repo::id(&p.repository.path))
        .collect();
    let mut found = listed(&repositories);
    found.retain(|f| of_these.contains(&repo::id(&f.repository)));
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
                "{}  {}  host=local  {}\ndisplayName: {}\nparentWorktreeId: {}\nchildWorktreeIds: {}\nlinkedIssue: null\ncomment: {}",
                field("id"),
                field("branch"),
                field("path"),
                field("displayName"),
                field("parentWorktreeId"),
                r["childWorktreeIds"],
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
    let since = call.optional("since").map(age).transpose()?;
    let stirred = if since.is_some() {
        last_stirred()?
    } else {
        BTreeMap::new()
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let recent = since.map(|age| Recent {
        after: now.saturating_sub(age),
        stirred,
    });
    summary(&repositories, call, &open, recent.as_ref())
}

/// The seconds of an age such as `30m`, `12h`, `7d` or `2w`.
fn age(text: &str) -> Result<u64, Failure> {
    let text = text.trim();
    let unit = match text.chars().last() {
        Some('m') => Some(60),
        Some('h') => Some(3600),
        Some('d') => Some(86_400),
        Some('w') => Some(604_800),
        _ => None,
    };
    let number = text
        .get(..text.len().saturating_sub(1))
        .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u64>().ok());
    unit.zip(number)
        .map(|(unit, number)| number.saturating_mul(unit))
        .ok_or_else(|| Failure::argument("--since takes an age such as 30m, 12h, 7d or 2w."))
}

/// What `--since` lists by: when something last happened in each workspace, as the window last kept it.
struct Recent {
    after: u64,
    stirred: BTreeMap<PathBuf, u64>,
}

fn last_stirred() -> Result<BTreeMap<PathBuf, u64>, Failure> {
    let Ok(context) = agent::Context::of_user() else {
        return Ok(BTreeMap::new());
    };
    let Some(layout) = context.client.layout().map_err(Failure::runtime)? else {
        return Ok(BTreeMap::new());
    };
    let saved: Saved = serde_json::from_str(&layout).map_err(Failure::runtime)?;
    let beside = saved.windows.into_iter().flat_map(|w| w.workspaces);
    Ok(saved
        .workspaces
        .into_iter()
        .chain(beside)
        .filter_map(|w| Some((w.path?, w.stirred?)))
        .collect())
}

fn summary(
    repositories: &Repositories,
    call: &Call,
    open: &[Open],
    recent: Option<&Recent>,
) -> Result<Reply, Failure> {
    let mut found: Vec<Found> = repositories.list().into_iter().flat_map(of).collect();
    if let Some(recent) = recent {
        let stirred = |one: &Found| {
            let at = recent.stirred.get(&one.worktree.path);
            at.copied().unwrap_or(0)
        };
        // An agent that is busy or waits right now is active, whatever the clocks say.
        let busy = |one: &Found| {
            open.iter().any(|terminal| {
                terminal.directory.starts_with(&one.worktree.path)
                    && terminal
                        .agent
                        .as_ref()
                        .is_some_and(|(_, state)| state != "done" && state != "failed")
            })
        };
        found.retain(|one| stirred(one) >= recent.after || busy(one));
        found.sort_by_key(|one| std::cmp::Reverse(stirred(one)));
    }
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
                let mut row = json!({"handle": terminal.handle, "agent": name, "state": &state});
                // Absent when nothing was reported: it was never looked, which is not "not waiting".
                if let Some(state) = state.filter(|state| state != "running")
                    && call.has("agent-wait")
                {
                    row["agentWait"] = if state == "waiting" {
                        json!({"source": "hook"})
                    } else {
                        Value::Null
                    };
                }
                row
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

/// The parent of a worktree that is being made: the named one, or else the one the command is run in.
fn parent_of_new(repositories: &Repositories, call: &Call) -> Result<Option<PathBuf>, Failure> {
    if let Some(parent) = named_parent(repositories, call)? {
        return Ok(Some(parent));
    }
    if call.has("no-parent") {
        return Ok(None);
    }
    let here = select(repositories, call.here, "current").ok();
    Ok(here.map(|here| here.worktree.path))
}

/// `worktree create --host` for an SSH host; nothing where the workspace is made here.
fn on_host(repositories: &Repositories, call: &Call) -> Result<Option<Reply>, Failure> {
    let Some(flag) = call.optional("host") else {
        return Ok(None);
    };
    if call.has("repo") {
        return Err(Failure::argument(
            "Choose either --repo or project target flags, not both.",
        ));
    }
    if !call.has("project") {
        return Err(Failure::argument("--host requires --project."));
    }
    match super::hosts::host(flag)? {
        super::hosts::Host::Local => Ok(None),
        super::hosts::Host::Ssh(name) => super::hosts::Hosts::of_user()?
            .create(repositories, call, &name)
            .map(Some),
    }
}

fn create(call: &Call) -> Result<Reply, Failure> {
    let name = call.required("name")?;
    let repositories = repositories().map_err(Failure::runtime)?;
    if call.has("repo") && call.has("project") {
        return Err(Failure::argument(
            "Choose either --repo or --project, not both.",
        ));
    }
    if let Some(reply) = on_host(&repositories, call)? {
        return Ok(reply);
    }
    // A project of orcxide is one repository, or a folder with several: its id and name are those of the repository.
    let project = if let Some(selector) = call.optional("repo").or_else(|| call.optional("project"))
    {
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
    // Settled before the worktree is made: a wrong selector, link or option makes nothing.
    let parent = parent_of_new(&repositories, call)?;
    let started = agent_of_new(call)?;
    let setup = if call.has("run-hooks") {
        Some(true)
    } else {
        setup_wanted(call)?
    };
    let links = links::of_new(&project.repository.path, call)?;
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
    if call.has("member") {
        let selectors = call.all("member");
        let named = if selectors.is_empty() {
            vec![""]
        } else {
            selectors
        };
        wanted.members = Some(members::selected(&project.repository, &named)?);
    }
    let repository = project.repository.path;
    let (path, notice) = repositories
        .change_noting(Change::Create { repository, wanted })
        .map_err(Failure::runtime)?;
    if let Some(notice) = notice {
        eprintln!("orcxide: warning: {}", notice.sentence());
    }
    let details = Details {
        name: Some(name.to_owned()),
        comment: call.optional("comment").map(str::to_owned),
        from_cli: true,
        parent,
        links,
        ..Details::default()
    };
    repositories
        .change(Change::Details {
            path: path.clone(),
            details,
        })
        .map_err(Failure::runtime)?;
    // The workspace is there from here on: what fails after this is said and does not take it back.
    let (setup_terminal, notes) = set_up_new(&repositories, &path, setup, started.is_some())?;
    let launched = started
        .map(|started| started.launch(&path))
        .transpose()
        .map_err(|failure| {
            Failure::new(
                failure.code,
                format!(
                    "{} The worktree was created at {}.",
                    failure.message,
                    path.display()
                ),
            )
        })?;
    if call.has("activate") || call.has("run-hooks") {
        activate_in(crate::requests::socket().as_deref(), path.clone())?;
    }
    let made = format!("path:{}", path.display());
    let mut reply = shown(&select(&repositories, call.here, &made)?);
    say_setup(&mut reply, setup_terminal, &notes);
    if let Some((agent, handle)) = launched {
        let _ = write!(reply.text, "\nStarted {agent} in a terminal: {handle}");
        reply.result["launch"] = json!({"outcome": {"kind": "terminal", "handle": handle}});
    }
    Ok(reply)
}

/// Where the setup of a new worktree runs, and what is to be said of it.
fn say_setup(reply: &mut Reply, terminal: Option<u64>, notes: &[String]) {
    if let Some(id) = terminal {
        let handle = format!("term_{id}");
        let _ = write!(reply.text, "\nThe setup runs in a terminal: {handle}");
        reply.result["setupTerminal"] = handle.into();
    }
    if !notes.is_empty() {
        let warning = notes.join("; ");
        let _ = write!(reply.text, "\nwarning: {warning}");
        reply.result["warning"] = warning.into();
    }
}

/// The agent that `worktree create` is to start.
struct Started {
    surface: Option<crate::config::Surface>,
    agent: String,
    prompt: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

impl Started {
    /// The agent and the handle of its terminal.
    fn launch(self, directory: &Path) -> Result<(String, String), Failure> {
        let context = crate::cli::agent::Context::of_user().map_err(Failure::runtime)?;
        let (handle, _) = crate::cli::agent::launch_in(
            &context,
            directory,
            &self.agent,
            self.surface,
            self.prompt,
            self.model.as_deref(),
            self.effort.as_deref(),
        )?;
        Ok((self.agent, handle))
    }
}

fn agent_of_new(call: &Call) -> Result<Option<Started>, Failure> {
    let text = |flag| call.optional(flag).map(str::to_owned);
    let Some(agent) = text("agent") else {
        let alone = ["prompt", "model", "effort", "surface"];
        return alone.into_iter().find(|flag| call.has(flag)).map_or_else(
            || Ok(None),
            |flag| Err(Failure::argument(format!("--{flag} requires --agent."))),
        );
    };
    let (model, effort) = (text("model"), text("effort"));
    if effort.is_some() && model.is_none() {
        return Err(Failure::argument("--effort requires --model."));
    }
    let surface = crate::cli::agent::surface(call)?;
    Ok(Some(Started {
        surface,
        agent,
        prompt: text("prompt"),
        model,
        effort,
    }))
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
                let statuses = crate::cli::board().statuses;
                let ids: Vec<&str> = statuses.iter().map(|s| s.id.id()).collect();
                let ids = ids.join(", ");
                Failure::argument(format!("Unknown workspace status {id}: use one of {ids}."))
            })
        })
        .transpose()?;
    if call.has("unread") && call.has("read") {
        return Err(Failure::argument(
            "Choose either --unread or --read, not both.",
        ));
    }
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
    let unlinked = links::set(&found.repository, call, &mut details.links)?;
    if let Some(parent) = named_parent(repositories, call)? {
        details.parent = Some(parent);
    } else if call.has("no-parent") {
        details.parent = None;
    }
    let mut replaced = replaced(&found.details, &details);
    replaced.extend(unlinked);
    if !replaced.is_empty() {
        confirmed(call, &replaced.join(", "))?;
    }
    let path = found.worktree.path.clone();
    // Only a window keeps what is unread: it is asked first, so that nothing is half done without one.
    if call.has("unread") || call.has("read") {
        let asked = Asked::Unread {
            path: path.clone(),
            unread: call.has("unread"),
        };
        crate::requests::socket()
            .ok_or_else(|| "there is no runtime directory".to_owned())
            .and_then(|socket| crate::requests::tell(&socket, &asked))
            .map_err(Failure::runtime)?;
    }
    let details_status = details.status;
    repositories
        .change(Change::Details { path, details })
        .map_err(Failure::runtime)?;
    let id = format!("id:{}", found.id());
    let mut reply = shown(&select(repositories, call.here, &id)?);
    if details_status != found.details.status {
        let before = found.details.status.id();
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
pub fn keep_worktree(
    call: &Call,
    path: &Path,
    folder: Option<&TaskFolder>,
) -> Result<Vec<String>, Failure> {
    let mut lost = lost(path);
    let mut all = vec![format!("the worktree {}", path.display())];
    // The other repositories of a task folder go with it.
    for (name, loss) in folder.map_or_default(|folder| member_losses(folder, path)) {
        let files = loss.map_or_else(|| vec!["cannot be checked".to_owned()], files);
        all.push(format!("its checkout of {name}"));
        lost.extend(files.into_iter().map(|file| format!("{name}: {file}")));
    }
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
    orcxide_core::loss(path).map_or_default(files)
}

fn files(loss: orcxide_core::Loss) -> Vec<String> {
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
    let allowed = call.has("allow-failed-archive-hook");
    if allowed && !call.has("run-hooks") {
        return Err(Failure::argument(
            "--allow-failed-archive-hook requires --run-hooks.",
        ));
    }
    let how = Removal {
        force: call.has("force"),
        delete_branch: call.has("delete-branch"),
        skip_archive: !call.has("run-hooks"),
        // As in Orca, --force does not waive a script that failed.
        archive_must_succeed: call.has("run-hooks"),
        ..Removal::default()
    };
    let path = found.worktree.path.clone();
    let lost = keep_worktree(call, &path, found.folder.as_ref())?;
    let change = Change::Remove {
        repository: found.repository.clone(),
        path,
        how,
    };
    let waived = match repositories.change(change.clone()) {
        Ok(_) => None,
        Err(error) if !error.contains("the archive script failed") => {
            return Err(Failure::runtime(error));
        }
        Err(error) if !allowed => {
            return Err(Failure::new("worktree_archive_hook_failed", error)
                .next("Pass --allow-failed-archive-hook to remove it anyway."));
        }
        // It has run: what is left is to remove the worktree without it.
        Err(error) => {
            let mut skipped = change;
            if let Change::Remove { how, .. } = &mut skipped {
                how.skip_archive = true;
            }
            repositories.change(skipped).map_err(Failure::runtime)?;
            Some(error)
        }
    };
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
    let mut result = json!({"removed": true, "lost": lost});
    if let Some(error) = waived {
        let _ = write!(text, "\nwarning: {error}; removed anyway");
        result["archiveHookOverride"] = error.into();
    }
    Ok(Reply { result, text })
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
        let said = summary(&repositories, &call, &open, None).expect("summary");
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

    #[test]
    fn a_parent_is_inferred_named_shown_and_taken_away() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-nest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = root.join("repo");
        std::fs::create_dir_all(&repository).expect("directory");
        git(&repository, &["init", "-q", "-b", "main"]);
        git(
            &repository,
            &["commit", "-q", "--allow-empty", "-m", "start"],
        );
        let other = root.join("other");
        let target = other.to_string_lossy().into_owned();
        git(&repository, &["worktree", "add", "-q", &target]);
        let places = Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = Arc::new(Projects::open(places).expect("projects"));
        projects.add(&repository).expect("add");
        let repositories = Repositories::Local(Some(projects));
        let repository = repository.canonicalize().expect("path");
        let other = other.canonicalize().expect("path");

        let inferred = |here: &Path, words: &[&str]| {
            let call = test_call("worktree create", here, words);
            parent_of_new(&repositories, &call).map_err(|f| f.message)
        };
        assert_eq!(inferred(&repository, &[]), Ok(Some(repository.clone())));
        assert_eq!(inferred(&root, &[]), Ok(None));
        assert_eq!(inferred(&repository, &["--no-parent"]), Ok(None));
        let named = format!("path:{}", other.display());
        assert_eq!(
            inferred(&repository, &["--parent-worktree", &named]),
            Ok(Some(other))
        );
        assert!(inferred(&repository, &["--parent-worktree", "path:/nowhere"]).is_err());
        assert!(inferred(&repository, &["--parent-worktree"]).is_err());
        assert!(inferred(&repository, &["--parent-worktree", &named, "--no-parent"]).is_err());

        let main = format!("path:{}", repository.display());
        let set = |of: &str, words: &[&str]| {
            let words = [&["--worktree", of], words].concat();
            let call = test_call("worktree set", &root, &words);
            set_in(&repositories, &call).map_err(|f| f.message)
        };
        let nested = set(&named, &["--parent-worktree", &main]).expect("nested");
        let record = &nested.result["worktree"];
        let parent = record["parentWorktreeId"].as_str().expect("a parent");
        assert!(
            parent.ends_with(&repository.display().to_string()),
            "{parent}"
        );
        let looped = set(&main, &["--parent-worktree", &named]).map(|r| r.text);
        assert!(looped.is_err(), "{looped:?}");
        let call = test_call("worktree show", &root, &["--worktree", &main]);
        let shown = shown(&select(&repositories, call.here, &main).expect("found"));
        let children = &shown.result["worktree"]["childWorktreeIds"];
        assert_eq!(children.as_array().map(Vec::len), Some(1), "{children}");
        let apart = set(&named, &["--no-parent"]).expect("apart");
        assert!(apart.result["worktree"]["parentWorktreeId"].is_null());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_age_is_read_and_a_failed_archive_hook_keeps_the_worktree() {
        assert_eq!(age("30m").ok(), Some(1800));
        assert_eq!(age(" 2w ").ok(), Some(1_209_600));
        for wrong in ["", "7", "d", "-1d", "1y", "1.5h"] {
            assert!(age(wrong).is_err(), "{wrong:?}");
        }
        let root = std::env::temp_dir().join(format!("orcxide-cli-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = root.join("repo");
        std::fs::create_dir_all(&repository).expect("directory");
        git(&repository, &["init", "-q", "-b", "main"]);
        std::fs::write(
            repository.join("orca.yaml"),
            "scripts:\n  archive: exit 3\n",
        )
        .expect("yaml");
        git(&repository, &["add", "orca.yaml"]);
        git(&repository, &["commit", "-q", "-m", "start"]);
        let other = root.join("other");
        let target = other.to_string_lossy().into_owned();
        git(&repository, &["worktree", "add", "-q", &target]);
        let places = Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = Arc::new(Projects::open(places).expect("projects"));
        projects.add(&repository).expect("add");
        let found = projects.hooks(&repository, &other).expect("hooks");
        projects
            .accept(&repository, found.commands())
            .expect("accepted");
        let repositories = Repositories::Local(Some(projects));
        let named = format!("path:{}", other.display());
        let remove = |words: &[&str]| {
            let words = [&["--worktree", &named, "--force"], words].concat();
            let call = test_call("worktree rm", &root, &words);
            remove_in(&repositories, &call)
        };
        let refused = remove(&["--allow-failed-archive-hook"])
            .err()
            .map(|f| f.message);
        assert_eq!(
            refused.as_deref(),
            Some("--allow-failed-archive-hook requires --run-hooks.")
        );
        let failed = remove(&["--run-hooks"]).err().map(|f| f.code);
        assert_eq!(failed, Some("worktree_archive_hook_failed"));
        assert!(other.is_dir());
        let waived = remove(&["--run-hooks", "--allow-failed-archive-hook"]).expect("removed");
        assert!(
            waived.result["archiveHookOverride"].is_string(),
            "{}",
            waived.text
        );
        assert!(!other.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_task_folder_is_listed_found_from_inside_and_named_in_full_before_it_goes() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-task-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for name in ["web", "api"] {
            let repository = root.join(name);
            std::fs::create_dir_all(&repository).expect("directory");
            git(&repository, &["init", "-q", "-b", "main"]);
            git(
                &repository,
                &["commit", "-q", "--allow-empty", "-m", "start"],
            );
        }
        let root = root.canonicalize().expect("path");
        let places = Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        };
        let projects = Arc::new(Projects::open(places).expect("projects"));
        let web = projects.add(&root.join("web")).expect("add").path;
        let repositories = Repositories::Local(Some(projects));
        let settings = orcxide_core::RepositorySettings {
            members: vec![orcxide_core::ProjectMember {
                path: root.join("api"),
                name: "api".to_owned(),
                ..orcxide_core::ProjectMember::default()
            }],
            ..orcxide_core::RepositorySettings::default()
        };
        repositories
            .change(Change::Configure {
                repository: web.clone(),
                name: "web".to_owned(),
                settings: Box::new(settings),
            })
            .expect("configured");
        let wanted = NewWorktree {
            name: "work".to_owned(),
            ..NewWorktree::default()
        };
        let made = repositories
            .change(Change::Create {
                repository: web,
                wanted,
            })
            .expect("made");

        let task = made.parent().expect("root").to_owned();
        let inside = task.join("api");
        let found = select(&repositories, &inside, "current").expect("found");
        assert_eq!(found.worktree.path, made);
        let record = found.record();
        assert_eq!(record["taskFolderRoot"], json!(task));
        assert_eq!(record["taskFolderMembers"][1]["displayName"], "api");

        std::fs::write(inside.join("draft"), "x").expect("write");
        let named = format!("path:{}", made.display());
        let words = ["--worktree", named.as_str()];
        let call = test_call("worktree rm", &root, &words);
        let refused = remove_in(&repositories, &call).map(|r| r.text);
        let refused = refused.expect_err("refused").message;
        assert!(refused.contains("api: untracked: draft"), "{refused}");
        assert!(inside.join("draft").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
