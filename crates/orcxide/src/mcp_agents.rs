// Which files of an agent hold its MCP servers, and how an entry of one is read, follow Orca
// (https://github.com/stablyai/orca), commit a89d54042:
//   src/main/mcp-servers/agent-configs/agent-mcp-config-locations.ts
//   src/main/mcp-servers/agent-configs/agent-mcp-config-read.ts
//   src/shared/mcp/agent-mcp-config-entry.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "In your agents": the servers that the agents keep in their own files for the user, one row for each name and
//! definition. Files of repositories are shared, and are listed with the project instead.

use std::fs;
use std::path::{Path, PathBuf};

use orcxide_core::Roots;
use orcxide_core::without_comments;
use serde_json::{Map, Value};

use crate::bot_tools::{self, Values};
use crate::mcp::McpServer;

/// How one agent spells an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// The `mcpServers` of Claude Code, Cursor, Copilot, Droid, Amp and others.
    Json,
    Pi,
    Gemini,
    OpenCode1,
    OpenCode2,
    Codex,
    Grok,
}

/// Where one copy of a server stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub agent: &'static str,
    pub file: PathBuf,
    /// The keys down to the table of servers in the file.
    pub at: Vec<String>,
    /// The key of the entry there.
    pub key: String,
    /// The folder that alone the entry is for.
    pub project: Option<PathBuf>,
    /// The agent keeps it and does not start it.
    pub off: bool,
}

/// One server of the agents, with every place it stands in.
#[derive(Clone, PartialEq, Eq)]
pub struct Discovered {
    pub server: McpServer,
    /// The values of its variables or headers.
    pub values: Values,
    pub sources: Vec<Source>,
}

/// The values are secrets: they are never written out.
impl std::fmt::Debug for Discovered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discovered")
            .field("server", &self.server.name)
            .field("sources", &self.sources)
            .finish_non_exhaustive()
    }
}

impl Discovered {
    /// The agents that have it, in the order they are read.
    pub fn agents(&self) -> Vec<&'static str> {
        let mut agents: Vec<&'static str> = self.sources.iter().map(|s| s.agent).collect();
        agents.dedup();
        agents
    }

    /// The folders it is limited to; empty when one copy is for every workspace. The copies that are on decide,
    /// and all of them when every one is off.
    pub fn projects(&self) -> Vec<PathBuf> {
        let on: Vec<&Source> = self.sources.iter().filter(|s| !s.off).collect();
        let reach = if on.is_empty() {
            self.sources.iter().collect()
        } else {
            on
        };
        if reach.iter().any(|s| s.project.is_none()) {
            return Vec::new();
        }
        let mut all: Vec<PathBuf> = reach.iter().filter_map(|s| s.project.clone()).collect();
        all.sort();
        all.dedup();
        all
    }

    /// Whether every copy that `agent` has is switched off.
    pub fn off_for(&self, agent: &str) -> bool {
        let mut its = self.sources.iter().filter(|s| s.agent == agent).peekable();
        its.peek().is_some() && its.all(|s| s.off)
    }
}

/// The directories and variables that say where the files are.
pub struct Places<'a> {
    pub roots: &'a Roots,
    /// The `.claude.json` of Claude Code.
    pub claude_file: PathBuf,
    /// `$XDG_CONFIG_HOME`; `.config` of the home without one.
    pub config_home: Option<PathBuf>,
}

/// The directory of an agent, of which `roots` may name a folder inside.
fn above<'a>(directory: &'a Path, inside: &str) -> &'a Path {
    match directory.parent() {
        Some(parent) if directory.ends_with(inside) => parent,
        _ => directory,
    }
}

/// The files of the user that each agent keeps servers in, in the order rows name the agents.
fn files(places: &Places) -> Vec<(&'static str, PathBuf)> {
    let roots = places.roots;
    let gemini = above(&roots.gemini, "tmp");
    let home = gemini.parent().unwrap_or(gemini);
    let config = places.config_home.clone();
    let config = config.unwrap_or_else(|| home.join(".config"));
    vec![
        ("claude", places.claude_file.clone()),
        ("codex", roots.codex.join("config.toml")),
        ("opencode", config.join("opencode/opencode.json")),
        ("opencode", config.join("opencode/opencode.jsonc")),
        ("gemini", gemini.join("settings.json")),
        (
            "copilot",
            above(&roots.copilot, "session-state").join("mcp-config.json"),
        ),
        ("pi", above(&roots.pi, "sessions").join("mcp.json")),
        ("grok", roots.grok.join("config.toml")),
        ("cursor", roots.cursor.join("mcp.json")),
        ("droid", roots.droid.join("mcp.json")),
        ("amp", config.join("amp/settings.json")),
        ("antigravity", home.join(".gemini/config/mcp_config.json")),
        ("muse", config.join("muse/settings.json")),
        ("zcode", home.join(".zcode/cli/setting.json")),
        ("zcode", home.join(".zcode/cli/config.json")),
    ]
}

