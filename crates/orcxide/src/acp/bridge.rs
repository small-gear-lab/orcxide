// The messages of the Agent Client Protocol and what a chat does with them follow Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/acp/protocol/acp-session-runtime-options.ts
//   src/main/acp/timeline/acp-session-update.ts
//   src/main/acp/turns/ (prompting, stopping, steering and permission requests)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One conversation with an agent over the Agent Client Protocol, run in a terminal: what is typed there is sent to
//! the agent, what the agent says is printed and kept in a record that the chat view reads, and the state of the
//! conversation is reported as the hooks of other agents report theirs.

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value, json};

use super::input::Input;
use super::steering::{self, Outcome, Steering};
use super::subagents;
use crate::i18n::{tr, trf};
use crate::status::{keep_session, permission_file, report};

/// The most of a picture that is sent with a message.
const PICTURE: u64 = 10 * 1024 * 1024;

/// How the conversation is to be started.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub agent: String,
    /// Allow whatever the agent asks for.
    pub full_access: bool,
    /// The mode that holds the agent to the permissions, until it has taken it: nothing is sent before. Empty
    /// where the agent has none for them.
    pub mode: Option<String>,
    pub model: Option<String>,
    /// The conversation to go on with.
    pub resume: Option<String>,
    pub prompt: Option<String>,
    pub directory: PathBuf,
    /// Where the records of chats are kept.
    pub records: PathBuf,
    /// The file that the state is reported in.
    pub status: Option<PathBuf>,
    /// The command that signs the agent in.
    pub login: String,
    /// The `OPENCODE_CONFIG_CONTENT` that the agent is started with, when it is `OpenCode` and is to be told.
    pub opencode_config: Option<String>,
}

/// What a request to the agent was for.
#[derive(Debug)]
enum Asked {
    Initialize,
    SignIn,
    Open {
        loading: bool,
    },
    Model,
    /// The mode that holds it to the permissions.
    Permission,
    Prompt,
    /// Whether `session/steer` is there.
    Probe,
    Steer,
}

/// Words that wait to be given to the agent.
struct Waiting {
    text: String,
    pictures: Vec<PathBuf>,
    /// Only the end of the turn takes them.
    held: bool,
}

/// Words that were given to steer with, until the agent says what became of them.
struct Steered {
    words: Waiting,
    /// The turn was stopped since: they are not sent again.
    stopped: bool,
}

#[derive(Debug)]
struct Permission {
    /// The id of the request of the agent.
    id: Value,
    allow: Option<String>,
    always: Option<String>,
    reject: Option<String>,
}

// What the agent can and what goes on are each a yes or a no of their own.
#[allow(clippy::struct_excessive_bools)]
pub struct Bridge<A: Write, S: Write> {
    start: Start,
    agent: A,
    screen: S,
    record: Option<fs::File>,
    session: Option<String>,
    asked: Vec<(u64, Asked)>,
    next: u64,
    /// What was typed and not sent yet.
    line: String,
    pictures: Vec<PathBuf>,
    queue: VecDeque<Waiting>,
    working: bool,
    steering: Steering,
    steered: Option<Steered>,
    /// The prompts that run; more than one only where a prompt steers.
    prompts: u32,
    /// What Hermes writes on taking a `/steer`, which is not shown.
    receipt: Option<String>,
    /// The turn is cancelled so that what was refused can go.
    cancelled_to_steer: bool,
    /// The conversation is over. What is typed goes nowhere, and above all not to the shell that would follow.
    ended: bool,
    permission: Option<Permission>,
    takes_pictures: bool,
    can_load: bool,
    /// The way of signing in that the protocol offers and that needs nobody.
    auth: Option<String>,
    /// The conversation is being told again, and is in the record already.
    replaying: bool,
    /// The last words of the turn, for what a notification says.
    reply: String,
    /// The id and the choices of the setting that chooses the model, when there is one.
    model_option: Option<String>,
    /// The mode and the level of effort that the agent offers to set.
    selects: Vec<Select>,
    /// The calls of Droid that are subagents.
    tasks: BTreeSet<String>,
}

/// A setting of the agent that is chosen from a list.
struct Select {
    /// `mode` or `effort`: the command of the chat that sets it.
    name: &'static str,
    /// The id of its configuration option; `None` for the modes of the protocol, which have a request of their own.
    option: Option<String>,
    current: Option<String>,
    choices: Vec<(String, String)>,
}

