// Holding a look of Codex to reads follows Orca (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/main/codex/structured/prompts/codex-structured-read-only.ts
//   src/main/codex/structured/prompts/codex-read-only-thread-config.ts
//   src/main/codex/structured/prompts/codex-server-request-disposition.ts
//   src/main/codex/structured/launch/codex-structured-launch-resolution.ts
//   src/shared/agent-launch/permissions/codex-permission-policy.ts
//   src/main/claude/structured/journal/claude-usage-limits.ts
//   src/shared/bots/look-around/bot-look-steps.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Running a look to its end, and saying whether a usage limit ended it. Codex is spoken to as an app server: the
//! thread is read-only and every approval it asks for is answered from the list of reads, as nobody watches it.
//! Claude is asked for its events, a line each.

use std::io::{BufRead as _, BufReader, Write};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Map, Value, json};

use crate::bot_look::LookEnd;
use crate::bot_look_policy::{look_command_refusal, unwrap_shell};
use crate::redaction::redact_secrets;

/// A tool call of a look, as far as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookStep {
    /// Tells the call from the others: what its end names it by.
    pub id: String,
    /// The name of the tool, `Bash` for a command; empty in what only says how a call ended.
    pub tool: String,
    /// The command, the file or what is searched for, on one line.
    pub target: String,
    /// Nothing while it runs, else whether it worked.
    pub worked: Option<bool>,
}

/// The first line of `text`, without what looks like a secret.
fn one_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    redact_secrets(line).chars().take(200).collect()
}

/// The steps that an event of Claude tells of.
fn claude_steps(event: &Value, step: &mut dyn FnMut(LookStep)) {
    let blocks = event["message"]["content"].as_array().into_iter().flatten();
    for block in blocks {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match block["type"].as_str() {
            Some("tool_use") => {
                let input = &block["input"];
                let target = ["command", "file_path", "pattern", "path"]
                    .iter()
                    .find_map(|name| input[name].as_str())
                    .unwrap_or_default();
                step(LookStep {
                    id: text(&block["id"]),
                    tool: text(&block["name"]),
                    target: one_line(target),
                    worked: None,
                });
            }
            Some("tool_result") => step(LookStep {
                id: text(&block["tool_use_id"]),
                tool: String::new(),
                target: String::new(),
                worked: Some(block["is_error"] != true),
            }),
            _ => {}
        }
    }
}

