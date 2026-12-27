// When the next message of a chat is suggested follows Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/native-chat/prompt-suggestions/prompt-suggestion-eligibility.ts
//   src/shared/native-chat/prompt-suggestions/prompt-suggestion-predictor-config.ts
//   src/renderer/src/components/native-chat/composer/editor/native-chat-prompt-suggestion-accept.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! After a turn of a chat on screen, an agent is asked for what the user would most likely write next. It stands in
//! the empty field, and Tab or the right arrow puts it there; nothing is sent by itself.

use gpui_kit::*;
use orcxide_core::source_ai::{Recipe, suggestion, suggestion_prompt};

use super::super::draft::Writer;
use super::super::{Id, Workbench};
use crate::config::SuggestionPredictor;
use crate::i18n::tr;
use crate::status::Status;

/// What is known of the turn that a suggestion would follow.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Turn {
    /// No turn was seen at work: what had ended before is not asked about.
    Unseen,
    /// One was seen, and its reply was not asked about.
    Seen,
    /// This reply was asked about.
    Asked(String),
}

impl Workbench {
    /// Ask for a suggestion where a turn of a chat on screen ended, and drop the one that no longer fits.
    pub(in crate::workbench) fn follow_suggestions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for pane in self.shown_chats() {
            self.predict(pane, window, cx);
        }
    }

    /// Show `text` as what could be written next in the chat of `pane`.
    pub(in crate::workbench) fn set_suggestion(
        &mut self,
        pane: Id,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat_mut(pane) else {
            return;
        };
        if chat.composer.suggestion == text {
            return;
        }
        let placeholder = text
            .clone()
            .unwrap_or_else(|| tr("Message the agent").to_owned());
        chat.composer.suggestion = text;
        chat.composer.input.clone().update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    /// Put the suggestion into the empty field, as typing it would.
    pub(in crate::workbench) fn accept_suggestion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = self.chat.as_ref() else {
            return false;
        };
        let Some(text) = chat.composer.suggestion.clone() else {
            return false;
        };
        if !chat.composer.input.read(cx).value().is_empty() {
            return false;
        }
        let pane = chat.pane;
        chat.composer.draft(&text, window, cx);
        self.set_suggestion(pane, None, window, cx);
        true
    }

    fn predict(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat_mut(pane) else {
            return;
        };
        let file = chat.status_file.clone();
        if Status::read(&file) != Some(Status::Done) {
            if Status::read(&file) == Some(Status::Working) || chat.predicted != Turn::Unseen {
                chat.predicted = Turn::Seen;
            }
            self.set_suggestion(pane, None, window, cx);
            return;
        }
        if !self.prefs.chat.prompt_suggestions {
            self.set_suggestion(pane, None, window, cx);
            return;
        }
        let Some(chat) = self.chat_mut(pane) else {
            return;
        };
        // What had ended before the chat was looked at is not asked about.
        if chat.predicted == Turn::Unseen || chat.waits_for_answer() || !chat.background.is_empty()
        {
            return;
        }
        let said: Vec<_> = chat
            .messages
            .iter()
            .filter(|m| !m.tool && m.aside.is_none() && !m.text.trim().is_empty())
            .collect();
        let Some(reply) = said.last().filter(|m| !m.from_user) else {
            return;
        };
        let asked: Vec<&str> = said
            .iter()
            .filter(|m| m.from_user)
            .map(|m| m.text.trim())
            .collect();
        // A command was not written to be followed up.
        let Some(&last) = asked.last().filter(|text| !text.starts_with('/')) else {
            return;
        };
        let key = format!("{:?}:{}", reply.at, reply.text);
        if matches!(&chat.predicted, Turn::Asked(asked) if *asked == key) {
            return;
        }
        let Some(prompt) = suggestion_prompt(&asked, &reply.text) else {
            return;
        };
        let last = last.to_owned();
        let kind = chat.kind().to_owned();
        let over_protocol = crate::acp::marker(&file).exists();
        chat.predicted = Turn::Asked(key.clone());
        let directory = chat.composer.directory().map(std::path::Path::to_path_buf);
        let Some(writer) = self.predictor(&kind, over_protocol) else {
            return;
        };
        let directory = directory.unwrap_or_else(std::env::temp_dir);
        cx.spawn_in(window, async move |this, cx| {
            let asked = cx
                .background_spawn(async move { writer.ask(&directory, &prompt) })
                .await;
            let found = asked.ok().and_then(|answer| suggestion(&answer, &last));
            let _ = this.update_in(cx, |this, window, cx| {
                let still = this.chat_mut(pane).is_some_and(|chat| {
                    matches!(&chat.predicted, Turn::Asked(asked) if *asked == key)
                        && Status::read(&chat.status_file) == Some(Status::Done)
                });
                if still && this.prefs.chat.prompt_suggestions {
                    this.set_suggestion(pane, found, window, cx);
                }
            });
        })
        .detach();
    }

    /// Who suggests for a chat of the agent `kind`: Claude Code and Codex for their own, and for others the chosen
    /// predictor, when that is asked for.
    fn predictor(&self, kind: &str, over_protocol: bool) -> Option<Writer> {
        let own = super::chat_transcript(kind).filter(|_| !over_protocol);
        let agent = match own {
            Some(agent @ ("claude" | "codex")) => agent,
            _ if !self.prefs.chat.prompt_suggestions_fallback => return None,
            _ => match self.prefs.chat.suggestion_predictor {
                SuggestionPredictor::Claude => "claude",
                SuggestionPredictor::Codex => "codex",
                SuggestionPredictor::Auto => {
                    let installed = |id: &str| self.launches().iter().any(|l| l.id == Some(id));
                    ["claude", "codex"].into_iter().find(|id| installed(id))?
                }
            },
        };
        // A small model is enough for one line.
        let recipe = Recipe {
            model: (agent == "claude").then(|| "haiku".to_owned()),
            ..Recipe::default()
        };
        Some(Writer::of_agent(&self.ai.drafts.command, agent, recipe))
    }
}
