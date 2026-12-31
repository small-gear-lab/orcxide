//! The past conversations that agents keep on this machine.

mod asides;
pub use asides::{Aside, claude_warning};
mod cache;
mod calls;
pub use calls::{Call, Change, FileEdit, Line};
mod chats;
mod codex_history;
mod codex_rewind;
pub use codex_rewind::{CodexRewindError, rewind_codex};
mod databases;
mod deletion;
pub use deletion::{Deleters, Undeletable, delete_session, undeletable};
mod devin;
mod documents;
mod graphs;
mod hermes;
mod journal;
mod limit;
pub use limit::{LimitCut, limit_cut};
mod meters;
pub use meters::{Context, PromptCache, UsageLimit};
mod branching;
mod opencode;
mod others;
mod pictures;
pub use branching::{Until, branch_conversation};
mod subagents;
pub use subagents::{ListedSubagent, Subagent, SubagentState, chat_modified, listed_subagents};
mod tasks;
mod transcripts;
pub use pictures::Picture;
pub use tasks::{Background, Plan, Task, TaskStatus};
pub use transcripts::chat_transcript;
mod search;
#[cfg(test)]
mod testing;
mod within;
pub use search::{
    CONVERSATION_HITS_MOST, CONVERSATION_HITS_PAGE, ConversationHit, ConversationOrder,
    ConversationSought, conversations, search_conversations,
};
pub use within::{
    ChatWithin, chats_of_gone_workspaces, chats_within, codex_history_bytes, delete_chat,
};

pub use others::{add_resume_arguments, resume_arguments};

use std::fs;
use std::io::{BufRead as _, BufReader};
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::bot_chats::Deleted;
use cache::{Cache, Known, Stamp};

/// How much of a conversation is kept for searching, in bytes.
const TEXT: usize = 64 * 1024;
const TITLE: usize = 120;
/// How much of the last thing said is kept to be shown.
const PREVIEW: usize = 200;

/// The directory a variable of the environment names, when it is a whole path.
fn variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Where the agents keep their sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub gemini: PathBuf,
    pub copilot: PathBuf,
    /// The `.factory` directory of Droid.
    pub droid: PathBuf,
    pub pi: PathBuf,
    pub qoder: PathBuf,
    pub codebuddy: PathBuf,
    /// The state directories of `OpenClaw`.
    pub openclaw: Vec<PathBuf>,
    pub prime_agent: PathBuf,
    /// Where OMP keeps sessions, one place for each profile.
    pub omp: Vec<PathBuf>,
    /// The directories in which these keep their sessions.
    pub cline: PathBuf,
    pub kimi: PathBuf,
    pub kiro: PathBuf,
    pub rovo: PathBuf,
    pub jcode: PathBuf,
    pub muse: PathBuf,
    pub dsh: PathBuf,
    /// The home of Grok, and the one its desktop host uses whatever `GROK_HOME` says.
    pub grok: PathBuf,
    pub grok_desktop: PathBuf,
    /// The `.cursor` directory.
    pub cursor: PathBuf,
    /// The directory of the command line of Antigravity.
    pub antigravity: PathBuf,
    /// The data directory of `OpenCode`, and a database `OPENCODE_DB` names.
    pub opencode: PathBuf,
    pub opencode_db: Option<PathBuf>,
    /// The database of `ZCode`.
    pub zcode: PathBuf,
    /// The directory of the command line of Devin.
    pub devin: PathBuf,
    /// The home of Hermes, above its profiles.
    pub hermes: PathBuf,
}

impl Roots {
    /// Every place in a directory of its own under `directory`: for the places of an account, and for tests.
    #[must_use]
    pub fn under(directory: &Path) -> Self {
        let at = |name: &str| directory.join(name);
        Self {
            claude: at("claude"),
            codex: at("codex"),
            gemini: at("gemini"),
            copilot: at("copilot"),
            droid: at("droid"),
            pi: at("pi"),
            qoder: at("qoder"),
            codebuddy: at("codebuddy"),
            openclaw: vec![at("openclaw")],
            prime_agent: at("prime-agent"),
            omp: vec![at("omp")],
            cline: at("cline"),
            kimi: at("kimi"),
            kiro: at("kiro"),
            rovo: at("rovo"),
            jcode: at("jcode"),
            muse: at("muse"),
            dsh: at("dsh"),
            grok: at("grok"),
            grok_desktop: at("grok_desktop"),
            cursor: at("cursor"),
            antigravity: at("antigravity"),
            opencode: at("opencode"),
            opencode_db: None,
            zcode: at("zcode/db.sqlite"),
            devin: at("devin"),
            hermes: at("hermes"),
        }
    }

