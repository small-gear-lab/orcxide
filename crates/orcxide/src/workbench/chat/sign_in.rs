// The one line that signs a chat's agent in follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/native-chat/host-access/NativeChatSignInRow.tsx
//   src/renderer/src/components/native-chat/host-access/native-chat-sign-in-notice.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A structured chat whose turn failed for want of a sign-in offers one, and says when it was done.

use std::path::PathBuf;
use std::time::SystemTime;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::Chat;
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::{Id, Workbench};

/// Where a chat stands with its sign-in.
#[derive(Debug, Default)]
pub(super) struct SignIn {
    /// The agent is not signed in.
    pub out: bool,
    /// The file that keeps the sign-in, and when it was written before the sign-in was opened.
    asked: Option<(PathBuf, Option<SystemTime>)>,
    done: bool,
}

impl SignIn {
    /// Take what the client says of the last turn.
    pub(super) fn told(&mut self, out: bool) {
        if !out {
            *self = Self::default();
        }
        self.out = out;
    }
}

fn written(file: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(file).ok()?.modified().ok()
}

impl Workbench {
    /// See whether a sign-in that was opened from a chat is done: only when its file was written is looked at.
    pub(in crate::workbench) fn follow_sign_ins(&mut self, cx: &mut Context<Self>) {
        for pane in self.shown_chats() {
            let Some(chat) = self.chat_in(pane) else {
                continue;
            };
            let now = chat.sign_in.asked.as_ref().filter(|_| !chat.sign_in.done);
            if now.is_some_and(|(file, before)| written(file).is_some_and(|at| Some(at) != *before))
            {
                if let Some(chat) = self.chat_mut(pane) {
                    chat.sign_in.done = true;
                }
                cx.notify();
            }
        }
    }

    /// Open the sign-in of the agent of the chat in `pane`, with its account.
    fn sign_in_to_chat(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat_in(pane) else {
            return;
        };
        let kind = chat.kind().to_owned();
        let account = chat.agent.split_once(':').map(|(_, name)| name.to_owned());
        let file = self.chat_roots(&chat.agent).map(|roots| {
            if kind == "codex" {
                roots.codex.join("auth.json")
            } else {
                roots.claude.join(".credentials.json")
            }
        });
        if let Some(chat) = self.chat_mut(pane) {
            chat.sign_in.asked = file.map(|file| {
                let before = written(&file);
                (file, before)
            });
        }
        let directory = account.and_then(|name| self.account_directory(&kind, &name));
        self.sign_in_agent(&kind, directory.as_deref(), window, cx);
    }

    /// The line that offers the sign-in, or says that it was done.
    pub(super) fn chat_sign_in_row(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        if !chat.sign_in.out {
            return None;
        }
        let row = div().flex().items_center().gap_2().text_sm();
        if chat.sign_in.done {
            let words = div()
                .debug_selector(|| "chat-signed-in".to_owned())
                .child(tr("Signed in. Send again."));
            return Some(row.text_color(cx.theme().muted_foreground).child(words));
        }
        let name = if chat.kind() == "codex" {
            "Codex"
        } else {
            "Claude"
        };
        let pane = chat.pane;
        let sign_in = button("chat-sign-in", tr("Sign in").to_owned(), true, cx)
            .debug_selector(|| "chat-sign-in".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.sign_in_to_chat(pane, window, cx);
            }));
        Some(
            row.child(trf("{} isn't signed in.", &[name]))
                .child(sign_in),
        )
    }
}
