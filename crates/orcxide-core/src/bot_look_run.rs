// Holding a look of Codex to reads follows Orca (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/main/codex/structured/prompts/codex-structured-read-only.ts
//   src/main/codex/structured/prompts/codex-read-only-thread-config.ts
//   src/main/codex/structured/prompts/codex-server-request-disposition.ts
//   src/main/codex/structured/launch/codex-structured-launch-resolution.ts
//   src/shared/agent-launch/permissions/codex-permission-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Running a look to its end. Codex is spoken to as an app server: the thread is read-only and every approval it
//! asks for is answered from the list of reads, as nobody watches it.

use std::io::{BufRead as _, BufReader, Write};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Map, Value, json};

use crate::bot_look_policy::look_command_refusal;

/// How a look ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookEnd {
    Done,
    /// Its turn did not finish.
    Failed,
    TimedOut,
    CouldNotStart,
}

/// What a look of Codex is given.
#[derive(Debug, Clone)]
pub struct CodexLook {
    pub directory: String,
    /// The model of the bot, else that of the user's settings.
    pub model: Option<String>,
    /// What the bot is told in every chat.
    pub preamble: String,
    pub prompt: String,
}

/// The process and all it started, ended when the look is over.
struct Group(Child);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = i32::try_from(self.0.id()).ok().and_then(Pid::from_raw) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.0.wait();
    }
}

/// The lines a program writes, as they come.
fn lines_of(child: &mut Child) -> Option<Receiver<String>> {
    let output = child.stdout.take()?;
    let (sender, lines) = channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    Some(lines)
}

const MCP_LAYERS_OVER_THREAD: [&str; 2] = [
    "legacyManagedConfigTomlFromFile",
    "legacyManagedConfigTomlFromMdm",
];

/// The config of the thread: no plugins, no web search and every MCP server off. Nothing when a server cannot be
/// turned off, as then the look must not run.
fn thread_config(read: &Value) -> Option<Map<String, Value>> {
    let config = read["config"].as_object()?;
    let origins = read["origins"].as_object()?;
    let mut out = Map::new();
    out.insert("features.plugins".to_owned(), json!(false));
    out.insert("web_search".to_owned(), json!("disabled"));
    let servers = match config.get("mcp_servers") {
        None | Some(Value::Null) => return Some(out),
        Some(servers) => servers.as_object()?,
    };
    for name in servers.keys() {
        let plain = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let layer = origins
            .get(&format!("mcp_servers.{name}.enabled"))
            .and_then(|origin| origin["name"]["type"].as_str());
        if !plain || layer.is_some_and(|layer| MCP_LAYERS_OVER_THREAD.contains(&layer)) {
            return None;
        }
        out.insert(format!("mcp_servers.{name}.enabled"), json!(false));
    }
    Some(out)
}

/// The answer to what the server asks of a look: a result, or an error.
fn answer(method: &str, params: &Value) -> Result<Value, (i64, String)> {
    Ok(match method {
        "item/commandExecution/requestApproval" => {
            // An argument list cannot be joined back faithfully, so only a command in text is judged.
            let reads = params["command"]
                .as_str()
                .is_some_and(|command| look_command_refusal(command).is_none());
            json!({"decision": if reads { "accept" } else { "decline" }})
        }
        "item/fileChange/requestApproval" => json!({"decision": "decline"}),
        "mcpServer/elicitation/request" => {
            json!({"action": "decline", "content": null, "_meta": null})
        }
        "item/tool/requestUserInput" => {
            return Err((
                -32001,
                "Nobody is watching a look-around run to answer.".to_owned(),
            ));
        }
        "item/permissions/requestApproval" => {
            json!({"permissions": {}, "scope": "turn", "strictAutoReview": true})
        }
        "item/tool/call" => json!({"contentItems": [], "success": false}),
        "applyPatchApproval" | "execCommandApproval" => json!({"decision": "abort"}),
        other => return Err((-32000, format!("orcxide rejected the request {other}"))),
    })
}