/// The whole of a file, whichever of TOML and JSON with comments it is.
fn parsed(file: &Path) -> Option<Value> {
    let text = fs::read_to_string(file).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    if file.extension().is_some_and(|e| e == "toml") {
        toml::from_str(text).ok()
    } else {
        serde_json::from_str(&without_comments(text)?).ok()
    }
}

/// The names of a list of words.
fn names(value: Option<&Value>) -> Vec<String> {
    let list = value.and_then(Value::as_array).into_iter().flatten();
    list.filter_map(|v| v.as_str().map(str::to_owned)).collect()
}

/// A table of servers in one file.
struct Block {
    at: Vec<String>,
    dialect: Dialect,
    project: Option<PathBuf>,
    /// Names that the agent keeps switched off.
    off: Vec<String>,
    /// Names with limits on their tools that are kept beside the entry: they stay with the agent.
    restricted: Vec<String>,
}

fn blocks(agent: &str, whole: &Value) -> Vec<Block> {
    let block = |at: &[&str], dialect: Dialect| Block {
        at: at.iter().map(|&key| key.to_owned()).collect(),
        dialect,
        project: None,
        off: Vec::new(),
        restricted: Vec::new(),
    };
    match agent {
        "claude" => {
            let projects = whole["projects"].as_object().into_iter().flatten();
            let projects = projects.map(|(path, project)| Block {
                project: Some(PathBuf::from(path)),
                off: names(project.get("disabledMcpServers")),
                ..block(&["projects", path, "mcpServers"], Dialect::Json)
            });
            std::iter::once(block(&["mcpServers"], Dialect::Json))
                .chain(projects)
                .collect()
        }
        "codex" => vec![block(&["mcp_servers"], Dialect::Codex)],
        "grok" => vec![Block {
            off: names(whole.get("disabled_mcp_servers")),
            restricted: whole["disabled_mcp_tools"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, _)| name.clone())
                .collect(),
            ..block(&["mcp_servers"], Dialect::Grok)
        }],
        "gemini" => vec![block(&["mcpServers"], Dialect::Gemini)],
        "opencode" => {
            // 2.x nests the servers under `mcp.servers`; a 1.x server named "servers" has a `type`.
            let nested = &whole["mcp"]["servers"];
            if nested.is_object() && !nested["type"].is_string() {
                vec![block(&["mcp", "servers"], Dialect::OpenCode2)]
            } else {
                vec![block(&["mcp"], Dialect::OpenCode1)]
            }
        }
        "amp" => vec![block(&["amp.mcpServers"], Dialect::Json)],
        "zcode" => vec![block(&["mcp", "servers"], Dialect::Json)],
        "pi" => vec![block(&["mcpServers"], Dialect::Pi)],
        _ => vec![block(&["mcpServers"], Dialect::Json)],
    }
}

/// A table of words; `None` when a value is no word.
fn words(value: Option<&Value>) -> Option<Values> {
    let Some(value) = value else {
        return Some(Values::new());
    };
    value
        .as_object()?
        .iter()
        .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .collect()
}

fn list(value: Option<&Value>) -> Option<Vec<String>> {
    let Some(value) = value else {
        return Some(Vec::new());
    };
    value
        .as_array()?
        .iter()
        .map(|word| word.as_str().map(str::to_owned))
        .collect()
}

