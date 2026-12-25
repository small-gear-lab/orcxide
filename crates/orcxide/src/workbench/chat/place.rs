// Following the end of the conversation until the reader goes up, and the button back to it, follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/viewport/scroll/native-chat-autoscroll.ts
//   src/renderer/src/components/native-chat/viewport/scroll/NativeChatJumpToLatest.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The place of the reader: at the end, which is kept in sight, or further up, which is left as it is.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::i18n::tr;
use crate::workbench::Workbench;

/// How far from the end the way back is not offered yet.
const NEARBY: Pixels = px(48.);
/// How near the end a reader who scrolls down is followed again.
const ARRIVED: Pixels = px(4.);

/// How much of the conversation is below what is seen.
pub(super) fn below(scroll: &ScrollHandle) -> Pixels {
    (scroll.max_offset().y + scroll.offset().y).max(px(0.))
}

impl Workbench {
    /// How far the end of the chat is below what is seen.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_below(&self) -> Option<Pixels> {
        Some(below(&self.chat.as_ref()?.scroll))
    }

    /// The words of the message in the row at the top of the view.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_top_message(&self) -> Option<String> {
        let chat = self.chat.as_ref()?;
        let top = chat.scroll.top_item();
        let working = Self::works(chat);
        let message = (0..chat.messages.len())
            .find(|&at| super::runs::row_of(&chat.messages, working, at) == top)?;
        Some(chat.messages[message].text.clone())
    }

    /// Keep the end of the chat in sight from now on.
    pub(in crate::workbench) const fn follow_chat(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.following = true;
        }
    }

    pub(super) fn chat_wheeled(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height()).y;
        let Some(chat) = &mut self.chat else {
            return;
        };
        // The mark of what was gone to stays until the reader moves.
        chat.rail.picked = None;
        // The button over a selection would stay where the text was.
        chat.selected = None;
        if delta > px(0.) {
            if chat.scroll.max_offset().y > px(0.) {
                chat.following = false;
                cx.notify();
            }
        } else if delta < px(0.) && !chat.following {
            // Where the wheel took the view is known once every listener has had it.
            cx.defer_in(window, |this, _, cx| {
                if let Some(chat) = &mut this.chat
                    && below(&chat.scroll) <= ARRIVED
                {
                    chat.following = true;
                }
                cx.notify();
            });
        }
    }

    /// The conversation, with the way back to its end over it.
    pub(super) fn messages_area(&self, chat: &super::Chat, cx: &Context<Self>) -> Div {
        let away = !chat.following && below(&chat.scroll) > NEARBY;
        let jump = away.then(|| {
            let button = Button::new("jump-latest")
                .debug_selector(|| "jump-latest".to_owned())
                .outline()
                .small()
                .rounded_full()
                .icon(IconName::ArrowDown)
                .tooltip(tr("Jump to latest"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.follow_chat();
                    cx.notify();
                }));
            div()
                .absolute()
                .bottom_3()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().rounded_full().bg(cx.theme().popover).child(button))
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_mouse_up(MouseButton::Left, cx.listener(Self::selected_in_chat))
            .child(self.messages_view(chat, cx))
            .child(Self::rail_room(chat))
            .children(self.prompt_rail(chat, cx))
            .children(jump)
            .children(Self::selection_button(chat, cx))
    }
}
