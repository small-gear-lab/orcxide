//! `orcxide mcp ...`.

use std::io::Write;
use std::path::{Path, PathBuf};

use orcxide_core::Roots;
use serde_json::json;

use super::usage;
use crate::config::Config;
use crate::mcp::{configured, without_secrets};

#[derive(serde::Serialize)]
struct Agents {
    agents: Table,
}

#[derive(serde::Serialize)]
struct Table {
    mcp_servers: Vec<crate::mcp::McpServer>,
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
            let all: Vec<_> = handed
                .iter()
                .map(|s| ("orcxide", s))
                .chain(found.iter().map(|f| (f.source, &f.server)))
                .map(|(source, s)| {
                    let reached = s.url.as_deref().map(without_secrets);
                    (
                        source,
                        s.name.clone(),
                        reached.or_else(|| s.command.clone()),
                    )
                })
                .collect();
            if as_json {
                let list: Vec<_> = all
                    .iter()
                    .map(|(source, name, at)| json!({"source": source, "name": name, "at": at}))
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            all.iter()
                .try_for_each(|(source, name, at)| {
                    writeln!(out, "{name}\t{source}\t{}", at.as_deref().unwrap_or("-"))
                })
                .map_err(|error| error.to_string())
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
