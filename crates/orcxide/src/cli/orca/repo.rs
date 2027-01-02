//! `orcxide repo ...`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/repo.ts`,
//! `src/cli/projects/repo.ts` and `src/cli/projects/repo-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orcxide_core::{Project, Repository, RepositorySettings};
use serde_json::{Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, confirmed};
use crate::backend::{Change, Repositories};
use crate::cli::repositories;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "repo list",
        summary: "List repos registered in orcxide",
        usage: "repo list [--json]",
        run: list,
        ..SPEC
    },
    Spec {
        path: "repo add",
        summary: "Add a project to orcxide by filesystem path",
        usage: "repo add --path <path> [--kind git|folder] [--json]",
        flags: "path kind",
        notes: &[
            "Defaults to git. Use --kind folder for an ordinary directory, including a parent of separate Git repositories.",
        ],
        examples: &["orcxide repo add --path /abs/path/to/folder --kind folder --json"],
        run: add,
        ..SPEC
    },
    Spec {
        path: "repo show",
        summary: "Show one registered repo",
        usage: "repo show --repo <selector> [--json]",
        flags: "repo",
        run: show,
        ..SPEC
    },
    Spec {
        path: "repo set",
        summary: "Set a repo's non-orcxide worktree visibility or browser profile",
        usage: "repo set --repo <selector> [--external-worktree-visibility show|hide|inherit] [--browser-profile <id>|inherit] [--json]",
        flags: "repo external-worktree-visibility browser-profile",
        notes: &[
            "show and hide override the global non-orcxide worktree visibility default for this repo; inherit clears the override.",
            "Per-worktree visibility rules still apply.",
            "--browser-profile picks the profile new browser tabs in this repo use, overriding the Browser setting's profile for new tabs; inherit clears it. Ids come from `orcxide browser tab profile list`; `default` is the Default profile.",
        ],
        examples: &[
            "orcxide repo set --repo path:/path/to/repo --external-worktree-visibility show --json",
        ],
        run: |call| set(&repositories().map_err(Failure::runtime)?, call),
        ..SPEC
    },
    Spec {
        path: "repo hide",
        summary: "Hide a project from the sidebar",
        usage: "repo hide --repo <selector> [--host local] [--json]",
        flags: "repo host",
        notes: &[
            "Only the view changes: open terminals, agents, automations and scripts keep running, and repo list still lists the repo with hiddenAt set.",
        ],
        examples: &["orcxide repo hide --repo name:orca --json"],
        run: |call| set_hidden(&repositories().map_err(Failure::runtime)?, call, true),
        ..SPEC
    },
    Spec {
        path: "repo unhide",
        summary: "Show a hidden project in the sidebar again",
        usage: "repo unhide --repo <selector> [--host local] [--json]",
        flags: "repo host",
        run: |call| set_hidden(&repositories().map_err(Failure::runtime)?, call, false),
        ..SPEC
    },
    Spec {
        path: "project list",
        summary: "List projects",
        usage: "project list [--json]",
        run: |_| Ok(project_list(&repositories().map_err(Failure::runtime)?)),
        ..SPEC
    },
    Spec {
        path: "project setups",
        summary: "List the host setups of projects",
        usage: "project setups [--project <id>] [--host <host>] [--json]",
        flags: "project host",
        notes: &[
            "A setup means a project is available on a host at a concrete filesystem path.",
            "--host takes local, ssh:<name> or the name of an SSH host. Without it, and for a host, each clone that is listed there is asked over ssh which repository it is of.",
        ],
        run: |call| project_setups(&repositories().map_err(Failure::runtime)?, call),
        ..SPEC
    },
    Spec {
        path: "repo set-base-ref",
        summary: "Set the repo's default base ref for future worktrees",
        usage: "repo set-base-ref --repo <selector> --ref <ref> [--force] [--json]",
        flags: "repo ref force",
        switches: "force",
        notes: &["A base ref that was chosen before is replaced only with --force."],
        run: set_base_ref,
        ..SPEC
    },
    Spec {
        path: "repo search-refs",
        summary: "Search branch/tag refs within a repo",
        usage: "repo search-refs --repo <selector> --query <text> [--limit <n>] [--json]",
        flags: "repo query limit",
        run: search_refs,
        ..SPEC
    },
];

