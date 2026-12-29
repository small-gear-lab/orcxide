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

/// A model that the agent offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// The levels of effort it takes.
    pub efforts: Vec<String>,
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
    /// The turn was stopped here.
    pub interrupted: bool,
    /// The model that was chosen, or that the agent said it uses; kept from turn to turn, as the two below are.
    pub model: Option<String>,
    pub effort: Option<String>,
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
        self.interrupted = false;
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
