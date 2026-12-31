// What an uninstall takes away follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/uninstall/orca-uninstall-cleanup.ts
//   src/main/uninstall/orca-uninstall-execution.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What orcxide put outside itself, and taking it away: the hooks in the settings of the agents, the command and
//! the entry of the desktop, and the hook script. Every place is given, so that a test works in directories of its own.

use std::fs;
use std::path::{Path, PathBuf};

use orcxide_core::AGENTS;

use crate::agent_hooks::{self, AGENTS_WITH_FILES, Places};
use crate::config::Account;

/// The agents that have hooks of orcxide, by their names; those of the accounts count with them.
pub fn hooked(places: &Places, accounts: &[Account]) -> Vec<&'static str> {
    let homes: Vec<(&str, Places)> = accounts
        .iter()
        .map(|account| (account.agent.as_str(), of_account(places, account)))
        .collect();
    AGENTS_WITH_FILES
        .iter()
        .filter(|&&agent| {
            let own = homes.iter().filter(|(of, _)| *of == agent);
            std::iter::once(places)
                .chain(own.map(|(_, places)| places))
                .any(|places| has_hooks(places, agent))
        })
        .filter_map(|&id| AGENTS.iter().find(|agent| agent.id == id))
        .map(|agent| agent.name)
        .collect()
}

/// The places of the agent of `account`, whose files are in a directory of its own.
pub fn of_account(places: &Places, account: &Account) -> Places {
    let mut own = places.clone();
    let set = crate::account_kinds::environment(&account.agent, &account.directory);
    for (variable, value) in set {
        if variable == "XDG_CONFIG_HOME" {
            own.config = PathBuf::from(&value);
        }
        own.variables.insert(variable.to_owned(), value);
    }
    own
}

/// Whether a file that the agent reads runs the script of orcxide, or is a plugin that orcxide wrote.
fn has_hooks(places: &Places, agent: &str) -> bool {
    let script = places.script();
    let said = script.to_string_lossy();
    agent_hooks::read_by(places, agent)
        .into_iter()
        .filter(|file| *file != script)
        .flat_map(|file| matching(&file))
        .any(|file| {
            fs::read_to_string(file)
                .is_ok_and(|text| text.contains(&*said) || text.contains(agent_hooks::MARKER))
        })
}

/// The paths that `pattern` names, where `*` stands for any name.
fn matching(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let name = part.as_os_str().to_string_lossy();
        found = found
            .into_iter()
            .flat_map(|path| match name.split_once('*') {
                None => vec![path.join(part)],
                Some((start, end)) => fs::read_dir(&path)
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .filter(|entry| {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        name.starts_with(start) && name.ends_with(end)
                    })
                    .map(|entry| entry.path())
                    .collect(),
            })
            .collect();
    }
    found
}

/// Take the hooks out of the settings of every agent and of every account, and then the script they ran and what
/// else was written for them. Gives what could not be done; the script stays then, as something may still run it.
pub fn remove_hooks(places: &Places, accounts: &[Account]) -> Vec<String> {
    let mut failed = Vec::new();
    for agent in AGENTS_WITH_FILES {
        if let Err(error) = agent_hooks::apply(places, agent, false) {
            failed.push(error);
        }
    }
    for account in accounts {
        if AGENTS_WITH_FILES.contains(&account.agent.as_str())
            && let Err(error) =
                agent_hooks::apply(&of_account(places, account), &account.agent, false)
        {
            failed.push(error);
        }
    }
    if failed.is_empty() {
        let gone = [
            fs::remove_file(places.script()),
            fs::remove_dir_all(places.own()),
        ];
        failed.extend(
            gone.into_iter()
                .filter_map(Result::err)
                .filter(|error| error.kind() != std::io::ErrorKind::NotFound)
                .map(|error| error.to_string()),
        );
    }
    failed
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn the_hooks_of_every_agent_and_account_are_found_and_taken_out_again() {
        let root = std::env::temp_dir().join(format!("orcxide-uninstall-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let places = Places {
            home: root.join("home"),
            config: root.join("config"),
            variables: BTreeMap::new(),
        };
        let account = Account {
            agent: "claude".to_owned(),
            name: "work".to_owned(),
            directory: root.join("work"),
        };
        let accounts = [account.clone()];
        fs::create_dir_all(root.join("work")).expect("directory");
        fs::create_dir_all(places.claude_dir()).expect("directory");
        fs::write(
            places.claude_dir().join("settings.json"),
            "{\"mine\": true}\n",
        )
        .expect("write");
        assert_eq!(hooked(&places, &accounts), Vec::<&str>::new());

        agent_hooks::write_script(&places).expect("script");
        agent_hooks::apply(&of_account(&places, &account), "claude", true).expect("account");
        assert_eq!(hooked(&places, &accounts), ["Claude"]);
        agent_hooks::apply(&places, "claude", true).expect("usual");
        agent_hooks::apply(&places, "pi", true).expect("a plugin");
        assert_eq!(hooked(&places, &accounts), ["Claude", "Pi"]);

        assert_eq!(remove_hooks(&places, &accounts), Vec::<String>::new());
        assert_eq!(hooked(&places, &accounts), Vec::<&str>::new());
        assert!(!places.script().exists() && !places.own().exists());
        let kept = fs::read_to_string(places.claude_dir().join("settings.json")).expect("settings");
        assert!(kept.contains("\"mine\""), "{kept}");
        let _ = fs::remove_dir_all(&root);
    }
}
