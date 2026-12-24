//! MCP servers: those the agents have configured, and those orcxide hands to the agents it starts.
//!
//! The files of the agents are only read. Values of variables and headers are never taken from them, as they can
//! be secrets.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::i18n::tr;
use orcxide_core::Roots;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A server of the configuration of orcxide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServer {
    pub name: String,
    /// The program of a server that is started; absent for one that is reached at `url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Names of variables of the environment that the server gets; their values stay in the environment.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env_vars: Vec<String>,
    /// The agents that get it, `claude` or `codex`; both when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// The workspaces that get it, with all that is under them; every one when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub directories: Vec<PathBuf>,
}

impl McpServer {
    /// What is wrong with it, if anything.
    pub fn check(&self) -> Result<(), String> {
        let named = !self.name.is_empty()
            && self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !named {
            return Err(format!(
                "{:?}: the name of an MCP server is letters, digits, `-` and `_`",
                self.name
            ));
        }
        if self.command.is_some() == self.url.is_some() {
            return Err(format!("{}: give either `command` or `url`", self.name));
        }
        if let Some(agent) = self
            .agents
            .iter()
            .find(|a| !["claude", "codex"].contains(&a.as_str()))
        {
            return Err(format!("{}: {agent:?} cannot be given servers", self.name));
        }
        if self.directories.iter().any(|d| !d.is_absolute()) {
            return Err(format!("{}: directories are absolute paths", self.name));
        }
        Ok(())
    }

    pub fn is_for(&self, agent: &str) -> bool {
        self.agents.is_empty() || self.agents.iter().any(|a| a == agent)
    }

    fn is_in(&self, directory: Option<&Path>) -> bool {
        self.directories.is_empty()
            || directory.is_some_and(|d| self.directories.iter().any(|one| d.starts_with(one)))
    }
}

