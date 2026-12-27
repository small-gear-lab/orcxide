// Answering an earlier message of a chat, and adding a selection of the chat to the message box, follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/composer/reply/NativeChatReplyStrip.tsx
//   src/renderer/src/components/native-chat/composer/reply/NativeChatReplyQuote.tsx
//   src/renderer/src/components/native-chat/conversation/NativeChatSelectionToolbar.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is said in a chat, taken back to the message box: a reply to a message, or what was selected.

use gpui_kit::assets::IconName;
use gpui_kit::base::TextSelection;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Quoted, reply_excerpt};

use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::composer::Composer;
use crate::workbench::presence::name_of;

use super::Chat;

/// The message that what is written answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::workbench) struct Reply {
    /// The name of the agent that said it; none when the reader did.
    pub(in crate::workbench) agent: Option<String>,
    pub(in crate::workbench) excerpt: String,
}

fn heading(agent: Option<&str>) -> String {
    agent.map_or_else(
        || tr("Replying to your message").to_owned(),
        |name| trf("Replying to {}", &[name]),
    )
}

/// The quote of a reply: who it answers over the first lines of what they said.
fn quote_box(agent: Option<&str>, excerpt: &str, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .pl_2()
        .border_l_2()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(heading(agent))
        .child(div().line_clamp(2).child(excerpt.to_owned()))
}

impl Workbench {
    /// Answer the message at `index` with what is written next.
    pub(super) fn answer_message(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let Some(message) = chat.messages.get(index) else {
            return;
        };
        let agent = (!message.from_user).then(|| {
            let name = name_of(chat.kind());
            if name.is_empty() {
                tr("Agent").to_owned()
            } else {
                name.to_owned()
            }
        });
        let excerpt = reply_excerpt(&message.text);
        chat.composer.reply = Some(Reply { agent, excerpt });
        let input = chat.composer.input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Whether there was a reply to give up.
    pub(in crate::workbench) fn cancel_reply(&mut self, cx: &mut Context<Self>) -> bool {
        let had = self
            .chat
            .as_mut()
            .is_some_and(|chat| chat.composer.reply.take().is_some());
        if had {
            cx.notify();
        }
        had
    }

    pub(super) fn reply_button(index: usize, cx: &Context<Self>) -> Div {
        div()
            .debug_selector(move || format!("reply-{index}"))
            .child(
                Button::new(("reply", index))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Undo2)
                    .tooltip(tr("Reply"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.answer_message(index, window, cx);
                    })),
            )
    }

    /// The quote at the top of a reply that was sent; a press goes to what it answers.
    pub(super) fn quoted_row(
        chat: &Chat,
        index: usize,
        quoted: &Quoted<'_>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let original = chat.messages[..index]
            .iter()
            .rposition(|m| !m.tool && reply_excerpt(&m.text) == quoted.excerpt);
        let row = quote_box(quoted.agent, &quoted.excerpt, cx)
            .id(("quoted", index))
            .debug_selector(move || format!("quoted-{index}"));
        match original {
            Some(original) => row
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_message(original, cx)))
                .into_any_element(),
            None => row.into_any_element(),
        }
    }

    /// What is being answered, over the message box.
    pub(in crate::workbench) fn reply_strip(
        composer: &Composer,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let reply = composer.reply.as_ref()?;
        let cancel = div().debug_selector(|| "cancel-reply".to_owned()).child(
            Button::new("cancel-reply")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(tr("Cancel reply"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_reply(cx);
                })),
        );
        let quote = quote_box(reply.agent.as_deref(), &reply.excerpt, cx).flex_1();
        Some(
            div()
                .debug_selector(|| "reply-strip".to_owned())
                .flex()
                .items_start()
                .gap_1()
                .child(quote)
                .child(cancel),
        )
    }

    /// Note what is selected once the button of the mouse is let go over the conversation.
    pub(super) fn selected_in_chat(
        _: &mut Self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = event.position;
        // The selection is settled once every listener has had the release.
        cx.defer_in(window, move |this, window, cx| {
            let text = TextSelection::selected_text(window, cx);
            let Some(chat) = &mut this.chat else {
                return;
            };
            let selected = (!text.trim().is_empty()).then_some((text, at));
            if chat.selected != selected {
                chat.selected = selected;
                cx.notify();
            }
        });
    }

    /// "Add to Chat", where the selection ended.
    pub(super) fn selection_button(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let (text, at) = chat.selected.as_ref()?;
        let (text, room) = (text.clone(), chat.rail.room());
        let left = (at.x - room.origin.x).clamp(px(0.), (room.size.width - px(120.)).max(px(0.)));
        let top =
            (at.y - room.origin.y + px(8.)).clamp(px(0.), (room.size.height - px(32.)).max(px(0.)));
        let button = Button::new("add-selection")
            .outline()
            .small()
            .label(tr("Add to Chat"))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(chat) = &mut this.chat {
                    chat.selected = None;
                }
                TextSelection::clear(window, cx);
                this.add_to_chat(&text, window, cx);
            }));
        Some(
            div()
                .absolute()
                .left(left)
                .top(top)
                .rounded_md()
                .bg(cx.theme().popover)
                .debug_selector(|| "add-selection".to_owned())
                // A press on it must not take the selection away first.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(button),
        )
    }
}
