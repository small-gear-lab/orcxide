//! What is written for the agent of a pane, and what becomes of it when the agent does not read: nothing is written
//! then, and what the user wrote is kept.

use std::path::PathBuf;

use gpui_kit::*;

use super::{Id, Workbench};
use crate::reader::Reader;

/// Said by the composer when a message was not sent, as Orca says it.
pub(super) const MESSAGE_NOT_SENT: &str = "Message not sent";
/// Said when what answers a question or a request was not sent, as Orca says it.
pub(super) const ANSWER_NOT_SENT: &str = "Your answer was not sent.";

/// What is given back when the agent stops reading while something is written to it.
pub(super) enum Kept {
    /// A message that had left the field.
    Message {
        text: String,
        attached: Vec<PathBuf>,
    },
    /// The answer to a question, whose card still holds it.
    Answer,
    /// Keys that hold nothing of the user's.
    Nothing,
}

impl Workbench {
    /// Who reads for the agent `kind`, or for whichever one.
    pub(super) fn reader(&self, kind: Option<&str>) -> Reader {
        Reader::new(&self.agents, &self.hook_program, kind)
    }

    /// Whether the agent `kind` is what reads the terminal of `pane`.
    pub(super) fn agent_reads(&self, pane: Id, kind: Option<&str>, cx: &App) -> bool {
        let reader = self.reader(kind);
        self.panes
            .get(&pane)
            .is_some_and(|held| held.view.read(cx).read_by(&reader))
    }

    /// Say under the field of the chat of `pane` that something was not sent.
    pub(super) fn say_not_sent(&mut self, pane: Id, said: &'static str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat_mut(pane) {
            let value = chat.composer.input.read(cx).value();
            let value = value.trim_end_matches('\n').to_owned();
            chat.composer.not_sent = Some((said, value));
        }
        cx.notify();
    }

    /// Keep what was on its way to the agent of `pane` when it stopped reading. A message waits in the queue, which
    /// is held until the user says to go on.
    pub(super) fn keep_unsent(&mut self, pane: Id, kind: &str, kept: Kept, cx: &mut Context<Self>) {
        match kept {
            Kept::Message { text, attached } => {
                if !text.is_empty() {
                    self.sidebar
                        .queued
                        .entry(pane)
                        .or_default()
                        .put_back(kind, text);
                    self.remember();
                }
                if let Some(chat) = self.chat_mut(pane) {
                    for path in attached {
                        if !chat.composer.attached.contains(&path) {
                            chat.composer.attached.push(path);
                        }
                    }
                }
                self.say_not_sent(pane, MESSAGE_NOT_SENT, cx);
            }
            Kept::Answer => {
                if let Some(asked) = self.chat_mut(pane).and_then(|chat| chat.asked.as_mut()) {
                    asked.sent = false;
                }
                self.say_not_sent(pane, ANSWER_NOT_SENT, cx);
            }
            Kept::Nothing => {}
        }
    }
}
