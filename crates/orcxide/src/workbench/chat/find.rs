// The search of a chat, its keys and its words follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/viewport/find/NativeChatFindBar.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Finding words in the chat: the messages that hold them are gone through, the latest first.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::Message;

use crate::i18n::tr;
use crate::workbench::Workbench;

pub(in crate::workbench) struct Find {
    pub(super) input: Entity<InputState>,
    /// Which of the matches is shown, counted from the last.
    back: usize,
    _events: Subscription,
}

/// The places of the messages that hold `query`, in their order.
fn matches(messages: &[Message], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    if query.trim().is_empty() {
        return Vec::new();
    }
    let holds = |m: &Message| m.text.to_lowercase().contains(&query);
    (0..messages.len())
        .filter(|&at| holds(&messages[at]))
        .collect()
}

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(chat, [FindInChat]);
}
pub(in crate::workbench) use keys::FindInChat;

impl Workbench {
    /// Open the field of the search, or go back to it.
    pub(super) fn find_in_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        if let Some(find) = &chat.find {
            find.input.focus_handle(cx).focus(window, cx);
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in chat")));
        let events = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(find) = this.chat.as_mut().and_then(|c| c.find.as_mut()) {
                    find.back = 0;
                }
                this.show_found(cx);
            }
        });
        input.focus_handle(cx).focus(window, cx);
        chat.find = Some(Find {
            input,
            back: 0,
            _events: events,
        });
        cx.notify();
    }

    fn close_chat_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.find = None;
            chat.composer.input.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// The message that the search is at, with its place among the matches and their number.
    pub(in crate::workbench) fn found_in_chat(&self, cx: &App) -> Option<(usize, usize, usize)> {
        Self::found_in(self.chat.as_ref()?, cx)
    }

    pub(super) fn found_in(chat: &super::Chat, cx: &App) -> Option<(usize, usize, usize)> {
        let find = chat.find.as_ref()?;
        let found = matches(&chat.messages, &find.input.read(cx).value());
        let place = found
            .len()
            .checked_sub(1 + find.back % found.len().max(1))?;
        Some((found[place], place, found.len()))
    }

    fn show_found(&mut self, cx: &mut Context<Self>) {
        if let Some((message, ..)) = self.found_in_chat(cx) {
            self.open_turn_of(message);
        }
        if let Some((message, ..)) = self.found_in_chat(cx)
            && let Some(chat) = &self.chat
        {
            let working = chat.live();
            let folded = chat.folds().hidden;
            let row = super::runs::row_of(&chat.messages, working, &folded, message);
            // The notes of automation results, of CI and of answered permissions that stand above it are rows too.
            let mut notes = self.chat_notes(chat, cx);
            notes.extend(self.ci_notes(chat, cx));
            notes.extend(Self::answered_notes(chat, cx));
            notes.extend(Self::receipt_notes(chat, cx));
            let above = notes.iter().filter(|(place, _)| *place <= row).count();
            if let Some(chat) = &mut self.chat {
                chat.following = false;
                chat.scroll.scroll_to_item(row + above);
            }
        }
        cx.notify();
    }

    /// Show the details of the turn that hides this message.
    fn open_turn_of(&mut self, message: usize) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        if !chat.folds().hidden.contains(&message) {
            return;
        }
        let asked = chat.messages[..message].iter().rfind(|m| m.from_user);
        if let Some(key) = asked.and_then(super::turns::key) {
            chat.opened.insert(key);
        }
    }

    /// Go to the match before the shown one, or after it.
    fn step_found(&mut self, earlier: bool, cx: &mut Context<Self>) {
        let Some((.., count)) = self.found_in_chat(cx) else {
            return;
        };
        if let Some(find) = self.chat.as_mut().and_then(|c| c.find.as_mut()) {
            let step = if earlier { 1 } else { count - 1 };
            find.back = (find.back + step) % count;
        }
        self.show_found(cx);
    }

    pub(super) fn chat_find_bar(chat: &super::Chat, find: &Find, cx: &Context<Self>) -> Div {
        let count = match Self::found_in(chat, cx) {
            Some((_, place, count)) => format!("{}/{count}", place + 1),
            None if find.input.read(cx).value().trim().is_empty() => String::new(),
            None => tr("No results").to_owned(),
        };
        let tool = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(label))
        };
        div()
            .debug_selector(|| "find-in-chat".to_owned())
            .flex()
            .items_center()
            .gap_1()
            .capture_action(cx.listener(|this, action: &Enter, _, cx| {
                cx.stop_propagation();
                this.step_found(!action.shift, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.close_chat_find(window, cx);
            }))
            .child(div().flex_1().child(Input::new(&find.input).small()))
            .child(div().text_color(cx.theme().muted_foreground).child(count))
            .child(
                tool("find-previous", IconName::ChevronUp, "Previous match")
                    .on_click(cx.listener(|this, _, _, cx| this.step_found(true, cx))),
            )
            .child(
                tool("find-next", IconName::ChevronDown, "Next match")
                    .on_click(cx.listener(|this, _, _, cx| this.step_found(false, cx))),
            )
            .child(
                tool("find-close", IconName::X, "Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close_chat_find(window, cx))),
            )
    }
}
