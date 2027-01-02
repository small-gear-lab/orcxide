// "Test connection" of a custom ACP agent is ported from Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/main/acp/registry/acp-registry-probe.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a program that speaks the Agent Client Protocol says of itself when it is started once: its name, how it is
//! signed in to and, where it can take the conversation back, its models and commands. It runs in an empty folder
//! and is ended, with what it started, when the answer is there.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::custom_agents::{from_home, joined_arguments};
use crate::i18n::tr;

/// How long the whole test may take.
pub const LIMIT: Duration = Duration::from_secs(20);
/// How long models that were not in the answer are waited for.
const MODEL_GRACE: Duration = Duration::from_millis(2500);
const DELETE_LIMIT: Duration = Duration::from_secs(3);

/// A way of signing in that the agent names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthMethod {
    pub name: String,
    pub description: Option<String>,
    /// The variables that hold its keys.
    pub variables: Vec<String>,
    /// The command that signs in from a terminal.
    pub command: Option<String>,
    /// Where a key is had.
    pub link: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    pub name: Option<String>,
    pub version: Option<String>,
    pub sign_in_required: bool,
    pub methods: Vec<AuthMethod>,
    pub models: usize,
    pub commands: usize,
}

/// The ways of signing in among `listed`, of the agent that `command` starts.
fn methods(listed: &Value, command: &[String]) -> Vec<AuthMethod> {
    let text = |value: &Value, name: &str| {
        let found = value[name].as_str().map(str::trim);
        found.filter(|text| !text.is_empty()).map(str::to_owned)
    };
    let listed = listed.as_array().into_iter().flatten().take(16);
    listed
        .filter_map(|method| {
            let id = text(method, "id")?;
            let kind = method["type"].as_str().unwrap_or_default();
            let variables = (method["vars"].as_array().into_iter().flatten())
                .filter_map(|entry| text(entry, "name"))
                .filter(|_| kind == "env_var")
                .take(12)
                .collect();
            let command = (kind == "terminal").then(|| {
                let more = method["args"].as_array().into_iter().flatten();
                let more = more.filter_map(Value::as_str).map(str::to_owned);
                let words: Vec<String> = command.iter().cloned().chain(more).collect();
                joined_arguments(&words)
            });
            let link = text(method, "link").filter(|link| {
                kind == "env_var"
                    && link.len() <= 1024
                    && (link.starts_with("https://") || link.starts_with("http://"))
            });
            Some(AuthMethod {
                name: text(method, "name").unwrap_or(id),
                description: text(method, "description").map(|d| d.chars().take(512).collect()),
                variables,
                command,
                link,
            })
        })
        .collect()
}

/// How many models `result`, the answer to a new session or a change of its options, offers.
fn models(result: &Value) -> usize {
    let options = result["configOptions"].as_array().into_iter().flatten();
    let chosen = options
        .filter(|option| option["category"] == "model" || option["id"] == "model")
        .find_map(|option| option["options"].as_array().map(Vec::len));
    chosen.unwrap_or_else(|| {
        let listed = result["models"]["availableModels"].as_array();
        listed.map_or(0, Vec::len)
    })
}

/// The program and all it started, ended when the test is over.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(group) = rustix::process::Pid::from_raw(self.0.id().cast_signed()) {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        let _ = self.0.wait();
    }
}

/// The empty folder that the program runs in.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let name = format!(
            "orcxide-acp-probe-{}-{}",
            std::process::id(),
            now.as_nanos()
        );
        let path = std::env::temp_dir().join(name);
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Talk {
    input: ChildStdin,
    heard: Receiver<Value>,
    models: usize,
    commands: usize,
    /// What the agent wrote as its answer.
    answer: String,
}

impl Talk {
    fn hear(&mut self, message: &Value) {
        let update = &message["params"]["update"];
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => self.models = models(update).max(self.models),
            Some("agent_message_chunk") => {
                let text = update["content"]["text"].as_str().unwrap_or_default();
                // An answer that is asked for here is short.
                if self.answer.len() < 64 * 1024 {
                    self.answer.push_str(text);
                }
            }
            Some("available_commands_update") => {
                self.commands = update["availableCommands"].as_array().map_or(0, Vec::len);
            }
            _ => {}
        }
    }

    /// Ask, and wait until `deadline` for the answer: its result, or the error.
    fn ask(
        &mut self,
        id: u64,
        method: &str,
        params: &Value,
        deadline: Instant,
    ) -> Result<Result<Value, Value>, ()> {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.input, "{request}").map_err(drop)?;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self.heard.recv_timeout(left).map_err(drop)?;
            if message["method"].is_string() {
                self.hear(&message);
                // Nothing is allowed to it.
                if !message["id"].is_null() {
                    let mut reply = json!({"jsonrpc": "2.0", "id": message["id"]});
                    if message["method"] == "session/request_permission" {
                        reply["result"] = json!({"outcome": {"outcome": "cancelled"}});
                    } else {
                        reply["error"] = json!({"code": -32601, "message": "Method not found"});
                    }
                    writeln!(self.input, "{reply}").map_err(drop)?;
                }
            } else if message["id"] == id {
                return Ok(match &message["error"] {
                    Value::Null => Ok(message["result"].clone()),
                    error => Err(error.clone()),
                });
            }
        }
    }
}

