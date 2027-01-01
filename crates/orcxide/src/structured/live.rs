//! What a structured chat holds beside the conversation that the agent itself writes down: the reply that is still
//! coming, what went wrong, and what can be chosen. The client writes it beside the status of its tab; the window
//! reads it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use orcxide_core::{Aside, Message};
use serde::{Deserialize, Serialize};

use super::context::Report;
use super::mcp::Mcp;

/// The file beside `status` whose being there says that the tab is a structured chat.
pub fn marker(status: &Path) -> PathBuf {
    status.with_extension("structured")
}

/// The file beside `status` that holds [`Live`].
pub fn file(status: &Path) -> PathBuf {
    status.with_extension("live")
}

/// A piece of the reply as far as it has come.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Block {
    pub thought: bool,
    pub text: String,
}

/// The switch of Ultracode, where it is one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ultracode {
    #[default]
    Off,
    On,
}

/// A model that the agent offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// The levels of effort it takes.
    pub efforts: Vec<String>,
    /// Ultracode can be turned on beside any of them.
    pub ultracode: bool,
    /// The level it runs at where none is chosen, where the agent says it.
    pub default_effort: Option<String>,
    /// The model an alias runs, where the agent says.
    pub resolved: String,
    /// The agent runs it when none is chosen.
    pub default: bool,
}

impl Model {
    /// Whether it runs at `effort`. One that lists no levels says nothing against any, and `none` (no reasoning) is
    /// run without being listed.
    pub(super) fn takes(&self, effort: &str) -> bool {
        self.efforts.is_empty() || effort == "none" || self.efforts.iter().any(|e| e == effort)
    }
}

/// Why a request of the agent is retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trouble {
    RateLimited,
    ServerBusy,
    Connection,
    Temporary,
}

/// A request that is retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    pub kind: Trouble,
    pub attempt: Option<u64>,
    pub most: Option<u64>,
    /// When the next try is made, in milliseconds since 1970.
    pub at_ms: Option<u64>,
    /// The HTTP status that was answered.
    pub status: Option<u64>,
}

impl Retry {
    /// Tell the kind of trouble from what the agent says of it, as Orca does.
    pub fn of(status: Option<u64>, code: &str, unreached: bool) -> Self {
        let code = code.to_ascii_lowercase().replace(['-', '_'], "");
        let kind = if status == Some(429)
            || matches!(
                code.as_str(),
                "ratelimit" | "ratelimitexceeded" | "toomanyrequests"
            ) {
            Trouble::RateLimited
        } else if matches!(status, Some(503 | 529))
            || status.is_none() && matches!(code.as_str(), "overloaded" | "serveroverloaded")
        {
            Trouble::ServerBusy
        } else if status.is_none() && unreached {
            Trouble::Connection
        } else {
            Trouble::Temporary
        };
        Self {
            kind,
            attempt: None,
            most: None,
            at_ms: None,
            status,
        }
    }
}

/// What the agent does in place of answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Activity {
    Retrying(Retry),
    /// Its history is being summarized.
    Compacting,
}

/// What the conversation that the agent writes down does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Live {
    /// The blocks of the message that is being written, or was written last.
    pub blocks: Vec<Block>,
    /// What went wrong in this turn.
    pub errors: Vec<String>,
    /// What was asked of the agent about itself, in Markdown.
    pub note: Option<String>,
    /// What was said while the agent retried requests, a line for each run of retries of the turn.
    pub retries: Vec<String>,
    /// What the agent warned of or told of itself in this turn.
    pub notices: Vec<String>,
    /// The turn was stopped here.
    pub interrupted: bool,
    /// The conversations that were cleared away before the one that runs, the oldest first.
    pub earlier: Vec<String>,
    pub activity: Option<Activity>,
    /// The turn failed because the agent is not signed in.
    pub signed_out: bool,
    /// The model that was chosen, or that the agent said it uses; kept from turn to turn, as the two below are.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Whether Ultracode is on beside the level of effort.
    pub ultracode: Ultracode,
    /// The permission mode, by the name the agent has for it.
    pub mode: Option<String>,
    /// Codex is in plan mode, which is apart from its permissions.
    pub plan: bool,
    /// The models to choose from, where the agent lists them.
    pub models: Vec<Model>,
    /// The MCP servers it connects, once they were asked for.
    pub mcp: Mcp,
    /// What it reported of its context last.
    pub context: Option<Report>,
    /// The runs of the Workflow tool, until the next turn once they ended.
    pub workflows: Vec<super::workflow::Workflow>,
    /// The goal that is pursued.
    pub goal: Option<super::goal::Goal>,
    /// The commands that the agent says it takes, each with what it is for.
    pub commands: Vec<(String, String)>,
    /// The sub-agents of Claude Code that run: the call that started each, and the name it stops it by.
    pub tasks: Vec<(String, String)>,
}

impl Live {
    /// Say that a request is retried: on a new row, or in place of the row of the retry before it.
    pub fn retrying(&mut self, words: String, new_run: bool) {
        if !new_run {
            self.retries.pop();
        }
        self.retries.push(words);
    }

    /// Drop what was about the turn before.
    pub fn clear_turn(&mut self) {
        self.blocks.clear();
        self.errors.clear();
        self.note = None;
        self.retries.clear();
        self.notices.clear();
        self.interrupted = false;
        self.activity = None;
        self.signed_out = false;
        self.workflows.retain(|run| run.failed.is_none());
    }

    /// Put what the conversation does not say yet after the `messages` that it does.
    pub fn add_to(&self, messages: &mut Vec<Message>) {
        // Only this turn can hold the same words.
        let since = messages
            .iter()
            .rposition(|m| m.from_user)
            .map_or(0, |at| at + 1);
        let blocks = self.blocks.iter().filter_map(|block| {
            let aside = block.thought.then_some(Aside::Reasoning);
            (!block.text.trim().is_empty()).then(|| (aside, block.text.trim().to_owned()))
        });
        let note = self.note.iter().map(|note| (None, note.clone()));
        let errors = self
            .errors
            .iter()
            .map(|error| (Some(Aside::Error), error.clone()));
        let retries = self
            .retries
            .iter()
            .chain(&self.notices)
            .map(|retry| (Some(Aside::Warning), retry.clone()));
        let interrupted = self
            .interrupted
            .then(|| (Some(Aside::Interrupted), String::new()));
        let coming: Vec<_> = blocks
            .chain(note)
            .chain(errors)
            .chain(retries)
            .chain(interrupted)
            .collect();
        let written = messages.len();
        for (aside, text) in coming {
            let said = messages[since..written].iter().enumerate().any(|(at, one)| {
                !one.tool
                    && one.aside == aside
                    // The last one may have been written down further than it is here.
                    && (one.text == text || since + at + 1 == written && one.text.starts_with(&text))
            });
            if !said {
                messages.push(Message {
                    from_user: false,
                    text,
                    tool: false,
                    call: None,
                    pictures: Vec::new(),
                    at: None,
                    aside,
                    record: None,
                });
            }
        }
    }

    pub fn write(&self, status: &Path) -> io::Result<()> {
        let beside = status.with_extension("live-new");
        fs::write(&beside, serde_json::to_vec(self)?)?;
        fs::rename(beside, file(status))
    }

    pub fn read(status: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(file(status)).ok()?).ok()
    }
}