    /// As the agents themselves decide it.
    #[must_use]
    pub fn of_user() -> Option<Self> {
        let home = variable("HOME")?;
        let openclaw = variable("OPENCLAW_STATE_DIR").unwrap_or_else(|| home.join(".openclaw"));
        // A directory a variable names, or else one under the home.
        let place = |name, usual: &str| variable(name).unwrap_or_else(|| home.join(usual));
        let cline = variable("CLINE_SESSION_DATA_DIR")
            .or_else(|| Some(variable("CLINE_DATA_DIR")?.join("sessions")))
            .unwrap_or_else(|| place("CLINE_DIR", ".cline").join("data/sessions"));
        let data = place("XDG_DATA_HOME", ".local/share");
        let opencode = data.join("opencode");
        // A whole path, or a name in the data directory.
        let opencode_db = std::env::var_os("OPENCODE_DB")
            .filter(|name| !name.is_empty() && name != ":memory:")
            .map(|name| opencode.join(name));
        let hermes = place("HERMES_HOME", ".hermes");
        // That of a profile is below the one that holds them all.
        let hermes = hermes
            .parent()
            .filter(|above| above.file_name().is_some_and(|name| name == "profiles"))
            .and_then(Path::parent)
            .map_or_else(|| hermes.clone(), Path::to_owned);
        Some(Self {
            devin: variable("DEVIN_HOME").unwrap_or_else(|| data.join("devin/cli")),
            hermes,
            opencode,
            opencode_db,
            zcode: home.join(".zcode/cli/db/db.sqlite"),
            cline,
            grok: place("GROK_HOME", ".grok"),
            grok_desktop: home.join(".grok"),
            cursor: home.join(".cursor"),
            antigravity: home.join(".gemini/antigravity-cli"),
            kimi: place("KIMI_CODE_HOME", ".kimi-code").join("sessions"),
            kiro: place("KIRO_HOME", ".kiro").join("sessions"),
            rovo: home.join(".rovodev/sessions"),
            jcode: place("JCODE_HOME", ".jcode").join("sessions"),
            muse: data.join("muse/sessions"),
            dsh: place("DSH_HOME", ".dsh").join("sessions"),
            openclaw: vec![openclaw, home.join(".clawdbot")],
            prime_agent: variable("PRIME_AGENT_SESSION_DIR")
                .or_else(|| variable("PRIME_AGENT_CODING_AGENT_SESSION_DIR"))
                .unwrap_or_else(|| {
                    variable("PRIME_AGENT_CODING_AGENT_DIR")
                        .unwrap_or_else(|| home.join(".prime/agent"))
                        .join("sessions")
                }),
            omp: graphs::omp_directories(&home, variable),
            claude: variable("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")),
            codex: variable("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            gemini: home.join(".gemini/tmp"),
            copilot: variable("COPILOT_HOME")
                .unwrap_or_else(|| home.join(".copilot"))
                .join("session-state"),
            droid: variable("FACTORY_HOME_OVERRIDE")
                .unwrap_or_else(|| home.clone())
                .join(".factory"),
            pi: variable("PI_CODING_AGENT_DIR")
                .unwrap_or_else(|| home.join(".pi/agent"))
                .join("sessions"),
            qoder: home.join(".qoder/projects"),
            codebuddy: variable("CODEBUDDY_CONFIG_DIR")
                .unwrap_or_else(|| home.join(".codebuddy"))
                .join("projects"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The id of the agent in the catalog.
    pub agent: &'static str,
    pub id: String,
    /// Where it ran.
    pub directory: Option<PathBuf>,
    pub title: String,
    /// Seconds since 1970 of the last change.
    pub modified: u64,
    /// When it was started, as far as its file says; else when it was changed last.
    pub created: u64,
    /// What it was read from. For a row of a database it names no file.
    pub file: PathBuf,
    /// What was said, in lower case, as far as it is kept.
    pub text: String,
    /// The last thing that was said, on one line.
    pub preview: String,
    /// The branch it ran on last, where the agent records one.
    pub branch: Option<String>,
    /// The model that answered last, where the agent records one.
    pub model: Option<String>,
    /// Nothing was said by the user or the agent and no sub-agent wrote: Orca's "empty" session.
    pub empty: bool,
}

/// One thing said in a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub from_user: bool,
    pub text: String,
    /// A call of a tool and not something said.
    pub tool: bool,
    /// The call, for the agents whose conversation is shown as a chat.
    pub call: Option<Box<Call>>,
    /// The pictures sent with it.
    pub pictures: Vec<Picture>,
    /// When it was said, in seconds since 1970, for the agents whose conversation is shown as a chat.
    pub at: Option<i64>,
    /// What is neither said nor a call: only a chat is told of these.
    pub aside: Option<Aside>,
    /// The id of the record of Claude Code it comes from, for a chat: a conversation is branched there.
    pub record: Option<String>,
}

impl Message {
    /// Said by the user or the agent: neither a call nor an event.
    #[must_use]
    pub const fn said(&self) -> bool {
        !self.tool && self.aside.is_none()
    }
}

/// How many messages of a conversation are shown.
const MESSAGES: usize = 200;

/// Where the list of sessions keeps what it has read.
#[must_use]
pub fn session_cache() -> Option<PathBuf> {
    variable("XDG_CACHE_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".cache")))
        .map(|cache| cache.join("orcxide/sessions.json"))
}

/// The file of the session with this id. A row of a database is named by the file and the id.
#[must_use]
pub fn session_file_of(roots: &Roots, agent: &str, id: &str) -> Option<PathBuf> {
    let kind = chat_transcript(agent).unwrap_or(agent);
    let mut found = Vec::new();
    match kind {
        "codex" => return codex_history::of_thread(&roots.codex.join("sessions"), id),
        "claude" => transcripts(&roots.claude.join("projects"), 1, &mut found),
        "grok" | "muse" | "omp" | "opencode" => return named_session(roots, agent, id),
        _ => {}
    }
    found.into_iter().map(|(_, file)| file).find(|file| {
        // Claude Code names the file after the session.
        file.file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem == id)
    })
}

/// The session of an agent whose list tells the files and rows apart: its id is in the name of the file or of the
/// directory that holds it.
fn named_session(roots: &Roots, agent: &str, id: &str) -> Option<PathBuf> {
    let agent = agent.split(':').next()?;
    // `OpenCode` 2 goes by the name of `OpenCode` too.
    let is_of = |found: &str| found == agent || agent == "opencode" && found == "opencode2";
    let named = |path: &Path| {
        if let Some((_, row)) = databases::split(path) {
            return row == id;
        }
        let stem = path.file_stem().and_then(|s| s.to_str());
        let holder = path.parent().and_then(Path::file_name);
        match agent {
            // OMP is also told the whole path, and puts the time before the id.
            "omp" => {
                path == Path::new(id)
                    || stem.is_some_and(|stem| stem == id || stem.ends_with(&format!("_{id}")))
            }
            // `<id>/session.jsonl`, `<id>/summary.json` and `<id>/<id>.jsonl`.
            "grok" | "muse" => holder.is_some_and(|name| name == id),
            _ => stem == Some(id),
        }
    };
    candidates(roots)
        .0
        .into_iter()
        .filter(|candidate| is_of(candidate.agent) && named(&candidate.file))
        .max_by_key(|candidate| candidate.modified)
        .map(|candidate| candidate.file)
}

/// What was said in a session, the oldest first, as far as it is shown.
#[must_use]
pub fn conversation(agent: &str, file: &Path) -> Vec<Message> {
    window(agent, file, MESSAGES, false).messages
}

/// What a chat shows of a session.
#[derive(Debug, Default)]
pub struct Shown {
    /// The last messages, with the reasoning of the agent and what happened between them.
    pub messages: Vec<Message>,
    /// There are earlier ones.
    pub more: bool,
    /// The task list of the agent, as it is now.
    pub plan: Option<Plan>,
    /// What it started in the background and runs still.
    pub background: Vec<Background>,
    /// The model that answered last.
    pub model: Option<String>,
    /// How full the context was on its last request.
    pub context: Option<Context>,
    /// The usage limit that ended its last turn.
    pub limit: Option<UsageLimit>,
    /// Its prompt cache, of a Claude.
    pub cache: Option<PromptCache>,
    /// Something it set up is to start a turn by itself.
    pub scheduled: bool,
    /// The title its agent gave it, where it saves one.
    pub named: Option<String>,
    /// A thread of Codex whose history cannot be taken back.
    pub older_history: bool,
}

/// What a chat shows of a session, with its last `limit` messages.
#[must_use]
pub fn chat_window(agent: &str, file: &Path, limit: usize) -> Shown {
    window(agent, file, limit, true)
}

fn window(agent: &str, file: &Path, limit: usize, chat: bool) -> Shown {
    // `OpenClaude` keeps its conversations as Claude Code does.
    let agent = if agent == "openclaude" {
        "claude"
    } else {
        agent
    };
    let mut reading = reading_of(agent, file, limit, chat).unwrap_or_default();
    if chat && agent == "claude" {
        reading.add_subagents(file);
    }
    let extra = reading.messages.len().saturating_sub(limit);
    let scheduled = reading.kept.scheduled();
    let plan = reading.kept.plan;
    Shown {
        messages: reading.messages.split_off(extra),
        more: extra > 0 || reading.dropped,
        plan: (!plan.tasks.is_empty()).then_some(plan),
        background: reading.kept.background,
        model: reading.model,
        context: reading.context,
        limit: reading.spent,
        cache: reading.cache,
        scheduled,
        named: reading.named,
        older_history: reading.paginated == Some(false),
    }
}

/// The `.jsonl` files at most `depth` directories under `directory`, with their times.
pub fn transcripts(directory: &Path, depth: usize, found: &mut Vec<(u64, PathBuf)>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            if depth > 0 {
                transcripts(&path, depth - 1, found);
            }
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            found.push((modified, path));
        }
    }
}

/// What `directory` holds, in the order of the names.
fn entries(directory: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// Each record of a file of JSON lines. A line that is none is passed over.
fn each_line(file: &Path, mut record: impl FnMut(Value)) -> Option<()> {
    let lines = BufReader::new(fs::File::open(file).ok()?);
    for line in lines.split(b'\n').map_while(Result::ok) {
        if let Ok(value) = serde_json::from_slice(&line) {
            record(value);
        }
    }
    Some(())
}

/// The record of a file that is one JSON document.
fn document(file: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

/// The text of a message, whose content is a string or a list of parts.
fn said(content: &Value) -> String {
    content.as_str().map_or_else(
        || {
            content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part.as_str().or_else(|| part.get("text")?.as_str()))
                .collect::<Vec<_>>()
                .join(" ")
        },
        str::to_owned,
    )
}

#[derive(Default)]
struct Reading {
    id: Option<String>,
    directory: Option<PathBuf>,
    /// A title the agent or the user gave.
    named: Option<String>,
    first: Option<String>,
    text: String,
    messages: Vec<Message>,
    /// How many of the last messages are wanted.
    limit: usize,
    /// Earlier messages were let go.
    dropped: bool,
    /// When the record that is being read was written.
    at: Option<i64>,
    /// Read for a chat, which shows the reasoning and the events too.
    chat: bool,
    /// The transcript of a sub-agent is read, whose records say they are beside the conversation.
    side: bool,
    /// The tasks of the agent, for a chat.
    kept: tasks::Kept,
    model: Option<String>,
    /// The branch the agent ran on, as its records say.
    branch: Option<String>,
    context: Option<Context>,
    spent: Option<UsageLimit>,
    /// The prompt cache of a Claude.
    cache: Option<PromptCache>,
    /// How many calls were given an id for want of one.
    calls_made: usize,
    /// The message of Gemini that was read last, and whether it said something.
    last: Option<(String, bool)>,
    /// Whether the history of a thread of Codex is kept in pages, where it says.
    paginated: Option<bool>,
}

impl Reading {
    fn hear(&mut self, role: &str, message: &str) {
        self.hear_with(role, message, Vec::new());
    }

    fn hear_with(&mut self, role: &str, message: &str, pictures: Vec<Picture>) {
        let message = if pictures.is_empty() {
            message.trim().to_owned()
        } else {
            pictures::without_markers(message)
        };
        let message = message.as_str();
        // What orcxide put before the words of the user is for the agent only.
        let message = if role == "user" {
            crate::without_context(message)
        } else {
            message
        };
        // What programs put into a conversation comes in tags.
        if message.starts_with('<') || message.is_empty() && pictures.is_empty() {
            return;
        }
        self.messages.push(Message {
            from_user: role == "user",
            text: message.to_owned(),
            tool: false,
            call: None,
            pictures,
            at: self.at,
            aside: None,
            record: None,
        });
        self.trim();
        if message.is_empty() {
            return;
        }
        if role == "user" && self.first.is_none() {
            self.first = Some(message.to_owned());
        }
        if self.text.len() < TEXT {
            self.text.push_str(&message.to_lowercase());
            self.text.push('\n');
        }
    }

    /// Something that is shown in the chat only.
    fn aside(&mut self, aside: Aside, text: &str) {
        if !self.chat {
            return;
        }
        self.messages.push(Message {
            from_user: false,
            text: text.trim().to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: self.at,
            aside: Some(aside),
            record: None,
        });
        self.trim();
    }

    /// Listing many sessions must not keep all they hold.
    fn trim(&mut self) {
        let kept = self.limit.max(MESSAGES);
        if self.messages.len() >= 2 * kept {
            self.messages.drain(..self.messages.len() - kept);
            self.dropped = true;
        }
    }

    /// A tool that was called, with the part of its input that says on what.
    fn call(&mut self, name: &str, input: &Value) {
        let told = [
            "command",
            "cmd",
            "file_path",
            "path",
            "pattern",
            "query",
            "url",
            "description",
        ]
        .iter()
        .find_map(|key| input.get(key).and_then(Value::as_str))
        .and_then(|text| text.lines().next())
        .unwrap_or_default();
        let told: String = told.chars().take(TITLE).collect();
        self.messages.push(Message {
            from_user: false,
            text: format!("{name} {told}").trim_end().to_owned(),
            tool: true,
            call: None,
            pictures: Vec::new(),
            at: self.at,
            aside: None,
            record: None,
        });
        self.trim();
    }

    /// A tool that was called, with all that the chat shows of it.
    fn detailed(&mut self, id: Option<&str>, name: &str, input: &Value) {
        self.call(name, input);
        if let Some(message) = self.messages.last_mut() {
            message.call = Some(Box::new(Call::new(id.unwrap_or_default(), name, input)));
        }
        self.keep_call(id.unwrap_or_default(), name, input);
    }

    /// What came of the call with this id.
    fn answered(&mut self, id: &str, output: &str, failed: bool) {
        self.keep_answer(id, output, failed);
        let mut calls = self
            .messages
            .iter_mut()
            .rev()
            .filter_map(|m| m.call.as_mut());
        if let Some(call) = calls.find(|call| !id.is_empty() && call.id == id) {
            call.answered(output, failed);
        }
    }

    /// The files of the pictures of the last message of the user.
    fn pictured(&mut self, paths: Vec<PathBuf>) {
        let pictures = paths.into_iter().map(Picture::File).collect();
        let last = self
            .messages
            .iter_mut()
            .rev()
            .find(|message| message.said());
        let Some(message) = last.filter(|message| message.from_user) else {
            self.hear_with("user", "", pictures);
            return;
        };
        if message.pictures.is_empty() {
            message.pictures = pictures;
            message.text = pictures::without_markers(&message.text);
        }
    }

    /// Note which record the messages that were just added come from.
    fn keep_record(&mut self, line: &Value) {
        let Some(record) = line.get("uuid").and_then(Value::as_str) else {
            return;
        };
        for message in self.messages.iter_mut().rev() {
            if message.record.is_some() {
                break;
            }
            message.record = Some(record.to_owned());
        }
    }

    fn claude(&mut self, line: &Value) {
        let field = |name| line.get(name).and_then(Value::as_str);
        let flag = |name| line.get(name).and_then(Value::as_bool) == Some(true);
        // Claude Code writes where the pictures of a message are kept in a record of its own after it.
        if field("type") == Some("user")
            && let Some(content) = line.pointer("/message/content")
            && let Some(paths) = pictures::sources(content)
        {
            self.pictured(paths);
            return;
        }
        self.keep_notes(line);
        if let Some(branch) = field("gitBranch").filter(|branch| !branch.is_empty()) {
            self.branch = Some(branch.to_owned());
        }
        let model = line.pointer("/message/model").and_then(Value::as_str);
        if field("type") == Some("assistant")
            && let Some(model) = model.filter(|model| *model != "<synthetic>")
        {
            self.model = Some(model.to_owned());
        }
        if self.chat {
            self.claude_meters(line);
        }
        if self.chat && self.claude_aside(line) {
            return;
        }
        match field("type") {
            Some("ai-title") => self.named = field("aiTitle").map(str::to_owned),
            Some("custom-title") => self.named = field("customTitle").map(str::to_owned),
            Some(role @ ("user" | "assistant"))
                if !flag("isMeta") && (self.side || !flag("isSidechain")) =>
            {
                if self.directory.is_none() {
                    self.directory = field("cwd").map(PathBuf::from);
                }
                if let Some(content) = line.pointer("/message/content") {
                    // What the agent thought came before what it then said.
                    self.claude_thoughts(content);
                    let pictures = pictures::in_content(content);
                    // What is said to it takes the place of a wake that it asked for.
                    let parts = content.as_array().into_iter().flatten();
                    let answers = parts
                        .filter_map(|part| part.get("type")?.as_str())
                        .any(|kind| kind == "tool_result");
                    if role == "user" && !answers {
                        self.kept.wake = false;
                    }
                    self.hear_with(role, &said(content), pictures);
                    for part in content.as_array().into_iter().flatten() {
                        if part.get("type").and_then(Value::as_str) == Some("tool_result")
                            && let Some(id) = part.get("tool_use_id").and_then(Value::as_str)
                        {
                            let output = part.get("content").map_or_default(said);
                            let failed = part.get("is_error").and_then(Value::as_bool);
                            self.answered(id, &output, failed == Some(true));
                        }
                        if part.get("type").and_then(Value::as_str) == Some("tool_use")
                            && let Some(name) = part.get("name").and_then(Value::as_str)
                        {
                            let id = part.get("id").and_then(Value::as_str);
                            self.detailed(id, name, part.get("input").unwrap_or(&Value::Null));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The turn of Codex that the words of the user began is where a chat of it can be rewound to. Codex says with
    /// each item which turn it is part of; what is said later in the same turn steers it and is no place of its own.
    fn keep_turn(&mut self, payload: &Value) {
        if payload.pointer("/item/type").and_then(Value::as_str) != Some("UserMessage") {
            return;
        }
        let Some(turn) = payload.get("turn_id").and_then(Value::as_str) else {
            return;
        };
        if self
            .messages
            .iter()
            .any(|m| m.record.as_deref() == Some(turn))
        {
            return;
        }
        let parts = payload.pointer("/item/content").and_then(Value::as_array);
        let words: Vec<&str> = parts
            .into_iter()
            .flatten()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect();
        let words = words.join(" ");
        let words = crate::without_context(&words);
        let said = self
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.from_user && m.said());
        if let Some(message) = said
            && message.record.is_none()
            && (message.text == words.trim() || !message.pictures.is_empty())
        {
            message.record = Some(turn.to_owned());
        }
    }

    fn codex(&mut self, line: &Value) {
        let Some(payload) = line.get("payload") else {
            return;
        };
        let field = |name| payload.get(name).and_then(Value::as_str);
        match line.get("type").and_then(Value::as_str) {
            Some("session_meta") => {
                self.paginated = Some(field("history_mode") == Some("paginated"));
                self.id = field("id").map(str::to_owned);
                self.directory = field("cwd").map(PathBuf::from);
                let branch = payload.pointer("/git/branch").and_then(Value::as_str);
                self.branch = branch.map(str::to_owned);
            }
            Some("response_item") if field("type") == Some("reasoning") => {
                let thought = asides::codex_reasoning(payload);
                if !thought.is_empty() {
                    self.aside(Aside::Reasoning, &thought);
                }
            }
            Some("turn_context") => {
                if let Some(model) = field("model") {
                    self.model = Some(model.to_owned());
                }
            }
            Some("event_msg") if self.chat && field("type") == Some("token_count") => {
                self.codex_meters(payload);
            }
            Some("event_msg") => match field("type") {
                Some("item_completed") if self.chat => self.keep_turn(payload),
                Some("turn_aborted") => self.aside(Aside::Interrupted, ""),
                Some("context_compacted") => {
                    self.codex_meters(payload);
                    self.aside(Aside::Compaction, "");
                }
                _ => {}
            },
            Some("response_item") if field("type") == Some("function_call") => {
                // The arguments are JSON inside a string.
                let input = field("arguments")
                    .and_then(|a| serde_json::from_str(a).ok())
                    .unwrap_or(Value::Null);
                if let Some(name) = field("name") {
                    self.detailed(field("call_id"), name, &input);
                }
            }
            Some("response_item") if field("type") == Some("custom_tool_call") => {
                if let Some(name) = field("name") {
                    let input = payload.get("input").unwrap_or(&Value::Null);
                    self.detailed(field("call_id"), name, input);
                }
            }
            Some("response_item")
                if matches!(
                    field("type"),
                    Some("function_call_output" | "custom_tool_call_output")
                ) =>
            {
                let output = payload.get("output").map_or_default(|output| {
                    let text = output.get("content").unwrap_or(output);
                    said(text)
                });
                let failed = payload.pointer("/output/success").and_then(Value::as_bool);
                if let Some(id) = field("call_id") {
                    self.answered(id, &output, failed == Some(false));
                }
            }
            Some("response_item") if field("type") == Some("message") => {
                if let (Some(role @ ("user" | "assistant")), Some(content)) =
                    (field("role"), payload.get("content"))
                {
                    let text = pictures::without_tags(content);
                    self.hear_with(role, &text, pictures::in_content(content));
                }
            }
            _ => {}
        }
    }

    fn session(self, agent: &'static str, file: &Path, modified: u64) -> Option<Session> {
        let id = self
            .id
            .or_else(|| file.file_stem()?.to_str().map(str::to_owned))?;
        // It becomes an argument of a command.
        if id.starts_with('-') {
            return None;
        }
        let title = self.named.or(self.first)?;
        let title = title.lines().next()?.chars().take(TITLE).collect();
        let last = self.messages.iter().rev().find(|message| message.said());
        let preview = last.map_or_default(|message| {
            let words: Vec<&str> = message.text.split_whitespace().collect();
            words.join(" ").chars().take(PREVIEW).collect()
        });
        // Claude Code keeps what its sub-agents did beside the conversation, which can be got back from them.
        let empty = last.is_none() && !subagents::wrote(file);
        Some(Session {
            agent,
            id,
            directory: self.directory,
            title,
            modified,
            created: modified,
            file: PathBuf::new(),
            text: self.text,
            preview,
            branch: self.branch,
            model: self.model,
            empty,
        })
    }
}

fn read(agent: &'static str, file: &Path, modified: u64) -> Option<Session> {
    reading_of(agent, file, MESSAGES, false)?.session(agent, file, modified)
}

/// What a sub-agent of Claude Code wrote.
fn reading_of_side(file: &Path, limit: usize) -> Option<Reading> {
    let mut reading = Reading {
        limit,
        chat: true,
        side: true,
        ..Reading::default()
    };
    each_line(file, |value| {
        reading.at = written(&value);
        reading.claude(&value);
    })?;
    Some(reading)
}

fn reading_of(agent: &str, file: &Path, limit: usize, chat: bool) -> Option<Reading> {
    let mut reading = Reading {
        limit,
        chat,
        ..Reading::default()
    };
    // The record of a chat over the Agent Client Protocol.
    if agent == "acp" {
        journal::read(file, &mut reading)?;
        return Some(reading);
    }
    // A chat shows more of these than the list of past sessions keeps.
    if chat && transcripts::read(agent, file, &mut reading).is_some() {
        return Some(reading);
    }
    // Copilot may keep each session in a directory of its own.
    if agent == "copilot" && file.file_stem().is_some_and(|stem| stem == "events") {
        reading.id = file
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(str::to_owned);
    }
    // Pi takes up a session by its file.
    if agent == "pi" {
        reading.id = file.to_str().map(str::to_owned);
    }
    // Older chats of Gemini are one document.
    if agent == "gemini" && file.extension().is_some_and(|e| e == "json") {
        reading.gemini(&document(file)?);
        return Some(reading);
    }
    match agent {
        "openclaw" | "prime-agent" | "omp" => graphs::read(agent, file, &mut reading)?,
        "cline" => documents::cline(file, &mut reading)?,
        "kimi" => documents::kimi(file, &mut reading)?,
        "kiro" => documents::kiro(file, &mut reading)?,
        "rovo" => documents::rovo(file, &mut reading)?,
        "jcode" => documents::jcode(file, &mut reading)?,
        "muse" => documents::muse(file, &mut reading)?,
        "dsh" => documents::dsh(file, &mut reading)?,
        "codex" => codex_history::each_record(file, |value| {
            reading.at = written(&value);
            reading.codex(&value);
        })?,
        "grok" => chats::grok(file, &mut reading)?,
        "cursor" => chats::cursor(file, &mut reading)?,
        "antigravity" => chats::antigravity(file, &mut reading)?,
        "opencode" | "opencode2" | "zcode" => opencode::read(agent, file, &mut reading)?,
        "devin" => devin::read(file, &mut reading)?,
        "hermes" => hermes::read(file, &mut reading)?,
        _ => each_line(file, |value| {
            reading.at = written(&value);
            match agent {
                // Qoder writes its records as Claude Code does.
                "claude" | "qoder" => {
                    reading.claude(&value);
                    if chat {
                        reading.keep_record(&value);
                    }
                }
                "codebuddy" => reading.codebuddy(&value),
                "gemini" => reading.gemini(&value),
                "copilot" => reading.copilot(&value),
                "droid" => reading.droid(&value),
                _ => reading.pi(&value),
            }
        })?,
    }
    Some(reading)
}

/// The time of a record of Claude Code or of Codex.
fn written(record: &Value) -> Option<i64> {
    let time = record.get("timestamp")?.as_str()?;
    Some(time.parse::<jiff::Timestamp>().ok()?.as_second())
}

/// The sessions that were changed last, the latest first, at most `limit`. Those without anything the user said are
/// left out. What was read is kept in the file `cache`, to read only what changed.
#[must_use]
pub fn sessions(roots: &Roots, limit: usize, cache: Option<&Path>) -> Vec<Session> {
    sessions_where(roots, limit, cache, |_| true)
}

/// Those of [`sessions`] that `wanted` keeps: the older ones are read until there are `limit` of them.
#[must_use]
pub fn sessions_where(
    roots: &Roots,
    limit: usize,
    cache: Option<&Path>,
    wanted: impl Fn(&Session) -> bool,
) -> Vec<Session> {
    let (mut files, databases) = candidates(roots);
    files.sort_by(|a, b| (b.modified, b.agent, &b.file).cmp(&(a.modified, a.agent, &a.file)));
    let workers = thread::available_parallelism().map_or(4, NonZero::get);
    let mut known = cache.map_or_default(Cache::read);
    known.forget_rows(&databases, files.iter().map(|c| c.file.as_path()));
    let mut found = Vec::new();
    let mut deleted = Deleted::default();
    // In batches, newest first, until there are enough: some files hold nothing the user said.
    for batch in files.chunks(limit.max(1)) {
        found.extend(
            listed(batch, &mut known, workers)
                .into_iter()
                .filter(|s| !deleted.has(s.directory.as_deref(), &s.id))
                .filter(&wanted),
        );
        if found.len() >= limit {
            break;
        }
    }
    found.truncate(limit);
    if let Some(cache) = cache {
        known.write(cache);
    }
    found
}

/// The conversations under `roots`, not yet read, and the databases some of them are rows of.
fn candidates(roots: &Roots) -> (Vec<Candidate>, Vec<PathBuf>) {
    let mut files = Vec::new();
    // One directory for each project; deeper are the files of subagents.
    add(&mut files, "claude", &roots.claude.join("projects"), 1);
    // Year, month, day.
    add_codex(&mut files, &roots.codex.join("sessions"));
    let mut gemini = Vec::new();
    others::gemini_chats(&roots.gemini, &mut gemini);
    files.extend(
        gemini
            .into_iter()
            .filter_map(|(_, file)| Candidate::of("gemini", file, &[])),
    );
    add(&mut files, "copilot", &roots.copilot, 1);
    for directory in ["sessions", "projects"] {
        add(&mut files, "droid", &roots.droid.join(directory), 2);
    }
    add(&mut files, "pi", &roots.pi, 1);
    add(&mut files, "qoder", &roots.qoder, 1);
    add(&mut files, "codebuddy", &roots.codebuddy, 1);
    graphs::find(&roots.openclaw, &roots.prime_agent, &roots.omp, &mut files);
    documents::find(roots, &mut files);
    chats::find(roots, &mut files);
    let mut databases = Vec::new();
    opencode::find(roots, &mut files, &mut databases);
    devin::find(&roots.devin, &mut files, &mut databases);
    hermes::find(&roots.hermes, &mut files, &mut databases);
    (files, databases)
}

/// One conversation that was found, before it is read.
#[derive(Debug, Clone)]
struct Candidate {
    agent: &'static str,
    /// Seconds since 1970 of the last change.
    modified: u64,
    /// What is read, and the key in the cache.
    file: PathBuf,
    stamp: Stamp,
    /// A row of a database and not a file.
    row: bool,
}

impl Candidate {
    /// A conversation in `file`, which `beside` adds to: a change to any of them is read again.
    fn of(agent: &'static str, file: PathBuf, beside: &[PathBuf]) -> Option<Self> {
        let stamp = Stamp::of(&file, beside)?;
        Some(Self {
            agent,
            modified: stamp.seconds(),
            file,
            stamp,
            row: false,
        })
    }

    /// A change to `files` is read again too, but says nothing of when the conversation was held.
    fn watch(&mut self, files: &[PathBuf]) {
        self.stamp = self.stamp.with(files);
    }
}

/// The transcripts under `directory` as conversations of `agent`.
fn add(found: &mut Vec<Candidate>, agent: &'static str, directory: &Path, depth: usize) {
    let mut files = Vec::new();
    transcripts(directory, depth, &mut files);
    found.extend(
        files
            .into_iter()
            .filter_map(|(_, file)| Candidate::of(agent, file, &[])),
    );
}

/// The threads of Codex under `directory`, each once.
fn add_codex(found: &mut Vec<Candidate>, directory: &Path) {
    let mut files = Vec::new();
    transcripts(directory, 3, &mut files);
    let mut files: Vec<PathBuf> = files.into_iter().map(|(_, file)| file).collect();
    codex_history::newest(&mut files);
    let files = files.into_iter();
    found.extend(files.filter_map(|file| Candidate::of("codex", file, &[])));
}

/// The sessions of `files`, from what is known or else read now, in their order.
fn listed(files: &[Candidate], known: &mut Cache, workers: usize) -> Vec<Session> {
    let mut found: Vec<Option<Session>> = Vec::with_capacity(files.len());
    let mut unread = Vec::new();
    for (at, candidate) in files.iter().enumerate() {
        // The stamp was taken before the file is read: what is written meanwhile is read the next time.
        let kept = known.get(
            candidate.agent,
            &candidate.file,
            candidate.stamp,
            candidate.modified,
        );
        if kept.is_none() {
            unread.push((at, candidate.clone()));
        }
        found.push(match kept {
            Some(Known::Listed(session)) => Some(*session),
            Some(Known::Nothing) | None => None,
        });
    }
    let wanted: Vec<_> = unread.iter().map(|(_, c)| c.clone()).collect();
    for ((at, candidate), session) in unread.into_iter().zip(read_all(&wanted, workers)) {
        // A database may have been busy: nothing from a row is not remembered.
        if session.is_some() || !candidate.row {
            known.put(candidate.file, candidate.stamp, session.as_ref());
        }
        found[at] = session;
    }
    let found = found.into_iter().zip(files);
    let found = found.filter_map(|(session, candidate)| {
        let mut session = session?;
        session.created = born(&candidate.file).unwrap_or(session.modified);
        session.file.clone_from(&candidate.file);
        Some(session)
    });
    found.collect()
}

/// When `file` was made, where the file system says so.
fn born(file: &Path) -> Option<u64> {
    let made = fs::metadata(file).and_then(|found| found.created()).ok()?;
    let since = made.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

/// Read files on several threads, and keep their order.
fn read_all(files: &[Candidate], workers: usize) -> Vec<Option<Session>> {
    let next = AtomicUsize::new(0);
    let read_ones: Vec<(usize, Option<Session>)> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers.min(files.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut own = Vec::new();
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(candidate) = files.get(at) else {
                            return own;
                        };
                        let session = read(candidate.agent, &candidate.file, candidate.modified);
                        own.push((at, session));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    // One answer for each file, in its place, whatever became of a thread.
    let mut all = vec![None; files.len()];
    for (at, session) in read_ones {
        all[at] = session;
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_thing_said_is_the_preview_on_one_line() {
        let mut reading = Reading::default();
        reading.hear("user", "first words");
        reading.hear("assistant", "done,\n\n  see Zebras");
        reading.call("Bash", &Value::Null);
        let session = reading
            .session("claude", Path::new("a.jsonl"), 1)
            .expect("session");
        assert_eq!(session.title, "first words");
        assert_eq!(session.preview, "done, see Zebras");
    }

    #[test]
    fn a_turn_of_codex_is_rewound_to_by_its_first_words() {
        let file = std::env::temp_dir().join(format!("orcxide-turns-{}.jsonl", std::process::id()));
        let prompt = |turn: &str, words: &str| {
            format!(
                "{}\n{}\n",
                serde_json::json!({"type": "response_item", "payload": {"type": "message",
                    "role": "user", "content": [{"type": "input_text", "text": words}]}}),
                serde_json::json!({"type": "event_msg", "payload": {"type": "item_completed",
                    "turn_id": turn, "item": {"type": "UserMessage",
                    "content": [{"type": "text", "text": words}]}}}),
            )
        };
        let shown = |mode: &str| {
            let meta = serde_json::json!({"type": "session_meta",
                "payload": {"id": "t", "history_mode": mode}});
            let turns = prompt("a", "one") + &prompt("a", "steered") + &prompt("b", "two");
            fs::write(&file, format!("{meta}\n{turns}")).expect("write");
            chat_window("codex", &file, 10)
        };
        let paged = shown("paginated");
        let records: Vec<_> = paged.messages.iter().map(|m| m.record.as_deref()).collect();
        assert_eq!(records, [Some("a"), None, Some("b")]);
        assert!(!paged.older_history);
        assert!(shown("legacy").older_history);
        let _ = fs::remove_file(&file);
    }

    #[test]
    fn the_histories_of_gemini_and_copilot_are_read() {
        let root = std::env::temp_dir().join(format!("orcxide-others-{}", std::process::id()));
        let roots = Roots::under(&root);
        let chats = roots.gemini.join("abc/chats");
        fs::create_dir_all(&chats).expect("directory");
        fs::create_dir_all(roots.copilot.join("p-2")).expect("directory");
        fs::write(
            chats.join("session-1.jsonl"),
            concat!(
                "{\"sessionId\":\"g-1\"}\n",
                "{\"id\":\"a\",\"type\":\"user\",\"content\":[{\"text\":\"<session_context>\\n**Workspace Directories:**\\n  - /g\"}]}\n",
                "{\"id\":\"b\",\"type\":\"user\",\"content\":\"Paint it\"}\n",
                "{\"id\":\"c\",\"type\":\"gemini\",\"content\":\"Painted\"}\n",
                "{\"id\":\"c\",\"type\":\"gemini\",\"content\":\"Painted\"}\n",
            ),
        )
        .expect("write");
        fs::write(
            chats.join("session-0.json"),
            "{\"sessionId\":\"g-0\",\"messages\":[{\"type\":\"user\",\"content\":\"Old one\"}]}",
        )
        .expect("write");
        fs::write(
            roots.copilot.join("p-2/events.jsonl"),
            concat!(
                "{\"type\":\"session.start\",\"data\":{\"context\":{\"cwd\":\"/c\"}}}\n",
                "{\"type\":\"user.message\",\"data\":{\"source\":\"agent-x\",\"content\":\"from an agent\"}}\n",
                "{\"type\":\"user.message\",\"data\":{\"content\":\"Ship it\"}}\n",
                "{\"type\":\"assistant.message\",\"agentId\":\"s\",\"data\":{\"content\":\"of a subagent\"}}\n",
            ),
        )
        .expect("write");

        let mut found = sessions(&roots, 10, None);
        found.sort_by(|a, b| a.id.cmp(&b.id));
        let told: Vec<_> = found
            .iter()
            .map(|s| {
                (
                    s.agent,
                    s.id.as_str(),
                    s.title.as_str(),
                    s.directory.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                ("gemini", "g-0", "Old one", None),
                ("gemini", "g-1", "Paint it", Some(Path::new("/g"))),
                ("copilot", "p-2", "Ship it", Some(Path::new("/c"))),
            ]
        );
        assert_eq!(found[1].text.matches("painted").count(), 1);
        assert!(!found[2].text.contains("agent"));
        assert_eq!(resume_arguments("copilot", "p-2"), ["--resume=p-2"]);
        assert_eq!(resume_arguments("codex:work", "c"), ["resume", "c"]);
        let _ = fs::remove_dir_all(&root);
    }

    fn roots_under(name: &str) -> (PathBuf, Roots) {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let roots = Roots::under(&root);
        (root, roots)
    }

    #[test]
    fn the_histories_of_droid_and_pi_are_read() {
        let (root, roots) = roots_under("droid-pi");
        let droid = roots.droid.join("sessions/-w");
        fs::create_dir_all(&droid).expect("directory");
        fs::write(
            droid.join("d.jsonl"),
            concat!(
                "{\"type\":\"session_start\",\"id\":\"d-1\",\"cwd\":\"/d\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"visibility\":\"llm_only\",\"content\":\"context\"}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"text\":\"Dig\"}]}}\n",
            ),
        )
        .expect("write");
        let found = sessions(&roots, 10, None);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (
                found[0].agent,
                found[0].id.as_str(),
                found[0].title.as_str()
            ),
            ("droid", "d-1", "Dig")
        );
        fs::remove_dir_all(&roots.droid).expect("removed");
        let pi = roots.pi.join("--w--");
        fs::create_dir_all(&pi).expect("directory");
        let transcript = pi.join("s.jsonl");
        fs::write(
            &transcript,
            concat!(
                "{\"type\":\"session\",\"id\":\"p\",\"cwd\":\"/w\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"Knead\"}}\n",
                "{\"type\":\"session_info\",\"name\":\"Bread\"}\n",
            ),
        )
        .expect("write");
        let found = sessions(&roots, 10, None);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].agent, found[0].title.as_str()), ("pi", "Bread"));
        assert_eq!(Path::new(&found[0].id), transcript);
        assert_eq!(resume_arguments("pi", &found[0].id)[0], "--session");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_histories_of_qoder_and_codebuddy_are_read() {
        let (root, roots) = roots_under("qoder");
        for (directory, name, text) in [
            (
                roots.qoder.join("p"),
                "q",
                "{\"type\":\"user\",\"cwd\":\"/q\",\"message\":{\"content\":\"Sweep\"}}\n",
            ),
            (
                roots.codebuddy.join("p"),
                "b",
                concat!(
                    "{\"type\":\"message\",\"role\":\"user\",\"providerData\":{\"skipRun\":true},\"content\":\"put in\"}\n",
                    "{\"type\":\"message\",\"role\":\"user\",\"cwd\":\"/b\",\"content\":[{\"type\":\"input_text\",\"text\":\"Mop\"}]}\n",
                ),
            ),
        ] {
            fs::create_dir_all(&directory).expect("directory");
            fs::write(directory.join(format!("{name}.jsonl")), text).expect("write");
        }
        let mut found = sessions(&roots, 10, None);
        found.sort_by_key(|s| s.agent);
        let told: Vec<_> = found.iter().map(|s| (s.agent, s.title.as_str())).collect();
        assert_eq!(told, [("codebuddy", "Mop"), ("qoder", "Sweep")]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sessions_of_both_agents_are_read() {
        let root = std::env::temp_dir().join(format!("orcxide-sessions-{}", std::process::id()));
        let roots = Roots::under(&root);
        let claude = roots.claude.join("projects/-w");
        let codex = roots.codex.join("sessions/2026/01/02");
        fs::create_dir_all(claude.join("abc/subagents")).expect("directory");
        fs::create_dir_all(&codex).expect("directory");
        fs::write(
            claude.join("abc.jsonl"),
            concat!(
                "{\"type\":\"user\",\"isMeta\":true,\"message\":{\"content\":\"meta\"}}\n",
                "{\"type\":\"user\",\"cwd\":\"/w\",\"message\":{\"content\":\"<command>x</command>\"}}\n",
                "{\"type\":\"user\",\"cwd\":\"/w\",\"message\":{\"content\":\"Fix the Login\\nplease\"}}\n",
                "not json\n",
                "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Done: the Cookie\"}]}}\n",
            ),
        )
        .expect("write");
        fs::write(claude.join("abc/subagents/deep.jsonl"), "{}").expect("write");
        fs::write(claude.join("empty.jsonl"), "{\"type\":\"mode\"}\n").expect("write");
        fs::write(
            codex.join("rollout-1.jsonl"),
            concat!(
                "{\"type\":\"session_meta\",\"payload\":{\"id\":\"c-1\",\"cwd\":\"/v\"}}\n",
                "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":[{\"text\":\"rules\"}]}}\n",
                "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Add tests\"}]}}\n",
            ),
        )
        .expect("write");

        let mut found = sessions(&roots, 10, None);
        found.sort_by_key(|s| s.agent);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(
            (found[0].id.as_str(), found[0].title.as_str()),
            ("abc", "Fix the Login")
        );
        assert_eq!(found[0].directory, Some("/w".into()));
        assert!(found[0].text.contains("cookie") && !found[0].text.contains("meta"));
        assert_eq!(
            (found[1].id.as_str(), found[1].title.as_str()),
            ("c-1", "Add tests")
        );
        assert!(!found[1].text.contains("rules"));
        assert_eq!(sessions(&roots, 1, None).len(), 1);
        let file = session_file_of(&roots, "claude", "abc").expect("file");
        let said = conversation("claude", &file);
        assert_eq!(said.len(), 2);
        assert!(said[0].from_user && !said[1].from_user);
        assert_eq!(said[1].text, "Done: the Cookie");
        let tools = codex.join("tools.jsonl");
        fs::write(
            &tools,
            "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"shell\",\"arguments\":\"{\\\"cmd\\\":\\\"ls\\\\nrm\\\"}\"}}\n",
        )
        .expect("write");
        let called = conversation("codex", &tools);
        assert_eq!(
            (called[0].text.as_str(), called[0].tool),
            ("shell ls", true)
        );
        assert_eq!(
            session_file_of(&roots, "codex", "1"),
            Some(codex.join("rollout-1.jsonl"))
        );
        assert_eq!(session_file_of(&roots, "codex", "2"), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_transcript_is_read_again_only_when_it_changed() {
        let root = std::env::temp_dir().join(format!("orcxide-cache-{}", std::process::id()));
        let project = root.join("claude/projects/a");
        fs::create_dir_all(&project).expect("directories");
        let transcript = project.join("one.jsonl");
        let line =
            |text: &str| format!("{{\"type\":\"user\",\"message\":{{\"content\":\"{text}\"}}}}\n");
        fs::write(&transcript, line("first")).expect("write");
        let roots = Roots::under(&root);
        let cache = root.join("cache/sessions.json");
        let titles = || -> Vec<String> {
            sessions(&roots, 10, Some(&cache))
                .into_iter()
                .map(|s| s.title)
                .collect()
        };
        assert_eq!(titles(), ["first"]);
        // What is kept is what is shown, as long as time and size are the same.
        let kept = fs::read_to_string(&cache).expect("cache");
        fs::write(
            &cache,
            kept.replace("\"title\":\"first\"", "\"title\":\"kept\""),
        )
        .expect("write");
        assert_eq!(titles(), ["kept"]);
        fs::write(&transcript, line("second one")).expect("write");
        assert_eq!(titles(), ["second one"]);
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &fs::metadata(&cache).expect("metadata").permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
        let _ = fs::remove_dir_all(&root);
    }
}
