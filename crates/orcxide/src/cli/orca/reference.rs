//! `orcxide reference ...`: the issues and reviews that a workspace is about.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 482c3f763: `src/cli/specs/reference.ts`,
//! `src/cli/references/reference.ts` and `src/cli/references/reference-input.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use orcxide_core::{
    Details, Link, LinkSource, Project, ReferenceQuery, is_issue_key, parse_reference,
    reference_identity,
};
use orcxide_protocol::runtime_directory;
use serde_json::{Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, confirmed, environment, jira, repo, worktree};
use crate::backend::{Change, Client, Repositories};
use crate::cli::repositories;
use crate::github::forges::Env;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "reference list",
        summary: "List the reviews and issues attached to a workspace",
        usage: "reference list --worktree <selector> [--json]",
        flags: "worktree",
        run: |call| list(&user()?, call),
        ..SPEC
    },
    Spec {
        path: "reference add",
        summary: "Attach reviews or issues to a workspace",
        usage: "reference add <url-or-jira-key>... --worktree <selector> [--reference-site <url>] [--json]",
        flags: "worktree url reference-site",
        positional: &["url..."],
        notes: &[
            "Bare keys resolve Jira issues on the Jira site of orcxide. Other providers require full URLs.",
            "Existing links are unchanged; all inputs are validated and Jira keys resolved before writing. Full URLs do not require Jira lookup.",
        ],
        examples: &[
            "orcxide reference add https://github.com/acme/api/pull/5123 https://linear.app/acme/issue/STA-1234 --worktree name:api",
        ],
        run: |call| add(&user()?, call, &environment),
        ..SPEC
    },
    Spec {
        path: "reference remove",
        aliases: &["reference rm"],
        summary: "Detach reviews or issues from a workspace",
        usage: "reference remove [<url>...] [--key <key>...] --worktree <selector> --force [--json]",
        flags: "worktree url key force",
        switches: "force",
        positional: &["url..."],
        notes: &[
            "Use full URLs, or opaque --key values from reference list for older links without URLs.",
            "Removing an absent link succeeds without changing the workspace.",
            "A link that there is is detached only with --force.",
        ],
        run: |call| remove(&user()?, call),
        ..SPEC
    },
    Spec {
        path: "reference find",
        summary: "Find workspaces and agents associated with a review or issue",
        usage: "reference find <url-or-issue-key> [--worktree <selector>|--repo <selector>] [--include-archived] [--limit <n>] [--json]",
        flags: "query worktree repo include-archived limit",
        switches: "include-archived",
        positional: &["query"],
        notes: &[
            "Reads stored references only. Use orcxide chat to read agent conversations.",
            "Issue keys search every matching source. Bare numbers and custom shorthand are unsupported.",
            "Returns up to 50 workspaces by default; truncated is true when more match.",
            "Membership of a workspace alone does not establish that an agent owns the reference.",
        ],
        examples: &["orcxide reference find STA-1234 --json"],
        run: |call| find(&user()?, call, &agents_of),
        ..SPEC
    },
];

fn user() -> Result<Repositories, Failure> {
    repositories().map_err(Failure::runtime)
}

/// A workspace with what is said about it.
struct Workspace {
    repository: PathBuf,
    path: PathBuf,
    name: String,
    details: Details,
}

impl Workspace {
    fn id(&self) -> String {
        format!("{}::{}", repo::id(&self.repository), self.path.display())
    }

    fn record(&self) -> Value {
        json!({"id": self.id(), "name": self.name, "path": self.path, "kind": "worktree"})
    }
}

fn workspaces_of(project: Project) -> impl Iterator<Item = Workspace> {
    let repository = project.repository.path;
    let mut details = project.details;
    project.worktrees.into_iter().map(move |worktree| {
        let details = details.remove(&worktree.path).unwrap_or_default();
        let folder = || worktree.path.file_name().unwrap_or_default();
        let name = details.name.clone().or_else(|| worktree.branch.clone());
        Workspace {
            repository: repository.clone(),
            name: name.unwrap_or_else(|| folder().to_string_lossy().into_owned()),
            path: worktree.path.clone(),
            details,
        }
    })
}

