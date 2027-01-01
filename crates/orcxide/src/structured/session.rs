// Starting a cleared conversation anew follows Orca (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/main/native-chat/agent-session-wire/operations/structured-conversation-command.ts
//   src/main/native-chat/agent-session-journal/context-epochs/journal-domain-context-command.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the structured chats of all agents share: the terminal that the client runs in, where the window types and
//! reads what happens, the state that is reported as hooks report it, and what waits for the user.

use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use orcxide_core::{Bots, with_context, without_context};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::live::Activity;
use super::live::{self, Live, Ultracode};
use super::mcp;
use crate::acp::input::{Input, Reader};
use crate::bot_hook;
use crate::i18n::{tr, trf};
use crate::outcome::Outcome;
use crate::status::{
    CHAT_VARIABLE, FILE_VARIABLE, keep_session, permission_file, question_file, report,
};

/// What a chat says of an agent that ended in the middle of a reply; the chat offers to have it go on there.
pub const CUT_OFF: &str =
    "{} stopped while this response was in progress. You can continue in this conversation.";

/// The most of a picture that is sent with a message.
const PICTURE: u64 = 10 * 1024 * 1024;

/// The most of a reply that a group chat takes.
const GROUP_TEXT: usize = 20_000;

/// How often what is still coming is written for the window to read.
const WRITTEN_EVERY: Duration = Duration::from_millis(80);

/// What a conversation was set to, kept so that it goes on so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Ultracode is on beside the level of effort.
    pub ultracode: bool,
    pub mode: Option<String>,
    /// The group chat whose turn runs, so that its reply is posted also when the chat is gone on with.
    pub room: Option<Room>,
    /// The conversations that were cleared away before this one, the oldest first; they are still shown.
    pub earlier: Vec<String>,
    /// The conversation was cleared and nothing was said since: there is nothing of it to go on with.
    pub unsaid: bool,
    /// The goal it pursues, as it was last said.
    pub goal: Option<super::goal::Goal>,
}

/// The most cleared conversations that a chat remembers.
const EARLIER: usize = 50;

/// What was last chosen in a chat of an agent, which its next new chats begin with, as in Orca. An effort belongs to
/// the model that it was chosen for.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Picks {
    model: Option<String>,
    efforts: BTreeMap<String, String>,
}

/// No conversation id begins with a dot.
fn picks_of(records: &Path, agent: &str) -> PathBuf {
    records.join(agent).join(".picks.json")
}

fn picks(records: &Path, agent: &str) -> Picks {
    fs::read(picks_of(records, agent))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// A thread of a group chat, or its first room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    pub group: u64,
    pub thread: Option<u64>,
}

/// The turn of a member of a group chat: what it is told is in `file`, which only the owner can read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub room: Room,
    pub file: PathBuf,
}

/// How a conversation is to be started.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub agent: String,
    /// The conversation to go on with.
    pub resume: Option<String>,
    /// Of Codex: the turn that a fork of the conversation goes up to.
    pub fork: Option<String>,
    pub prompt: Option<String>,
    /// Claude Code is given its tool that publishes to claude.ai.
    pub artifacts: bool,
    /// The group turn that `prompt` was read for.
    pub turn: Option<Turn>,
    pub directory: PathBuf,
    /// Where it is kept which conversations are structured chats.
    pub records: PathBuf,
    /// The launch says which model or effort the agent runs with, so that what was chosen before is left out.
    pub own_model: bool,
    /// The file that the state is reported in.
    pub status: Option<PathBuf>,
    /// The bots, for what the agent is told beside the words of the user, as the hooks of a terminal chat do.
    pub bots: Option<Bots>,
    /// The folder of the bot that the agent is, when it is one.
    pub bot: Option<String>,
    /// The agent prepares summaries of its context while it works.
    pub background_compaction: bool,
    /// What the login shell adds to the environment of the agent.
    pub environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

/// What an agent wants of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// To be allowed; `always`, when it can be allowed from now on.
    Approval {
        tool: String,
        input: Value,
        always: bool,
    },
    /// To have questions answered, in the form of the tool `AskUserQuestion`.
    Question { input: Value },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// What the protocol names the request by.
    pub id: Value,
    pub ask: Ask,
}

/// What the user chose for one question.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Answered {
    pub chosen: Vec<usize>,
    pub other: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Allow,
    Always,
    Deny,
    /// Refused, with what the agent is to do instead.
    DenyWith(String),
    Answers(Vec<Answered>),
}

/// What the window orders of the client, beside the answers to what it asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Mcp(mcp::Order),
    /// Stop one background task of Claude Code, by the name it has for it.
    StopTask(String),
    /// Take a turn in a group chat.
    Turn(Turn),
    /// Turn down the question or the form that stands first.
    Dismiss,
    /// Turn down the request that stands first, saying what is to be done instead.
    Decline(String),
    /// Clear, pause or resume the goal.
    Goal(super::goal::Change),
}