/// Where the conversation with the server is.
struct Talk<'a, W> {
    look: &'a CodexLook,
    input: W,
    /// The turn was asked for.
    asked: bool,
}

impl<W: Write> Talk<'_, W> {
    fn send(&mut self, message: &Value) -> Option<()> {
        writeln!(self.input, "{message}").ok()
    }

    fn ask(&mut self, id: u64, method: &str, params: &Value) -> Option<()> {
        self.send(&json!({"id": id, "method": method, "params": params}))
    }

    fn begin(&mut self) -> Option<()> {
        let client =
            json!({"name": "orcxide", "title": "orcxide", "version": env!("CARGO_PKG_VERSION")});
        self.ask(1, "initialize", &json!({"clientInfo": client}))
    }

    /// Go on from the answer to the request `id`.
    fn answered(&mut self, id: u64, result: &Value) -> Option<()> {
        match id {
            1 => {
                self.send(&json!({"method": "initialized", "params": {}}))?;
                self.ask(2, "config/read", &json!({"cwd": self.look.directory}))
            }
            2 => {
                let mut params = json!({
                    "cwd": self.look.directory,
                    "approvalPolicy": "on-request",
                    "approvalsReviewer": "user",
                    "sandbox": "read-only",
                    "ephemeral": true,
                    "developerInstructions": self.look.preamble,
                    "config": thread_config(result)?,
                });
                if let Some(model) = &self.look.model {
                    params["model"] = json!(model);
                }
                self.ask(3, "thread/start", &params)
            }
            3 => {
                let thread = result["thread"]["id"].as_str()?;
                self.asked = true;
                self.ask(
                    4,
                    "turn/start",
                    &json!({
                        "threadId": thread,
                        "input": [{"type": "text", "text": self.look.prompt}],
                        "approvalPolicy": "on-request",
                        "approvalsReviewer": "user",
                        "sandboxPolicy": {"type": "readOnly"},
                    }),
                )
            }
            _ => Some(()),
        }
    }

    /// Hear the server until the turn ends.
    fn hear(&mut self, lines: &Receiver<String>, deadline: Instant) -> Option<LookEnd> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => return Some(LookEnd::TimedOut),
                Err(RecvTimeoutError::Disconnected) => return None,
            };
            let message: Value = serde_json::from_str(line.trim()).unwrap_or_default();
            let method = message["method"].as_str();
            let id = &message["id"];
            match method {
                Some(method) if !id.is_null() => {
                    let reply = match answer(method, &message["params"]) {
                        Ok(result) => json!({"id": id, "result": result}),
                        Err((code, said)) => {
                            json!({"id": id, "error": {"code": code, "message": said}})
                        }
                    };
                    self.send(&reply)?;
                }
                Some("turn/completed") => {
                    let done = message["params"]["turn"]["status"] == "completed";
                    return Some(if done { LookEnd::Done } else { LookEnd::Failed });
                }
                Some(_) => {}
                None => {
                    if !message["error"].is_null() {
                        return None;
                    }
                    self.answered(id.as_u64()?, &message["result"])?;
                }
            }
        }
    }
}

