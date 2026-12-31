// The agents that keep accounts apart, how each is signed in and what makes it use the folder of an account, follow
// Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/managed-data-accounts/service.ts
//   src/main/managed-data-accounts/launch-environment.ts
//   src/cli/accounts/data-account-commands.ts
//   src/cli/accounts/opencode-account-login-command.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What differs between the agents that keep accounts apart.
//!
//! Claude Code and Codex each have one variable that names their folder. `OpenCode`, Devin and Muse keep what they
//! know under the XDG directories, so the folder of an account of theirs holds `data`, `state` and `config`.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{Roots, find_command};

/// The variables that keep what a `XDG_…` variable was before the folder of an account took its place.
const OWN: &str = "ORCXIDE_OWN_";

pub struct Kind {
    pub id: &'static str,
    pub title: &'static str,
    /// What signs it in, after its command.
    pub login: &'static [&'static str],
    /// The file, under the folder of an account, in which it keeps the sign-in.
    pub credential: &'static str,
}

pub const KINDS: [Kind; 5] = [
    Kind {
        id: "claude",
        title: "Claude",
        login: &["auth", "login", "--claudeai"],
        credential: ".credentials.json",
    },
    Kind {
        id: "codex",
        title: "Codex",
        login: &["login"],
        credential: "auth.json",
    },
    Kind {
        id: "opencode",
        title: "OpenCode",
        login: &["auth", "login", "--standalone"],
        credential: "data/opencode/opencode.db",
    },
    Kind {
        id: "devin",
        title: "Devin",
        login: &["auth", "login", "--force-manual-token-flow"],
        credential: "data/devin/credentials.toml",
    },
    Kind {
        id: "muse",
        title: "Muse",
        login: &["login"],
        credential: "config/muse/auth.json",
    },
];

pub fn kind(agent: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.id == agent)
}

/// The agent whose accounts the agent `id` signs in with.
pub fn of_agent(id: &str) -> &str {
    if id == "opencode2" { "opencode" } else { id }
}

/// The variables that make `agent` use the folder `directory` of an account; none for one without accounts.
pub fn environment(agent: &str, directory: &Path) -> Vec<(&'static str, String)> {
    let under = |part: &str| directory.join(part).to_string_lossy().into_owned();
    let own = || directory.to_string_lossy().into_owned();
    let xdg = || {
        vec![
            ("XDG_DATA_HOME", under("data")),
            ("XDG_STATE_HOME", under("state")),
        ]
    };
    match agent {
        "claude" => vec![("CLAUDE_CONFIG_DIR", own())],
        "codex" => vec![("CODEX_HOME", own())],
        "devin" => xdg(),
        // Its own overrides would go past the sign-in of the account.
        "opencode" => {
            let mut set = xdg();
            set.push(("OPENCODE_DB", "opencode.db".to_owned()));
            set.push(("OPENCODE_AUTH_CONTENT", String::new()));
            set
        }
        "muse" => {
            let mut set = xdg();
            set.push(("XDG_CONFIG_HOME", under("config")));
            set.push(("TBH_CREDENTIAL_BACKEND", "file".to_owned()));
            set.push(("META_API_KEY", String::new()));
            set
        }
        _ => Vec::new(),
    }
}

/// [`environment`], with what the `XDG_…` variables were before, so that orcxide, run by the agent, still finds what
/// is its own. `was` tells the value of a variable.
pub fn launch_environment(
    agent: &str,
    directory: &Path,
    was: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let set = environment(agent, directory);
    let kept = set.iter().filter(|(name, _)| name.starts_with("XDG_"));
    let kept: Vec<(String, String)> = kept
        .map(|(name, _)| {
            let own = format!("{OWN}{name}");
            // One that an agent of an account starts keeps what was there first.
            let value = was(&own).or_else(|| was(name)).unwrap_or_default();
            (own, value)
        })
        .collect();
    let set = set
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value));
    set.chain(kept).collect()
}

/// Muse reads its hooks from where its settings are, which is in the folder of the account.
pub fn hooks_of_account(
    places: &crate::agent_hooks::Places,
    launch: &crate::launch::Launch,
    agents: &crate::config::AgentsConfig,
) {
    let on = agents.status_hooks && !agents.status_hooks_off.iter().any(|off| off == "muse");
    let mut muse = agents.accounts.iter().filter(|a| on && a.agent == "muse");
    let started = muse.find(|account| {
        let data = environment("muse", &account.directory);
        let data = data.first();
        data.is_some_and(|(name, value)| {
            let mut set = launch.environment.iter();
            set.any(|(set, is)| set == name && is == value)
        })
    });
    if let Some(account) = started {
        let own = crate::uninstall::of_account(places, account);
        if let Err(error) = crate::agent_hooks::apply(&own, "muse", true) {
            let name = &account.name;
            eprintln!("orcxide: {name}: {error}");
        }
    }
}