/// What was given to a chat whose agent had ended, which starts it again.
enum Again {
    /// A line and the pictures with it.
    Typed(String, Vec<PathBuf>),
    Turn(Turn),
    /// The conversation was cleared: nothing is given to the new process.
    Cleared,
}

/// The protocol of one agent.
pub trait Protocol {
    /// Say what is said first.
    fn begin(&mut self, core: &mut Core) -> io::Result<()>;

    /// Send words of the user. A turn may be running.
    fn send(&mut self, core: &mut Core, text: String, pictures: Vec<PathBuf>) -> io::Result<()>;

    /// Stop the running turn.
    fn stop(&mut self, core: &mut Core) -> io::Result<()>;

    /// Take a line that starts with `/`; false when it is to be sent as it is.
    fn command(&mut self, _core: &mut Core, _name: &str, _rest: &str) -> io::Result<bool> {
        Ok(false)
    }

    /// Give the agent the answer to what it asked.
    fn answer(&mut self, core: &mut Core, asked: Asked, reply: Reply) -> io::Result<()>;

    /// Do what the window orders.
    fn order(&mut self, core: &mut Core, order: Order) -> io::Result<()>;

    /// Called now and then, for what has to be asked again.
    fn tick(&mut self, _core: &mut Core) -> io::Result<()> {
        Ok(())
    }

    /// Take one message of the agent.
    fn heard(&mut self, core: &mut Core, message: &Value) -> io::Result<()>;
}

/// What may be printed: an agent does not get to send the terminal commands.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// The servers of the Model Context Protocol with how each is, for the terminal.
pub fn servers_note(servers: &[mcp::Server]) -> String {
    if servers.is_empty() {
        return tr("No MCP servers.").to_owned();
    }
    let listed = servers
        .iter()
        .map(|server| format!("- {}: {}", server.name, mcp::status_line(server)));
    let listed: Vec<String> = listed.collect();
    format!("{}\n\n{}", tr("MCP servers"), listed.join("\n"))
}

/// Whether `id` may name a file and be an argument of a command.
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && !id.starts_with(['-', '.'])
        && !id.contains('/')
        && !id.chars().any(char::is_control)
}

pub fn record_of(records: &Path, agent: &str, id: &str) -> PathBuf {
    records.join(agent).join(format!("{id}.json"))
}

pub fn keep_record(records: &Path, agent: &str, id: &str, saved: &Saved) -> io::Result<()> {
    let path = record_of(records, agent, id);
    if let Some(directory) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    fs::write(path, serde_json::to_vec(saved)?)
}

// What happens to a conversation is told by these, each on its own.
#[allow(clippy::struct_excessive_bools)]
pub struct Core {
    pub start: Start,
    agent: Box<dyn Write>,
    screen: Box<dyn Write>,
    live: Live,
    /// When what is live was written, and whether it changed since.
    written: Option<Instant>,
    unwritten: bool,
    asked: VecDeque<Asked>,
    pub working: bool,
    /// The conversation is over. What is typed goes nowhere, and above all not to the shell that would follow.
    ended: bool,
    /// The agent said that it takes messages.
    pub ready: bool,
    /// The agent is to be started again before it takes more, so that it reads a new sign-in.
    stale: bool,
    /// What the agent is to be started again for.
    again: Option<Again>,
    /// What was typed and not sent yet.
    line: String,
    pictures: Vec<PathBuf>,
    session: Option<String>,
    /// The agent has been given words, so that there is a conversation to go on with.
    kept: bool,
    pub saved: Saved,
    /// The last words of the turn, for what a notification says.
    pub reply: String,
    /// The last message of the turn, which is the reply of a member of a group chat.
    pub last: String,
}

impl Core {
    pub fn new(start: Start, agent: Box<dyn Write>, screen: Box<dyn Write>) -> Self {
        Self {
            start,
            agent,
            screen,
            live: Live::default(),
            written: None,
            unwritten: false,
            asked: VecDeque::new(),
            working: false,
            ended: false,
            ready: false,
            stale: false,
            again: None,
            line: String::new(),
            pictures: Vec::new(),
            session: None,
            kept: false,
            saved: Saved::default(),
            reply: String::new(),
            last: String::new(),
        }
    }

    pub fn show(&mut self, text: &str) -> io::Result<()> {
        self.screen.write_all(printable(text).as_bytes())?;
        self.screen.flush()
    }

