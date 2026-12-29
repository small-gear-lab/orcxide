// The MCP servers of a structured chat, what can be done with each and how the two agents are asked, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/shared/agent-session/options/protocol/agent-session-mcp.ts
//   src/shared/agent-session/view/use-agent-session-mcp-panel.ts
//   src/main/claude/sdk-transport/claude-agent-sdk-control-requests.ts
//   src/main/claude/structured/lifecycle/claude-structured-mcp.ts
//   src/main/codex/structured/session-lifecycle/codex-session-mcp.ts
//   src/main/codex/structured/session-lifecycle/codex-mcp-server-status.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The MCP servers that the agent of a structured chat connects: what the chat lists, what is ordered of one, and
//! how long what has not settled is asked about again.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::{tr, trf};

/// How a server is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Connected,
    #[default]
    Pending,
    NeedsAuth,
    Failed,
    Disabled,
    /// Configured, but the agent connects it only once the chat starts.
    NotStarted,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub name: String,
    pub state: State,
    /// Where the agent found it.
    pub source: Option<String>,
    pub tools: Option<u64>,
    pub error: Option<String>,
    pub sign_in: bool,
    pub reconnect: bool,
    pub toggle: bool,
}

/// What is ordered of the servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Status,
    SignIn {
        server: String,
    },
    Reconnect {
        server: String,
    },
    Toggle {
        server: String,
        enabled: bool,
    },
    /// The sign-in is not waited for any more.
    Dismiss,
}

impl Order {
    pub fn server(&self) -> Option<&str> {
        match self {
            Self::SignIn { server } | Self::Reconnect { server } | Self::Toggle { server, .. } => {
                Some(server)
            }
            Self::Status | Self::Dismiss => None,
        }
    }
}

/// A sign-in that was begun.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignIn {
    pub server: String,
    /// The page to sign in on.
    pub url: String,
    /// The agent waits for the browser to come back to it; else the page of the provider finishes it.
    pub callback: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mcp {
    /// The servers were read once.
    pub read: bool,
    pub servers: Vec<Server>,
    /// What is being done, one at a time.
    pub pending: Option<Order>,
    pub sign_in: Option<SignIn>,
    /// The server and what was said when the last order was refused.
    pub failure: Option<(String, String)>,
}

/// What the row of a server says, in Orca's words. The dot says that it is connected.
pub fn status_line(server: &Server) -> String {
    match server.state {
        State::Connected => server.tools.map_or_else(
            || tr("Connected").to_owned(),
            |count| trf("{} tools", &[&count.to_string()]),
        ),
        State::Pending => tr("Connecting…").to_owned(),
        State::NeedsAuth if server.sign_in => tr("Needs sign-in").to_owned(),
        State::NeedsAuth => tr("Needs sign-in. Send a message to sign in here.").to_owned(),
        State::Failed => server.error.as_ref().map_or_else(
            || tr("Failed").to_owned(),
            |error| trf("Failed: {}", &[error]),
        ),
        State::Disabled => tr("Disabled").to_owned(),
        State::NotStarted => tr("Not started").to_owned(),
    }
}

/// A page that may be opened: providers pass on addresses that a server wrote.
pub fn web_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The first line of a failure that an agent reports, not too long.
pub fn failure_words(error: &str) -> String {
    let line = error.lines().next().unwrap_or_default().trim();
    line.chars().take(300).collect()
}