/// Run a look with `codex`, the program with what goes before its arguments, for at most `limit`.
#[must_use]
pub fn run_codex_look(mut codex: Command, look: &CodexLook, limit: Duration) -> LookEnd {
    let deadline = Instant::now() + limit;
    let started = codex
        .args(["-c", "features.plugins=false", "app-server"])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = started else {
        return LookEnd::CouldNotStart;
    };
    let mut server = Group(child);
    let (Some(input), Some(lines)) = (server.0.stdin.take(), lines_of(&mut server.0)) else {
        return LookEnd::CouldNotStart;
    };
    let mut talk = Talk {
        look,
        input,
        asked: false,
    };
    let end = talk.begin().and_then(|()| talk.hear(&lines, deadline));
    end.unwrap_or(if talk.asked {
        LookEnd::Failed
    } else {
        LookEnd::CouldNotStart
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;
    use std::time::Duration;

    use super::{CodexLook, LookEnd, run_codex_look, thread_config};

    /// A stand-in for the app server: it keeps what it is told, asks for two commands and ends the turn.
    const SERVER: &str = r#"
told=$1/told
read -r line; echo "$line" >> "$told"
echo '{"id":1,"result":{}}'
read -r line; read -r line; echo "$line" >> "$told"
echo '{"id":2,"result":{"config":{"mcp_servers":{"docs":{}}},"origins":{}}}'
read -r line; echo "$line" >> "$told"
echo '{"id":3,"result":{"thread":{"id":"t1"}}}'
read -r line; echo "$line" >> "$told"
echo '{"id":4,"result":{}}'
echo '{"id":1,"method":"item/commandExecution/requestApproval","params":{"command":"/bin/bash -lc '"'git status'"'"}}'
read -r line; echo "$line" >> "$told"
echo '{"id":2,"method":"item/commandExecution/requestApproval","params":{"command":"git push"}}'
read -r line; echo "$line" >> "$told"
echo '{"method":"turn/completed","params":{"turn":{"status":"'"$2"'"}}}'
sleep 30
"#;

    fn look(name: &str, script: &str, status: &str, limit: Duration) -> (LookEnd, String) {
        let root = std::env::temp_dir().join(format!("orcxide-look-{name}-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        fs::write(root.join("server.sh"), script).expect("write");
        let mut command = Command::new("sh");
        command.arg(root.join("server.sh")).arg(&root).arg(status);
        let ask = CodexLook {
            directory: root.display().to_string(),
            model: Some("m1".to_owned()),
            preamble: "You are Scout.".to_owned(),
            prompt: "Look around".to_owned(),
        };
        let end = run_codex_look(command, &ask, limit);
        let told = fs::read_to_string(root.join("told")).unwrap_or_default();
        let _ = fs::remove_dir_all(&root);
        (end, told)
    }

    #[test]
    fn a_look_of_codex_only_reads() {
        let long = Duration::from_secs(20);
        let (end, told) = look("done", SERVER, "completed", long);
        assert_eq!(end, LookEnd::Done);
        let lines: Vec<&str> = told.lines().collect();
        assert!(lines[0].contains("\"initialize\""), "{told}");
        assert!(lines[2].contains("\"sandbox\":\"read-only\""), "{told}");
        assert!(
            lines[2].contains("\"mcp_servers.docs.enabled\":false"),
            "{told}"
        );
        assert!(lines[2].contains("\"ephemeral\":true"), "{told}");
        assert!(lines[2].contains("You are Scout."), "{told}");
        assert!(lines[3].contains("Look around"), "{told}");
        assert!(lines[4].contains("\"accept\""), "{told}");
        assert!(lines[5].contains("\"decline\""), "{told}");
        assert_eq!(look("failed", SERVER, "failed", long).0, LookEnd::Failed);
        let short = Duration::from_millis(200);
        assert_eq!(look("slow", "sleep 30", "", short).0, LookEnd::TimedOut);
        assert_eq!(look("gone", "exit 1", "", long).0, LookEnd::CouldNotStart);
    }

    #[test]
    fn a_server_that_cannot_be_turned_off_stops_the_look() {
        let managed = serde_json::json!({"config": {"mcp_servers": {"x": {}}}, "origins":
            {"mcp_servers.x.enabled": {"name": {"type": "legacyManagedConfigTomlFromMdm"}}}});
        assert_eq!(thread_config(&managed), None);
        let odd = serde_json::json!({"config": {"mcp_servers": {"a.b": {}}}, "origins": {}});
        assert_eq!(thread_config(&odd), None);
    }
}