    /// Write one message to the agent.
    pub fn tell(&mut self, message: &Value) -> io::Result<()> {
        writeln!(self.agent, "{message}")?;
        self.agent.flush()
    }

    /// Change what is live. The window is told at once when `now`, and else soon.
    pub fn change(&mut self, now: bool, change: impl FnOnce(&mut Live)) {
        change(&mut self.live);
        self.unwritten = true;
        if now || self.written.is_none_or(|at| at.elapsed() >= WRITTEN_EVERY) {
            self.write_live();
        }
    }

    /// The turn failed because the agent is not signed in.
    pub fn signed_out(&mut self) {
        self.stale = true;
        self.change(true, |live| live.signed_out = true);
    }

    /// Say what the agent does in place of answering, or that it answers again.
    pub fn doing(&mut self, activity: Option<Activity>) {
        if self.live.activity != activity {
            self.change(true, |live| live.activity = activity);
        }
    }

    fn write_live(&mut self) {
        if let (true, Some(status)) = (self.unwritten, &self.start.status) {
            // A file that cannot be written only leaves the window behind: the terminal shows all.
            let _ = self.live.write(status);
            self.written = Some(Instant::now());
            self.unwritten = false;
        }
    }

    /// Show what was asked of the agent about itself.
    pub fn note(&mut self, words: String) -> io::Result<()> {
        self.show(&format!("\n{words}\n"))?;
        self.change(true, |live| live.note = Some(words));
        Ok(())
    }

    /// Say what went wrong.
    pub fn error(&mut self, words: &str) -> io::Result<()> {
        self.change(true, |live| live.errors.push(words.to_owned()));
        self.show(&format!("\n{words}\n"))
    }

    fn report(&self, words: &[&str]) {
        if let Some(status) = &self.start.status {
            let words: Vec<String> = words.iter().map(|&word| word.to_owned()).collect();
            let _ = report(status, &words);
        }
    }

    fn said(&self, state: &str, payload: &Value) {
        if let Some(status) = &self.start.status {
            let _ = crate::said::keep(status, state, &payload.to_string());
        }
    }

    /// A conversation that is gone on with is there already: it is found again as soon as it is named, and what it
    /// was set to is kept.
    fn go_on(&mut self) {
        let Some(id) = self.start.resume.as_deref() else {
            // Not the chat of a bot, which has its own.
            if !self.start.own_model && self.start.bot.is_none() {
                let mut chosen = picks(&self.start.records, &self.start.agent);
                let model = chosen.model;
                self.saved.effort = model.as_ref().and_then(|m| chosen.efforts.remove(m));
                self.saved.model = model;
            }
            return;
        };
        self.kept = true;
        let record = record_of(&self.start.records, &self.start.agent, id);
        self.saved = fs::read(record)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if self.saved.unsaid {
            self.start.resume = None;
        }
        let earlier = self.saved.earlier.clone();
        let goal = self.saved.goal.clone();
        self.change(true, |live| {
            live.earlier = earlier;
            live.goal = goal;
        });
    }

    /// Keep what is said of the goal.
    pub fn goal(&mut self, goal: Option<super::goal::Goal>) {
        self.set(|saved| saved.goal.clone_from(&goal));
        self.change(true, |live| live.goal = goal);
    }

    /// The conversation was set to something else.
    pub fn set(&mut self, change: impl FnOnce(&mut Saved)) {
        change(&mut self.saved);
        self.save();
        let saved = self.saved.clone();
        self.change(true, |live| {
            // What was not chosen stays as the agent has it.
            live.model = saved.model.or_else(|| live.model.take());
            live.effort = saved.effort.or_else(|| live.effort.take());
            live.ultracode = if saved.ultracode {
                Ultracode::On
            } else {
                Ultracode::Off
            };
            live.mode = saved.mode.or_else(|| live.mode.take());
        });
    }

    /// The conversation runs `model` from here: an effort that this does not take gives way to its default, or to
    /// none, as in Orca.
    pub fn run_model(&mut self, model: &str) {
        let to = self.live.models.iter().find(|to| to.id == model);
        let effort = self.saved.effort.as_ref().or(self.live.effort.as_ref());
        let lost = to
            .zip(effort)
            .filter(|(to, effort)| !to.takes(effort))
            .map(|(to, _)| to.default_effort.clone().filter(|e| to.takes(e)));
        if lost.is_some() {
            self.live.effort = None;
        }
        self.set(|saved| {
            saved.model = Some(model.to_owned());
            if let Some(default) = lost {
                saved.effort = default;
            }
        });
    }

