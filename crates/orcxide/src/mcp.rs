//! MCP servers: those the agents have configured, and those orcxide hands to the agents it starts.
//!
//! The files of the agents are only read. Values of variables and headers are never taken from them, as they can
//! be secrets.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::http::quoted;
use crate::i18n::tr;
use crate::mcp_bridge::Bridge;
use orcxide_core::Roots;
use rustix::process::{Pid, Signal, kill_process_group};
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
    /// The agents that get it. When empty, `claude` and `codex`: those that the servers of the settings can be given to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// The only repositories and folders that get it, each with its worktrees and all that is under it. When empty,
    /// every one gets it, those added later too, unless `only_directories` says otherwise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub directories: Vec<PathBuf>,
    /// Of every repository and folder, those that do not get it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub except_directories: Vec<PathBuf>,
    /// Only those of `directories`, even when there are none.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub only_directories: bool,
    /// Given to no agent, and kept.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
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
        let mut directories = self.directories.iter().chain(&self.except_directories);
        if directories.any(|d| !d.is_absolute()) {
            return Err(format!("{}: directories are absolute paths", self.name));
        }
        Ok(())
    }

    pub fn is_for(&self, agent: &str) -> bool {
        if self.off {
            false
        } else if self.agents.is_empty() {
            matches!(agent, "claude" | "codex")
        } else {
            self.agents.iter().any(|a| a == agent)
        }
    }

    pub fn is_in(&self, directory: Option<&Path>) -> bool {
        let within = |list: &[PathBuf]| {
            !list.is_empty()
                && directory.is_some_and(|directory| {
                    let repository = repository_of(directory);
                    list.iter()
                        .any(|one| directory.starts_with(one) || repository.as_ref() == Some(one))
                })
        };
        if self.takes_later() {
            !within(&self.except_directories)
        } else {
            within(&self.directories)
        }
    }

    // `isMcpWorkspaceOn` and what changes it follow Orca (https://github.com/stablyai/orca), commit a89d54042:
    // `mcp-server-workspace-choice.ts`. Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

    /// Whether a repository or folder that is added later gets it.
    pub const fn takes_later(&self) -> bool {
        self.directories.is_empty() && !self.only_directories
    }

    /// Whether the repository or folder at `place` is checked for it.
    pub fn takes(&self, place: &Path) -> bool {
        let has = |list: &[PathBuf]| list.iter().any(|one| one == place);
        has(&self.directories) || (self.takes_later() && !has(&self.except_directories))
    }

    /// Keep one way of writing a choice: what only repeats what is said of those added later is left out.
    fn choose(&mut self, later: bool, mut on: Vec<PathBuf>, mut off: Vec<PathBuf>) {
        on.dedup();
        off.dedup();
        self.only_directories = !later && on.is_empty();
        self.directories = if later { Vec::new() } else { on };
        self.except_directories = if later { off } else { Vec::new() };
    }

    /// `place` checked or not; every other one keeps what it had.
    pub fn with_place(&self, place: &Path, on: bool) -> Self {
        let other = |list: &[PathBuf]| -> Vec<PathBuf> {
            list.iter().filter(|one| *one != place).cloned().collect()
        };
        let (mut taking, mut leaving) = (other(&self.directories), other(&self.except_directories));
        if on {
            taking.push(place.to_owned());
        } else {
            leaving.push(place.to_owned());
        }
        let mut changed = self.clone();
        changed.choose(self.takes_later(), taking, leaving);
        changed
    }

    /// "Workspaces added later" turned on or off; the `known` ones keep their state.
    pub fn with_later(&self, known: &[PathBuf], later: bool) -> Self {
        // Those chosen that are not listed are kept.
        let (mut on, mut off): (Vec<PathBuf>, Vec<PathBuf>) =
            known.iter().cloned().partition(|place| self.takes(place));
        let unlisted = |list: &[PathBuf]| -> Vec<PathBuf> {
            list.iter()
                .filter(|one| !known.contains(one))
                .cloned()
                .collect()
        };
        on.extend(unlisted(&self.directories));
        off.extend(unlisted(&self.except_directories));
        let mut changed = self.clone();
        changed.choose(later, on, off);
        changed
    }
}

/// The primary checkout of the repository that `directory` is in, as its files say.
fn repository_of(directory: &Path) -> Option<PathBuf> {
    let checkout = directory.ancestors().find(|d| d.join(".git").exists())?;
    let git = checkout.join(".git");
    if git.is_dir() {
        return Some(checkout.to_owned());
    }
    // A linked worktree names its directory in the repository, which names the common one.
    let text = fs::read_to_string(git).ok()?;
    let own = checkout.join(text.strip_prefix("gitdir:")?.trim());
    let common = fs::read_to_string(own.join("commondir")).ok()?;
    let common = fs::canonicalize(own.join(common.trim())).ok()?;
    common.parent().map(Path::to_owned)
}