/// The settings among the configuration options and the modes of `result`.
fn selects_of(result: &Value) -> Vec<Select> {
    let text =
        |value: &Value, name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
    let listed = |value: &Value, list: &str, id: &str| {
        let rows = value
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        rows.filter_map(|row| {
            let id = text(row, id)?;
            let name = text(row, "name").unwrap_or_else(|| id.clone());
            Some((id, name))
        })
        .collect::<Vec<_>>()
    };
    let options = result.get("configOptions").and_then(Value::as_array);
    let mut selects: Vec<Select> = Vec::new();
    for option in options.into_iter().flatten() {
        let kind = text(option, "category").or_else(|| text(option, "id"));
        let name = match kind.as_deref() {
            Some("mode") => "mode",
            Some("thought_level" | "effort") => "effort",
            _ => continue,
        };
        selects.push(Select {
            name,
            option: text(option, "id"),
            current: text(option, "currentValue"),
            choices: listed(option, "options", "value"),
        });
    }
    if let Some(modes) = result.get("modes")
        && !selects.iter().any(|select| select.name == "mode")
    {
        selects.push(Select {
            name: "mode",
            option: None,
            current: text(modes, "currentModeId"),
            choices: listed(modes, "availableModes", "id"),
        });
    }
    selects.retain(|select| !select.choices.is_empty());
    selects
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What may be printed: an agent does not get to send the terminal commands.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn text_of(content: &Value) -> Option<&str> {
    content.get("text").and_then(Value::as_str)
}

/// What a call of the protocol is for the chat: a name and an input as the other agents give them.
fn call_of(call: &Value) -> (String, Value) {
    let text = |name| call.get(name).and_then(Value::as_str);
    let raw = call.get("rawInput").filter(|input| !input.is_null());
    let content = call.get("content").and_then(Value::as_array);
    // An edit shows as its lines.
    let diff = content
        .into_iter()
        .flatten()
        .find(|part| part.get("type").and_then(Value::as_str) == Some("diff"));
    if let Some(diff) = diff {
        let part = |name| diff.get(name).and_then(Value::as_str);
        let old = part("oldText");
        let input = json!({
            "file_path": part("path"),
            "old_string": old.unwrap_or_default(),
            "new_string": part("newText").unwrap_or_default(),
            "content": part("newText").unwrap_or_default(),
        });
        let name = if old.is_some() { "Edit" } else { "Write" };
        return (name.to_owned(), input);
    }
    let command = raw.and_then(|raw| raw.get("command"));
    if text("kind") == Some("execute") && command.is_some() {
        return ("Bash".to_owned(), raw.cloned().unwrap_or_default());
    }
    let name = text("title")
        .or_else(|| text("kind"))
        .unwrap_or("tool")
        .to_owned();
    (name, raw.cloned().unwrap_or_else(|| json!({})))
}

/// What a finished call printed.
fn printed(call: &Value) -> String {
    let content = call.get("content").and_then(Value::as_array);
    let words: Vec<&str> = content
        .into_iter()
        .flatten()
        .filter_map(|part| part.get("content").and_then(text_of))
        .collect();
    if !words.is_empty() {
        return words.join("\n");
    }
    match call.get("rawOutput") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

impl Waiting {
    const fn new(text: String, pictures: Vec<PathBuf>) -> Self {
        Self {
            text,
            pictures,
            held: false,
        }
    }
}

impl<A: Write, S: Write> Bridge<A, S> {
    pub const fn new(start: Start, agent: A, screen: S) -> Self {
        Self {
            start,
            agent,
            screen,
            record: None,
            session: None,
            asked: Vec::new(),
            next: 0,
            line: String::new(),
            pictures: Vec::new(),
            queue: VecDeque::new(),
            working: false,
            steering: Steering::None,
            steered: None,
            prompts: 0,
            receipt: None,
            cancelled_to_steer: false,
            ended: false,
            permission: None,
            takes_pictures: false,
            can_load: false,
            auth: None,
            replaying: false,
            reply: String::new(),
            model_option: None,
            selects: Vec::new(),
            tasks: BTreeSet::new(),
        }
    }

    fn of_agent(&self) -> &str {
        self.start.agent.split(':').next().unwrap_or_default()
    }

    pub fn begin(&mut self) -> io::Result<()> {
        if let Some(prompt) = self.start.prompt.take() {
            // What is typed here shows as it is typed; this was not.
            self.show(&format!("> {prompt}\n"))?;
            self.queue.push_back(Waiting::new(prompt, Vec::new()));
        }
        if let Some(status) = &self.start.status {
            crate::subagents::forget(status)?;
        }
        self.show(&format!("{}\n", tr("Connecting…")))?;
        let mut client = json!({
            "fs": {"readTextFile": false, "writeTextFile": false},
            "terminal": false,
        });
        subagents::capabilities(self.of_agent(), &mut client);
        self.ask(
            Asked::Initialize,
            "initialize",
            &json!({
                "protocolVersion": 1,
                "clientCapabilities": client,
                "clientInfo": {
                    "name": "orcxide",
                    "title": "orcxide",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            }),
        )
    }

    fn show(&mut self, text: &str) -> io::Result<()> {
        self.screen.write_all(printable(text).as_bytes())?;
        self.screen.flush()
    }

    fn tell(&mut self, message: &Value) -> io::Result<()> {
        writeln!(self.agent, "{message}")?;
        self.agent.flush()
    }

    fn ask(&mut self, asked: Asked, method: &str, params: &Value) -> io::Result<()> {
        self.next += 1;
        self.asked.push((self.next, asked));
        let request =
            json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params});
        self.tell(&request)
    }

    /// Put a line into the record, when there is a conversation.
    fn keep(&mut self, mut line: Value) {
        let Some(record) = self.record.as_mut().filter(|_| !self.replaying) else {
            return;
        };
        line["at"] = now().into();
        // A record that cannot be written only leaves the chat behind: the terminal shows all.
        let _ = writeln!(record, "{line}");
    }

    fn report(&self, state: &str) {
        if let Some(status) = &self.start.status {
            let _ = report(status, &[state.to_owned()]);
        }
    }

    fn said(&self, state: &str, payload: &Value) {
        if let Some(status) = &self.start.status {
            let _ = crate::said::keep(status, state, &payload.to_string());
        }
    }

    /// Open the record of the conversation `id` and say which it is.
    fn opened(&mut self, id: &str) -> io::Result<()> {
        // The id names a file and becomes an argument of a command.
        let safe = !id.is_empty()
            && id.len() <= 200
            && !id.starts_with(['-', '.'])
            && !id.contains('/')
            && !id.chars().any(char::is_control);
        if !safe {
            return Err(io::Error::other(tr(
                "The agent gave its conversation an id that cannot be kept.",
            )));
        }
        let directory = self.start.records.join(&self.start.agent);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let path = directory.join(format!("{id}.jsonl"));
        self.record = Some(
            fs::OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o600)
                .open(&path)?,
        );
        self.session = Some(id.to_owned());
        if let Some(status) = &self.start.status {
            keep_session(status, &self.start.agent, id)?;
            fs::write(
                status.with_extension("transcript"),
                path.to_string_lossy().as_bytes(),
            )?;
            fs::write(marker(status), path.to_string_lossy().as_bytes())?;
        }
        Ok(())
    }

    /// Ask for the conversation: the one to go on with, or a new one.
    fn open(&mut self) -> io::Result<()> {
        let directory = self.start.directory.to_string_lossy().into_owned();
        let mut params = json!({"cwd": directory, "mcpServers": []});
        let resume = self.start.resume.clone().filter(|_| self.can_load);
        let Some(id) = resume else {
            if self.start.resume.is_some() {
                let words = tr(
                    "This agent cannot go on with an earlier conversation, so this is a new one.",
                );
                self.show(&format!("{words}\n"))?;
            }
            return self.ask(Asked::Open { loading: false }, "session/new", &params);
        };
        params["sessionId"] = id.clone().into();
        let kept = self
            .start
            .records
            .join(&self.start.agent)
            .join(format!("{id}.jsonl"));
        let replaying = kept.metadata().is_ok_and(|m| m.len() > 0);
        self.opened(&id)?;
        // What is in the record already is not put into it again.
        self.replaying = replaying;
        self.ask(Asked::Open { loading: true }, "session/load", &params)
    }

    fn ready(&mut self, result: &Value) -> io::Result<()> {
        let options = result.get("configOptions").and_then(Value::as_array);
        self.models(result, options.map_or(&[][..], Vec::as_slice));
        self.settings(result);
        if self.start.mode.is_some() {
            return self.hold();
        }
        self.readied()
    }

    /// Set the mode that holds the agent to the permissions; without one, the conversation does not go on.
    fn hold(&mut self) -> io::Result<()> {
        let mode = self.start.mode.clone().unwrap_or_default();
        let Some(session) = self.session.clone().filter(|_| !mode.is_empty()) else {
            return self.unheld(tr(
                "This agent has no mode for the chosen permissions. Set one in Settings, under Agents.",
            ));
        };
        let select = self.selects.iter().find(|select| select.name == "mode");
        match select.and_then(|select| select.option.clone()) {
            Some(option) => self.ask(
                Asked::Permission,
                "session/set_config_option",
                &json!({"sessionId": session, "configId": option, "value": mode}),
            ),
            None => self.ask(
                Asked::Permission,
                "session/set_mode",
                &json!({"sessionId": session, "modeId": mode}),
            ),
        }
    }

    /// Nothing is sent to an agent that may do more than was chosen.
    fn unheld(&mut self, why: &str) -> io::Result<()> {
        self.keep(json!({"type": "error", "text": why}));
        self.show(&format!("\n{why}\n"))?;
        self.over();
        Ok(())
    }

    /// The agent took the mode: an option says so in its answer.
    fn held(&mut self, result: &Value) -> io::Result<()> {
        let wanted = self.start.mode.take().unwrap_or_default();
        let listed = result.get("configOptions").is_some();
        self.settings(result);
        let select = self.selects.iter_mut().find(|select| select.name == "mode");
        if let Some(select) = select {
            if !listed {
                select.current = Some(wanted);
            } else if select.current.as_deref() != Some(&wanted) {
                return self.unheld(tr("Permission mode could not be confirmed"));
            }
        }
        self.note_settings();
        self.readied()
    }

    fn readied(&mut self) -> io::Result<()> {
        let words = tr("Ready. Type a message and press Enter; Escape stops a turn.");
        self.show(&format!("{words}\n"))?;
        self.report("done");
        if self.of_agent() == "codebuddy" {
            self.ask(Asked::Probe, "session/steer", &json!({}))?;
        }
        if let Some(model) = self.start.model.take() {
            return self.choose_model(&model);
        }
        self.send_next()
    }

    /// Keep the models that the agent offers, for the menu of the chat.
    fn models(&mut self, result: &Value, options: &[Value]) {
        let text =
            |value: &Value, name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
        let choosing = options.iter().find(|option| {
            text(option, "category").as_deref() == Some("model")
                || text(option, "id").as_deref() == Some("model")
        });
        let (current, offered): (Option<String>, Vec<Value>) = if let Some(option) = choosing {
            self.model_option = text(option, "id");
            let choices = option.get("options").and_then(Value::as_array);
            let offered = choices.into_iter().flatten().filter_map(|choice| {
                let id = text(choice, "value")?;
                let name = text(choice, "name").unwrap_or_else(|| id.clone());
                Some(json!({"id": id, "name": name}))
            });
            (text(option, "currentValue"), offered.collect())
        } else {
            let models = result.get("models");
            let listed = models
                .and_then(|m| m.get("availableModels"))
                .and_then(Value::as_array);
            let offered = listed.into_iter().flatten().filter_map(|model| {
                let id = text(model, "modelId")?;
                let name = text(model, "name").unwrap_or_else(|| id.clone());
                Some(json!({"id": id, "name": name}))
            });
            (
                models.and_then(|m| text(m, "currentModelId")),
                offered.collect(),
            )
        };
        if let Some(current) = &current {
            self.keep(json!({"type": "model", "id": current}));
        }
        if let Some(status) = &self.start.status
            && !offered.is_empty()
        {
            note(status, "model", json!(current));
            note(status, "models", json!(offered));
        }
    }

    fn choose_model(&mut self, model: &str) -> io::Result<()> {
        let Some(session) = self.session.clone() else {
            self.start.model = Some(model.to_owned());
            return Ok(());
        };
        self.keep(json!({"type": "model", "id": model}));
        if let Some(status) = &self.start.status {
            note(status, "model", json!(model));
        }
        match self.model_option.clone() {
            Some(option) => self.ask(
                Asked::Model,
                "session/set_config_option",
                &json!({"sessionId": session, "configId": option, "value": model}),
            ),
            None => self.ask(
                Asked::Model,
                "session/set_model",
                &json!({"sessionId": session, "modelId": model}),
            ),
        }
    }

    /// Take over the settings that `result` lists, where it lists any, and put them in the menu of the chat.
    fn settings(&mut self, result: &Value) {
        let listed = selects_of(result);
        if listed.is_empty() {
            return;
        }
        self.selects = listed;
        self.note_settings();
    }

    fn note_settings(&self) {
        let Some(status) = &self.start.status else {
            return;
        };
        for select in &self.selects {
            let choices: Vec<Value> = select
                .choices
                .iter()
                .map(|(id, name)| json!({"id": id, "name": name}))
                .collect();
            let kept = json!({"current": select.current, "choices": choices});
            note(status, select.name, kept);
        }
    }

    /// Set the setting `name` to `value`; false when the agent does not offer that, so that the line is its own.
    fn choose_setting(&mut self, name: &str, value: &str) -> io::Result<bool> {
        let Some(session) = self.session.clone() else {
            return Ok(false);
        };
        let offered = |select: &&mut Select| {
            select.name == name && select.choices.iter().any(|(id, _)| id == value)
        };
        let Some(select) = self.selects.iter_mut().find(offered) else {
            return Ok(false);
        };
        select.current = Some(value.to_owned());
        let option = select.option.clone();
        self.note_settings();
        match option {
            Some(option) => self.ask(
                Asked::Model,
                "session/set_config_option",
                &json!({"sessionId": session, "configId": option, "value": value}),
            ),
            None => self.ask(
                Asked::Model,
                "session/set_mode",
                &json!({"sessionId": session, "modeId": value}),
            ),
        }?;
        Ok(true)
    }

    fn send_next(&mut self) -> io::Result<()> {
        // What was given to steer with goes first, or not at all.
        // Nor before the agent is held to the permissions.
        if self.session.is_none() || self.steered.is_some() || self.start.mode.is_some() {
            return Ok(());
        }
        if self.working {
            return self.steer_next();
        }
        let Some(next) = self.queue.pop_front() else {
            return Ok(());
        };
        self.working = true;
        self.reply.clear();
        let shown = self.sent_words(&next);
        self.said("working", &json!({"prompt": shown}));
        self.report("working");
        self.prompt(&next)
    }

    /// Give what waits to the turn that runs, as far as the agent takes it.
    fn steer_next(&mut self) -> io::Result<()> {
        while self.steered.is_none() {
            let Some(next) = self.queue.front_mut().filter(|next| !next.held) else {
                return Ok(());
            };
            if self.steering == Steering::None {
                return Ok(());
            }
            let agent = self.start.agent.split(':').next().unwrap_or_default();
            let pictures = !next.pictures.is_empty();
            if steering::only_as_prompt(self.steering, agent, &next.text, pictures) {
                next.held = true;
                return Ok(());
            }
            let Some(next) = self.queue.pop_front() else {
                return Ok(());
            };
            let session = self.session.clone().unwrap_or_default();
            match self.steering {
                Steering::Prompt => {
                    self.sent_words(&next);
                    self.prompt(&next)?;
                    continue;
                }
                Steering::Extension => {
                    let prompt = self.content(&next);
                    let params = json!({"sessionId": session, "prompt": prompt});
                    self.ask(Asked::Steer, "_session/steering", &params)?;
                }
                Steering::Session => {
                    let blocks = self.content(&next);
                    let params = json!({
                        "sessionId": session,
                        "contentBlocks": blocks,
                        "clientUserMessageId": format!("orcxide-{}", self.next + 1),
                    });
                    self.ask(Asked::Steer, "session/steer", &params)?;
                }
                Steering::Command => {
                    self.receipt = Some(steering::receipt(&next.text));
                    let command = format!("/steer {}", next.text);
                    let prompt = json!([{"type": "text", "text": command}]);
                    let params = json!({"sessionId": session, "prompt": prompt});
                    self.ask(Asked::Steer, "session/prompt", &params)?;
                }
                Steering::None => {}
            }
            self.steered = Some(Steered {
                words: next,
                stopped: false,
            });
        }
        Ok(())
    }

    /// Take what the agent says of the words that were to steer it.
    fn steered(&mut self, reply: Result<&Value, &Value>) -> io::Result<()> {
        let Some(Steered { mut words, stopped }) = self.steered.take() else {
            return Ok(());
        };
        self.receipt = None;
        let agent = self.start.agent.split(':').next().unwrap_or_default();
        match steering::outcome(self.steering, agent, reply) {
            Outcome::Injected => {
                self.sent_words(&words);
            }
            // Sending them again could deliver them twice.
            Outcome::Unknown => {
                let why = tr("ACP steering delivery could not be confirmed");
                self.keep(json!({"type": "error", "text": why}));
                self.show(&format!("\n{why}\n"))?;
            }
            outcome => {
                if !stopped {
                    words.held = true;
                    self.queue.push_front(words);
                    if outcome == Outcome::Refused && self.working {
                        self.cancelled_to_steer = true;
                        self.cancel()?;
                    }
                }
            }
        }
        self.send_next()
    }

    /// Keep in the record what the user said, and give it back as it shows there.
    fn sent_words(&mut self, words: &Waiting) -> String {
        let mut shown: Vec<String> = words
            .pictures
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        shown.extend((!words.text.is_empty()).then(|| words.text.clone()));
        let shown = shown.join("\n");
        self.keep(json!({"type": "user", "text": shown}));
        shown
    }

    /// The words and pictures as the content of a prompt.
    fn content(&self, words: &Waiting) -> Vec<Value> {
        let mut prompt = Vec::new();
        for picture in &words.pictures {
            match self.picture(picture) {
                Some(content) => prompt.push(content),
                // The agent can read it itself.
                None => prompt.push(json!({"type": "text", "text": picture.to_string_lossy()})),
            }
        }
        if !words.text.is_empty() {
            prompt.push(json!({"type": "text", "text": words.text}));
        }
        prompt
    }

    fn prompt(&mut self, words: &Waiting) -> io::Result<()> {
        let prompt = self.content(words);
        let session = self.session.clone().unwrap_or_default();
        self.prompts += 1;
        self.ask(
            Asked::Prompt,
            "session/prompt",
            &json!({"sessionId": session, "prompt": prompt}),
        )
    }

    /// A picture as the protocol takes it, when the agent takes pictures.
    fn picture(&self, path: &Path) -> Option<Value> {
        let mime = picture_type(path)?;
        let small = fs::metadata(path).ok()?.len() <= PICTURE;
        if !self.takes_pictures || !small {
            return None;
        }
        let data = base64::engine::general_purpose::STANDARD.encode(fs::read(path).ok()?);
        Some(json!({"type": "image", "mimeType": mime, "data": data}))
    }

    pub fn typed(&mut self, input: Input) -> io::Result<()> {
        if self.permission.is_some() {
            return match input {
                Input::Char('1') => self.answer(|p| p.allow.clone()),
                Input::Char('2') => self.answer(|p| p.always.clone()),
                Input::Escape => self.answer(|p| p.reject.clone()),
                _ => Ok(()),
            };
        }
        match input {
            Input::Char(c) => {
                self.line.push(c);
                self.show(c.encode_utf8(&mut [0; 4]))?;
            }
            Input::Paste(text) => {
                // A path of a picture that is pasted alone attaches the picture.
                let path = PathBuf::from(unquoted(&text));
                if path.is_absolute() && picture_type(&path).is_some() && path.is_file() {
                    self.show(&format!("[{}]", path.display()))?;
                    self.pictures.push(path);
                } else {
                    self.show(&text)?;
                    self.line.push_str(&text);
                }
            }
            Input::Backspace => {
                if self.line.pop().is_some() {
                    self.screen.write_all(b"\x08 \x08")?;
                    self.screen.flush()?;
                }
            }
            Input::Clear => {
                self.line.clear();
                self.screen.write_all(b"\r\x1b[K")?;
                self.screen.flush()?;
            }
            Input::Enter => return self.entered(),
            Input::Escape => return self.stop(),
            Input::Told(_) | Input::End => {}
        }
        Ok(())
    }

    fn entered(&mut self) -> io::Result<()> {
        let line = std::mem::take(&mut self.line).trim().to_owned();
        let pictures = std::mem::take(&mut self.pictures);
        self.show("\n")?;
        if line.is_empty() && pictures.is_empty() {
            return Ok(());
        }
        if self.ended {
            let words = tr("The agent ended.");
            self.keep(json!({"type": "error", "text": words}));
            return self.show(&format!("{words}\n"));
        }
        if let Some(model) = line.strip_prefix("/model ") {
            return self.choose_model(model.trim());
        }
        for name in ["mode", "effort"] {
            let command = format!("/{name} ");
            if let Some(value) = line.strip_prefix(&command)
                && self.choose_setting(name, value.trim())?
            {
                return Ok(());
            }
        }
        self.queue.push_back(Waiting::new(line, pictures));
        self.send_next()
    }

    /// Stop the turn, as the key of the agents of a terminal does.
    fn stop(&mut self) -> io::Result<()> {
        if !self.working {
            return Ok(());
        }
        // What waits is not for an agent that was stopped.
        self.queue.clear();
        self.cancelled_to_steer = false;
        if let Some(steered) = &mut self.steered {
            steered.stopped = true;
        }
        self.cancel()
    }

    fn cancel(&mut self) -> io::Result<()> {
        let session = self.session.clone().unwrap_or_default();
        self.tell(&json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": session},
        }))
    }

    fn answer(&mut self, choose: impl Fn(&Permission) -> Option<String>) -> io::Result<()> {
        let Some(permission) = self.permission.take() else {
            return Ok(());
        };
        let Some(option) = choose(&permission) else {
            self.permission = Some(permission);
            return Ok(());
        };
        self.outcome(
            &permission.id,
            &json!({"outcome": "selected", "optionId": option}),
        )?;
        self.withdraw_permission();
        self.report("working");
        Ok(())
    }

    fn outcome(&mut self, id: &Value, outcome: &Value) -> io::Result<()> {
        let result = json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}});
        self.tell(&result)
    }

    fn withdraw_permission(&self) {
        if let Some(status) = &self.start.status {
            let _ = fs::remove_file(permission_file(status));
        }
    }

    /// Take one message of the agent.
    pub fn heard(&mut self, message: &Value) -> io::Result<()> {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").filter(|id| !id.is_null());
        let params = message.get("params").unwrap_or(&Value::Null);
        match (method, id) {
            (Some("session/update"), _) => {
                self.update(params.get("update").unwrap_or(&Value::Null))
            }
            (Some("session/request_permission"), Some(id)) => {
                self.permission_asked(id.clone(), params)
            }
            (Some(method), None) => {
                self.subagent(subagents::of_message(method, params));
                Ok(())
            }
            // Nothing else was offered to the agent.
            (Some(_), Some(id)) => self.tell(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "Method not found"},
            })),
            (None, Some(id)) => {
                let at = id
                    .as_u64()
                    .and_then(|id| self.asked.iter().position(|(n, _)| *n == id));
                let Some(at) = at else {
                    return Ok(());
                };
                let (_, asked) = self.asked.remove(at);
                if let Some(error) = message.get("error") {
                    match asked {
                        // A `CodeBuddy` that has the method refuses empty words as invalid.
                        Asked::Probe => {
                            if error.get("code").and_then(Value::as_i64) == Some(-32602) {
                                self.steering = Steering::Session;
                            }
                            self.send_next()
                        }
                        Asked::Steer => self.steered(Err(error)),
                        _ => self.failed(&asked, error),
                    }
                } else {
                    let result = message.get("result").unwrap_or(&Value::Null);
                    self.answered(&asked, result)
                }
            }
            // What is no message.
            (None, None) => Ok(()),
        }
    }

    fn answered(&mut self, asked: &Asked, result: &Value) -> io::Result<()> {
        match asked {
            Asked::Initialize => {
                let capability = |path| result.pointer(path) == Some(&Value::Bool(true));
                self.takes_pictures = capability("/agentCapabilities/promptCapabilities/image");
                self.can_load = capability("/agentCapabilities/loadSession");
                self.steering = steering::announced(self.of_agent(), result);
                // A chat that can go on later may be stopped while it sits idle.
                if let Some(status) = &self.start.status {
                    let file = status.with_extension("loads");
                    let _ = if self.can_load {
                        std::fs::write(file, "")
                    } else {
                        std::fs::remove_file(file)
                    };
                }
                let methods = result.get("authMethods").and_then(Value::as_array);
                let offered: Vec<&str> = methods
                    .into_iter()
                    .flatten()
                    .filter_map(|method| method.get("id").and_then(Value::as_str))
                    .collect();
                // As Orca signs Grok in: with the key of the environment, or else the sign-in it keeps.
                let key = std::env::var_os("XAI_API_KEY").is_some_and(|key| !key.is_empty());
                self.auth = (self.start.agent == "grok")
                    .then(|| {
                        ["xai.api_key", "cached_token"]
                            .into_iter()
                            .filter(|method| key || *method != "xai.api_key")
                            .find(|method| offered.contains(method))
                    })
                    .flatten()
                    .map(str::to_owned);
                match self.auth.clone() {
                    Some(method) => {
                        self.ask(Asked::SignIn, "authenticate", &json!({"methodId": method}))
                    }
                    None => self.open(),
                }
            }
            Asked::SignIn => self.open(),
            &Asked::Open { loading } => {
                self.replaying = false;
                if !loading {
                    let id = result.get("sessionId").and_then(Value::as_str);
                    self.opened(id.unwrap_or_default())?;
                }
                self.ready(result)
            }
            Asked::Model => {
                let options = result.get("configOptions").and_then(Value::as_array);
                if let Some(options) = options {
                    self.models(&Value::Null, options);
                }
                self.settings(result);
                self.send_next()
            }
            Asked::Permission => self.held(result),
            Asked::Probe => self.send_next(),
            Asked::Steer => self.steered(Ok(result)),
            Asked::Prompt => {
                self.prompts = self.prompts.saturating_sub(1);
                // A prompt that steers leaves the turn to the last one.
                if self.prompts > 0 {
                    return Ok(());
                }
                let to_steer = std::mem::take(&mut self.cancelled_to_steer);
                if !to_steer
                    && result.get("stopReason").and_then(Value::as_str) == Some("cancelled")
                {
                    self.keep(json!({"type": "interrupted"}));
                    self.show(&format!("\n{}\n", tr("Interrupted")))?;
                }
                self.turn_over()
            }
        }
    }

    fn failed(&mut self, asked: &Asked, error: &Value) -> io::Result<()> {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_else(|| tr("The agent reported an error."));
        // The code with which an agent says that it is not signed in.
        let signed_out = error.get("code").and_then(Value::as_i64) == Some(-32000)
            && matches!(asked, Asked::Open { .. } | Asked::SignIn);
        let words = if signed_out && !self.start.login.is_empty() {
            let sign_in = trf(
                "Sign in with `{}` in a terminal, then start the chat again.",
                &[&self.start.login],
            );
            format!("{message}\n{sign_in}")
        } else {
            message.to_owned()
        };
        if matches!(asked, Asked::Permission) {
            let unconfirmed = tr("Permission mode could not be confirmed");
            return self.unheld(&format!("{unconfirmed}: {words}"));
        }
        self.replaying = false;
        self.keep(json!({"type": "error", "text": words}));
        self.show(&format!("\n{words}\n"))?;
        match asked {
            Asked::Prompt => {
                self.prompts = self.prompts.saturating_sub(1);
                if self.prompts > 0 {
                    return Ok(());
                }
                self.turn_over()
            }
            // Taken where they come.
            Asked::Probe | Asked::Steer | Asked::Model => self.send_next(),
            // Without a conversation there is nothing more to do.
            Asked::Initialize | Asked::SignIn | Asked::Open { .. } | Asked::Permission => {
                self.over();
                Ok(())
            }
        }
    }

    fn over(&mut self) {
        if let Some(status) = &self.start.status {
            let _ = crate::subagents::forget(status);
        }
        self.ended = true;
        self.working = false;
        self.permission = None;
        self.queue.clear();
        self.steered = None;
        self.receipt = None;
        self.prompts = 0;
        self.withdraw_permission();
        self.report("done");
    }

    fn turn_over(&mut self) -> io::Result<()> {
        self.working = false;
        self.permission = None;
        self.withdraw_permission();
        self.said("done", &json!({"last_assistant_message": self.reply}));
        self.report("done");
        self.send_next()
    }

    fn update(&mut self, update: &Value) -> io::Result<()> {
        let kind = update.get("sessionUpdate").and_then(Value::as_str);
        let content = update.get("content").unwrap_or(&Value::Null);
        match kind {
            Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
                let Some(text) = text_of(content) else {
                    return Ok(());
                };
                let thought = kind == "agent_thought_chunk";
                if !thought && self.receipt.as_deref() == Some(text) {
                    self.receipt = None;
                    return Ok(());
                }
                let role = if thought { "thought" } else { "assistant" };
                self.keep(json!({"type": "chunk", "role": role, "text": text}));
                if !thought && !self.replaying {
                    self.reply.push_str(text);
                    self.show(text)?;
                }
            }
            // Only a conversation that is told again says what the user said.
            Some("user_message_chunk") => {
                if let Some(text) = text_of(content) {
                    self.keep(json!({"type": "user", "text": text}));
                }
            }
            Some("tool_call" | "tool_call_update") => self.tool(update)?,
            Some("plan") => {
                self.keep(json!({"type": "plan", "entries": update.get("entries")}));
            }
            Some("usage_update") => {
                self.keep(json!({
                    "type": "usage",
                    "used": update.get("used"),
                    "size": update.get("size"),
                }));
            }
            Some("config_option_update") => {
                if let Some(options) = update.get("configOptions").and_then(Value::as_array) {
                    self.models(&Value::Null, options);
                }
                self.settings(update);
            }
            Some("current_mode_update") => {
                let now = update.get("currentModeId").and_then(Value::as_str);
                if let Some(select) = self.selects.iter_mut().find(|s| s.name == "mode") {
                    select.current = now.map(str::to_owned);
                    self.note_settings();
                }
            }
            Some("available_commands_update") => {
                let rows = update.get("availableCommands").and_then(Value::as_array);
                let commands: Vec<Value> = rows.into_iter().flatten().cloned().collect();
                if let Some(status) = &self.start.status {
                    note(status, "commands", json!(commands));
                }
                if self.of_agent() == "hermes" {
                    let steers = commands.iter().any(|command| command["name"] == "steer");
                    self.steering = if steers {
                        Steering::Command
                    } else {
                        Steering::None
                    };
                }
            }
            _ => self.subagent(subagents::of_grok(update)),
        }
        Ok(())
    }

    /// Show a subagent with the agent while it runs; what is told again of the past starts none.
    fn subagent(&self, change: Option<subagents::Change>) {
        let Some(status) = self.start.status.as_ref().filter(|_| !self.replaying) else {
            return;
        };
        let _ = match change {
            Some(subagents::Change::Started { id, label }) => {
                crate::subagents::started(status, &id, &label)
            }
            Some(subagents::Change::Ended { id }) => crate::subagents::ended(status, &id),
            None => Ok(()),
        };
    }

    fn tool(&mut self, update: &Value) -> io::Result<()> {
        let id = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let told = ["title", "kind", "rawInput"]
            .iter()
            .any(|field| update.get(field).is_some_and(|v| !v.is_null()));
        let first = update.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call");
        // An update that only says how it goes changes nothing of what was asked.
        if first || told {
            let (name, input) = call_of(update);
            if first {
                self.show(&format!("\n• {name}\n"))?;
            }
            self.keep(json!({"type": "call", "id": id, "name": name, "input": input}));
        }
        if self.of_agent() == "droid" {
            let (name, input) = call_of(update);
            // An update that says nothing of the call is of the one that was told.
            let name = if first || told {
                name
            } else if self.tasks.contains(&id) {
                "Task".to_owned()
            } else {
                name
            };
            if name == "Task" {
                self.tasks.insert(id.clone());
                self.subagent(subagents::of_droid_tool(update, &name, &input));
            }
        }
        let status = update.get("status").and_then(Value::as_str);
        if matches!(status, Some("completed" | "failed")) {
            self.keep(json!({
                "type": "result",
                "id": id,
                "output": printed(update),
                "failed": status == Some("failed"),
            }));
        }
        Ok(())
    }

    fn permission_asked(&mut self, id: Value, params: &Value) -> io::Result<()> {
        let options = params.get("options").and_then(Value::as_array);
        let option = |wanted: &str| {
            options.into_iter().flatten().find_map(|option| {
                let kind = option.get("kind").and_then(Value::as_str)?;
                let id = option.get("optionId").and_then(Value::as_str)?;
                (kind == wanted).then(|| id.to_owned())
            })
        };
        let permission = Permission {
            id,
            allow: option("allow_once").or_else(|| option("allow_always")),
            always: option("allow_always"),
            reject: option("reject_once").or_else(|| option("reject_always")),
        };
        if self.start.full_access
            && let Some(allow) = permission.allow.clone()
        {
            return self.outcome(
                &permission.id,
                &json!({"outcome": "selected", "optionId": allow}),
            );
        }
        if permission.reject.is_none() || permission.allow.is_none() {
            return self.outcome(&permission.id, &json!({"outcome": "cancelled"}));
        }
        let call = params.get("toolCall").unwrap_or(&Value::Null);
        let (name, input) = call_of(call);
        if let Some(status) = &self.start.status {
            let told = json!({
                "tool_name": name,
                "tool_input": input,
                "always": permission.always.is_some(),
            });
            // The chat reads it while it is written.
            let beside = status.with_extension("asking");
            fs::write(&beside, told.to_string())?;
            fs::rename(beside, permission_file(status))?;
        }
        let what = input
            .get("command")
            .or_else(|| input.get("file_path"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let asked = trf("Allow {}?", &[&format!("{name} {what}")]);
        self.show(&format!("\n{asked}\n  1: {}\n", tr("Allow")))?;
        if permission.always.is_some() {
            self.show(&format!("  2: {}\n", tr("Always allow")))?;
        }
        self.show(&format!("  Esc: {}\n", tr("Deny")))?;
        self.permission = Some(permission);
        self.said("waiting", &json!({"tool_name": name, "tool_input": input}));
        self.report("waiting");
        Ok(())
    }

    /// The agent is gone.
    pub fn gone(&mut self) -> io::Result<()> {
        // What went wrong at the start said why already.
        if self.ended {
            return Ok(());
        }
        let words = tr("The agent ended.");
        self.keep(json!({"type": "error", "text": words}));
        self.over();
        self.show(&format!("\n{words}\n"))
    }
}

/// The file beside `status` whose being there says that the tab is a chat over the protocol: it names the record.
pub fn marker(status: &Path) -> PathBuf {
    status.with_extension("acp")
}

/// Keep `value` under `key` in what the menus of the chat beside `status` offer.
fn note(status: &Path, key: &str, value: Value) {
    let file = choices(status);
    let kept = fs::read_to_string(&file).ok();
    let mut kept: Value = kept
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}));
    kept[key] = value;
    // Written beside and renamed: the menus and tests read this file while the agent goes on telling.
    let new = status.with_extension("acp-models-new");
    if fs::write(&new, kept.to_string()).is_ok() {
        let _ = fs::rename(new, file);
    }
}

/// The commands that the agent of the chat beside `status` says it takes, each with what it is for.
pub fn commands(status: &Path) -> Vec<(String, String)> {
    let kept = fs::read_to_string(choices(status)).ok();
    let kept: Option<Value> = kept.and_then(|text| serde_json::from_str(&text).ok());
    let rows = kept.as_ref().and_then(|kept| kept["commands"].as_array());
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    rows.into_iter()
        .flatten()
        .map(|row| (text(&row["name"]), text(&row["description"])))
        .filter(|(name, _)| !name.is_empty())
        .collect()
}

/// The file beside `status` with the models and settings that the agent offers.
pub fn choices(status: &Path) -> PathBuf {
    status.with_extension("acp-models")
}

fn picture_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// A path as a terminal is given it when it has spaces or the like.
fn unquoted(text: &str) -> String {
    let text = text.trim();
    let quoted = text
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''));
    quoted.map_or_else(
        || text.replace("\\ ", " "),
        |text| text.replace("'\\''", "'"),
    )
}
