// Ported from Orca (https://github.com/stablyai/orca), commit 219953a35:
//   src/main/mcp-servers/shared-process/shared-mcp-process.ts
//   src/main/mcp-servers/shared-process/shared-mcp-peer.ts
//   src/main/mcp-servers/shared-process/shared-mcp-resource-subscriptions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Who is told what: the messages between the agents and the one server, without their carriage.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

/// The newest version of MCP that is asked for.
const VERSION: &str = "2025-11-25";
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const LEVELS: [&str; 8] = [
    "debug",
    "info",
    "notice",
    "warning",
    "error",
    "critical",
    "alert",
    "emergency",
];

/// Whom a message is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum To {
    Child,
    Agent(u64),
}

type Out = Vec<(To, Value)>;

/// A request that the server has not answered.
#[derive(Debug)]
enum Asked {
    Start,
    /// Of an agent, under its own id.
    Agent(u64, Value),
    /// The first subscription to a resource, of an agent; those that joined while it was asked.
    Subscribe(u64, Value, String),
    /// One of the host's own, whose answer nobody waits for.
    Own,
}

#[derive(Debug, Default)]
pub struct Hub {
    /// The answer of the server to `initialize`, which every agent is introduced with.
    server: Option<Value>,
    /// Why it cannot be used any more.
    stopped: Option<String>,
    agents: BTreeSet<u64>,
    /// What agents said before the server answered.
    held: Vec<(u64, Value)>,
    next: u64,
    asked: BTreeMap<u64, Asked>,
    /// By the token of progress that the server is told: the agent's.
    progress: BTreeMap<u64, (u64, Value)>,
    subscribers: BTreeMap<String, BTreeSet<u64>>,
    /// Who waits for a first subscription that the server has not answered.
    waiting: BTreeMap<String, Vec<(u64, Value)>>,
    levels: BTreeMap<u64, usize>,
    level: Option<usize>,
}