/// What Codex reports with the paths of its own types; its innermost cause.
pub fn codex_failure(raw: &str) -> Option<String> {
    let mut text = String::new();
    let mut bracketed = 0_u32;
    for c in raw.chars() {
        match c {
            '[' => bracketed += 1,
            ']' if bracketed > 0 => bracketed -= 1,
            _ if bracketed == 0 => text.push(c),
            _ => {}
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cause = text
        .rsplit_once("error: ")
        .map_or(text.as_str(), |(_, cause)| cause);
    let cause = match cause.rfind(", when send ") {
        Some(at) if cause.ends_with(" request") => &cause[..at],
        _ => cause,
    }
    .trim();
    let mut letters = cause.chars();
    let first = letters.next()?;
    Some(first.to_uppercase().chain(letters).take(160).collect())
}

/// A server as `mcp_status` of Claude Code lists it.
pub fn claude_server(row: &Value) -> Server {
    let text = |name| row.get(name).and_then(Value::as_str);
    let state = match text("status") {
        Some("connected") => State::Connected,
        Some("needs-auth") => State::NeedsAuth,
        Some("failed") => State::Failed,
        Some("disabled") => State::Disabled,
        _ => State::Pending,
    };
    // Claude Code refuses to sign in to a command.
    let kind = row.pointer("/config/type").and_then(Value::as_str);
    let signs = matches!(kind, Some("http" | "sse" | "claudeai-proxy"));
    let tools = row.get("tools").and_then(Value::as_array).map(Vec::len);
    Server {
        name: text("name").unwrap_or_default().to_owned(),
        state,
        source: text("source").or_else(|| text("scope")).map(str::to_owned),
        tools: (state == State::Connected)
            .then(|| u64::try_from(tools.unwrap_or(0)).unwrap_or_default()),
        error: (state == State::Failed)
            .then(|| failure_words(text("error").unwrap_or_default()))
            .filter(|error| !error.is_empty()),
        sign_in: signs && state != State::Disabled,
        reconnect: state != State::Disabled,
        toggle: true,
    }
}

/// Whether the name is one bare key of TOML, as the switch of Codex takes it.
pub fn toml_key(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// The servers as the configuration of Codex and `mcpServerStatus/list` have them.
pub fn codex_servers(config: &Value, listed: &[Value], live: bool) -> Vec<Server> {
    let configured = config
        .pointer("/config/mcp_servers")
        .and_then(Value::as_object);
    let disabled = |name: &str| {
        configured
            .and_then(|servers| servers.get(name))
            .is_some_and(|server| server.get("enabled") == Some(&Value::Bool(false)))
    };
    let layers = config.get("layers").and_then(Value::as_array);
    let users = layers
        .into_iter()
        .flatten()
        .find(|layer| layer.pointer("/name/type") == Some(&Value::from("user")))
        .and_then(|layer| layer.pointer("/config/mcp_servers"))
        .and_then(Value::as_object);
    let declared = |name: &str| users.is_some_and(|users| users.contains_key(name));
    let mut servers: Vec<Server> = listed
        .iter()
        .filter_map(|entry| {
            let text = |name| entry.get(name).and_then(Value::as_str);
            let name = text("name")?;
            let plugin = text("pluginId").is_some();
            let auth = text("authStatus");
            let state = if disabled(name) {
                State::Disabled
            } else {
                match text("runtimeStatus") {
                    Some("connected") => State::Connected,
                    Some("authenticationRequired") => State::NeedsAuth,
                    Some("failed" | "cancelled") => State::Failed,
                    Some("disabled") => State::Disabled,
                    Some(_) => State::Pending,
                    None if auth == Some("notLoggedIn") => State::NeedsAuth,
                    None if text("toolsError").is_some() => State::Failed,
                    None => State::Connected,
                }
            };
            let tools = entry.get("tools").and_then(Value::as_object);
            let tools = tools.map_or(0, serde_json::Map::len);
            Some(Server {
                name: name.to_owned(),
                state,
                source: plugin.then(|| "plugin".to_owned()),
                tools: (state == State::Connected)
                    .then(|| u64::try_from(tools).unwrap_or_default()),
                error: (state == State::Failed)
                    .then(|| codex_failure(text("toolsError").unwrap_or_default()))
                    .flatten(),
                // Its listener for the callback lives in the app server of a running chat.
                sign_in: live
                    && state != State::Disabled
                    && matches!(auth, Some("notLoggedIn" | "oAuth")),
                reconnect: live && state == State::Failed,
                toggle: !plugin && declared(name) && toml_key(name),
            })
        })
        .collect();
    // A read without a thread leaves out the servers of the project.
    for name in configured.into_iter().flat_map(serde_json::Map::keys) {
        if servers.iter().any(|server| server.name == *name) {
            continue;
        }
        servers.push(Server {
            name: name.clone(),
            state: if disabled(name) {
                State::Disabled
            } else {
                State::NotStarted
            },
            toggle: declared(name) && toml_key(name),
            ..Server::default()
        });
    }
    servers
}

/// The first and the longest wait between two reads of what has not settled.
const POLL: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(15);
/// The agents close their listener for a sign-in after this.
const WINDOW: Duration = Duration::from_mins(5);

/// When the servers are read again: nothing tells when a sign-in in the browser ends or a server connects.
#[derive(Debug, Default)]
pub struct Watch {
    since: Option<Instant>,
    next: Option<(Instant, Duration)>,
}

impl Mcp {
    /// Whether something is waited for that only another read can tell.
    fn unsettled(&self) -> bool {
        self.sign_in
            .as_ref()
            .is_some_and(|sign_in| sign_in.callback)
            || self.servers.iter().any(|s| s.state == State::Pending)
    }

    /// Take a fresh list; a sign-in is over once its server is connected or gone.
    pub fn listed(&mut self, servers: Vec<Server>) {
        self.sign_in.take_if(|sign_in| {
            !servers
                .iter()
                .any(|s| s.name == sign_in.server && s.state != State::Connected)
        });
        self.servers = servers;
        self.read = true;
    }
}

impl Watch {
    /// Whether the servers are to be read now.
    pub fn due(&mut self, mcp: &Mcp, now: Instant) -> bool {
        if !mcp.unsettled() || mcp.pending.is_some() {
            self.since = None;
            self.next = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now.duration_since(since) > WINDOW {
            return false;
        }
        let (at, wait) = *self.next.get_or_insert((now + POLL, POLL));
        if now < at {
            return false;
        }
        let wait = (wait * 3 / 2).min(LONGEST);
        self.next = Some((now + wait, wait));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_rows_of_claude_say_what_can_be_done() {
        let remote = claude_server(&json!({
            "name": "docs", "status": "needs-auth", "scope": "user", "config": {"type": "http"},
        }));
        assert!(remote.sign_in && remote.toggle);
        assert_eq!(remote.source.as_deref(), Some("user"));
        let command = claude_server(&json!({
            "name": "files", "status": "failed", "error": "boom\nat x", "config": {"type": "stdio"},
        }));
        assert!(!command.sign_in && command.reconnect);
        assert_eq!(command.error.as_deref(), Some("boom"));
    }

    #[test]
    fn codex_switches_only_what_the_user_declared() {
        let config = json!({
            "config": {"mcp_servers": {"mine": {"enabled": false}, "ours": {}}},
            "layers": [{"name": {"type": "user"}, "config": {"mcp_servers": {"mine": {}}}}],
        });
        let listed = [json!({"name": "mine", "authStatus": "oAuth"})];
        let servers = codex_servers(&config, &listed, true);
        assert_eq!(servers[0].state, State::Disabled);
        assert!(servers[0].toggle && !servers[0].sign_in);
        assert_eq!(servers[1].state, State::NotStarted);
        assert!(!servers[1].toggle);
        assert_eq!(
            codex_failure(
                "x [a::B] failed: error: connection refused, when send initialize request"
            ),
            Some("Connection refused".to_owned())
        );
    }

    #[test]
    fn only_web_pages_are_opened() {
        assert!(web_url("https://x.example/a?b=c"));
        assert!(!web_url("file:///etc/passwd"));
        assert!(!web_url("https://x.example/a b"));
    }
}
