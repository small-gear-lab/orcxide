// The rows of the reasoning and of what happened to a conversation follow Orca (https://github.com/stablyai/orca),
// commit f1b336028:
//   src/renderer/src/components/native-chat/messages/reasoning/NativeChatReasoningRow.tsx
//   src/renderer/src/components/native-chat/messages/notices/NativeChatCompactionRow.tsx
//   src/shared/native-chat/transcript/notices/native-chat-notice.ts
//   src/renderer/src/components/native-chat/messages/notices/NativeChatHookRow.tsx (at commit 16eda7de0)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The reasoning of the agent, folded, and the lines for what happened to the conversation.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Aside, Message};

use super::{Chat, rows};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// A line across the chat with its label.
fn divider(index: usize, label: &'static str, cx: &App) -> Div {
    let rule = || div().h_px().flex_1().bg(cx.theme().border);
    div()
        .debug_selector(move || format!("aside-{index}"))
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(rule())
        .child(tr(label))
        .child(rule())
}

impl Workbench {
    pub(super) fn aside_row(
        chat: &Chat,
        index: usize,
        aside: &Aside,
        message: &Message,
        cx: &Context<Self>,
    ) -> AnyElement {
        match aside {
            Aside::Compaction => {
                // One that was sent for being idle is told apart, as Orca does.
                let idle = message.at.is_some_and(|at| {
                    let asked = chat.compacted_at.iter();
                    asked
                        .copied()
                        .any(|sent| (sent - 5..=sent + 900).contains(&at))
                });
                let words = if idle {
                    "Context compacted while idle"
                } else {
                    "Context compacted"
                };
                divider(index, words, cx).into_any_element()
            }
            Aside::ContextCleared => divider(index, "Context cleared", cx).into_any_element(),
            Aside::Interrupted => divider(index, "Conversation interrupted", cx).into_any_element(),
            Aside::Error | Aside::Warning => div()
                .debug_selector(move || format!("aside-{index}"))
                .text_color(if *aside == Aside::Warning {
                    cx.theme().warning
                } else {
                    cx.theme().danger
                })
                .child(message.text.clone())
                .into_any_element(),
            Aside::Hook => Self::hook_row(chat, index, message, cx),
            Aside::Reasoning => {
                // By what it is, so that it stays open when earlier messages come above it.
                let key = format!("reasoning-{:?}-{}", message.at, message.text.len());
                let open = chat.opened.contains(&key);
                let head = div()
                    .id(("reasoning", index))
                    .debug_selector(move || format!("aside-{index}"))
                    .flex()
                    .gap_1()
                    .opacity(0.6)
                    .cursor_pointer()
                    .child(if open { "▾" } else { "▸" })
                    .child(tr("Reasoning"))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
                let body = open.then(|| {
                    div()
                        .id(("reasoning-text", index))
                        .debug_selector(|| "reasoning-text".to_owned())
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .pl_4()
                        .text_color(cx.theme().muted_foreground)
                        .child(rows::words(
                            index,
                            &message.text,
                            Self::noting(chat.pane, cx),
                        ))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
        }
    }

    /// What the user's own hook told the agent: one quiet line, with the longer words on a click.
    fn hook_row(chat: &Chat, index: usize, message: &Message, cx: &Context<Self>) -> AnyElement {
        const LINE: usize = 80;
        let reason = &message.text;
        let first = reason.split('\n').next().unwrap_or_default();
        let longer = reason.chars().count() > LINE || first != reason;
        let key = format!("hook-{:?}-{}", message.at, reason.len());
        let open = longer && chat.opened.contains(&key);
        let head = div()
            .id(("hook", index))
            .debug_selector(move || format!("aside-{index}"))
            .flex()
            .items_center()
            .gap_1()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::Webhook).size_3p5())
            .child(div().min_w_0().truncate().child(trf("Hook: {}", &[first])))
            .when(longer, |head| {
                head.cursor_pointer()
                    .child(if open { "▾" } else { "▸" })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)))
            });
        let body = open.then(|| {
            div()
                .debug_selector(|| "hook-reason".to_owned())
                .pl_4()
                .text_color(cx.theme().muted_foreground)
                .child(reason.clone())
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .children(body)
            .into_any_element()
    }

    /// Open a row of the chat that is folded, or fold it again.
    pub(super) fn toggle_row(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            if !chat.opened.remove(key) {
                chat.opened.insert(key.to_owned());
            }
            cx.notify();
        }
    }
}