    /// Keep the `model`, or the `effort` of the model that runs, that the user chose for the next new chats.
    pub fn pick(&self, model: Option<&str>, effort: Option<&str>) {
        let (records, agent) = (&self.start.records, &self.start.agent);
        let mut chosen = picks(records, agent);
        if let Some(model) = model {
            chosen.model = Some(model.to_owned());
        }
        // Claude Code keeps these to one session, so that one costly chat does not set the level of every later one.
        let kept = effort.filter(|e| agent != "claude" || !["max", "ultracode"].contains(e));
        let running = self.saved.model.as_ref().or(self.live.model.as_ref());
        if let (Some(effort), Some(running)) = (kept, running) {
            chosen.model = Some(running.clone());
            chosen.efforts.insert(running.clone(), effort.to_owned());
        }
        let path = picks_of(records, agent);
        let made = path.parent().map_or(Ok(()), |directory| {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)
        });
        // What cannot be written only leaves the next chat with the agent's own default.
        let _ = made.and_then(|()| fs::write(path, serde_json::to_vec(&chosen)?));
    }

    /// What is shown of the conversation beside what the agent writes down.
    pub const fn live(&self) -> &Live {
        &self.live
    }

    /// Say which conversation this is.
    pub fn session(&mut self, id: &str) -> io::Result<()> {
        if !is_safe_id(id) {
            return Err(io::Error::other(tr(
                "The agent gave its conversation an id that cannot be kept.",
            )));
        }
        if self.session.as_deref() == Some(id) {
            return Ok(());
        }
        self.session = Some(id.to_owned());
        self.keep()
    }

    /// Put the conversation where it is found again, once there is one.
    fn keep(&self) -> io::Result<()> {
        let Some(id) = self.session.clone().filter(|_| self.kept) else {
            return Ok(());
        };
        if let Some(status) = &self.start.status {
            keep_session(status, &self.start.agent, &id)?;
        }
        self.save();
        Ok(())
    }

    /// Keep what the conversation was set to; that there is such a record says that it is a structured chat.
    pub fn save(&self) {
        let Some(id) = self.session.as_deref().filter(|_| self.kept) else {
            return;
        };
        // A record that cannot be written only leaves the chat to be resumed in a terminal.
        let _ = keep_record(&self.start.records, &self.start.agent, id, &self.saved);
    }

    /// What is sent to the agent for `words` of the user: with the notes of the automation results that arrived in
    /// the Home Chat of a bot, and what to know of the bots that the words name. A terminal chat gets them from its
    /// hooks.
    pub fn told(&self, words: &str) -> String {
        // A command of the agent is taken only as it is.
        let (Some(bots), Some(status), false) =
            (&self.start.bots, &self.start.status, words.starts_with('/'))
        else {
            return words.to_owned();
        };
        let input = json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": self.session,
            "prompt": words,
        })
        .to_string();
        let own = self.start.bot.as_deref();
        let changed = own.and_then(|own| {
            crate::turns::open_turn(status);
            let told = std::env::var(bot_hook::WORK_VARIABLE).ok()?;
            bot_hook::work_note(bots, own, status, &told)
        });
        let results = own.and_then(|own| bot_hook::context(bots, own, status, &input));
        let named = bot_hook::mentioned(bots, own, &input);
        let added: Vec<String> = [changed, results, named].into_iter().flatten().collect();
        with_context(&added, words)
    }

    /// The conversation is cleared: what waited to be told to it is not told any more.
    fn cleared(&self) {
        if let (Some(bots), Some(own), Some(status)) =
            (&self.start.bots, &self.start.bot, &self.start.status)
        {
            let input = json!({
                "hook_event_name": "SessionStart",
                "source": "clear",
                "session_id": self.session,
            });
            bot_hook::context(bots, own, status, &input.to_string());
        }
    }

    /// The conversation is set aside for a new one, which says its id next. What was said stays in sight.
    pub fn new_conversation(&mut self) {
        let left = self.session.take();
        // One that never took a message leaves nothing behind.
        if self.kept {
            if let Some(left) = left.filter(|_| !self.saved.unsaid) {
                self.saved.earlier.push(left);
                let over = self.saved.earlier.len().saturating_sub(EARLIER);
                self.saved.earlier.drain(..over);
            }
            self.saved.unsaid = true;
        }
        self.start.resume = None;
        self.saved.goal = None;
        let earlier = self.saved.earlier.clone();
        self.change(true, |live| {
            live.goal = None;
            live.clear_turn();
            live.context = None;
            live.earlier = earlier;
        });
    }

    /// A turn begins with `prompt`, or words join the one that runs.
    pub fn turn_begins(&mut self, prompt: &str) -> io::Result<()> {
        let prompt = without_context(prompt);
        if !self.working {
            self.reply.clear();
            self.last.clear();
            self.change(true, Live::clear_turn);
        }
        self.working = true;
        self.kept = true;
        self.saved.unsaid = false;
        self.keep()?;
        self.said("working", &json!({"prompt": prompt}));
        if self.asked.is_empty() {
            self.report(&["working"]);
        }
        Ok(())
    }

    /// A turn that the agent began by itself, as when work in the background wakes it.
    pub fn woken(&mut self) {
        if !self.working {
            self.working = true;
            self.reply.clear();
            self.change(true, Live::clear_turn);
            self.report(&["working"]);
        }
    }

    pub fn turn_over(&mut self, outcome: Option<Outcome>) {
        self.working = false;
        self.forget_asked();
        if let Some(room) = self.saved.room.take() {
            self.save();
            // A turn that was stopped or failed has no reply.
            if outcome.is_none() {
                self.post(room);
            }
        }
        self.said("done", &json!({"last_assistant_message": self.reply}));
        match outcome {
            Some(outcome) => self.report(&["done", outcome.word()]),
            None => self.report(&["done"]),
        }
    }

    /// Post the last message of the turn to the group chat, as Orca takes it for the member's reply.
    fn post(&mut self, room: Room) {
        let words: String = self.last.trim().chars().take(GROUP_TEXT).collect();
        let Some((bots, own)) = self.start.bots.as_ref().zip(self.start.bot.as_deref()) else {
            return;
        };
        if words.is_empty() {
            return;
        }
        let posted = bots
            .get(own)
            .map_err(|error| error.to_string())
            .and_then(|bot| {
                let now = jiff::Timestamp::now().as_second();
                let groups = bots.groups();
                groups.reply(room.group, room.thread, &bot, &words, &bots.list(), now)
            });
        if let Err(error) = posted {
            // What can not be shown is lost with the terminal.
            let _ = self.error(&error);
        }
    }

    /// Give the agent the turn of a group chat.
    fn take_turn(&mut self, turn: &Turn, protocol: &mut dyn Protocol) -> io::Result<()> {
        let words = match fs::read_to_string(&turn.file) {
            Ok(words) => words,
            Err(error) => return self.error(&format!("{}: {error}", turn.file.display())),
        };
        self.saved.room = Some(turn.room);
        self.save();
        self.show(&format!("\n> {words}\n"))?;
        let told = self.told(&words);
        protocol.send(self, told, Vec::new())
    }

    /// The agent asks something of the user.
    pub fn ask(&mut self, asked: Asked) -> io::Result<()> {
        self.asked.push_back(asked);
        if self.asked.len() == 1 {
            self.present()?;
        }
        Ok(())
    }

    fn withdraw_files(&self) {
        if let Some(status) = &self.start.status {
            let _ = fs::remove_file(permission_file(status));
            let _ = fs::remove_file(question_file(status));
        }
    }

    pub fn forget_asked(&mut self) {
        self.asked.clear();
        self.withdraw_files();
    }

    /// Ask again for a form that was not filled in, saying why.
    pub fn ask_again(&mut self, mut asked: Asked, why: &str) -> io::Result<()> {
        if let Ask::Question { input } = &mut asked.ask
            && let Some(first) = input["questions"][0].get_mut("question")
        {
            let text = first.as_str().unwrap_or_default();
            // Once is enough, however often it is asked.
            let text = text.split_once("\n\n").filter(|(said, _)| *said == why);
            let text = text.map_or_else(
                || first.as_str().unwrap_or_default().to_owned(),
                |(_, rest)| rest.to_owned(),
            );
            *first = format!("{why}\n\n{text}").into();
        }
        self.asked.push_front(asked);
        self.present()?;
        self.change(true, |_| {});
        Ok(())
    }

    /// Put what is asked first where the window reads it.
    fn present(&mut self) -> io::Result<()> {
        let Some(asked) = self.asked.front().cloned() else {
            return Ok(());
        };
        let (tool, input) = match &asked.ask {
            Ask::Approval { tool, input, .. } => (tool.clone(), input.clone()),
            Ask::Question { input } => ("AskUserQuestion".to_owned(), input.clone()),
        };
        if let Some(status) = &self.start.status {
            let (path, told) = match &asked.ask {
                Ask::Approval { always, .. } => (
                    permission_file(status),
                    // Each request is another text, however alike two are.
                    json!({"tool_name": tool, "tool_input": input, "always": always, "request": asked.id, "direct": true}),
                ),
                Ask::Question { input } => (question_file(status), input.clone()),
            };
            // The window reads it while it is written.
            let beside = status.with_extension("asking");
            fs::write(&beside, told.to_string())?;
            fs::rename(beside, path)?;
        }
        match &asked.ask {
            Ask::Approval { always, .. } => {
                let what = input
                    .get("command")
                    .or_else(|| input.get("file_path"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let words = trf("Allow {}?", &[&format!("{tool} {what}")]);
                self.show(&format!("\n{words}\n  1: {}\n", tr("Allow")))?;
                if *always {
                    self.show(&format!("  2: {}\n", tr("Always allow")))?;
                }
                self.show(&format!("  Esc: {}\n", tr("Deny")))?;
            }
            Ask::Question { input } => {
                for question in orcxide_core::questions_of(input) {
                    self.show(&format!("\n{}\n", question.text))?;
                    for (label, _) in &question.choices {
                        self.show(&format!("  - {label}\n"))?;
                    }
                }
                self.show(&format!("{}\n", tr("Answer in the chat.")))?;
            }
        }
        self.said("waiting", &json!({"tool_name": tool, "tool_input": input}));
        self.report(&["waiting"]);
        Ok(())
    }

    /// The first of what is asked, taken to be answered.
    fn take_asked(&mut self) -> io::Result<Option<Asked>> {
        let Some(asked) = self.asked.pop_front() else {
            return Ok(None);
        };
        self.advance()?;
        Ok(Some(asked))
    }

    fn advance(&mut self) -> io::Result<()> {
        self.withdraw_files();
        if self.asked.is_empty() {
            self.report(&[if self.working { "working" } else { "done" }]);
            Ok(())
        } else {
            self.present()
        }
    }

    /// The agent took a request back.
    pub fn withdraw(&mut self, which: impl Fn(&Value) -> bool) -> io::Result<()> {
        let Some(at) = self.asked.iter().position(|asked| which(&asked.id)) else {
            return Ok(());
        };
        self.asked.remove(at);
        if at == 0 {
            self.advance()?;
        }
        Ok(())
    }

    /// The agent can not go on; the next message starts it again, as in Orca.
    pub fn over(&mut self, words: &str) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        self.ended = true;
        self.working = false;
        self.forget_asked();
        self.report(&["done", "failed"]);
        let again = tr("Send your message to try again.");
        self.error(&format!("{words} {again}"))
    }

    /// What the agent is called in what is said of it.
    fn agent_name(&self) -> &'static str {
        if self.start.agent == "codex" {
            "Codex"
        } else {
            "Claude"
        }
    }

    /// The process of the agent ended.
    fn gone(&mut self) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        let name = self.agent_name();
        if !self.ready {
            return self.over(&trf("{} stopped before it finished starting.", &[name]));
        }
        self.ended = true;
        self.forget_asked();
        if !std::mem::take(&mut self.working) {
            // Nothing was lost: it is started again without a word.
            return self.show(&format!("\n{}\n", tr("The agent ended.")));
        }
        self.report(&["done", "failed"]);
        self.error(&trf(CUT_OFF, &[name]))
    }

    /// The conversation that a new process of the agent is to go on with. One that never took a message has none.
    fn to_go_on_with(&self) -> Option<String> {
        if self.saved.unsaid {
            return None;
        }
        let had = self.start.resume.is_some() || self.ready && self.kept;
        self.session
            .clone()
            .filter(|_| had)
            .or_else(|| self.start.resume.clone())
    }

    /// A new process of the agent takes `input`.
    fn started_again(&mut self, input: Box<dyn Write>) {
        self.agent = input;
        self.ended = false;
        self.ready = false;
        self.stale = false;
        self.change(true, Live::clear_turn);
    }

    /// The pictures and the words of a message, as blocks of a request. Both protocols take these two.
    pub fn picture(path: &Path) -> Option<(&'static str, String)> {
        let mime = picture_type(path)?;
        let small = fs::metadata(path).ok()?.len() <= PICTURE;
        if !small {
            return None;
        }
        let data = base64::engine::general_purpose::STANDARD.encode(fs::read(path).ok()?);
        Some((mime, data))
    }

    /// Take a key or a paste of the terminal.
    pub fn typed(&mut self, input: Input, protocol: &mut dyn Protocol) -> io::Result<()> {
        if let Input::Told(told) = &input {
            return self.answered(told, protocol);
        }
        if let Some(asked) = self.asked.front() {
            let reply = match (&asked.ask, &input) {
                (Ask::Approval { .. }, Input::Char('1')) => Some(Reply::Allow),
                (Ask::Approval { always: true, .. }, Input::Char('2')) => Some(Reply::Always),
                (Ask::Approval { .. }, Input::Escape) => Some(Reply::Deny),
                // A question takes Stop, which leaves it unanswered.
                (Ask::Question { .. }, Input::Escape) => return self.stop(protocol),
                _ => None,
            };
            if let Some(reply) = reply
                && let Some(asked) = self.take_asked()?
            {
                protocol.answer(self, asked, reply)?;
            }
            return Ok(());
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
            Input::Enter => return self.entered(protocol),
            Input::Escape => return self.stop(protocol),
            Input::Told(_) | Input::End => {}
        }
        Ok(())
    }

    fn stop(&mut self, protocol: &mut dyn Protocol) -> io::Result<()> {
        if self.working && !self.ended {
            protocol.stop(self)?;
        }
        Ok(())
    }

    /// Turn down the question that stands first; the turn goes on.
    fn dismiss(&mut self, protocol: &mut dyn Protocol) -> io::Result<()> {
        let question = self.asked.front();
        if !question.is_some_and(|asked| matches!(asked.ask, Ask::Question { .. })) {
            return Ok(());
        }
        if let Some(asked) = self.take_asked()? {
            protocol.answer(self, asked, Reply::Deny)?;
        }
        Ok(())
    }

    /// What the window gives: an order, or the answers of the card of a question.
    fn answered(&mut self, told: &str, protocol: &mut dyn Protocol) -> io::Result<()> {
        if let Ok(order) = serde_json::from_str::<Order>(told) {
            return match order {
                Order::Turn(turn) if self.ended || self.stale => {
                    self.again = Some(Again::Turn(turn));
                    Ok(())
                }
                _ if self.ended => Ok(()),
                Order::Turn(turn) => self.take_turn(&turn, protocol),
                Order::Dismiss => self.dismiss(protocol),
                Order::Decline(words) => self.decline(words, protocol),
                order => protocol.order(self, order),
            };
        }
        let Ok(answers) = serde_json::from_str::<Vec<Answered>>(told) else {
            return Ok(());
        };
        if !matches!(
            self.asked.front(),
            Some(Asked {
                ask: Ask::Question { .. },
                ..
            })
        ) {
            return Ok(());
        }
        if let Some(asked) = self.take_asked()? {
            protocol.answer(self, asked, Reply::Answers(answers))?;
        }
        Ok(())
    }

    fn decline(&mut self, words: String, protocol: &mut dyn Protocol) -> io::Result<()> {
        let approval = self.asked.front();
        if !approval.is_some_and(|asked| matches!(asked.ask, Ask::Approval { .. })) {
            return Ok(());
        }
        if let Some(asked) = self.take_asked()? {
            self.show(&format!("\n> {words}\n"))?;
            protocol.answer(self, asked, Reply::DenyWith(words))?;
        }
        Ok(())
    }

    fn entered(&mut self, protocol: &mut dyn Protocol) -> io::Result<()> {
        let line = std::mem::take(&mut self.line).trim().to_owned();
        let pictures = std::mem::take(&mut self.pictures);
        self.show("\n")?;
        if line.is_empty() && pictures.is_empty() {
            return Ok(());
        }
        // Claude Code would change its conversation under the chat: it is started anew instead, as in Orca.
        if self.start.agent == "claude" && pictures.is_empty() && line == "/clear" {
            if self.working {
                return self.error(tr(
                    "Wait for pending work and messages to finish before using this command.",
                ));
            }
            self.cleared();
            self.new_conversation();
            self.again = Some(Again::Cleared);
            return Ok(());
        }
        if self.ended || self.stale {
            self.again = Some(Again::Typed(line, pictures));
            return Ok(());
        }
        if line == "/clear" {
            self.cleared();
        }
        if let Some(command) = line.strip_prefix('/') {
            let (name, rest) = command
                .split_once(char::is_whitespace)
                .unwrap_or((command, ""));
            if protocol.command(self, name, rest.trim())? {
                return Ok(());
            }
        }
        let told = self.told(&line);
        protocol.send(self, told, pictures)
    }
}