/// The arguments that give `agent`, started in `directory`, the servers that are chosen for it.
pub fn arguments(agent: &str, servers: &[McpServer], directory: Option<&Path>) -> Vec<String> {
    let chosen = servers
        .iter()
        .filter(|s| s.is_for(agent) && s.is_in(directory));
    match agent {
        "copilot" => crate::bot_tool_agents::copilot(chosen),
        "amp" => crate::bot_tool_agents::amp(chosen),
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
pub fn words(line: &str) -> Result<Vec<String>, String> {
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

/// What a check of the connection to a server found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    Connected,
    NeedsSignIn,
    /// The program of the server is not to be found.
    CommandNotFound,
    /// The program was started and did not answer as an MCP server does.
    CouldNotStart,
    Unreachable,
}

/// How long a server has to answer; one that fetches itself on its first start takes a while.
const ANSWERS_WITHIN: Duration = Duration::from_secs(30);

/// The first thing that a client says to an MCP server.
fn hello() -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "orcxide", "version": env!("CARGO_PKG_VERSION")}}})
    .to_string()
}

/// Whether `text` is the answer to [`hello`].
fn welcomes(text: &str) -> bool {
    let value: Value = serde_json::from_str(text.trim()).unwrap_or_default();
    value["id"] == 1 && value["result"].is_object()
}

struct Group(Child);

impl Drop for Group {
    /// The server and what it started.
    fn drop(&mut self) {
        if let Some(group) = i32::try_from(self.0.id()).ok().and_then(Pid::from_raw) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.0.wait();
    }
}

fn start(program: &str, args: &[String], directory: Option<&Path>) -> Result<Group, Connection> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    command
        .spawn()
        .map(Group)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Connection::CommandNotFound,
            _ => Connection::CouldNotStart,
        })
}

/// The second and third things that a client says, to be told the tools.
fn ask_tools() -> String {
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    format!("{initialized}\n{list}")
}

/// The names of the tools in the answer to `tools/list`; nothing when `text` is not that answer.
fn told_tools(text: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(text.trim()).ok()?;
    if value["id"] != 2 || value.get("method").is_some() {
        return None;
    }
    let tools = value["result"]["tools"].as_array();
    let named = |tool: &Value| tool["name"].as_str().map(str::to_owned);
    Some(tools.map_or_default(|tools| tools.iter().filter_map(named).collect()))
}

/// Start the program and say hello; with `tools`, ask for its tools too. A server that does not answer that has none.
fn greet_command(
    server: &McpServer,
    program: &str,
    directory: Option<&Path>,
    tools: bool,
) -> Result<Vec<String>, Connection> {
    let mut started = start(program, &server.args, directory)?;
    let (Some(mut input), Some(output)) = (started.0.stdin.take(), started.0.stdout.take()) else {
        return Err(Connection::CouldNotStart);
    };
    let (sender, answered) = channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let until = Instant::now() + ANSWERS_WITHIN;
    let next = || {
        let left = until.saturating_duration_since(Instant::now());
        answered.recv_timeout(left).ok()
    };
    if writeln!(input, "{}", hello()).is_err() {
        return Err(Connection::CouldNotStart);
    }
    loop {
        match next() {
            Some(line) if welcomes(&line) => break,
            Some(_) => {}
            None => return Err(Connection::CouldNotStart),
        }
    }
    if !tools || writeln!(input, "{}", ask_tools()).is_err() {
        return Ok(Vec::new());
    }
    while let Some(line) = next() {
        if let Some(tools) = told_tools(&line) {
            return Ok(tools);
        }
    }
    Ok(Vec::new())
}

/// What a bridge says, kept to be read.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Heard {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether the server answers as an MCP server does, and the names of its tools. It waits for the answers.
pub fn list_tools(
    server: &McpServer,
    headers: &[(String, String)],
    directory: Option<&Path>,
    curl: &[&str],
) -> Result<Vec<String>, Connection> {
    if let Some(program) = &server.command {
        return greet_command(server, program, directory, true);
    }
    let found = check_connection(server, headers, directory, curl);
    let (Connection::Connected, Some(url)) = (found, &server.url) else {
        return Err(found);
    };
    let heard = Heard::default();
    let bridge = Bridge::new(url.clone(), headers.to_vec(), None, curl, heard.clone());
    let said = format!("{}\n{}\n", hello(), ask_tools());
    bridge.serve(said.as_bytes());
    let text = String::from_utf8_lossy(&heard.0.lock().unwrap_or_else(PoisonError::into_inner))
        .into_owned();
    Ok(text.lines().find_map(told_tools).unwrap_or_default())
}

