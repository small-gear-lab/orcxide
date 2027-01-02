// The flag of a host, the setups of a project on hosts and a new workspace on one follow Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/cli/specs/worktree-create.ts
//   src/cli/specs/project.ts
//   src/cli/workspaces/worktree-project-target.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Projects that have a clone on an SSH host: `--host` of `project setups` and of `worktree create`.

use std::path::{Path, PathBuf};

use orcxide_core::{
    Git as _, NewWorktree, create_beside_noting, list_with, remote_address, remote_identity,
};
use serde_json::{Value, json};

use super::{Call, Failure, Reply};
use crate::backend::Repositories;
use crate::config::Config;
use crate::remotes::{Over, Reach, Remote};
use crate::ssh_target::SshTarget;

/// The machine that `--host` names.
#[derive(Debug, PartialEq, Eq)]
pub enum Host {
    Local,
    /// By the name `ssh` takes for it, or that it was added under.
    Ssh(String),
}

pub fn host(flag: &str) -> Result<Host, Failure> {
    if flag == "local" {
        return Ok(Host::Local);
    }
    if flag.starts_with("runtime:") {
        return Err(Failure::argument(
            "orcxide has no paired servers: --host takes local, ssh:<name> or the name of an SSH host.",
        ));
    }
    let name = flag.strip_prefix("ssh:").unwrap_or(flag);
    if name.is_empty() {
        return Err(Failure::argument("--host needs the name of a host."));
    }
    Ok(Host::Ssh(name.to_owned()))
}

/// The repositories on hosts, and how they are reached.
pub struct Hosts {
    pub ssh: PathBuf,
    pub targets: Vec<SshTarget>,
    pub remotes: Vec<Remote>,
    /// What the names of new branches start with, and so on.
    pub wanted: crate::config::WorkspacesConfig,
}

/// A repository on a host: where it is, and which project it belongs to.
struct Found {
    remote: Remote,
    /// The project here that it is a clone of.
    here: Option<PathBuf>,
    reached: bool,
}

impl Hosts {
    /// What the configuration lists.
    pub fn of_user() -> Result<Self, Failure> {
        let config = Config::load().map_err(Failure::runtime)?;
        let search = std::env::var_os("PATH").unwrap_or_default();
        Ok(Self {
            ssh: orcxide_core::find_command("ssh", &search).unwrap_or_else(|| "ssh".into()),
            targets: config.ssh_hosts,
            remotes: config.remotes,
            wanted: config.workspaces,
        })
    }

    fn git(&self, host: &str) -> Over {
        Over {
            reach: Reach::of(host, &self.targets),
            ssh: self.ssh.clone(),
        }
    }

    /// The repositories on `host`, or on every host, with the projects of `repositories` that they are clones of.
    fn found(&self, repositories: &Repositories, host: Option<&str>) -> Vec<Found> {
        let on = self
            .remotes
            .iter()
            .filter(|remote| host.is_none_or(|host| remote.host == host));
        let here: Vec<(PathBuf, Option<String>)> = repositories
            .list()
            .into_iter()
            .map(|project| {
                let path = project.repository.path;
                let origin = remote_address(&path, "origin");
                let identity = origin.and_then(|origin| remote_identity(&origin));
                (path, identity)
            })
            .collect();
        on.map(|remote| {
            let git = self.git(&remote.host);
            let reached = git
                .output(&remote.repository, &["rev-parse", "--git-dir"])
                .is_ok();
            let identity = reached
                .then(|| git.output(&remote.repository, &["remote", "get-url", "origin"]))
                .and_then(Result::ok)
                .and_then(|said| remote_identity(String::from_utf8_lossy(&said).trim()));
            let project = identity.and_then(|identity| {
                let mut here = here.iter();
                here.find(|(_, other)| other.as_deref() == Some(identity.as_str()))
            });
            Found {
                remote: remote.clone(),
                here: project.map(|(path, _)| path.clone()),
                reached,
            }
        })
        .collect()
    }