/// [`environment`] while the sign-in runs, which keeps everything apart.
pub fn sign_in_environment(agent: &str, directory: &Path) -> Vec<(&'static str, String)> {
    let under = |part: &str| directory.join(part).to_string_lossy().into_owned();
    let mut set = environment(agent, directory);
    if matches!(agent, "opencode" | "devin" | "muse") {
        set.retain(|(name, _)| *name != "XDG_CONFIG_HOME");
        set.push(("XDG_CONFIG_HOME", under("config")));
        set.push(("XDG_CACHE_HOME", under("cache")));
    }
    if agent == "opencode" {
        set.push(("OPENCODE_CONFIG_DIR", under("config/opencode")));
    }
    if agent == "muse" {
        set.push(("MUSE_NO_AUTO_UPDATE", "1".to_owned()));
        set.push(("MUSE_LAUNCHER_INSTALL", "0".to_owned()));
    }
    set
}

/// The program that signs `agent` in: `OpenCode` keeps accounts from its version 2 on.
pub fn sign_in_program(agent: &str, search: &OsStr) -> Result<PathBuf, &'static str> {
    if agent != "opencode" {
        return find_command(agent, search).ok_or("{} is not installed");
    }
    find_command("opencode2", search)
        .or_else(|| {
            find_command("opencode", search).filter(|program| crate::opencode::is_2(program))
        })
        .ok_or("Accounts of {} need OpenCode 2, which is not installed")
}

/// Where the sessions of an account of `agent` are read. The places of the other agents are paths without sessions.
pub fn roots(agent: &str, directory: &Path) -> Roots {
    let mut roots = Roots::under(&directory.join("none"));
    match agent {
        "codex" => directory.clone_into(&mut roots.codex),
        "opencode" => roots.opencode = directory.join("data/opencode"),
        "devin" => roots.devin = directory.join("data/devin/cli"),
        "muse" => roots.muse = directory.join("data/muse/sessions"),
        _ => directory.clone_into(&mut roots.claude),
    }
    roots
}

/// The `XDG_…` variables as they were before an account took their place, when this process was started under one:
/// what is to be set, and what is to be unset.
fn undone(variables: impl Iterator<Item = (String, String)>) -> Vec<(String, String, String)> {
    variables
        .filter_map(|(kept, value)| {
            let name = kept.strip_prefix(OWN)?.to_owned();
            name.starts_with("XDG_").then_some((kept, name, value))
        })
        .collect()
}

/// Run this program again with its own directories, when the agent of an account started it: its registry and its
/// settings are not to be looked for in the folder of the account. Returns when there is nothing to undo, or when
/// that could not be done.
pub fn leave_account() {
    let text = |(name, value): (std::ffi::OsString, std::ffi::OsString)| {
        Some((name.into_string().ok()?, value.into_string().ok()?))
    };
    let undone = undone(std::env::vars_os().filter_map(text));
    if undone.is_empty() {
        return;
    }
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new(program);
    command.args(std::env::args_os().skip(1));
    for (kept, name, value) in undone {
        command.env_remove(kept);
        if value.is_empty() {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }
    let error = command.exec();
    eprintln!("orcxide: could not leave the folder of the account: {error}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_of_xdg_keeps_what_was_there_and_gives_it_back() {
        let was = |name: &str| (name == "XDG_DATA_HOME").then(|| "/mine".to_owned());
        let set = launch_environment("opencode", Path::new("/a"), was);
        let value = |wanted: &str| {
            let found = set.iter().find(|(name, _)| name == wanted);
            found.map(|(_, value)| value.as_str())
        };
        assert_eq!(value("XDG_DATA_HOME"), Some("/a/data"));
        assert_eq!(value("OPENCODE_AUTH_CONTENT"), Some(""));
        assert_eq!(value("ORCXIDE_OWN_XDG_DATA_HOME"), Some("/mine"));
        assert_eq!(value("ORCXIDE_OWN_XDG_STATE_HOME"), Some(""));
        let back = undone(set.clone().into_iter());
        let names: Vec<(&str, &str)> = back.iter().map(|b| (b.1.as_str(), b.2.as_str())).collect();
        assert_eq!(names, [("XDG_DATA_HOME", "/mine"), ("XDG_STATE_HOME", "")]);
        // Claude Code takes one variable, and nothing is to be undone.
        assert_eq!(launch_environment("claude", Path::new("/a"), was).len(), 1);
    }
}