enum Event {
    Typed(Vec<Input>),
    /// What the process of this number said.
    Agent(usize, Value),
    Gone(usize),
}

/// Start the agent as the `number`th process of the chat, and pass on what it says.
fn start_agent(
    mut command: Command,
    status: Option<&Path>,
    number: usize,
    events: &mpsc::Sender<Event>,
) -> io::Result<(Child, ChildStdin)> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        // The hooks of the agent are to report nothing: this program says how the conversation goes.
        .env_remove(FILE_VARIABLE)
        .envs(status.map(|file| (CHAT_VARIABLE, file)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("{program}: {error}")))?;
    let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("no pipes"));
    };
    let from_agent = events.clone();
    thread::spawn(move || {
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            // What is no message of the protocol is passed over.
            if let Ok(message) = serde_json::from_slice(&line)
                && from_agent.send(Event::Agent(number, message)).is_err()
            {
                return;
            }
        }
        let _ = from_agent.send(Event::Gone(number));
    });
    Ok((child, input))
}

/// The processes of the agent, one after the other.
struct Agent<L, P> {
    /// The command and the protocol that go on with a conversation, or start one with what was asked at first.
    launch: L,
    protocol: P,
    child: Option<Child>,
    number: usize,
    events: mpsc::Sender<Event>,
}

