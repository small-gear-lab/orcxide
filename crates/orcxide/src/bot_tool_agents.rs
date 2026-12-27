// How a terminal agent other than Claude Code and Codex is given the tools of a bot for one run follows Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/main/mcp-servers/terminal/terminal-mcp-adapters.ts
//   src/main/mcp-servers/terminal/terminal-mcp-opencode-adapter.ts
//   src/main/mcp-servers/terminal/terminal-mcp-pi-adapter.ts
//   src/main/bots/tools/bot-tools-pi.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The servers of a bot as Copilot, Amp, `OpenCode` and Pi take them. No file of theirs is changed, and no value is
//! written here: a variable is named, in the way each agent reads one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

use crate::mcp::McpServer;

/// The agents that a bot's tools reach.
pub const AGENTS: [&str; 7] = [
    "claude",
    "codex",
    "copilot",
    "amp",
    "opencode",
    "opencode2",
    "pi",
];

/// The variable that the extension of Pi reads the servers of one run from.
pub const PI_VARIABLE: &str = "ORCXIDE_PI_MCP_SERVERS";

/// An extension of Pi that registers the servers of [`PI_VARIABLE`], for that run only. It takes the variable away,
/// so that what Pi runs does not have it, and keeps it for a reload. A Pi before 0.99 cannot register any.
const PI_EXTENSION: &str = "const KEPT = Symbol.for('orcxide.ORCXIDE_PI_MCP_SERVERS')
export default function (pi) {
  globalThis[KEPT] ??= process.env.ORCXIDE_PI_MCP_SERVERS
  delete process.env.ORCXIDE_PI_MCP_SERVERS
  const raw = globalThis[KEPT]
  if (!raw || typeof pi.registerMcpServer !== 'function') return
  for (const [name, config] of Object.entries(JSON.parse(raw))) {
    try {
      pi.registerMcpServer(name, config)
    } catch (error) {
      console.error(`orcxide could not add the tool ${name}:`, error)
    }
  }
}
";

/// The variables that a server gets, each named as `reference` writes it.
fn variables(server: &McpServer, reference: impl Fn(&str) -> String) -> Option<Value> {
    let named: Map<String, Value> = server
        .env_vars
        .iter()
        .map(|name| (name.clone(), Value::String(reference(name))))
        .collect();
    (!named.is_empty()).then_some(Value::Object(named))
}

fn braced(name: &str) -> String {
    format!("${{{name}}}")
}

/// A server as `mcp.json` of most agents has it.
fn plain(server: &McpServer) -> Value {
    server.url.as_ref().map_or_else(
        || {
            let mut entry = json!({"command": server.command, "args": server.args});
            if let Some(env) = variables(server, braced) {
                entry["env"] = env;
            }
            entry
        },
        |url| json!({"url": url}),
    )
}

fn by_name<'a>(
    servers: impl Iterator<Item = &'a McpServer>,
    entry: impl Fn(&McpServer) -> Value,
) -> Map<String, Value> {
    servers
        .map(|server| (server.name.clone(), entry(server)))
        .collect()
}

/// The words that give Copilot the servers.
pub fn copilot<'a>(servers: impl Iterator<Item = &'a McpServer>) -> Vec<String> {
    let all = by_name(servers, |server| {
        let mut entry = plain(server);
        entry["type"] = json!(if server.url.is_some() {
            "http"
        } else {
            "local"
        });
        entry["tools"] = json!(["*"]);
        entry
    });
    if all.is_empty() {
        return Vec::new();
    }
    let config = json!({ "mcpServers": all }).to_string();
    vec!["--additional-mcp-config".to_owned(), config]
}

/// The words that give Amp the servers.
pub fn amp<'a>(servers: impl Iterator<Item = &'a McpServer>) -> Vec<String> {
    let all = by_name(servers, plain);
    if all.is_empty() {
        return Vec::new();
    }
    vec!["--mcp-config".to_owned(), Value::Object(all).to_string()]
}

/// The flag that `agent` takes servers with, when an older one of it may not know the flag.
pub fn flag(agent: &str) -> Option<&'static str> {
    match agent {
        "copilot" => Some("--additional-mcp-config"),
        "amp" => Some("--mcp-config"),
        _ => None,
    }
}

/// Whether `program` says that it has `flag`: an agent stops at one it does not know.
pub fn takes_flag(program: &Path, flag: &str) -> bool {
    Command::new(program)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| {
            [output.stdout, output.stderr]
                .iter()
                .any(|said| String::from_utf8_lossy(said).contains(flag))
        })
}