/// Start `command` in `folder`: the program, what is said to it, and at its end what it complained of.
fn start(
    command: &[String],
    variables: &BTreeMap<String, String>,
    search: &OsStr,
    folder: &Path,
) -> Result<(Running, Talk, Receiver<String>), String> {
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| tr("no command").to_owned())?;
    let mut spawned = Command::new(from_home(program))
        .args(arguments.iter().map(|word| from_home(word)))
        .env("PATH", search)
        .envs(
            variables
                .iter()
                .map(|(name, value)| (name, from_home(value))),
        )
        .current_dir(folder)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    let pipes = (
        spawned.stdin.take(),
        spawned.stdout.take(),
        spawned.stderr.take(),
    );
    let running = Running(spawned);
    let (Some(input), Some(output), Some(errors)) = pipes else {
        return Err(tr("Could not reach ACP agent.").to_owned());
    };
    let (told, heard) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            if let Ok(message) = serde_json::from_slice(&line)
                && told.send(message).is_err()
            {
                return;
            }
        }
    });
    let (last, said) = mpsc::channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.take(64 * 1024).read_to_end(&mut text);
        let _ = last.send(String::from_utf8_lossy(&text).into_owned());
    });
    let talk = Talk {
        input,
        heard,
        models: 0,
        commands: 0,
        answer: String::new(),
    };
    Ok((running, talk, said))
}

/// Start `command` with `variables`, found on `search`, and ask what it is, for at most `limit`.
///
/// # Errors
///
/// Why it did not answer, in words for the user.
pub fn probe(
    command: &[String],
    variables: &BTreeMap<String, String>,
    search: &OsStr,
    limit: Duration,
) -> Result<Probe, String> {
    let deadline = Instant::now() + limit;
    let folder = Folder::new().map_err(|error| error.to_string())?;
    let (running, mut talk, said) = start(command, variables, search, &folder.0)?;
    let client = json!({
        "protocolVersion": 1,
        "clientCapabilities": {"elicitation": {"form": {}, "url": {}}},
        "clientInfo": {"name": "orcxide", "title": "orcxide", "version": env!("CARGO_PKG_VERSION")},
    });
    let initialized = talk.ask(1, "initialize", &client, deadline);
    let result = match initialized {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => return Err(error["message"].as_str().unwrap_or_default().to_owned()),
        Err(()) => {
            // Ending it closes what it wrote its complaint to.
            drop(running);
            let said = said.recv_timeout(DELETE_LIMIT).unwrap_or_default();
            let complaint = said.lines().rev().find(|line| !line.trim().is_empty());
            let complaint = complaint.map(|line| line.trim().chars().take(400).collect());
            return Err(complaint.unwrap_or_else(|| tr("Could not reach ACP agent.").to_owned()));
        }
    };
    let text = |value: &Value| {
        let found = value.as_str().map(str::trim);
        found.filter(|text| !text.is_empty()).map(str::to_owned)
    };
    let mut probe = Probe {
        name: text(&result["agentInfo"]["name"]),
        version: text(&result["agentInfo"]["version"]),
        methods: methods(&result["authMethods"], command),
        ..Probe::default()
    };
    // A conversation that cannot be deleted again is not made only to look.
    let deletes = !result["agentCapabilities"]["sessionCapabilities"]["delete"].is_null();
    if !deletes {
        return Ok(probe);
    }
    let params = json!({"cwd": folder.0, "mcpServers": []});
    match talk.ask(2, "session/new", &params, deadline) {
        Ok(Ok(session)) => {
            talk.models = models(&session).max(talk.models);
            let grace = deadline.min(Instant::now() + MODEL_GRACE);
            while talk.models == 0 {
                let left = grace.saturating_duration_since(Instant::now());
                let Ok(message) = talk.heard.recv_timeout(left) else {
                    break;
                };
                talk.hear(&message);
            }
            let id = &session["sessionId"];
            let params = json!({"sessionId": id});
            let _ = talk.ask(3, "session/delete", &params, Instant::now() + DELETE_LIMIT);
        }
        Ok(Err(error)) if error["code"] == -32000 => {
            probe.sign_in_required = true;
            let more = methods(&error["data"]["authMethods"], command);
            if !more.is_empty() {
                probe.methods = more;
            }
        }
        _ => {}
    }
    probe.models = talk.models;
    probe.commands = talk.commands;
    Ok(probe)
}

