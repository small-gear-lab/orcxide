// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/cli/windows/open-new-window-target.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What `open --new-window` names: a project, a workspace or a bot.

use std::path::Path;

use super::worktree::{listed, path_of};
use super::{Call, Failure, repo};
use crate::cli::Repositories;
use crate::config::Config;
use crate::requests::Claim;

/// What the command names, and what it is called.
pub struct Target {
    pub claim: Claim,
    pub label: String,
}

impl Target {
    pub const fn kind(&self) -> &'static str {
        match self.claim {
            Claim::Project(_) => "project",
            Claim::Workspace(_) => "workspace",
            Claim::Bot(_) => "bot",
        }
    }
}

/// The value of a flag that was passed; one without a value is an error.
fn named<'a>(call: &'a Call, flag: &str) -> Result<Option<&'a str>, Failure> {
    let value = call.optional(flag).filter(|value| !value.trim().is_empty());
    if value.is_none() && call.has(flag) {
        return Err(Failure::argument(format!("Missing value for --{flag}")));
    }
    Ok(value)
}

fn missing(what: impl Into<String>) -> Failure {
    Failure::new("selector_not_found", what.into())
}

fn bot(wanted: &str) -> Result<Target, Failure> {
    if !Config::load().map_err(Failure::runtime)?.bots.enabled {
        return Err(Failure::argument("Bots are turned off in Settings."));
    }
    let bots = crate::launch::bots_of_user()
        .ok_or_else(|| Failure::argument("there is no home directory"))?;
    let wanted = wanted.trim();
    let name = wanted
        .strip_prefix("name:")
        .or_else(|| wanted.strip_prefix("id:"))
        .unwrap_or(wanted);
    let bot = bots
        .find(name)
        .map_err(|error| missing(format!("Bot not found: {wanted} ({error})")))?;
    Ok(Target {
        claim: Claim::Bot(bot.home),
        label: bot.name,
    })
}

fn workspace(repositories: &Repositories, here: &Path, selector: &str) -> Result<Target, Failure> {
    let path = path_of(repositories, here, selector)?;
    let label = listed(repositories)
        .into_iter()
        .find(|found| found.path() == path)
        .map_or_else(|| selector.to_owned(), |found| found.name());
    Ok(Target {
        claim: Claim::Workspace(path),
        label,
    })
}

fn project(repositories: &Repositories, here: &Path, selector: &str) -> Result<Target, Failure> {
    let project = repo::selected(repositories, here, selector).map_err(|failure| {
        if failure.code == "selector_ambiguous" {
            Failure::new(
                "selector_ambiguous",
                format!("More than one project matches \"{selector}\"."),
            )
            .next("Run `orcxide repo list` and pass --project id:<id> or path:<path>.")
        } else {
            missing(format!("Project not found: {selector}"))
        }
    })?;
    Ok(Target {
        label: project.repository.name,
        claim: Claim::Project(project.repository.path),
    })
}

/// A target given by itself: a project or a workspace, whichever one it names alone. A project wins over its own
/// primary checkout.
fn either(repositories: &Repositories, here: &Path, wanted: &str) -> Result<Target, Failure> {
    if ["current", "active"].contains(&wanted) || wanted.starts_with("branch:") {
        return workspace(repositories, here, wanted);
    }
    let path = here.join(wanted).canonicalize().ok();
    let projects: Vec<_> = repositories
        .list()
        .into_iter()
        .filter(|p| {
            let repository = &p.repository;
            let by_path = path.as_ref() == Some(&repository.path);
            match wanted.split_once(':') {
                Some(("id", id)) => repo::id(&repository.path) == id,
                Some(("name", name)) => repository.name == name,
                Some(("path", other)) => {
                    here.join(other).canonicalize().ok().as_ref() == Some(&repository.path)
                }
                _ => repo::id(&repository.path) == wanted || repository.name == wanted || by_path,
            }
        })
        .collect();
    let found: Vec<_> = listed(repositories)
        .into_iter()
        .filter(|found| found.answers_to(here, wanted))
        .collect();
    let others: Vec<_> = found.iter().filter(|found| !found.is_main()).collect();
    let ambiguous = |what: String| Failure::new("selector_ambiguous", what);
    let claim = |found: &super::worktree::Found| Target {
        claim: Claim::Workspace(found.path().to_path_buf()),
        label: found.name(),
    };
    if projects.len() > 1 {
        return Err(ambiguous(format!(
            "More than one project matches \"{wanted}\". Pass --project id:<id> or path:<path>."
        )));
    }
    match (&projects[..], &others[..], &found[..]) {
        ([only], [], _) => Ok(Target {
            label: only.repository.name.clone(),
            claim: Claim::Project(only.repository.path.clone()),
        }),
        ([], [only], _) => Ok(claim(only)),
        ([], _, [only]) => Ok(claim(only)),
        ([], _, [_, _, ..]) => Err(ambiguous(format!(
            "More than one workspace matches \"{wanted}\". Pass --worktree id:<id> or path:<path>."
        ))),
        ([_], _, _) => Err(Failure::argument(format!(
            "Ambiguous target \"{wanted}\": matches both a project and a workspace. Pass --project or --worktree."
        ))),
        _ => Err(missing(format!(
            "No project or workspace matched \"{wanted}\"."
        ))),
    }
}

/// What the flags of `open --new-window` name.
pub fn of(call: &Call, repositories: &Repositories) -> Result<Target, Failure> {
    let (project_named, worktree, bot_named) = (
        named(call, "project")?,
        named(call, "worktree")?,
        named(call, "bot")?,
    );
    let positional = named(call, "target")?;
    let explicit = [project_named, worktree, bot_named]
        .iter()
        .flatten()
        .count();
    if explicit > 1 {
        return Err(Failure::argument(
            "Pass only one of --project, --worktree, or --bot.",
        ));
    }
    if positional.is_some() && explicit > 0 {
        return Err(Failure::argument(
            "Pass a positional <project|workspace> or one of --project/--worktree/--bot, not both.",
        ));
    }
    // What is named here is found among the projects and workspaces of this computer only.
    if named(call, "host")?.is_some_and(|host| host != "local") {
        return Err(Failure::argument(
            "Only what is on this computer can be opened in a new window by this command: move terminals of SSH hosts from the menu of their tab.",
        ));
    }
    if let Some(wanted) = bot_named {
        return bot(wanted);
    }
    if let Some(wanted) = project_named {
        return project(repositories, call.here, wanted);
    }
    if let Some(wanted) = worktree {
        return workspace(repositories, call.here, wanted);
    }
    let wanted = positional.ok_or_else(|| {
        Failure::argument(
            "Pass a project, workspace, or --bot to open in a new window. Usage: orcxide open --new-window [<project|workspace> | --bot <bot>]",
        )
    })?;
    either(repositories, call.here, wanted)
}

#[cfg(test)]
mod tests;