/// The keys that an entry may have: those that are read, and those that change nothing that matters. Anything else
/// (filters of tools, OAuth clients, token files, working directories) changes what the server does, so the entry
/// stays with its agent.
const fn keys(dialect: Dialect) -> &'static [&'static str] {
    const JSON: &[&str] = &[
        "command",
        "args",
        "env",
        "url",
        "httpUrl",
        "serverUrl",
        "headers",
        "type",
        "transport",
        "enabled",
        "disabled",
        "timeout",
        "description",
    ];
    match dialect {
        Dialect::Json | Dialect::Pi => JSON,
        Dialect::Gemini => &[
            "command",
            "args",
            "env",
            "url",
            "httpUrl",
            "headers",
            "type",
            "timeout",
            "description",
            "trust",
        ],
        Dialect::OpenCode1 => &[
            "command",
            "environment",
            "url",
            "headers",
            "type",
            "enabled",
            "timeout",
        ],
        Dialect::OpenCode2 => &[
            "command",
            "environment",
            "url",
            "headers",
            "type",
            "disabled",
            "timeout",
        ],
        Dialect::Codex => &[
            "command",
            "args",
            "env",
            // orcxide passes such variables of the environment on itself.
            "env_vars",
            "url",
            "http_headers",
            "enabled",
            "startup_timeout_sec",
            "startup_timeout_ms",
            "tool_timeout_sec",
        ],
        Dialect::Grok => &[
            "command",
            "args",
            "env",
            "url",
            "headers",
            "type",
            "enabled",
            "startup_timeout_sec",
            "tool_timeout_sec",
            "tool_timeouts",
        ],
    }
}

/// What an agent would fill in from its environment or a command when it starts.
fn substituted(value: &str, dialect: Dialect) -> bool {
    let shell_name = |c: char| c.is_ascii_alphabetic() || c == '_';
    value.contains("${")
        || value.contains("{env:")
        || value.contains("{file:")
        || (dialect == Dialect::Gemini
            && value
                .split('$')
                .skip(1)
                .any(|after| after.starts_with(shell_name)))
        || (dialect == Dialect::Pi && value.starts_with('!'))
}

/// The server of an entry, with the values it holds; `None` when it cannot be run exactly as its agent does.
pub fn read_entry(name: &str, entry: &Value, dialect: Dialect) -> Option<(McpServer, Values)> {
    let entry: &Map<String, Value> = entry.as_object()?;
    let every_tool = |value: &Value| {
        value
            .as_array()
            .is_some_and(|l| l.len() == 1 && l[0] == "*")
    };
    let carried = entry.iter().all(|(key, value)| {
        keys(dialect).contains(&key.as_str()) || (key == "tools" && every_tool(value))
    });
    if !carried {
        return None;
    }
    let text = |key: &str| entry.get(key).and_then(Value::as_str);
    let kind = entry.get("type").or_else(|| entry.get("transport"));
    let kind = match kind {
        Some(kind) => Some(kind.as_str()?),
        None => None,
    };
    let http = kind.is_none_or(|k| k == "http" || k == "streamable-http");
    let stdio = kind.is_none_or(|k| k == "stdio" || k == "local");
    let remote = |url: Option<&str>, headers: &str| {
        Some((
            None,
            Some(url?.to_owned()),
            Vec::new(),
            words(entry.get(headers))?,
        ))
    };
    let (command, url, args, values) = match dialect {
        Dialect::OpenCode1 | Dialect::OpenCode2 => match kind {
            Some("remote") => remote(text("url"), "headers")?,
            Some("local") => {
                let mut command = list(entry.get("command"))?.into_iter();
                let program = command.next()?;
                let values = words(entry.get("environment"))?;
                (Some(program), None, command.collect(), values)
            }
            _ => return None,
        },
        _ if entry.get("command").is_some() => {
            if !stdio {
                return None;
            }
            let command = text("command")?.to_owned();
            let args = list(entry.get("args"))?;
            (Some(command), None, args, words(entry.get("env"))?)
        }
        Dialect::Codex if http => remote(text("url"), "http_headers")?,
        Dialect::Grok if http => remote(text("url"), "headers")?,
        Dialect::Codex | Dialect::Grok => return None,
        _ if entry.get("httpUrl").is_some() => {
            let typed_elsewhere = dialect != Dialect::Gemini
                && kind.is_some()
                && (entry.get("url").or_else(|| entry.get("serverUrl"))).is_some();
            if !http || typed_elsewhere {
                return None;
            }
            remote(text("httpUrl"), "headers")?
        }
        // Gemini reads a bare `url` as SSE.
        Dialect::Gemini if kind != Some("http") => return None,
        _ if http => remote(text("url").or_else(|| text("serverUrl")), "headers")?,
        _ => return None,
    };
    let mut env_vars = list(entry.get("env_vars"))?;
    let substituting = command
        .iter()
        .chain(url.iter())
        .chain(args.iter())
        .chain(values.values())
        .any(|value| substituted(value, dialect));
    if substituting {
        return None;
    }
    if command.is_some() {
        env_vars.extend(values.keys().cloned());
        env_vars.sort();
        env_vars.dedup();
    } else if !values.keys().all(|name| bot_tools::header_name(name)) {
        return None;
    }
    if url
        .as_deref()
        .is_some_and(|url| !url.starts_with("https://") && !url.starts_with("http://"))
    {
        return None;
    }
    let server = McpServer {
        name: plain_name(name, command.as_deref(), &args),
        command,
        args,
        url,
        env_vars,
        ..McpServer::default()
    };
    server.check().ok()?;
    Some((server, values))
}