/// The arguments that give `agent`, started in `directory`, the servers that are chosen for it.
pub fn arguments(agent: &str, servers: &[McpServer], directory: Option<&Path>) -> Vec<String> {
    let chosen = servers
        .iter()
        .filter(|s| s.is_for(agent) && s.is_in(directory));
    match agent {
        "claude" => {
            let all: serde_json::Map<String, Value> = chosen
                .map(|s| {
                    let server = s.url.as_ref().map_or_else(
                        || {
                            // Claude Code puts the value in where `${NAME}` stands.
                            let env: BTreeMap<&str, String> = s
                                .env_vars
                                .iter()
                                .map(|name| (name.as_str(), format!("${{{name}}}")))
                                .collect();
                            json!({"type": "stdio", "command": s.command, "args": s.args, "env": env})
                        },
                        |url| json!({"type": "http", "url": url}),
                    );
                    (s.name.clone(), server)
                })
                .collect();
            if all.is_empty() {
                return Vec::new();
            }
            vec![
                "--mcp-config".to_owned(),
                json!({ "mcpServers": all }).to_string(),
            ]
        }
        "codex" => chosen
            .flat_map(|s| {
                let text = |value: &str| toml::Value::String(value.to_owned()).to_string();
                let list = |values: &[String]| {
                    toml::Value::Array(values.iter().cloned().map(toml::Value::String).collect())
                        .to_string()
                };
                let mut set = Vec::new();
                if let Some(url) = &s.url {
                    set.push(("url", text(url)));
                }
                if let Some(command) = &s.command {
                    set.push(("command", text(command)));
                    set.push(("args", list(&s.args)));
                    set.push(("env_vars", list(&s.env_vars)));
                }
                set.into_iter().flat_map(|(key, value)| {
                    [
                        "-c".to_owned(),
                        format!("mcp_servers.{}.{key}={value}", s.name),
                    ]
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A server that an agent has configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The file it stands in, in a word: `claude`, `claude-project`, `project` or `codex`.
    pub source: &'static str,
    pub server: McpServer,
}

fn found(source: &'static str, servers: &Value, into: &mut Vec<Found>) {
    let Some(servers) = servers.as_object() else {
        return;
    };
    for (name, value) in servers {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        let names = |key: &str| -> Vec<String> {
            match &value[key] {
                Value::Object(map) => map.keys().cloned().collect(),
                Value::Array(list) => list
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            }
        };
        let mut env_vars = names("env");
        env_vars.extend(names("env_vars"));
        into.push(Found {
            source,
            server: McpServer {
                name: name.clone(),
                command: text("command"),
                args: names("args"),
                url: text("url"),
                env_vars,
                ..McpServer::default()
            },
        });
    }
}

fn read_json(file: &Path) -> Value {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// What the agents have configured, for the user and for the workspace at `directory`. `claude_file` is the
/// `.claude.json` of Claude Code.
pub fn configured(roots: &Roots, claude_file: &Path, directory: &Path) -> Vec<Found> {
    let mut all = Vec::new();
    let claude = read_json(claude_file);
    found("claude", &claude["mcpServers"], &mut all);
    let of_project = &claude["projects"][directory.to_string_lossy().as_ref()];
    found("claude-project", &of_project["mcpServers"], &mut all);
    found(
        "project",
        &read_json(&directory.join(".mcp.json"))["mcpServers"],
        &mut all,
    );
    let codex = fs::read_to_string(roots.codex.join("config.toml"))
        .ok()
        .and_then(|text| toml::from_str::<Value>(&text).ok())
        .unwrap_or_default();
    found("codex", &codex["mcp_servers"], &mut all);
    all
}

/// The words of a command line, as a shell would split them; an error for what only a shell could do with it.
fn words(line: &str) -> Result<Vec<String>, String> {
    let wrong = || tr("Check for unclosed quotes or unsupported shell operators.").to_owned();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = line.chars();
    while let Some(c) = characters.next() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some('"') | None, '\\') => {
                let next = characters.next().ok_or_else(wrong)?;
                // A line that goes on in the next one.
                if next != '\n' {
                    word.get_or_insert_default().push(next);
                }
            }
            (Some('"') | None, '`' | '$') | (None, '|' | '&' | ';' | '<' | '>' | '(' | ')') => {
                return Err(wrong());
            }
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(wrong());
    }
    words.extend(word);
    Ok(words)
}

/// A server from what was pasted: its URL, the command that starts it, or its entry of a configuration file. Of
/// variables only the names are taken. An entry under `mcpServers` brings its name.
pub fn pasted(text: &str) -> Result<McpServer, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(tr("Server URL, start command or config").to_owned());
    }
    if text.starts_with('{') {
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let entries = value.get("mcpServers").map_or_else(
            || {
                let mut one = serde_json::Map::new();
                one.insert(String::new(), value.clone());
                Value::Object(one)
            },
            Clone::clone,
        );
        let mut all = Vec::new();
        found("", &entries, &mut all);
        return match <[Found; 1]>::try_from(all) {
            Ok([one]) if one.server.command.is_some() != one.server.url.is_some() => Ok(one.server),
            _ => Err(tr("Paste one server, with a command or a URL").to_owned()),
        };
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        return Ok(McpServer {
            url: Some(text.to_owned()),
            ..McpServer::default()
        });
    }
    let mut words = words(text)?.into_iter().peekable();
    let mut env_vars = Vec::new();
    while let Some((name, _)) = words.peek().and_then(|word| word.split_once('=')) {
        env_vars.push(name.to_owned());
        words.next();
    }
    Ok(McpServer {
        command: Some(
            words
                .next()
                .ok_or_else(|| tr("Server URL, start command or config").to_owned())?,
        ),
        args: words.collect(),
        env_vars,
        ..McpServer::default()
    })
}

/// A URL without what can hold a secret.
pub fn without_secrets(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let host = host.rsplit('@').next().unwrap_or_default();
            format!("{scheme}://{host}{path}")
        }
        None => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> McpServer {
        McpServer {
            name: name.to_owned(),
            command: Some("serve".to_owned()),
            args: vec!["--port".to_owned()],
            env_vars: vec!["TOKEN".to_owned()],
            ..McpServer::default()
        }
    }

    #[test]
    fn an_agent_gets_the_servers_chosen_for_it_and_its_workspace() {
        let servers = [
            server("everywhere"),
            McpServer {
                agents: vec!["codex".to_owned()],
                ..server("codex-only")
            },
            McpServer {
                directories: vec!["/work/a".into()],
                ..server("in-a")
            },
        ];
        let claude = arguments("claude", &servers, Some(Path::new("/work/b")));
        assert_eq!(claude[0], "--mcp-config");
        let config: Value = serde_json::from_str(&claude[1]).expect("json");
        let given: Vec<_> = config["mcpServers"]
            .as_object()
            .expect("map")
            .keys()
            .collect();
        assert_eq!(given, ["everywhere"]);
        assert_eq!(
            config["mcpServers"]["everywhere"]["env"]["TOKEN"],
            "${TOKEN}"
        );

        let codex = arguments("codex", &servers, Some(Path::new("/work/a/sub")));
        assert!(codex.contains(&"mcp_servers.in-a.command=\"serve\"".to_owned()));
        assert!(codex.contains(&"mcp_servers.codex-only.env_vars=[\"TOKEN\"]".to_owned()));
        assert_eq!(arguments("gemini", &servers, None), Vec::<String>::new());
        assert_eq!(arguments("claude", &[], None), Vec::<String>::new());
    }

    #[test]
    fn configured_servers_are_read_without_their_secrets() {
        let root = std::env::temp_dir().join(format!("orcxide-mcp-{}", std::process::id()));
        fs::create_dir_all(root.join("codex")).expect("directories");
        let claude = root.join("claude.json");
        fs::write(&claude, r#"{"mcpServers":{"web":{"url":"https://me:pw@host/mcp?key=s","headers":{"A":"secret"}}}}"#)
            .expect("write");
        fs::write(
            root.join("codex/config.toml"),
            "[mcp_servers.tool]\ncommand = \"run\"\nenv = { KEY = \"secret\" }\n",
        )
        .expect("write");
        let roots = Roots::under(&root);
        let all = configured(&roots, &claude, &root);
        let names: Vec<_> = all
            .iter()
            .map(|f| (f.source, f.server.name.as_str()))
            .collect();
        assert_eq!(names, [("claude", "web"), ("codex", "tool")]);
        assert_eq!(all[1].server.env_vars, ["KEY"]);
        assert!(!format!("{all:?}").contains("secret"));
        assert_eq!(
            without_secrets(all[0].server.url.as_deref().expect("url")),
            "https://host/mcp"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_is_pasted_becomes_a_server() {
        let command =
            pasted("TOKEN=secret npx -y 'a server' \\\n --port \"1 2\"").expect("command");
        assert_eq!(command.command.as_deref(), Some("npx"));
        assert_eq!(command.args, ["-y", "a server", "--port", "1 2"]);
        assert_eq!(command.env_vars, ["TOKEN"]);
        assert!(!format!("{command:?}").contains("secret"));
        for wrong in ["a | b", "a 'b", "a $(b)", "a; b", "{}", "  "] {
            assert!(pasted(wrong).is_err(), "{wrong}");
        }
        assert_eq!(
            pasted("https://host/mcp").expect("url").url.as_deref(),
            Some("https://host/mcp")
        );
        let entry = pasted(r#"{"mcpServers":{"web":{"command":"run","env":{"K":"secret"}}}}"#)
            .expect("entry");
        assert_eq!((entry.name.as_str(), entry.env_vars.len()), ("web", 1));
    }

    #[test]
    fn a_server_needs_a_plain_name_and_one_way_to_reach_it() {
        assert!(server("ok_1").check().is_ok());
        assert!(server("a.b").check().is_err());
        let both = McpServer {
            url: Some("https://host".to_owned()),
            ..server("both")
        };
        assert!(both.check().is_err());
    }
}
