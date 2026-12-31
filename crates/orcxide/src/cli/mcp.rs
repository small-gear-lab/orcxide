//! `orcxide mcp ...`.

use std::io::Write;
use std::path::{Path, PathBuf};

use orcxide_core::Roots;
use serde_json::{Value, json};

use super::usage;
use crate::config::Config;
use crate::mcp::{McpServer, configured, without_secrets};

#[derive(serde::Serialize)]
struct Agents {
    agents: Table,
}

#[derive(serde::Serialize)]
struct Table {
    mcp_servers: Vec<crate::mcp::McpServer>,
}

/// What the server is reached at, without the secrets of an address.
fn at(server: &McpServer) -> Option<String> {
    let reached = server.url.as_deref().map(without_secrets);
    reached.or_else(|| server.command.clone())
}

/// One server as `--json` lists it, with the fields of Orca's `mcp list` for those of the settings.
fn row(source: &str, server: &McpServer) -> Value {
    let transport = if server.url.is_some() {
        "http"
    } else {
        "stdio"
    };
    let mut row = json!({"source": source, "id": server.name, "name": server.name,
        "transport": transport, "at": at(server)});
    if let Some(mark) = &server.plugin {
        row["plugin"] = json!({"key": mark.plugin, "name": mark.plugin});
    }
    if source == "orcxide" || source == "plugin" {
        let off: Vec<&str> = ["claude", "codex"]
            .into_iter()
            .filter(|agent| {
                server.off
                    || !(server.agents.is_empty() || server.agents.iter().any(|a| a == agent))
            })
            .collect();
        row["agentsOff"] = json!(off);
        row["sharedProcess"] = json!(server.shared_process);
        row["enabledForNewWorkspaces"] = json!(server.takes_later());
        row["enabledWorkspaceCount"] = json!(server.directories.len());
        row["disabledWorkspaceCount"] = json!(server.except_directories.len());
    }
    row
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let roots = Roots::of_user().ok_or("there is no home directory")?;
    // With a configuration directory of its own, Claude Code keeps the file in it.
    let claude_file = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or("there is no home directory")?
        .join(".claude.json");
    let found = configured(&roots, &claude_file, here);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            let handed = Config::load()?.agents.mcp_servers;
            let all = handed
                .iter()
                .map(|s| {
                    let source = if s.plugin.is_some() {
                        "plugin"
                    } else {
                        "orcxide"
                    };
                    (source, s)
                })
                .chain(found.iter().map(|f| (f.source, &f.server)));
            if as_json {
                let list: Vec<_> = all.map(|(source, server)| row(source, server)).collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            for (source, server) in all {
                let at = at(server);
                writeln!(
                    out,
                    "{}\t{source}\t{}",
                    server.name,
                    at.as_deref().unwrap_or("-")
                )
                .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        // Printed for the user to read and paste: the configuration is theirs to write.
        ["import", name] => {
            let server = found
                .into_iter()
                .find(|f| f.server.name == name)
                .ok_or_else(|| format!("no agent has a server {name:?}"))?
                .server;
            let table = Agents {
                agents: Table {
                    mcp_servers: vec![server],
                },
            };
            let text = toml::to_string(&table).map_err(|error| error.to_string())?;
            write!(
                out,
                "# Add to the configuration of orcxide. Look for secrets in `args` and `url` first.\n{text}"
            )
            .map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_of_the_settings_says_which_agents_and_workspaces_it_is_off_for() {
        let server = McpServer {
            name: "web".to_owned(),
            url: Some("https://user:secret@host/mcp".to_owned()),
            agents: vec!["claude".to_owned()],
            except_directories: vec!["/work/a".into()],
            ..McpServer::default()
        };
        let said = row("orcxide", &server);
        assert_eq!(said["transport"], "http");
        assert_eq!(said["agentsOff"], json!(["codex"]));
        assert_eq!(said["disabledWorkspaceCount"], 1);
        assert!(!said.to_string().contains("secret"), "{said}");
    }
}