/// The names of agents allow more than those of orcxide.
fn plain_name(key: &str, command: Option<&str>, args: &[String]) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let cleaned: String = key
        .chars()
        .map(|c| if plain(c) { c } else { '-' })
        .take(64)
        .collect();
    let cleaned = cleaned.trim_matches('-');
    if cleaned.is_empty() {
        command.map_or_else(
            || "server".to_owned(),
            |command| bot_tools::name_of_command(command, args),
        )
    } else {
        cleaned.to_owned()
    }
}

/// Every server of the files of the user, the same one of several agents as one.
pub fn discover(places: &Places) -> Vec<Discovered> {
    let mut all: Vec<(String, Discovered)> = Vec::new();
    for (agent, file) in files(places) {
        let Some(whole) = parsed(&file) else {
            continue;
        };
        for block in blocks(agent, &whole) {
            let table = block.at.iter().try_fold(&whole, |v, key| v.get(key));
            for (key, entry) in table.and_then(Value::as_object).into_iter().flatten() {
                if block.restricted.contains(key) {
                    continue;
                }
                let Some((server, values)) = read_entry(key, entry, block.dialect) else {
                    continue;
                };
                let source = Source {
                    agent,
                    file: file.clone(),
                    at: block.at.clone(),
                    key: key.clone(),
                    project: block.project.clone(),
                    off: entry["enabled"] == false
                        || entry["disabled"] == true
                        || block.off.contains(key),
                };
                let same = all.iter_mut().find(|(name, one)| {
                    name == key
                        && (&one.server.command, &one.server.args, &one.server.url)
                            == (&server.command, &server.args, &server.url)
                        && one.server.env_vars == server.env_vars
                        && one.values == values
                });
                if let Some((_, one)) = same {
                    one.sources.push(source);
                } else {
                    let sources = vec![source];
                    all.push((
                        key.clone(),
                        Discovered {
                            server,
                            values,
                            sources,
                        },
                    ));
                }
            }
        }
    }
    all.into_iter().map(|(_, found)| found).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_of_every_agent_are_one_row_for_each_definition() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpagents-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let file = root.join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("directory");
            fs::write(file, text).expect("written");
        };
        write(
            ".claude.json",
            r#"{"mcpServers":{"web":{"type":"http","url":"https://h/mcp"}},
                "projects":{"/work/a":{"mcpServers":{"my.tool":{"command":"run","env":{"K":"secret"}}},
                    "disabledMcpServers":["my.tool"]}}}"#,
        );
        write(
            "codex/config.toml",
            "[mcp_servers.web]\nurl = \"https://h/mcp\"\n[mcp_servers.filtered]\ncommand = \"x\"\n\
             enabled_tools = [\"a\"]\n",
        );
        write(
            ".config/opencode/opencode.jsonc",
            "// mine\n{\"mcp\":{\"oc\":{\"type\":\"local\",\"command\":[\"serve\",\"-x\"],},}}",
        );
        write(
            "gemini/settings.json",
            r#"{"mcpServers":{"sse":{"url":"https://h/sse"},"var":{"command":"run","args":["$HOME"]},
                "g":{"httpUrl":"https://g/mcp","headers":{"A":"b"}}}}"#,
        );
        let roots = Roots::under(&root);
        let places = Places {
            roots: &roots,
            claude_file: root.join(".claude.json"),
            config_home: None,
        };
        let found = discover(&places);
        let rows: Vec<(&str, Vec<&str>)> = found
            .iter()
            .map(|f| (f.server.name.as_str(), f.agents()))
            .collect();
        assert_eq!(
            rows,
            [
                ("web", vec!["claude", "codex"]),
                ("my-tool", vec!["claude"]),
                ("oc", vec!["opencode"]),
                ("g", vec!["gemini"]),
            ]
        );
        assert_eq!(found[1].sources[0].key, "my.tool");
        assert_eq!(found[1].projects(), [PathBuf::from("/work/a")]);
        assert!(found[1].off_for("claude") && !found[0].off_for("claude"));
        assert!(!format!("{found:?}").contains("secret"));
        assert_eq!(found[2].server.args, ["-x"]);
        assert_eq!(found[3].values["A"], "b");
        let _ = fs::remove_dir_all(&root);
    }
}