/// The configuration of one run of `OpenCode` with the servers added to `given`. A server that `given` already names
/// stays as it is. Nothing when there is none to add, or when `given` is not plain JSON, so that it is not lost.
/// `OpenCode` 2 has them under `mcp.servers`.
pub fn opencode<'a>(
    servers: impl Iterator<Item = &'a McpServer>,
    given: Option<&str>,
    version_2: bool,
) -> Option<String> {
    let mut config: Value = match given.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => serde_json::from_str(text).ok()?,
        None => json!({}),
    };
    let mcp = config
        .as_object_mut()?
        .entry("mcp")
        .or_insert_with(|| json!({}))
        .as_object_mut()?;
    // A 1.x server named "servers" has a `type` of its own.
    let nested = version_2
        || mcp
            .get("servers")
            .is_some_and(|s| s.is_object() && !s["type"].is_string());
    let taken: Vec<String> = mcp.keys().cloned().collect();
    let own = if nested {
        mcp.entry("servers")
            .or_insert_with(|| json!({}))
            .as_object_mut()?
    } else {
        mcp
    };
    let mut added = false;
    for server in servers {
        // Under `mcp` itself, an entry of 1.x beside `servers` is the user's too.
        let theirs = own.contains_key(&server.name)
            || (nested && server.name != "servers" && taken.contains(&server.name));
        if theirs {
            continue;
        }
        let mut entry = server.url.as_ref().map_or_else(
            || {
                let mut command = vec![server.command.clone().unwrap_or_default()];
                command.extend(server.args.iter().cloned());
                let mut entry = json!({"type": "local", "command": command});
                if let Some(env) = variables(server, |name| format!("{{env:{name}}}")) {
                    entry["environment"] = env;
                }
                entry
            },
            |url| json!({"type": "remote", "url": url}),
        );
        if !nested {
            entry["enabled"] = json!(true);
        }
        own.insert(server.name.clone(), entry);
        added = true;
    }
    added.then(|| config.to_string())
}

/// Writes the extension of Pi beside `status`, and gives its path and what [`PI_VARIABLE`] is to hold.
pub fn pi<'a>(
    servers: impl Iterator<Item = &'a McpServer>,
    status: &Path,
) -> Option<(PathBuf, String)> {
    let all = by_name(servers, plain);
    if all.is_empty() {
        return None;
    }
    let directory = status.parent()?;
    let file = directory.join("pi-mcp-servers.ts");
    if fs::read_to_string(&file).ok().as_deref() != Some(PI_EXTENSION) {
        fs::create_dir_all(directory).ok()?;
        fs::write(&file, PI_EXTENSION).ok()?;
    }
    Some((file, Value::Object(all).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers() -> [McpServer; 2] {
        let kept = McpServer {
            name: "kept".into(),
            command: Some("orcxide".into()),
            args: vec!["bot".into(), "serve".into()],
            env_vars: vec!["HTTPS_PROXY".into()],
            ..McpServer::default()
        };
        let remote = McpServer {
            name: "remote".into(),
            url: Some("https://example.com/mcp".into()),
            ..McpServer::default()
        };
        [kept, remote]
    }

    fn json(text: &str) -> Value {
        serde_json::from_str(text).expect("JSON")
    }

    #[test]
    fn copilot_and_amp_take_the_servers_on_the_command_line() {
        let all = servers();
        let words = copilot(all.iter());
        assert_eq!(words[0], "--additional-mcp-config");
        assert_eq!(
            json(&words[1]),
            json!({"mcpServers": {
                "kept": {"type": "local", "command": "orcxide", "args": ["bot", "serve"],
                    "env": {"HTTPS_PROXY": "${HTTPS_PROXY}"}, "tools": ["*"]},
                "remote": {"type": "http", "url": "https://example.com/mcp", "tools": ["*"]},
            }})
        );
        let words = amp(all.iter());
        assert_eq!(words[0], "--mcp-config");
        assert_eq!(
            json(&words[1])["remote"],
            json!({"url": "https://example.com/mcp"})
        );
        assert_eq!(json(&words[1])["kept"]["command"], "orcxide");
        assert_eq!(copilot([].iter()), Vec::<String>::new());
        assert_eq!(amp([].iter()), Vec::<String>::new());
    }

    #[test]
    fn opencode_keeps_what_the_user_configured() {
        let all = servers();
        let given = r#"{"model":"a/b","mcp":{"remote":{"type":"remote","url":"https://mine"}}}"#;
        let one = json(&opencode(all.iter(), Some(given), false).expect("config"));
        assert_eq!(one["model"], "a/b");
        assert_eq!(one["mcp"]["remote"]["url"], "https://mine");
        assert_eq!(
            one["mcp"]["kept"],
            json!({"type": "local", "command": ["orcxide", "bot", "serve"],
                "environment": {"HTTPS_PROXY": "{env:HTTPS_PROXY}"}, "enabled": true})
        );
        let two = json(&opencode(all.iter(), Some(given), true).expect("config"));
        assert_eq!(two["mcp"]["servers"]["kept"]["type"], "local");
        assert_eq!(two["mcp"]["servers"]["kept"].get("enabled"), None);
        assert_eq!(two["mcp"]["servers"].get("remote"), None);
        // What cannot be read is left as it is, and nothing is added for nothing.
        assert_eq!(opencode(all.iter(), Some("{ // mine"), false), None);
        assert_eq!(opencode(all.iter(), Some(r#"{"mcp":3}"#), false), None);
        assert_eq!(opencode([].iter(), None, false), None);
    }

    #[test]
    fn pi_takes_the_servers_through_an_extension_of_one_run() {
        let base = std::env::temp_dir().join(format!("orcxide-pi-{}", std::process::id()));
        let status = base.join("t.status");
        let (file, held) = pi(servers().iter(), &status).expect("extension");
        assert_eq!(fs::read_to_string(&file).expect("written"), PI_EXTENSION);
        assert!(PI_EXTENSION.contains(PI_VARIABLE));
        assert_eq!(json(&held)["kept"]["env"]["HTTPS_PROXY"], "${HTTPS_PROXY}");
        assert_eq!(pi([].iter(), &status), None);
        fs::remove_dir_all(&base).expect("remove");
    }
}