/// The id of a repository, which orcxide knows by its directory only: 64 bits of FNV-1a of it.
pub fn id(path: &Path) -> String {
    let hash = path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{hash:016x}")
}

fn record(repository: &Repository) -> Value {
    let kind = if repository.folder { "folder" } else { "git" };
    let mut record = json!({"id": id(&repository.path), "path": repository.path,
        "displayName": repository.name, "kind": kind});
    if let Some(base) = orcxide_core::chosen_base_ref(&repository.path) {
        record["worktreeBaseRef"] = json!(base);
    }
    if repository.settings.hidden {
        record["hiddenAt"] = json!(repository.settings.hidden_at);
    }
    record
}

/// Keep the settings of a repository as `change` makes them.
fn configure(
    repositories: &Repositories,
    project: Project,
    change: impl FnOnce(&mut RepositorySettings),
) -> Result<Reply, Failure> {
    let mut repository = project.repository;
    change(&mut repository.settings);
    repositories
        .change(Change::Configure {
            repository: repository.path.clone(),
            name: repository.name.clone(),
            settings: Box::new(repository.settings.clone()),
        })
        .map_err(Failure::runtime)?;
    Ok(shown(&repository))
}

fn set(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("repo")?;
    let show = match call.optional("external-worktree-visibility") {
        Some("show") => Some(Some(true)),
        Some("hide") => Some(Some(false)),
        Some("inherit") => Some(None),
        Some(_) => {
            return Err(Failure::argument(
                "--external-worktree-visibility must be show, hide, or inherit.",
            ));
        }
        None => None,
    };
    let profile = match call.optional("browser-profile") {
        Some("inherit") => Some(None),
        Some(id) => {
            super::browser::profile::known(id)?;
            Some(Some(id.to_owned()))
        }
        None => None,
    };
    if show.is_none() && profile.is_none() {
        return Err(Failure::argument(
            "Pass --external-worktree-visibility or --browser-profile.",
        ));
    }
    let project = selected(repositories, call.here, selector)?;
    configure(repositories, project, |settings| {
        if let Some(show) = show {
            settings.outside.show = show;
        }
        if let Some(profile) = profile {
            settings.browser_profile = profile;
        }
    })
}

fn set_hidden(repositories: &Repositories, call: &Call, hidden: bool) -> Result<Reply, Failure> {
    if call.optional("host").is_some_and(|host| host != "local") {
        return Err(Failure::argument(
            "orcxide sets up projects on this computer only: --host local.",
        ));
    }
    let project = selected(repositories, call.here, call.required("repo")?)?;
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    configure(repositories, project, |settings| {
        settings.hidden = hidden;
        settings.hidden_at = if hidden { at } else { 0 };
    })
}