/// Ask the address over HTTP. The address is handed to `curl` on its input, as it can hold a key.
fn greet_address(url: &str, headers: &[(String, String)], curl: &[&str]) -> Connection {
    let Some((program, before)) = curl.split_first() else {
        return Connection::Unreachable;
    };
    let args: Vec<String> = before
        .iter()
        .copied()
        .chain(["-q", "--silent", "--globoff", "--max-time", "30"])
        .chain([
            "--proto",
            "=http,https",
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        .map(str::to_owned)
        .collect();
    let Ok(mut started) = start(program, &args, None) else {
        return Connection::Unreachable;
    };
    let config = format!(
        "url = \"{}\"\ndata = \"{}\"\nheader = \"Content-Type: application/json\"\n\
         header = \"Accept: application/json, text/event-stream\"\n",
        quoted(url),
        quoted(&hello())
    );
    let config = headers.iter().fold(config, |config, (name, value)| {
        let header = quoted(&format!("{name}: {value}"));
        format!("{config}header = \"{header}\"\n")
    });
    let sent = started
        .0
        .stdin
        .take()
        .map(|mut input| input.write_all(config.as_bytes()));
    let mut text = String::new();
    let read = started
        .0
        .stdout
        .take()
        .map(|mut out| out.read_to_string(&mut text));
    if !matches!((sent, read), (Some(Ok(())), Some(Ok(_)))) {
        return Connection::Unreachable;
    }
    let (body, code) = text.rsplit_once('\n').unwrap_or_default();
    // The answer is JSON, or the data of an event.
    let welcomed = welcomes(body)
        || body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .any(welcomes);
    match code {
        "401" | "403" => Connection::NeedsSignIn,
        _ if welcomed => Connection::Connected,
        _ => Connection::Unreachable,
    }
}

/// Start the server, or reach it with `headers`, and see whether it answers as an MCP server does. It waits for the
/// answer.
pub fn check_connection(
    server: &McpServer,
    headers: &[(String, String)],
    directory: Option<&Path>,
    curl: &[&str],
) -> Connection {
    match (&server.command, &server.url) {
        (Some(program), _) => greet_command(server, program, directory, false)
            .err()
            .unwrap_or(Connection::Connected),
        (None, Some(url)) => greet_address(url, headers, curl),
        (None, None) => Connection::Unreachable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_answers_is_connected() {
        let answer = r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}"#;
        let shell = |script: String| McpServer {
            command: Some("sh".to_owned()),
            args: vec!["-c".to_owned(), script],
            ..McpServer::default()
        };
        let checked = |server: &McpServer| check_connection(server, &[], None, &[]);
        let good = shell(format!(
            "read line; echo starting; echo '{answer}'; read more"
        ));
        assert_eq!(checked(&good), Connection::Connected);
        assert_eq!(
            checked(&shell("exit 1".to_owned())),
            Connection::CouldNotStart
        );
        let missing = McpServer {
            command: Some("/nowhere/server".to_owned()),
            ..McpServer::default()
        };
        assert_eq!(checked(&missing), Connection::CommandNotFound);
        // The tools are those that the server tells.
        let listed = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"search"}]}}"#;
        let tooled = shell(format!(
            "read line; echo '{answer}'; read initialized; read list; echo '{listed}'; read more"
        ));
        assert_eq!(
            list_tools(&tooled, &[], None, &[]),
            Ok(vec!["search".to_owned()])
        );
        // A stand-in for `curl`, which answers what it is told to.
        let remote = McpServer {
            url: Some("https://host.invalid/mcp".to_owned()),
            ..McpServer::default()
        };
        for (said, found) in [
            (format!("data: {answer}\n200"), Connection::Connected),
            ("\n401".to_owned(), Connection::NeedsSignIn),
            ("\n500".to_owned(), Connection::Unreachable),
        ] {
            let script = format!("cat >/dev/null; printf '%s' '{said}'");
            let curl = ["sh", "-c", script.as_str()];
            assert_eq!(check_connection(&remote, &[], None, &curl), found, "{said}");
        }
    }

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
    fn a_choice_of_repositories_holds_for_their_worktrees_and_for_those_added_later() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpwt-{}", std::process::id()));
        let repository = root.join("app");
        let own = repository.join(".git/worktrees/one");
        fs::create_dir_all(&own).expect("directories");
        fs::write(own.join("commondir"), "../..\n").expect("write");
        let worktree = root.join("one");
        fs::create_dir_all(&worktree).expect("directory");
        let link = format!("gitdir: {}\n", own.display());
        fs::write(worktree.join(".git"), link).expect("write");
        let repository = fs::canonicalize(&repository).expect("there");
        let worktree = fs::canonicalize(&worktree).expect("there");

        let other = Path::new("/work/other");
        let all = McpServer::default();
        let but = all.with_place(&repository, false);
        assert!(but.takes_later() && !but.takes(&repository));
        assert!(!but.is_in(Some(&worktree)) && but.is_in(Some(other)));
        let known = [repository.clone(), other.to_owned()];
        // Turned off for those to come, the others stay as they are.
        let only = but.with_later(&known, false);
        assert!(only.is_in(Some(other)) && !only.is_in(Some(Path::new("/work/new"))));
        let only = only.with_place(&repository, true).with_place(other, false);
        assert!(only.is_in(Some(&worktree)) && !only.is_in(Some(other)));
        let none = only.with_place(&repository, false);
        assert!(!none.takes_later() && !none.is_in(Some(&worktree)) && !none.is_in(None));
        assert_eq!(none.with_later(&known, true).except_directories, known);
        let _ = fs::remove_dir_all(&root);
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
