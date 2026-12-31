// The servers that plugins add are kept apart from the user's own, with their switches, as in Orca
// (https://github.com/stablyai/orca), commit 219953a35:
//   src/main/plugins/contributions/plugin-mcp-server-sync.ts
//   src/main/mcp-servers/mcp-plugin-server-sync.ts
//   src/main/mcp-servers/mcp-plugin-server-mark.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The MCP servers of plugins. What a server is comes from the plugin as the user agreed to it; who gets it is kept
//! beside the settings, never in them, and stays while the plugin is off.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bot_tools::{self, Values};
use crate::mcp::McpServer;
use crate::plugins::{self, PluginServer};

const STATE: &str = ".orcxide/plugin-servers.json";

/// Which plugin added a server, under which of its names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub plugin: String,
    pub server: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    plugin: String,
    server: String,
    /// The name it has among all servers.
    name: String,
    agents: Vec<String>,
    directories: Vec<PathBuf>,
    except_directories: Vec<PathBuf>,
    only_directories: bool,
    off: bool,
}

/// Where the variables and sign-ins of the servers of plugins are kept: apart from those of the user's servers,
/// which can have the same names.
pub fn home(mcp_home: &Path) -> PathBuf {
    mcp_home.join("plugins")
}

fn records(mcp_home: &Path) -> Vec<Record> {
    fs::read_to_string(mcp_home.join(STATE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write(mcp_home: &Path, records: &[Record]) -> Result<(), String> {
    let file = mcp_home.join(STATE);
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let text = serde_json::to_string_pretty(records).map_err(|error| error.to_string())?;
    fs::write(&file, text).map_err(failed)
}

/// `name`, or the first of `name-2`, `name-3`, ... that is not taken.
fn free(name: &str, taken: &BTreeSet<&str>) -> String {
    let numbered = (2..).map(|number| format!("{name}-{number}"));
    let mut names = std::iter::once(name.to_owned()).chain(numbered);
    names
        .find(|name| !taken.contains(name.as_str()))
        .unwrap_or_else(|| name.to_owned())
}

/// Every server of an enabled plugin, with its record: a name that none of `own` has, and its switches.
fn resolve(mcp_home: &Path, own: &[McpServer]) -> Vec<(Record, PluginServer)> {
    let Some(plugins) = mcp_home.parent().map(|config| config.join("plugins")) else {
        return Vec::new();
    };
    let declared = plugins::agreed_servers(&plugins);
    let mut records = records(mcp_home);
    let mut all = Vec::new();
    for (plugin, server) in declared {
        let at = records
            .iter()
            .position(|r| r.plugin == plugin && r.server == server.name);
        let mut record = at.map_or_else(
            || Record {
                plugin,
                server: server.name.clone(),
                ..Record::default()
            },
            |at| records[at].clone(),
        );
        let taken: BTreeSet<&str> = own
            .iter()
            .map(|server| server.name.as_str())
            .chain(
                records
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| Some(*other) != at)
                    .map(|(_, record)| record.name.as_str()),
            )
            .collect();
        if record.name.is_empty() || taken.contains(record.name.as_str()) {
            record.name = free(&server.name, &taken);
        }
        match at {
            Some(at) => records[at] = record.clone(),
            None => records.push(record.clone()),
        }
        all.push((record, server));
    }
    all
}

fn served(record: &Record, server: &PluginServer) -> McpServer {
    McpServer {
        name: record.name.clone(),
        command: server.command.clone(),
        args: server.args.clone(),
        url: server.url.clone(),
        agents: record.agents.clone(),
        directories: record.directories.clone(),
        except_directories: record.except_directories.clone(),
        only_directories: record.only_directories,
        off: record.off,
        plugin: Some(Mark {
            plugin: record.plugin.clone(),
            server: record.server.clone(),
        }),
        ..McpServer::default()
    }
}

/// The servers of the enabled plugins, beside the user's `own`. Nothing is written.
pub fn servers(mcp_home: &Path, own: &[McpServer]) -> Vec<McpServer> {
    let all = resolve(mcp_home, own);
    all.iter().map(|(r, server)| served(r, server)).collect()
}

/// Keep the name and the switches of `server`, which a plugin added.
pub fn keep(mcp_home: &Path, server: &McpServer) -> Result<(), String> {
    let Some(mark) = &server.plugin else {
        return Ok(());
    };
    let record = Record {
        plugin: mark.plugin.clone(),
        server: mark.server.clone(),
        name: server.name.clone(),
        agents: server.agents.clone(),
        directories: server.directories.clone(),
        except_directories: server.except_directories.clone(),
        only_directories: server.only_directories,
        off: server.off,
    };
    let mut records = records(mcp_home);
    let had = records
        .iter_mut()
        .find(|r| r.plugin == record.plugin && r.server == record.server);
    match had {
        Some(had) if *had == record => return Ok(()),
        Some(had) => *had = record,
        None => records.push(record),
    }
    write(mcp_home, &records)
}

/// Make ready what an agent is started with: the names are kept, the variables of a plugin's servers are put where
/// `orcxide bot tools serve` reads them, and nothing that was kept for another destination stays.
pub fn sync(mcp_home: &Path, own: &[McpServer]) -> Result<Vec<McpServer>, String> {
    let all = resolve(mcp_home, own);
    let kept_in = home(mcp_home);
    let mut servers = Vec::new();
    for (record, declared) in all {
        let server = served(&record, &declared);
        keep(mcp_home, &server)?;
        let stored = bot_tools::read(&kept_in)?;
        let stored = stored.into_iter().find(|one| one.name == server.name);
        let same = stored.as_ref().is_some_and(|one| {
            (&one.command, &one.args, &one.url) == (&server.command, &server.args, &server.url)
        });
        // Headers of a server at a URL are not the plugin's to say, and none can be given to one of a plugin.
        let values: Values = declared.env;
        let changed =
            stored.is_some() && (!same || bot_tools::values(&kept_in, &server.name)? != values);
        if changed {
            bot_tools::remove(&kept_in, &server.name)?;
        }
        if !values.is_empty() && (stored.is_none() || changed) {
            bot_tools::add_all(&kept_in, vec![(server.clone(), true, values)], &[])?;
        }
        servers.push(server);
    }
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_adds_its_servers_once_agreed_to_and_the_switches_stay() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpplugin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (mcp, directory) = (root.join("mcp"), root.join("plugins"));
        let file = directory.join("acme/plugin.toml");
        fs::create_dir_all(directory.join("acme")).expect("directory");
        let text = "[[mcp_servers]]\nname = \"web\"\nurl = \"https://host.invalid/mcp\"\n\
                    [[mcp_servers]]\nname = \"local\"\ncommand = \"serve\"\nenv = { MODE = \"a\" }\n";
        fs::write(&file, text).expect("write");
        assert_eq!(servers(&mcp, &[]), []);
        plugins::agree(&directory, "acme", Some(text)).expect("agree");

        // A name of the user's is left to the user's.
        let own = McpServer {
            name: "web".to_owned(),
            ..McpServer::default()
        };
        let added = sync(&mcp, std::slice::from_ref(&own)).expect("synced");
        let names: Vec<&str> = added.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["web-2", "local"]);
        assert_eq!(
            bot_tools::values(&home(&mcp), "local").expect("read")["MODE"],
            "a"
        );

        let mut off = added[0].clone();
        off.off = true;
        keep(&mcp, &off).expect("kept");
        assert_eq!(servers(&mcp, &[])[0], off);

        // A changed plugin keeps giving what was agreed to; one that is turned off gives nothing.
        fs::write(&file, text.replace("\"serve\"", "\"other\"")).expect("write");
        assert_eq!(servers(&mcp, &[])[1].command.as_deref(), Some("serve"));
        plugins::agree(&directory, "acme", None).expect("off");
        assert_eq!(sync(&mcp, &[]).expect("synced"), []);
        // Agreed to as it is now: the switches are as they were left, and the old values are not handed on.
        let changed = text
            .replace("\"serve\"", "\"other\"")
            .replace("env = { MODE = \"a\" }", "");
        fs::write(&file, &changed).expect("write");
        plugins::agree(&directory, "acme", Some(&changed)).expect("agree");
        let added = sync(&mcp, &[]).expect("synced");
        assert!(added[0].off && added[0].name == "web-2", "{added:?}");
        assert_eq!(added[1].command.as_deref(), Some("other"));
        assert_eq!(bot_tools::read(&home(&mcp)).expect("read"), []);
        fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn what_a_plugin_says_of_a_server_is_checked() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpbad-{}", std::process::id()));
        fs::create_dir_all(root.join("bad")).expect("directory");
        for bad in [
            "name = \"a b\"\nurl = \"https://h.invalid\"",
            "name = \"a\"",
            "name = \"a\"\nurl = \"https://u:p@h.invalid\"",
            "name = \"a\"\nurl = \"https://h.invalid\"\nargs = [\"x\"]",
            "name = \"a\"\ncommand = \"x \"",
            "name = \"a\"\ncommand = \"x\"\nenv = { \"1A\" = \"v\" }",
            "name = \"a\"\nurl = \"https://h.invalid\"\nheaders = { A = \"v\" }",
        ] {
            let text = format!("[[mcp_servers]]\n{bad}\n");
            fs::write(root.join("bad/plugin.toml"), text).expect("write");
            let (read, problems) = plugins::list(&root);
            assert!(read.is_empty() && problems.len() == 1, "{bad}");
        }
        fs::remove_dir_all(&root).expect("remove");
    }
}
