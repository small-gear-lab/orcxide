//! `orcxide agent-context`: every command of this program's registry, for an agent to read.
//!
//! The command and the shape of what it prints follow Orca (<https://github.com/stablyai/orca>) at commit
//! 9e2ada721b08: `src/cli/discovery/agent-context.ts`, `src/cli/discovery/agent-context-handlers.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::{Reply, SPEC, Spec, specs};

pub const SPECS: &[Spec] = &[Spec {
    path: "agent-context",
    summary: "Print the schema of the commands, for agents to discover them",
    usage: "agent-context [--json]",
    notes: &[
        "Reads nothing and needs no window. It lists the commands that take flags as Orca's do; `orcxide --help` has the others.",
    ],
    run: |_| Ok(context()),
    ..SPEC
}];

fn words(text: &str) -> Vec<&str> {
    text.split(' ').filter(|word| !word.is_empty()).collect()
}

fn command(spec: &Spec) -> Value {
    let mut flags = words(spec.flags);
    flags.extend(["help", "json"]);
    let mut command = json!({
        "command": spec.path,
        "path": words(spec.path),
        "aliases": spec.aliases.iter().map(|alias| words(alias)).collect::<Vec<_>>(),
        "argumentMode": "parsed",
        "summary": spec.summary,
        "usage": format!("orcxide {}", spec.usage),
        "flags": flags,
        "positionalArgs": spec.positional.iter().map(|name| name.trim_end_matches("...")).collect::<Vec<_>>(),
        "examples": spec.examples,
        "notes": spec.notes,
    });
    if spec.positional.iter().any(|name| name.ends_with("...")) {
        command["variadicPositional"] = json!(true);
    }
    command
}

fn context() -> Reply {
    let mut commands: Vec<&Spec> = specs().collect();
    commands.sort_by_key(|spec| spec.path);
    let count = commands.len();
    Reply {
        result: json!({
            "schemaVersion": 1,
            "commandCount": count,
            "commands": commands.into_iter().map(command).collect::<Vec<_>>(),
        }),
        text: format!(
            "{count} commands (schema v1).\nRun `orcxide agent-context --json` for the full machine-readable command schema."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_of_the_registry_is_told_once() {
        let reply = context();
        let commands = reply.result["commands"].as_array().expect("commands");
        assert_eq!(commands.len(), specs().count());
        let names: std::collections::BTreeSet<&str> = commands
            .iter()
            .map(|command| command["command"].as_str().expect("name"))
            .collect();
        assert_eq!(names.len(), commands.len(), "a command is there twice");
        for wanted in ["agent-context", "agent send", "automations remove"] {
            assert!(names.contains(wanted), "{wanted}");
        }
    }
}