fn workspace(
    repositories: &Repositories,
    here: &Path,
    selector: &str,
) -> Result<Workspace, Failure> {
    let path = worktree::path_of(repositories, here, selector)?;
    repositories
        .list()
        .into_iter()
        .flat_map(workspaces_of)
        .find(|workspace| workspace.path == path)
        .ok_or_else(|| Failure::new("selector_not_found", "The worktree is gone."))
}

fn label(link: &Link) -> &str {
    if link.url.is_empty() {
        &link.key
    } else {
        &link.url
    }
}

fn item(link: &Link) -> Value {
    let kind = match link.source {
        LinkSource::Pull => "pr",
        _ => "issue",
    };
    json!({"key": reference_identity(link), "type": kind, "identifier": link.key, "url": link.url})
}

fn listed(workspace: &Workspace) -> Reply {
    let links = &workspace.details.links;
    let text = if links.is_empty() {
        "No linked references.".to_owned()
    } else {
        links
            .iter()
            .map(|link| format!("{}\t{}", label(link), reference_identity(link)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    Reply {
        result: json!({"worktree": workspace.record(),
            "references": links.iter().map(item).collect::<Vec<_>>()}),
        text,
    }
}

fn list(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("worktree")?;
    Ok(listed(&workspace(repositories, call.here, selector)?))
}

/// The values of a repeatable flag that are not blank.
fn values<'a>(call: &'a Call, flag: &str) -> Vec<&'a str> {
    let all = call.all(flag).into_iter().map(str::trim);
    all.filter(|value| !value.is_empty()).collect()
}

fn url_of(input: &str) -> Result<Link, Failure> {
    parse_reference(input).map_err(Failure::argument)
}

/// Every input is checked, and every bare key asked of Jira, before anything is written.
fn inputs(call: &Call, env: Env) -> Result<Vec<Link>, Failure> {
    let given = values(call, "url");
    if given.is_empty() {
        return Err(Failure::argument(
            "Pass at least one full URL or Jira issue key.",
        ));
    }
    let parsed = given
        .into_iter()
        .map(|value| {
            if is_issue_key(value) {
                Ok(Err(value.to_ascii_uppercase()))
            } else {
                url_of(value).map(Ok)
            }
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    parsed
        .into_iter()
        .map(|input| {
            input.or_else(|key| {
                let url = jira::browse_url(env, &key, call.optional("reference-site"))?;
                let source = LinkSource::Jira;
                Ok(Link { source, key, url })
            })
        })
        .collect()
}

/// The answer to `add` and `remove`: what was asked, whether it changed anything, and what is linked now.
fn changed(
    repositories: &Repositories,
    mut found: Workspace,
    links: Vec<Link>,
    changes: &[(String, bool)],
    operation: &str,
) -> Result<Reply, Failure> {
    if changes.iter().any(|(_, changed)| *changed) {
        found.details.links = links;
        let (path, details) = (found.path.clone(), found.details.clone());
        repositories
            .change(Change::Details { path, details })
            .map_err(Failure::runtime)?;
    }
    let unchanged = if operation == "add" {
        "already_linked"
    } else {
        "not_linked"
    };
    let mut reply = listed(&found);
    reply.result["changes"] = changes
        .iter()
        .map(|(key, changed)| {
            let mut change = json!({"key": key, "operation": operation, "changed": changed});
            if !changed {
                change["reason"] = json!(unchanged);
            }
            change
        })
        .collect();
    reply.text = changes
        .iter()
        .map(|(key, changed)| {
            let said = if *changed { "changed" } else { unchanged };
            format!("{operation}\t{said}\t{key}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(reply)
}

fn add(repositories: &Repositories, call: &Call, env: Env) -> Result<Reply, Failure> {
    let found = workspace(repositories, call.here, call.required("worktree")?)?;
    let wanted = inputs(call, env)?;
    let mut links = found.details.links.clone();
    let mut changes: Vec<(String, bool)> = Vec::new();
    for link in wanted {
        let key = reference_identity(&link);
        if changes.iter().any(|(asked, _)| *asked == key) {
            continue;
        }
        let new = !links.iter().any(|kept| reference_identity(kept) == key);
        if new {
            links.push(link);
        }
        changes.push((key, new));
    }
    changed(repositories, found, links, &changes, "add")
}

fn remove(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let found = workspace(repositories, call.here, call.required("worktree")?)?;
    let mut asked = Vec::new();
    for url in values(call, "url") {
        asked.push(reference_identity(&url_of(url)?));
    }
    asked.extend(values(call, "key").into_iter().map(str::to_owned));
    let mut seen = BTreeSet::new();
    asked.retain(|key| seen.insert(key.clone()));
    if asked.is_empty() {
        return Err(Failure::argument("Pass at least one full URL or --key."));
    }
    let (lost, links): (Vec<Link>, Vec<Link>) = found
        .details
        .links
        .iter()
        .cloned()
        .partition(|link| seen.contains(&reference_identity(link)));
    if !lost.is_empty() {
        let lost: Vec<&str> = lost.iter().map(label).collect();
        confirmed(
            call,
            &format!("the workspace's links to {}", lost.join(", ")),
        )?;
    }
    let linked: BTreeSet<String> = found.details.links.iter().map(reference_identity).collect();
    let changes: Vec<(String, bool)> = asked
        .into_iter()
        .map(|key| {
            let changed = linked.contains(&key);
            (key, changed)
        })
        .collect();
    changed(repositories, found, links, &changes, "remove")
}

/// The terminals of `directory` in which an agent that orcxide started runs. Without a daemon there are none.
fn agents_of(directory: &Path) -> Vec<Value> {
    let Some(Ok(client)) = runtime_directory().map(|runtime| Client::connect(&runtime)) else {
        return Vec::new();
    };
    let (Ok(terminals), Ok(agents)) = (client.terminals(), crate::cli::agent::Context::of_user())
    else {
        return Vec::new();
    };
    terminals
        .into_iter()
        .filter(|t| {
            (t.working_directory.as_ref()).is_some_and(|d| d.starts_with(directory))
                && crate::cli::agent::state_of(&agents, t.session).is_some()
        })
        .map(|t| {
            json!({"linked": false, "liveness": "live", "mailbox": null,
                "terminal": format!("term_{}", t.session)})
        })
        .collect()
}

fn find(
    repositories: &Repositories,
    call: &Call,
    agents: &dyn Fn(&Path) -> Vec<Value>,
) -> Result<Reply, Failure> {
    let query = ReferenceQuery::parse(call.required("query")?).map_err(Failure::argument)?;
    let worktree = call.optional("worktree");
    let repository = call.optional("repo");
    if worktree.is_some() && repository.is_some() {
        return Err(Failure::argument("Pass --worktree or --repo, not both."));
    }
    let limit = call.positive("limit")?.unwrap_or(50);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let only = worktree
        .map(|selector| worktree::path_of(repositories, call.here, selector))
        .transpose()?;
    let repository = repository
        .map(|selector| repo::selected(repositories, call.here, selector))
        .transpose()?
        .map(|project| project.repository.path);
    let mut matches: Vec<(Workspace, Link)> = repositories
        .list()
        .into_iter()
        .flat_map(workspaces_of)
        .filter(|w| only.as_ref().is_none_or(|only| *only == w.path))
        .filter(|w| repository.as_ref().is_none_or(|r| *r == w.repository))
        .filter_map(|w| {
            let link = w.details.links.iter().find(|link| query.matches(link))?;
            let link = link.clone();
            Some((w, link))
        })
        .collect();
    let truncated = matches.len() > limit;
    matches.truncate(limit);
    Ok(found(&matches, truncated, agents))
}

fn found(
    matches: &[(Workspace, Link)],
    truncated: bool,
    agents: &dyn Fn(&Path) -> Vec<Value>,
) -> Reply {
    let mut rows = Vec::new();
    let mut records = Vec::new();
    for (workspace, link) in matches {
        rows.push(format!(
            "{}\t{}\t{}",
            workspace.name,
            workspace.id(),
            label(link)
        ));
        let agents = agents(&workspace.path);
        for agent in &agents {
            let terminal = agent["terminal"].as_str().unwrap_or_default();
            rows.push(format!("  workspace live terminal={terminal}"));
        }
        records.push(
            json!({"workspace": workspace.record(), "reference": item(link), "agents": agents}),
        );
    }
    if truncated {
        rows.push(
            "More workspaces match. Increase --limit or narrow --repo/--worktree.".to_owned(),
        );
    }
    let text = if rows.is_empty() {
        "No matching references.".to_owned()
    } else {
        rows.join("\n")
    };
    Reply {
        result: json!({"matches": records, "truncated": truncated}),
        text,
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::Arc;

    use orcxide_core::{Places, Projects};

    use super::super::test_call;
    use super::*;

    const PULL: &str = "https://github.com/acme/api/pull/5";
    const TICKET: &str = "https://linear.app/acme/issue/STA-12";

    #[test]
    fn references_are_added_listed_found_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-reference-{}", std::process::id()));
        let repository = root.join("repo");
        std::fs::create_dir_all(&repository).expect("directory");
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
        let kept = || {
            let details = projects.list().remove(0).details;
            details.values().next().map_or(0, |d| d.links.len())
        };
        let none = |_: &str| None;

        let words = ["--worktree", "current", PULL, "--url", TICKET, PULL];
        let call = test_call("reference add", &repository, &words);
        let reply = add(&repositories, &call, &none).expect("added");
        assert_eq!(
            reply.text.matches("add\tchanged").count(),
            2,
            "{}",
            reply.text
        );
        assert_eq!(kept(), 2);
        let again = add(&repositories, &call, &none).expect("again");
        assert!(again.text.contains("add\talready_linked"), "{}", again.text);

        let call = test_call("reference list", &repository, &["--worktree", "current"]);
        let reply = list(&repositories, &call).expect("list");
        assert!(
            reply.text.starts_with(&format!("{TICKET}\t["))
                || reply.text.starts_with(&format!("{PULL}\t[")),
            "{}",
            reply.text
        );
        assert_eq!(reply.result["references"].as_array().map(Vec::len), Some(2));

        let call = test_call("reference find", &repository, &["sta-12"]);
        let reply = find(&repositories, &call, &|_| Vec::new()).expect("found");
        assert!(reply.text.ends_with(TICKET), "{}", reply.text);
        let call = test_call("reference find", &repository, &["STA-13"]);
        let reply = find(&repositories, &call, &|_| Vec::new()).expect("none");
        assert_eq!(reply.text, "No matching references.");

        let words = ["--worktree", "current", PULL];
        let call = test_call("reference remove", &repository, &words);
        let refused = remove(&repositories, &call).err().expect("kept");
        assert!(refused.message.contains(PULL), "{}", refused.message);
        assert_eq!(kept(), 2);
        let words = ["--worktree", "current", PULL, "--force"];
        let call = test_call("reference remove", &repository, &words);
        remove(&repositories, &call).expect("removed");
        assert_eq!(kept(), 1);
        // Removing what is not linked changes nothing, so it needs no --force.
        let call = test_call(
            "reference remove",
            &repository,
            &["--worktree", "current", PULL],
        );
        let reply = remove(&repositories, &call).expect("absent");
        assert!(reply.text.contains("remove\tnot_linked"), "{}", reply.text);

        let words = ["--worktree", "current", "ENG-1"];
        let call = test_call("reference add", &repository, &words);
        let refused = add(&repositories, &call, &none).err().expect("no site");
        assert_eq!(refused.code, "jira_not_connected");
        assert_eq!(kept(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
