// The line that stays of a permission that was answered follows Orca (https://github.com/stablyai/orca),
// commit 4215ecffe:
//   src/renderer/src/components/native-chat/prompts/native-chat-approval-record.ts
//   src/renderer/src/components/native-chat/prompts/NativeChatApprovalRecord.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What was answered on the card of a permission request stays in the conversation as a quiet line.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::Chat;
use crate::i18n::trf;
use crate::workbench::Workbench;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum How {
    Allowed,
    /// Allowed, and what is like it from now on.
    ForSession,
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Receipt {
    pub at: i64,
    pub how: How,
    pub tool: String,
    /// The command, or else what the call was about.
    pub detail: String,
    /// The person's words sent with the answer.
    pub said: Option<String>,
}

/// Kept beside what the agent of the pane reports, so that they outlive the chat that is shown.
fn kept_in(status_file: &Path) -> PathBuf {
    status_file.with_extension("receipts")
}

pub(super) fn read(status_file: &Path) -> Vec<Receipt> {
    fs::read(kept_in(status_file))
        .ok()
        .and_then(|kept| serde_json::from_slice(&kept).ok())
        .unwrap_or_default()
}

impl Chat {
    /// Keep the record of an answer to a request for `tool`.
    pub(super) fn answered(&mut self, how: How, tool: &str, detail: &str, said: Option<String>) {
        self.receipts.push(Receipt {
            at: super::progress::now(),
            how,
            tool: tool.to_owned(),
            detail: detail.to_owned(),
            said,
        });
        // The line is lost with the window where it cannot be written, and nothing else is.
        let _ = serde_json::to_vec(&self.receipts)
            .map(|kept| fs::write(kept_in(&self.status_file), kept));
    }
}

impl Workbench {
    /// Each answered request, where in the conversation it was asked, by its time.
    pub(super) fn receipt_notes(chat: &Chat, cx: &Context<Self>) -> Vec<(usize, AnyElement)> {
        if chat.receipts.is_empty() {
            return Vec::new();
        }
        let starts = super::row_times(chat);
        // Those of a conversation that was cleared away are not of this one.
        let began = chat.messages.iter().find_map(|message| message.at);
        chat.receipts
            .iter()
            .enumerate()
            .filter(|(_, receipt)| began.is_none_or(|began| receipt.at >= began))
            .map(|(at, receipt)| {
                let place = crate::workbench::bot_results::place(&starts, receipt.at);
                (place, Self::receipt_row(chat, at, receipt, cx))
            })
            .collect()
    }

    fn receipt_row(chat: &Chat, at: usize, receipt: &Receipt, cx: &Context<Self>) -> AnyElement {
        let (icon, words) = match receipt.how {
            How::Allowed => (IconName::ShieldCheck, "You allowed {}"),
            How::ForSession => (IconName::ShieldCheck, "You allowed {} for this session"),
            How::Denied => (IconName::ShieldX, "You denied {}"),
        };
        let key = format!("receipt-{}-{at}", receipt.at);
        let open = chat.opened.contains(&key);
        let under = open.then(|| {
            div()
                .debug_selector(move || format!("receipt-detail-{at}"))
                .ml_5()
                .font_family(cx.theme().mono_font_family.clone())
                .child(receipt.detail.clone())
        });
        let said = receipt.said.as_ref().map(|said| {
            div()
                .ml_5()
                .pl_2()
                .border_l_2()
                .border_color(cx.theme().border)
                .text_color(cx.theme().foreground)
                .child(said.clone())
        });
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .id(("receipt", at))
                    .debug_selector(move || format!("receipt-{at}"))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .child(Icon::new(icon).small())
                    .child(trf(words, &[&receipt.tool]))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx))),
            )
            .children(said)
            .children(under)
            .into_any_element()
    }
}