impl<L: FnMut(Option<String>) -> io::Result<(Command, P)>, P: Protocol> Agent<L, P> {
    /// Start a process and say what is said first. One that can not be started ends the chat until the next message.
    fn begin(&mut self, core: &mut Core, command: Command) -> io::Result<()> {
        self.number += 1;
        let status = core.start.status.clone();
        match start_agent(command, status.as_deref(), self.number, &self.events) {
            Ok((child, input)) => {
                self.child = Some(child);
                core.started_again(Box::new(input));
                // An agent that ended at once takes nothing; that it ended is said when it is heard.
                match self.protocol.begin(core) {
                    Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error),
                    _ => Ok(()),
                }
            }
            Err(error) => {
                let name = core.agent_name();
                let why = trf("{} couldn't start.", &[name]);
                core.over(&format!("{why} {error}."))
            }
        }
    }

    /// End the process that there is, and give the code it ended with.
    fn end(&mut self, core: &mut Core, kill: bool) -> io::Result<i32> {
        // Its input closes, at which an agent ends.
        core.agent = Box::new(io::sink());
        let Some(mut child) = self.child.take() else {
            return Ok(1);
        };
        if kill {
            let _ = child.kill();
        }
        Ok(child.wait()?.code().unwrap_or(1))
    }

    /// Start the agent again for what was given while there was none.
    fn again(&mut self, core: &mut Core, again: Again) -> io::Result<()> {
        // One that could not start a conversation may still run.
        self.end(core, true)?;
        let (command, protocol) = (self.launch)(core.to_go_on_with())?;
        self.protocol = protocol;
        self.begin(core, command)?;
        if core.ended {
            return Ok(());
        }
        match again {
            Again::Typed(line, pictures) => {
                core.line = line;
                core.pictures = pictures;
                core.entered(&mut self.protocol)
            }
            Again::Turn(turn) => core.take_turn(&turn, &mut self.protocol),
            Again::Cleared => {
                core.report(&["done"]);
                Ok(())
            }
        }
    }
}