/// The step that an item of Codex is, when it is a command.
fn codex_step(item: &Value, ended: bool) -> Option<LookStep> {
    if item["type"] != "commandExecution" {
        return None;
    }
    let command = item["command"].as_str().unwrap_or_default();
    let inner = unwrap_shell(command);
    Some(LookStep {
        id: item["id"].as_str()?.to_owned(),
        tool: "Bash".to_owned(),
        target: one_line(inner.as_deref().unwrap_or(command)),
        worked: ended.then(|| item["status"] == "completed"),
    })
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

/// The latest reset of the windows of a limit that are used up.
fn used_up(limits: &Value) -> Option<i64> {
    ["primary", "secondary"]
        .iter()
        .map(|name| &limits[name])
        .filter(|window| {
            window["usedPercent"]
                .as_f64()
                .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| window["resetsAt"].as_i64())
        .max()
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
    /// When the used up limit resets, as the server last said.
    resets: Option<i64>,
    /// What hears of each command.
    step: &'a mut dyn FnMut(LookStep),
    /// Which conversation the look is kept as.
    chat: &'a mut Option<String>,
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
                    // Kept, so that the look is a chat of the bot.
                    "ephemeral": false,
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
                *self.chat = Some(thread.to_owned());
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
                    let turn = &message["params"]["turn"];
                    return Some(if turn["status"] == "completed" {
                        LookEnd::Done
                    } else if turn["error"]["codexErrorInfo"] == "usageLimitExceeded" {
                        LookEnd::Limited(self.resets)
                    } else {
                        LookEnd::Failed
                    });
                }
                Some(method @ ("item/started" | "item/completed")) => {
                    let ended = method == "item/completed";
                    if let Some(found) = codex_step(&message["params"]["item"], ended) {
                        (self.step)(found);
                    }
                }
                Some("account/rateLimits/updated") => {
                    self.resets = used_up(&message["params"]["rateLimits"]);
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
pub fn run_codex_look(
    mut codex: Command,
    look: &CodexLook,
    limit: Duration,
    step: &mut dyn FnMut(LookStep),
    chat: &mut Option<String>,
) -> LookEnd {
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
        resets: None,
        step,
        chat,
    };
    let end = talk.begin().and_then(|()| talk.hear(&lines, deadline));
    end.unwrap_or(if talk.asked {
        LookEnd::Failed
    } else {
        LookEnd::CouldNotStart
    })
}

/// What the events of Claude have said of a usage limit.
#[derive(Default)]
struct ClaudeLimit {
    hit: bool,
    resets: Option<i64>,
}

impl ClaudeLimit {
    fn hear(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("rate_limit_event") => {
                let limit = &event["rate_limit_info"];
                if limit["status"] == "rejected" && limit["isUsingOverage"] != true {
                    self.hit = true;
                    self.resets = limit["resetsAt"].as_i64();
                }
            }
            Some("assistant") if event["error"] == "rate_limit" => {
                // A refusal for too many requests in a moment has the same error, and names no reset.
                let said = event["message"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase();
                self.hit |= said.contains("resets") || said.contains("usage limit");
            }
            Some("result") if event["is_error"] == true => {
                // Older versions say `Claude AI usage limit reached|<seconds>`.
                let said = event["result"].as_str().unwrap_or_default();
                if let Some((_, at)) = said.split_once("usage limit reached|") {
                    self.hit = true;
                    self.resets = self.resets.or_else(|| at.trim().parse().ok());
                }
            }
            _ => {}
        }
    }

    const fn end(&self, done: bool) -> LookEnd {
        if done {
            LookEnd::Done
        } else if self.hit {
            LookEnd::Limited(self.resets)
        } else {
            LookEnd::Failed
        }
    }
}

/// Run a look with `claude`, told to print its events as `stream-json`, with `prompt` as its input, for at most
/// `limit`.
#[must_use]
pub fn run_claude_look(
    mut claude: Command,
    prompt: String,
    limit: Duration,
    step: &mut dyn FnMut(LookStep),
    chat: &mut Option<String>,
) -> LookEnd {
    let deadline = Instant::now() + limit;
    let started = claude
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = started else {
        return LookEnd::CouldNotStart;
    };
    let mut claude = Group(child);
    let (input, lines) = (claude.0.stdin.take(), lines_of(&mut claude.0));
    let (Some(mut input), Some(lines)) = (input, lines) else {
        return LookEnd::CouldNotStart;
    };
    // On its own, so that a program that does not read cannot hold back the limit.
    thread::spawn(move || input.write_all(prompt.as_bytes()));
    let mut limited = ClaudeLimit::default();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok(line) => {
                let event: Value = serde_json::from_str(line.trim()).unwrap_or_default();
                limited.hear(&event);
                if let Some(id) = event["session_id"].as_str() {
                    *chat = Some(id.to_owned());
                }
                claude_steps(&event, step);
                if event["type"] == "result" {
                    return limited.end(event["is_error"] != true);
                }
            }
            Err(RecvTimeoutError::Timeout) => return LookEnd::TimedOut,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let done = claude.0.wait().is_ok_and(|status| status.success());
    limited.end(done)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;
    use std::time::Duration;

    use super::{CodexLook, LookEnd, run_claude_look, run_codex_look, thread_config};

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
        let mut chat = None;
        let end = run_codex_look(command, &ask, limit, &mut |_| {}, &mut chat);
        // The thread of the app server is what the look is kept as.
        assert!(chat.as_deref().is_none_or(|chat| chat == "t1"));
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
        assert!(lines[2].contains("\"ephemeral\":false"), "{told}");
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
    fn a_usage_limit_of_either_agent_is_said() {
        let limited = r#"
told=$1/told
read -r line; echo '{"id":1,"result":{}}'
read -r line; read -r line; echo '{"id":2,"result":{"config":{},"origins":{}}}'
read -r line; echo '{"id":3,"result":{"thread":{"id":"t1"}}}'
read -r line; echo '{"id":4,"result":{}}'
echo '{"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":100,"resetsAt":900}}}}'
echo '{"method":"turn/completed","params":{"turn":{"status":"failed","error":{"codexErrorInfo":"usageLimitExceeded"}}}}'
"#;
        let long = Duration::from_secs(20);
        assert_eq!(
            look("limit", limited, "", long).0,
            LookEnd::Limited(Some(900))
        );

        let claude = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            run_claude_look(
                command,
                "Look around".to_owned(),
                long,
                &mut |_| {},
                &mut None,
            )
        };
        let rejected = r#"cat >/dev/null
echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":900}}'
echo '{"type":"result","is_error":true,"result":"You have hit your limit"}'"#;
        assert_eq!(claude(rejected), LookEnd::Limited(Some(900)));
        let busy = r#"echo '{"type":"assistant","error":"rate_limit","message":{"content":[{"text":"Overloaded"}]}}'
exit 1"#;
        assert_eq!(claude(busy), LookEnd::Failed);
        let done = r#"cat >/dev/null; echo '{"type":"result","is_error":false}'; sleep 30"#;
        assert_eq!(claude(done), LookEnd::Done);
        let mut slow = Command::new("sh");
        slow.args(["-c", "sleep 30"]);
        let short = Duration::from_millis(200);
        assert_eq!(
            run_claude_look(slow, String::new(), short, &mut |_| {}, &mut None),
            LookEnd::TimedOut
        );
    }

    #[test]
    fn the_steps_of_a_look_are_told() {
        let script = r#"
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"gh pr list\nx"}}]}}'
printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true}]}}'"#;
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        let mut steps = Vec::new();
        let long = Duration::from_secs(20);
        let end = run_claude_look(
            command,
            String::new(),
            long,
            &mut |step| steps.push(step),
            &mut None,
        );
        assert_eq!(end, LookEnd::Done);
        assert_eq!(steps.len(), 2, "{steps:?}");
        assert_eq!(
            (steps[0].tool.as_str(), steps[0].target.as_str()),
            ("Bash", "gh pr list")
        );
        assert_eq!(steps[1].worked, Some(false));
        let item = serde_json::json!({"type": "commandExecution", "id": "c", "status": "completed",
            "command": "/bin/bash -lc 'git status'"});
        let step = super::codex_step(&item, true).expect("a step");
        assert_eq!(
            (step.target.as_str(), step.worked),
            ("git status", Some(true))
        );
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