fn result(id: &Value, result: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn request(id: u64, method: &str, params: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

impl Hub {
    pub fn start(&mut self) -> Out {
        let id = self.ask(Asked::Start);
        let client = json!({"name": "orcxide", "version": env!("CARGO_PKG_VERSION")});
        let params = json!({"protocolVersion": VERSION, "capabilities": {}, "clientInfo": client});
        vec![(To::Child, request(id, "initialize", &params))]
    }

    pub const fn ready(&self) -> bool {
        self.server.is_some() || self.stopped.is_some()
    }

    pub const fn stopped(&self) -> bool {
        self.stopped.is_some()
    }

    /// The server is gone: everything that waits for it is answered so.
    pub fn stop(&mut self, why: &str) -> Out {
        self.stopped = Some(why.to_owned());
        let mut out = Vec::new();
        for asked in std::mem::take(&mut self.asked).into_values() {
            if let Asked::Agent(agent, id) | Asked::Subscribe(agent, id, _) = asked {
                out.push((To::Agent(agent), error(&id, -32000, why)));
            }
        }
        for (agent, id) in std::mem::take(&mut self.waiting).into_values().flatten() {
            out.push((To::Agent(agent), error(&id, -32000, why)));
        }
        for (agent, message) in std::mem::take(&mut self.held) {
            if let Some(id) = message.get("id") {
                out.push((To::Agent(agent), error(id, -32000, why)));
            }
        }
        out
    }

    fn ask(&mut self, asked: Asked) -> u64 {
        self.next += 1;
        self.asked.insert(self.next, asked);
        self.next
    }

    pub fn joined(&mut self, agent: u64) -> Out {
        self.agents.insert(agent);
        Vec::new()
    }

    pub fn heard_agent(&mut self, agent: u64, message: Value) -> Out {
        if let Some(why) = &self.stopped {
            let id = message.get("method").and_then(|_| message.get("id"));
            let said = id.map(|id| (To::Agent(agent), error(id, -32000, why)));
            return said.into_iter().collect();
        }
        if self.server.is_none() {
            self.held.push((agent, message));
            return Vec::new();
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // An answer: the server asks agents nothing.
            return Vec::new();
        };
        let method = method.to_owned();
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let Some(id) = message.get("id").cloned() else {
            return self.told(agent, &method, &params);
        };
        match method.as_str() {
            "initialize" => vec![(To::Agent(agent), self.introduce(&id, &params))],
            "ping" => vec![(To::Agent(agent), result(&id, &json!({})))],
            "logging/setLevel" if self.can("logging") => self.set_level(agent, &id, &params),
            "resources/subscribe" | "resources/unsubscribe" => {
                match params.get("uri").and_then(Value::as_str) {
                    Some(uri) if method == "resources/subscribe" => {
                        self.subscribe(agent, id, uri.to_owned(), params)
                    }
                    Some(uri) => {
                        let uri = uri.to_owned();
                        self.unsubscribe(agent, id, &uri, params)
                    }
                    None => self.forward(Asked::Agent(agent, id), &method, params),
                }
            }
            _ => self.forward(Asked::Agent(agent, id), &method, params),
        }
    }

    fn told(&mut self, agent: u64, method: &str, params: &Value) -> Out {
        if method != "notifications/cancelled" {
            // `initialized` was said once, by the host.
            return Vec::new();
        }
        let Some(cancelled) = params.get("requestId") else {
            return Vec::new();
        };
        let found = self.asked.iter().find_map(|(id, asked)| match asked {
            Asked::Agent(of, own) if *of == agent && own == cancelled => Some(*id),
            _ => None,
        });
        found.map_or_else(Vec::new, |id| {
            // One that is cancelled gets no answer.
            self.asked.remove(&id);
            self.progress.remove(&id);
            vec![(To::Child, Self::cancelled(id))]
        })
    }

    fn cancelled(id: u64) -> Value {
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}})
    }

    /// Send a request on as the host's own; its progress goes along.
    fn forward(&mut self, asked: Asked, method: &str, mut params: Value) -> Out {
        let agent = match &asked {
            Asked::Agent(agent, _) | Asked::Subscribe(agent, ..) => Some(*agent),
            Asked::Start | Asked::Own => None,
        };
        let id = self.ask(asked);
        if let Some(agent) = agent
            && let Some(token) = params.pointer_mut("/_meta/progressToken")
        {
            self.progress.insert(id, (agent, token.take()));
            *token = id.into();
        }
        vec![(To::Child, request(id, method, &params))]
    }

    fn can(&self, capability: &str) -> bool {
        self.server
            .as_ref()
            .is_some_and(|server| server["capabilities"].get(capability).is_some())
    }

    /// The server, as the agent is introduced to it: at the agent's version of MCP where that is known.
    fn introduce(&self, id: &Value, params: &Value) -> Value {
        let server = self.server.clone().unwrap_or_default();
        let asked = params.get("protocolVersion").and_then(Value::as_str);
        let version = asked.filter(|version| VERSIONS.contains(version));
        let mut said = json!({
            "protocolVersion": version.unwrap_or(VERSION),
            "capabilities": server["capabilities"],
            "serverInfo": server["serverInfo"],
        });
        if let Some(instructions) = server.get("instructions") {
            said["instructions"] = instructions.clone();
        }
        result(id, &said)
    }

    fn set_level(&mut self, agent: u64, id: &Value, params: &Value) -> Out {
        let level = params.get("level").and_then(Value::as_str);
        let Some(level) = level.and_then(|level| LEVELS.iter().position(|one| *one == level))
        else {
            return vec![(To::Agent(agent), error(id, -32602, "Invalid params"))];
        };
        self.levels.insert(agent, level);
        let mut out = vec![(To::Agent(agent), result(id, &json!({})))];
        out.extend(self.sync_level());
        out
    }

    /// Ask the server for the most that any agent wants to hear.
    fn sync_level(&mut self) -> Out {
        let wanted = self.levels.values().min().copied();
        match wanted {
            Some(level) if self.level != Some(level) => {
                self.level = Some(level);
                let params = json!({"level": LEVELS[level]});
                self.forward(Asked::Own, "logging/setLevel", params)
            }
            _ => Vec::new(),
        }
    }

    // The server holds one subscription to a resource for all: it is asked for the first and let go with the last.
    fn subscribe(&mut self, agent: u64, id: Value, uri: String, params: Value) -> Out {
        let holders = self.subscribers.entry(uri.clone()).or_default();
        let first = holders.is_empty();
        holders.insert(agent);
        if first {
            self.waiting.insert(uri.clone(), Vec::new());
            let asked = Asked::Subscribe(agent, id, uri);
            return self.forward(asked, "resources/subscribe", params);
        }
        if let Some(waiting) = self.waiting.get_mut(&uri) {
            waiting.push((agent, id));
            return Vec::new();
        }
        vec![(To::Agent(agent), result(&id, &json!({})))]
    }

    /// Whether `agent` was the last one that held `uri`.
    fn drop_subscriber(&mut self, agent: u64, uri: &str) -> bool {
        let Some(holders) = self.subscribers.get_mut(uri) else {
            return false;
        };
        let was = holders.remove(&agent);
        if !holders.is_empty() {
            return false;
        }
        self.subscribers.remove(uri);
        was
    }

    fn unsubscribe(&mut self, agent: u64, id: Value, uri: &str, params: Value) -> Out {
        if self.drop_subscriber(agent, uri) {
            self.forward(Asked::Agent(agent, id), "resources/unsubscribe", params)
        } else {
            vec![(To::Agent(agent), result(&id, &json!({})))]
        }
    }

    /// An agent is gone: its calls are cancelled and what only it held is let go.
    pub fn left(&mut self, agent: u64) -> Out {
        self.agents.remove(&agent);
        self.levels.remove(&agent);
        self.held.retain(|(of, _)| *of != agent);
        self.progress.retain(|_, (of, _)| *of != agent);
        for waiting in self.waiting.values_mut() {
            waiting.retain(|(of, _)| *of != agent);
        }
        let mut out = Vec::new();
        let calls: Vec<u64> = (self.asked.iter())
            .filter(|(_, asked)| matches!(asked, Asked::Agent(of, _) if *of == agent))
            .map(|(id, _)| *id)
            .collect();
        for id in calls {
            self.asked.remove(&id);
            out.push((To::Child, Self::cancelled(id)));
        }
        let held: Vec<String> = self.subscribers.keys().cloned().collect();
        for uri in held {
            if self.drop_subscriber(agent, &uri) {
                let params = json!({"uri": uri});
                out.extend(self.forward(Asked::Own, "resources/unsubscribe", params));
            }
        }
        out.extend(self.sync_level());
        out
    }

    pub fn heard_child(&mut self, mut message: Value) -> Out {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method.map(str::to_owned), id) {
            // It was told of no capabilities of a client, so it may only ask whether anyone is there.
            (Some(method), Some(id)) => {
                let answer = if method == "ping" {
                    result(&id, &json!({}))
                } else {
                    error(&id, -32601, "Method not found")
                };
                vec![(To::Child, answer)]
            }
            (Some(method), None) => self.notified(&method, message),
            (None, Some(id)) => {
                let Some(asked) = id.as_u64().and_then(|id| {
                    self.progress.remove(&id);
                    self.asked.remove(&id)
                }) else {
                    return Vec::new();
                };
                match asked {
                    Asked::Start => self.started(&message),
                    Asked::Own => Vec::new(),
                    Asked::Agent(agent, own) => {
                        message["id"] = own;
                        vec![(To::Agent(agent), message)]
                    }
                    Asked::Subscribe(agent, own, uri) => {
                        let mut all = self.waiting.remove(&uri).unwrap_or_default();
                        all.push((agent, own));
                        // A refusal leaves the server with nothing, so nobody holds it.
                        if message.get("error").is_some() {
                            self.subscribers.remove(&uri);
                        }
                        let answer = |(agent, own)| {
                            let mut answer = message.clone();
                            answer["id"] = own;
                            (To::Agent(agent), answer)
                        };
                        let mut out: Out = all.into_iter().map(answer).collect();
                        // Everyone who asked for it is gone meanwhile.
                        if message.get("error").is_none() && !self.subscribers.contains_key(&uri) {
                            let params = json!({"uri": uri});
                            out.extend(self.forward(Asked::Own, "resources/unsubscribe", params));
                        }
                        out
                    }
                }
            }
            (None, None) => Vec::new(),
        }
    }

    fn started(&mut self, message: &Value) -> Out {
        let server = message.get("result").filter(|server| {
            let version = server.get("protocolVersion").and_then(Value::as_str);
            version.is_some_and(|version| VERSIONS.contains(&version))
        });
        let Some(server) = server else {
            return self.stop("The shared MCP server did not start.");
        };
        self.server = Some(server.clone());
        let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let mut out = vec![(To::Child, initialized)];
        for (agent, message) in std::mem::take(&mut self.held) {
            out.extend(self.heard_agent(agent, message));
        }
        out
    }

    fn notified(&self, method: &str, mut message: Value) -> Out {
        let to: Vec<u64> = match method {
            "notifications/progress" => {
                let token = message
                    .pointer("/params/progressToken")
                    .and_then(Value::as_u64);
                let Some((agent, own)) = token.and_then(|token| self.progress.get(&token)) else {
                    return Vec::new();
                };
                let (agent, own) = (*agent, own.clone());
                message["params"]["progressToken"] = own;
                vec![agent]
            }
            "notifications/resources/updated" => {
                let uri = message.pointer("/params/uri").and_then(Value::as_str);
                let holders = uri.and_then(|uri| self.subscribers.get(uri));
                holders.into_iter().flatten().copied().collect()
            }
            "notifications/message" => {
                let level = message.pointer("/params/level").and_then(Value::as_str);
                let level = level.and_then(|level| LEVELS.iter().position(|one| *one == level));
                let wants = |agent: &u64| {
                    let least = self.levels.get(agent);
                    least.is_none_or(|least| level.is_none_or(|level| level >= *least))
                };
                self.agents.iter().copied().filter(wants).collect()
            }
            // It cancels what it asked, and it asks nothing of agents.
            "notifications/cancelled" => Vec::new(),
            _ => self.agents.iter().copied().collect(),
        };
        let to = to.into_iter();
        to.map(|agent| (To::Agent(agent), message.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> Hub {
        let mut hub = Hub::default();
        hub.start();
        let server = json!({"protocolVersion": VERSION, "serverInfo": {"name": "s"},
            "capabilities": {"logging": {}, "resources": {"subscribe": true}}});
        let out = hub.heard_child(result(&json!(1), &server));
        assert_eq!(out[0].1["method"], "notifications/initialized");
        hub.joined(1);
        hub.joined(2);
        hub
    }

    fn call(hub: &mut Hub, agent: u64, id: u64, method: &str, params: &Value) -> Out {
        hub.heard_agent(agent, request(id, method, params))
    }

    #[test]
    fn two_agents_with_the_same_ids_are_each_answered_their_own() {
        let mut hub = started();
        let params = json!({"_meta": {"progressToken": "p"}});
        let one = call(&mut hub, 1, 7, "tools/call", &params);
        let two = call(&mut hub, 2, 7, "tools/call", &params);
        let (one, two) = (one[0].1["id"].clone(), two[0].1["id"].clone());
        assert_ne!(one, two);
        let progress = json!({"jsonrpc": "2.0", "method": "notifications/progress",
            "params": {"progressToken": two}});
        let out = hub.heard_child(progress);
        assert_eq!(
            (out[0].0, &out[0].1["params"]["progressToken"]),
            (To::Agent(2), &json!("p"))
        );
        let out = hub.heard_child(result(&two, &json!({"n": 2})));
        assert_eq!((out[0].0, &out[0].1["id"]), (To::Agent(2), &json!(7)));
        // One that leaves has its calls cancelled, and only those.
        let out = hub.left(1);
        assert_eq!(out[0].1["params"]["requestId"], one);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn a_resource_is_asked_of_the_server_once_and_let_go_with_the_last_agent() {
        let mut hub = started();
        let uri = json!({"uri": "file:///a"});
        let first = call(&mut hub, 1, 1, "resources/subscribe", &uri);
        assert_eq!(first[0].0, To::Child);
        assert_eq!(call(&mut hub, 2, 1, "resources/subscribe", &uri), []);
        let out = hub.heard_child(result(&first[0].1["id"], &json!({})));
        assert_eq!(out.len(), 2);
        let updated = json!({"jsonrpc": "2.0", "method": "notifications/resources/updated",
            "params": uri});
        assert_eq!(hub.heard_child(updated).len(), 2);
        let out = call(&mut hub, 1, 2, "resources/unsubscribe", &uri);
        assert_eq!(out[0].0, To::Agent(1));
        let out = hub.left(2);
        assert_eq!(out[0].1["method"], "resources/unsubscribe");
    }

    #[test]
    fn log_lines_go_to_those_who_want_them_and_the_server_is_asked_for_the_most() {
        let mut hub = started();
        let out = call(
            &mut hub,
            1,
            1,
            "logging/setLevel",
            &json!({"level": "error"}),
        );
        assert_eq!(out[1].1["params"]["level"], "error");
        let out = call(
            &mut hub,
            2,
            1,
            "logging/setLevel",
            &json!({"level": "debug"}),
        );
        assert_eq!(out[1].1["params"]["level"], "debug");
        let line = json!({"jsonrpc": "2.0", "method": "notifications/message",
            "params": {"level": "info"}});
        let out = hub.heard_child(line);
        assert_eq!(out.iter().map(|o| o.0).collect::<Vec<_>>(), [To::Agent(2)]);
    }

    #[test]
    fn what_is_said_before_the_server_answers_waits_and_a_server_that_stops_answers_all() {
        let mut hub = Hub::default();
        hub.start();
        hub.joined(1);
        let asked = call(
            &mut hub,
            1,
            1,
            "initialize",
            &json!({"protocolVersion": "2025-03-26"}),
        );
        assert_eq!(asked, []);
        let server = json!({"protocolVersion": VERSION, "serverInfo": {}, "capabilities": {}});
        let out = hub.heard_child(result(&json!(1), &server));
        assert_eq!(out[1].1["result"]["protocolVersion"], "2025-03-26");
        let out = call(&mut hub, 1, 2, "tools/list", &json!({}));
        assert_eq!(out[0].0, To::Child);
        let out = hub.stop("gone");
        assert_eq!(out[0].1["error"]["message"], "gone");
        assert_eq!(
            call(&mut hub, 1, 3, "tools/list", &json!({}))[0].0,
            To::Agent(1)
        );
    }
}