    /// The setups of `project setups` that are on hosts; `wanted` is the id or name of a project.
    pub fn setups(
        &self,
        repositories: &Repositories,
        host: Option<&str>,
        wanted: Option<&str>,
    ) -> Vec<Value> {
        let projects = repositories.list();
        let mut setups = Vec::new();
        for found in self.found(repositories, host) {
            let own = format!(
                "ssh:{}:{}",
                found.remote.host,
                found.remote.repository.display()
            );
            let project = found
                .here
                .as_deref()
                .map_or_else(|| own.clone(), super::repo::id);
            let name = found.here.as_deref().and_then(|path| {
                let mut projects = projects.iter();
                let project = projects.find(|project| project.repository.path == path);
                project.map(|project| project.repository.name.clone())
            });
            let name = name.unwrap_or_else(|| name_of(&found.remote.repository));
            if wanted.is_some_and(|wanted| wanted != project && wanted != name) {
                continue;
            }
            setups.push(json!({
                "id": own,
                "projectId": project,
                "hostId": format!("ssh:{}", found.remote.host),
                "setupState": if found.reached { "ready" } else { "error" },
                "path": found.remote.repository,
            }));
        }
        setups
    }

    /// `worktree create --host` for a host over SSH: a worktree beside the clone there.
    pub fn create(
        &self,
        repositories: &Repositories,
        call: &Call,
        host: &str,
    ) -> Result<Reply, Failure> {
        const HERE_ONLY: [&str; 17] = [
            "agent",
            "prompt",
            "model",
            "effort",
            "surface",
            "member",
            "reference",
            "reference-site",
            "issue",
            "pr",
            "linear-issue",
            "gitlab-issue",
            "gitlab-mr",
            "comment",
            "parent-worktree",
            "run-hooks",
            "activate",
        ];
        if let Some(flag) = HERE_ONLY.iter().find(|flag| call.has(flag)) {
            return Err(Failure::argument(format!(
                "--{flag} is not available for a workspace on an SSH host."
            )));
        }
        if call.optional("setup") == Some("run") {
            return Err(Failure::argument(
                "--setup run is not available for a workspace on an SSH host: open it in the window.",
            ));
        }
        let wanted = call.required("project")?;
        let here = super::repo::selected(repositories, call.here, wanted).ok();
        let found = self.found(repositories, Some(host));
        let chosen = found
            .iter()
            .find(|found| {
                // A project that is on hosts alone is named as its folder there.
                here.as_ref().map_or_else(
                    || found.here.is_none() && name_of(&found.remote.repository) == wanted,
                    |project| found.here.as_deref() == Some(&project.repository.path),
                )
            })
            .ok_or_else(|| {
                Failure::argument(format!(
                    "Project is not set up on the selected host: {wanted} on ssh:{host}"
                ))
                .next("Run `orcxide project setups` for where each project is set up.")
            })?;
        if !chosen.reached {
            return Err(Failure::runtime(format!(
                "The repository on ssh:{host} could not be reached."
            )));
        }
        let git = self.git(host);
        let mut new = NewWorktree {
            name: call.required("name")?.to_owned(),
            start: call.optional("base-branch").map(str::to_owned),
            branch: call.optional("branch").map(str::to_owned),
            ..NewWorktree::default()
        };
        new.prefix = self.wanted.prefix();
        let remote = &chosen.remote;
        let primary = list_with(&git, &remote.repository)
            .map_err(Failure::runtime)?
            .into_iter()
            .next()
            .map_or_else(|| remote.repository.clone(), |first| first.path);
        let (made, notice) =
            create_beside_noting(&git, &primary, &new).map_err(Failure::runtime)?;
        let mut warnings = crate::workbench::carry_over(&git, &primary, &made.path);
        warnings.extend(notice.map(|notice| notice.sentence()));
        match crate::workbench::hooks_of(&git, &primary, &made.path) {
            Ok(hooks) if hooks.setup.is_some() && call.optional("setup") != Some("skip") => {
                warnings
                    .push("The setup script was not run: open the workspace in the window.".into());
            }
            Ok(_) => {}
            Err(why) => warnings.push(why),
        }
        let mut result = json!({"worktree": {
            "hostId": format!("ssh:{host}"),
            "path": made.path,
            "branch": made.branch,
        }});
        let mut text = format!("Created {} on ssh:{host}", made.path.display());
        if !warnings.is_empty() {
            let warning = warnings.join("; ");
            text = format!("{text}\nwarning: {warning}");
            result["warning"] = warning.into();
        }
        Ok(Reply { result, text })
    }
}

fn name_of(repository: &Path) -> String {
    let name = repository.file_name().unwrap_or_default().to_string_lossy();
    name.strip_suffix(".git").unwrap_or(&name).to_owned()
}

#[cfg(test)]
mod tests;