fn project_list(repositories: &Repositories) -> Reply {
    let projects: Vec<Value> = repositories
        .list()
        .into_iter()
        .map(|project| {
            let repository = project.repository;
            let identity =
                orcxide_core::origin_remote(&repository.path).and_then(|(host, path)| {
                    let provider = match host.as_str() {
                        "github.com" => "github",
                        "gitlab.com" => "gitlab",
                        _ => return None,
                    };
                    let (owner, name) = path.rsplit_once('/')?;
                    Some(json!({"provider": provider, "owner": owner, "repo": name}))
                });
            json!({"id": id(&repository.path), "displayName": repository.name,
                "providerIdentity": identity})
        })
        .collect();
    let text = if projects.is_empty() {
        "No projects found.".to_owned()
    } else {
        projects
            .iter()
            .map(|project| {
                let identity = &project["providerIdentity"];
                let identity = identity["provider"].as_str().map_or_else(
                    || "no-provider".to_owned(),
                    |provider| {
                        let part = |name: &str| identity[name].as_str().unwrap_or_default();
                        format!("{provider}:{}/{}", part("owner"), part("repo"))
                    },
                );
                let said = |name: &str| project[name].as_str().unwrap_or_default().to_owned();
                format!("{}  {}  {identity}", said("id"), said("displayName"))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Reply {
        result: json!({ "projects": projects }),
        text,
    }
}

fn project_setups(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let on = call.optional("host").map(super::hosts::host).transpose()?;
    let wanted = call.optional("project");
    let mut setups: Vec<Value> = repositories
        .list()
        .into_iter()
        .map(|project| project.repository)
        .filter(|repository| {
            wanted.is_none_or(|wanted| id(&repository.path) == wanted || repository.name == wanted)
        })
        .map(|repository| {
            let id = id(&repository.path);
            let state = if repository.path.is_dir() {
                "ready"
            } else {
                "error"
            };
            json!({"id": id, "projectId": id, "hostId": "local", "setupState": state,
                "path": repository.path})
        })
        .collect();
    if matches!(on, Some(super::hosts::Host::Ssh(_))) {
        setups.clear();
    }
    if on != Some(super::hosts::Host::Local) {
        let hosts = super::hosts::Hosts::of_user()?;
        let named = match &on {
            Some(super::hosts::Host::Ssh(name)) => Some(name.as_str()),
            _ => None,
        };
        setups.extend(hosts.setups(repositories, named, wanted));
    }
    let text = if setups.is_empty() {
        "No project host setups found.".to_owned()
    } else {
        setups
            .iter()
            .map(|setup| {
                let said = |name: &str| setup[name].as_str().unwrap_or_default().to_owned();
                format!(
                    "{}  project:{}  host:{}  {}  {}",
                    said("id"),
                    said("projectId"),
                    said("hostId"),
                    said("setupState"),
                    said("path")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(Reply {
        result: json!({ "setups": setups }),
        text,
    })
}

/// The project that `selector` names: `id:`, `name:`, `path:`, or any of the three without a prefix.
pub fn selected(
    repositories: &Repositories,
    here: &Path,
    selector: &str,
) -> Result<Project, Failure> {
    let (form, value) = selector
        .split_once(':')
        .filter(|(form, _)| ["id", "name", "path"].contains(form))
        .unwrap_or(("", selector));
    let path = here.join(value).canonicalize().ok();
    let named = |repository: &Repository| {
        let by_path = || path.as_ref() == Some(&repository.path);
        match form {
            "id" => id(&repository.path) == value,
            "name" => repository.name == value,
            "path" => by_path(),
            _ => id(&repository.path) == value || repository.name == value || by_path(),
        }
    };
    let mut found = repositories
        .list()
        .into_iter()
        .filter(|project| named(&project.repository));
    let first = found.next().ok_or_else(|| {
        Failure::new(
            "selector_not_found",
            format!("No project matches --repo \"{selector}\"."),
        )
        .next("Run `orcxide repo list` to see registered projects.")
    })?;
    if found.next().is_some() {
        return Err(Failure::new(
            "selector_ambiguous",
            format!("More than one project matches --repo \"{selector}\"."),
        )
        .next("Run `orcxide repo list` and pass id:<id> or path:<path>."));
    }
    Ok(first)
}

/// The main checkout of the project that `selector` names.
pub fn project_path(
    repositories: &Repositories,
    here: &Path,
    selector: &str,
) -> Result<PathBuf, Failure> {
    selected(repositories, here, selector).map(|project| project.repository.path)
}

fn shown(repository: &Repository) -> Reply {
    let record = record(repository);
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
        result: json!({ "repo": record }),
        text,
    }
}

fn list(_: &Call) -> Result<Reply, Failure> {
    let projects = repositories().map_err(Failure::runtime)?.list();
    let records: Vec<Value> = projects.iter().map(|p| record(&p.repository)).collect();
    let text = if projects.is_empty() {
        "No repos found.".to_owned()
    } else {
        projects
            .iter()
            .map(|p| {
                let r = &p.repository;
                format!("{}  {}  {}", id(&r.path), r.name, r.path.display())
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(Reply {
        result: json!({ "repos": records }),
        text,
    })
}

fn add(call: &Call) -> Result<Reply, Failure> {
    let given = call.required("path")?;
    let path: PathBuf = call
        .here
        .join(given)
        .canonicalize()
        .map_err(|error| Failure::argument(format!("{given}: {error}")))?;
    let folder = match call.optional("kind") {
        None | Some("git") => false,
        Some("folder") => true,
        Some(_) => return Err(Failure::argument("--kind must be git or folder")),
    };
    // A directory is listed as what it is.
    if !folder && !path.join(".git").exists() && !path.join("HEAD").is_file() {
        return Err(Failure::runtime(format!(
            "Not a valid git repository: {}",
            path.display()
        ))
        .next("This directory is not itself a Git repository (for example, a parent folder of separate Git repositories). To open it as a folder workspace without Git worktrees or source control, rerun this command with --kind folder."));
    }
    let repositories = repositories().map_err(Failure::runtime)?;
    let added = repositories
        .change(Change::Add(path))
        .map_err(Failure::runtime)?;
    let project = selected(
        &repositories,
        call.here,
        &format!("path:{}", added.display()),
    )?;
    Ok(shown(&project.repository))
}

fn show(call: &Call) -> Result<Reply, Failure> {
    // Told before the daemon or the list is asked.
    let selector = call.required("repo")?;
    let repositories = repositories().map_err(Failure::runtime)?;
    let project = selected(&repositories, call.here, selector)?;
    Ok(shown(&project.repository))
}

fn set_base_ref(call: &Call) -> Result<Reply, Failure> {
    set_base_ref_in(&repositories().map_err(Failure::runtime)?, call)
}

pub fn set_base_ref_in(repositories: &Repositories, call: &Call) -> Result<Reply, Failure> {
    let (selector, base) = (call.required("repo")?, call.required("ref")?);
    let project = selected(repositories, call.here, selector)?;
    let chosen = orcxide_core::chosen_base_ref(&project.repository.path);
    if let Some(before) = chosen.filter(|before| before != base) {
        confirmed(call, &format!("the base ref {before} that was chosen"))?;
    }
    orcxide_core::choose_base_ref(&project.repository.path, base).map_err(Failure::runtime)?;
    Ok(shown(&project.repository))
}

fn search_refs(call: &Call) -> Result<Reply, Failure> {
    let (selector, query) = (call.required("repo")?, call.required("query")?);
    let limit = call.positive("limit")?.unwrap_or(25);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let repositories = repositories().map_err(Failure::runtime)?;
    let project = selected(&repositories, call.here, selector)?;
    let wanted = query.to_lowercase();
    let mut refs: Vec<String> = orcxide_core::branches(&project.repository.path)
        .map_err(Failure::runtime)?
        .into_iter()
        .map(|branch| branch.name)
        .filter(|name| name.to_lowercase().contains(&wanted))
        .collect();
    let truncated = refs.len() > limit;
    refs.truncate(limit);
    let mut text = if refs.is_empty() {
        "No refs found.".to_owned()
    } else {
        refs.join("\n")
    };
    if truncated {
        text.push_str("\n\ntruncated: yes");
    }
    Ok(Reply {
        result: json!({"refs": refs, "truncated": truncated}),
        text,
    })
}

#[cfg(test)]
mod set_tests {
    use std::path::Path;

    use super::*;
    use crate::cli::orca::test_call;

    #[test]
    fn a_profile_that_is_not_there_is_not_chosen() {
        let repositories = repositories().expect("repositories");
        let refused = |words: &[&str]| {
            let call = test_call("repo set", Path::new("/"), words);
            set(&repositories, &call).err().expect("refused").message
        };
        assert!(refused(&["--repo", "x"]).starts_with("Pass "));
        let said = refused(&["--repo", "x", "--browser-profile", "nowhere"]);
        assert_eq!(said, "Browser profile nowhere was not found");
    }
}