/// Start `command` in `folder`, ask it `prompt` in a conversation of its own, and give what it answers, in at most
/// `limit`.
///
/// # Errors
///
/// Why there is no answer.
pub fn ask_once(
    command: &[String],
    variables: &BTreeMap<String, String>,
    search: &OsStr,
    folder: &Path,
    prompt: &str,
    limit: Duration,
) -> Result<String, String> {
    let deadline = Instant::now() + limit;
    let (_running, mut talk, _said) = start(command, variables, search, folder)?;
    let ask = |talk: &mut Talk, id, method: &str, params: &Value| match talk
        .ask(id, method, params, deadline)
    {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(error)) => Err(error["message"].as_str().unwrap_or_default().to_owned()),
        Err(()) => Err(tr("Could not reach ACP agent.").to_owned()),
    };
    let client = json!({
        "protocolVersion": 1,
        "clientCapabilities": {},
        "clientInfo": {"name": "orcxide", "title": "orcxide", "version": env!("CARGO_PKG_VERSION")},
    });
    ask(&mut talk, 1, "initialize", &client)?;
    let params = json!({"cwd": folder, "mcpServers": []});
    let session = ask(&mut talk, 2, "session/new", &params)?;
    let params = json!({
        "sessionId": session["sessionId"],
        "prompt": [{"type": "text", "text": prompt}],
    });
    ask(&mut talk, 3, "session/prompt", &params)?;
    Ok(talk.answer)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::time::Duration;

    use super::{AuthMethod, probe};

    fn run(script: &str, limit: Duration) -> Result<super::Probe, String> {
        let command = ["/bin/sh", "-c", script].map(str::to_owned);
        probe(
            &command,
            &BTreeMap::new(),
            OsStr::new("/usr/bin:/bin"),
            limit,
        )
    }

    #[test]
    fn an_agent_says_what_it_is_and_its_conversation_is_deleted() {
        let long = Duration::from_secs(20);
        let script = r#"
read -r line
echo '{"id":1,"result":{"agentInfo":{"name":"Vibe","version":"1.2"},"agentCapabilities":{"sessionCapabilities":{"delete":{}}},"authMethods":[{"id":"key","type":"env_var","vars":[{"name":"VIBE_KEY"}],"link":"https://example.com/keys"}]}}'
read -r line
echo '{"method":"session/update","params":{"update":{"sessionUpdate":"available_commands_update","availableCommands":[{},{}]}}}'
echo '{"id":2,"result":{"sessionId":"s","models":{"availableModels":[{},{},{}]}}}'
read -r line
case $line in *session/delete*) echo '{"id":3,"result":{}}';; esac
"#;
        let found = run(script, long).expect("probe");
        assert_eq!((found.models, found.commands), (3, 2));
        assert_eq!(found.name.as_deref(), Some("Vibe"));
        assert_eq!(found.version.as_deref(), Some("1.2"));
        let method = AuthMethod {
            name: "key".to_owned(),
            variables: vec!["VIBE_KEY".to_owned()],
            link: Some("https://example.com/keys".to_owned()),
            ..AuthMethod::default()
        };
        assert_eq!(found.methods, [method]);

        // Without a way to delete it, no conversation is made.
        let plain = r#"read -r line
echo '{"id":1,"result":{"authMethods":[{"id":"t","name":"Terminal","type":"terminal","args":["login"]}]}}'
read -r line && echo "$line" >&2
"#;
        let found = run(plain, long).expect("probe");
        assert_eq!(found.models, 0);
        let command = found.methods[0].command.as_deref().expect("command");
        assert!(command.ends_with(" login"), "{command}");

        let failed = run("echo 'vibe: not signed in' >&2; exit 1", long);
        assert_eq!(failed, Err("vibe: not signed in".to_owned()));
        let slow = run("sleep 30", Duration::from_millis(200));
        assert_eq!(slow, Err("Could not reach ACP agent.".to_owned()));
    }
}