/// Talk with the agent that `launch` gives until the input closes; the code its last process ended with.
pub fn talk<P: Protocol>(
    start: Start,
    mut launch: impl FnMut(Option<String>) -> io::Result<(Command, P)>,
    mut typed: impl Read + Send + 'static,
    screen: Box<dyn Write>,
) -> io::Result<i32> {
    let status = start.status.clone();
    let (events, heard) = mpsc::channel();
    let typed_events = events.clone();
    thread::spawn(move || {
        let mut reader = Reader::default();
        let mut buffer = [0; 8 * 1024];
        loop {
            let found = match typed.read(&mut buffer) {
                Ok(0) | Err(_) => vec![Input::End],
                Ok(read) => reader.feed(&buffer[..read]),
            };
            let end = found.last() == Some(&Input::End);
            if typed_events.send(Event::Typed(found)).is_err() || end {
                return;
            }
        }
    });
    if let Some(status) = &status {
        // That the tab is such a chat, and nothing of the chat before in it.
        fs::write(live::marker(status), "")?;
        let _ = fs::remove_file(live::file(status));
    }
    let mut core = Core::new(start, Box::new(io::sink()), screen);
    core.go_on();
    let (command, protocol) = launch(core.start.resume.clone())?;
    if let Some(turn) = &core.start.turn {
        core.saved.room = Some(turn.room);
    }
    let mut agent = Agent {
        launch,
        protocol,
        child: None,
        number: 0,
        events,
    };
    let talked = (|| {
        agent.begin(&mut core, command)?;
        if !core.working && !core.ended {
            core.report(&["done"]);
        }
        loop {
            if !core.ended {
                agent.protocol.tick(&mut core)?;
            }
            let event = match heard.recv_timeout(WRITTEN_EVERY) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    core.write_live();
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            };
            match event {
                Event::Typed(found) => {
                    for input in found {
                        if input == Input::End {
                            return Ok(());
                        }
                        core.typed(input, &mut agent.protocol)?;
                        while let Some(again) = core.again.take() {
                            agent.again(&mut core, again)?;
                        }
                    }
                }
                Event::Agent(number, message) if number == agent.number => {
                    agent.protocol.heard(&mut core, &message)?;
                }
                // What is typed from now on starts it again.
                Event::Gone(number) if number == agent.number => core.gone()?,
                Event::Agent(..) | Event::Gone(_) => {}
            }
        }
    })();
    core.write_live();
    let ended = agent.end(&mut core, talked.is_err());
    talked.and(ended)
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
