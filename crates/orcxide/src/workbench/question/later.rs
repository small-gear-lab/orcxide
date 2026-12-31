// Questions that do not wait follow Orca (https://github.com/stablyai/orca), commit 520eb2c0f4:
//   src/renderer/src/components/native-chat/prompts/NativeChatStructuredAsyncQuestion.tsx
//   src/renderer/src/components/native-chat/prompts/use-native-chat-async-questions.ts
//   src/shared/native-chat/input/native-chat-ask.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The questions that Codex asks while it goes on working: the message box stays, and the next message of the
//! user answers them.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::*;
use orcxide_core::{Aside, Message, Question, answer_message, quote_of};

use crate::workbench::Workbench;
use crate::workbench::agent_input::{ANSWER_NOT_SENT, Kept};
use crate::workbench::composer::{AFTER_PASTE, Written};

/// Where the calls whose questions were skipped are kept.
fn kept_in(status_file: &Path) -> PathBuf {
    status_file.with_extension("skipped")
}

pub(in crate::workbench) fn skipped(status_file: &Path) -> Vec<String> {
    fs::read(kept_in(status_file))
        .ok()
        .and_then(|kept| serde_json::from_slice(&kept).ok())
        .unwrap_or_default()
}

/// The questions that wait for the next message of the user, and the calls that asked them. Those that were
/// skipped, or are quoted by a message that waits in the queue, are left out.
pub(super) fn pending(
    messages: &[Message],
    skipped: &[String],
    queued: &[String],
) -> (Vec<Question>, Vec<String>) {
    let since = messages
        .iter()
        .rposition(|m| m.from_user && m.said() || m.aside == Some(Aside::Interrupted))
        .map_or(0, |at| at + 1);
    let mut questions = Vec::new();
    let mut calls = Vec::new();
    for call in messages[since..].iter().filter_map(|m| m.call.as_deref()) {
        if call.failed || call.asks.is_empty() || skipped.contains(&call.id) {
            continue;
        }
        let answered = |question: &Question| {
            let quote = quote_of(&question.text);
            queued.iter().any(|text| text.contains(&quote))
        };
        if call.asks.iter().any(answered) {
            continue;
        }
        questions.extend(call.asks.iter().cloned());
        calls.push(call.id.clone());
    }
    (questions, calls)
}

impl Workbench {
    /// Put the questions away without answering; they do not come back.
    pub(super) fn skip_questions(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let Some(asked) = chat.asked.take() else {
            return;
        };
        let mut all = skipped(&chat.status_file);
        all.extend(asked.later);
        // Without the file they only come back when the chat is opened again.
        let _ = serde_json::to_vec(&all).map(|kept| fs::write(kept_in(&chat.status_file), kept));
        cx.notify();
    }

    /// Send the answer as a message, which waits for the turn to end where follow-ups do.
    pub(super) fn answer_later(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let (pane, kind) = (chat.pane, chat.kind().to_owned());
        if !self.agent_reads(pane, Some(&kind), cx) {
            self.say_not_sent(pane, ANSWER_NOT_SENT, cx);
            return;
        }
        let Some(asked) = self.chat.as_mut().and_then(|chat| chat.asked.as_mut()) else {
            return;
        };
        for (answer, other) in asked.answers.iter_mut().zip(&asked.others) {
            answer.other = other.read(cx).value().to_string();
        }
        let text = answer_message(&asked.questions, &asked.answers);
        if asked.sent || text.is_empty() {
            return;
        }
        asked.sent = true;
        if !self.kept_for_later(pane, Some(&text), false, cx) {
            let writes = vec![
                (Duration::ZERO, Written::Paste(text)),
                (AFTER_PASTE, Written::Keys(b"\r".to_vec())),
            ];
            self.write_to(pane, &kind, writes, Kept::Answer, cx);
        }
        cx.notify();
    }
}
