// The mark above the first message that came, or kept growing, while the reader was away follows Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/renderer/src/components/native-chat/viewport/new-rows/native-chat-new-rows-marker.ts
//   src/renderer/src/components/native-chat/viewport/new-rows/NativeChatNewRowsMarker.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where new messages start for a reader who comes back to a chat.

use std::collections::HashMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{Message, chat_modified};

use crate::i18n::tr;
use crate::workbench::{Id, Workbench};

/// What is known of the reader of the chat of each pane.
#[derive(Default)]
pub(in crate::workbench) struct Readers(HashMap<Id, Reader>);

#[derive(Default)]
struct Reader {
    /// The newest message that was in front of them.
    read_to: Option<Message>,
    away: bool,
    /// The first message they missed; it stands until they answer.
    missed: Option<Message>,
}

/// Whether `message` is the one that `known` was, which may have grown since.
fn is(message: &Message, known: &Message) -> bool {
    message.from_user == known.from_user
        && message.tool == known.tool
        && message.aside == known.aside
        && message.at == known.at
        && message.record == known.record
        && message.call.as_ref().map(|c| &c.id) == known.call.as_ref().map(|c| &c.id)
        && message.text.starts_with(&known.text)
}

/// The first of `messages` that is news to a reader who had read to `read_to`; what they wrote themselves is none.
fn first_missed<'a>(messages: &'a [Message], read_to: &Message) -> Option<&'a Message> {
    let at = messages.iter().rposition(|message| is(message, read_to))?;
    // A message that grew is missed as a whole.
    let grew = messages[at].text.len() > read_to.text.len();
    let after = if grew { at } else { at + 1 };
    messages.get(after..)?.iter().find(|m| !m.from_user)
}

impl Readers {
    /// The place among `messages` of the mark of `pane`.
    pub(super) fn mark(&self, pane: Id, messages: &[Message]) -> Option<usize> {
        let missed = self.0.get(&pane)?.missed.as_ref()?;
        messages.iter().rposition(|message| is(message, missed))
    }

    /// The reader answered the conversation, so nothing in it is news to them.
    pub(super) fn answered(&mut self, pane: Id) {
        if let Some(reader) = self.0.get_mut(&pane) {
            reader.missed = None;
        }
    }
}

impl Workbench {
    /// See which chats have their reader, and mark for one who comes back what came meanwhile.
    pub(in crate::workbench) fn mark_new_rows(&mut self, window: &Window, cx: &mut Context<Self>) {
        let active = window.is_window_active();
        let shown = self.shown_chats();
        let marks = self.prefs.chat.mark_new_messages;
        let chats = self.chat.iter().chain(&self.care.beside);
        let mut go_to = None;
        for chat in chats {
            let pane = chat.pane;
            if !marks {
                self.care.readers.0.remove(&pane);
                continue;
            }
            let reader = self.care.readers.0.entry(pane).or_default();
            if !active || !shown.contains(&pane) {
                reader.away = true;
                continue;
            }
            // What changed while the chat was hidden is read first.
            let read = chat.read.as_ref();
            let current = chat.host.is_some()
                || read.is_some_and(|(file, at)| chat_modified(file) == Some(*at));
            let Some(newest) = chat.messages.last() else {
                continue;
            };
            if reader.away {
                if !current {
                    continue;
                }
                reader.away = false;
                if reader.missed.is_none()
                    && let Some(read_to) = &reader.read_to
                    && let Some(missed) = first_missed(&chat.messages, read_to)
                {
                    reader.missed = Some(missed.clone());
                    // Who was at the latest message is brought to the mark.
                    if chat.following {
                        go_to = Some((pane, missed.clone()));
                    }
                    cx.notify();
                }
            }
            reader.read_to = Some(newest.clone());
        }
        if let Some((pane, missed)) = go_to
            && let Some(chat) = self.chat_mut(pane)
            && let Some(at) = chat.messages.iter().rposition(|m| is(m, &missed))
        {
            chat.following = false;
            let folded = chat.folds().hidden;
            let row = super::runs::row_of(&chat.messages, false, &folded, at);
            chat.scroll.scroll_to_top_of_item(row);
        }
    }

    /// What is typed into the field of the chat answers it.
    pub(in crate::workbench) fn answered_chat(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        if !chat.composer.input.read(cx).value().is_empty() {
            self.care.readers.answered(chat.pane);
            cx.notify();
        }
    }

    /// The line that says where the new messages start.
    pub(super) fn new_rows_mark(cx: &App) -> impl IntoElement {
        let color = cx.theme().info;
        div()
            .debug_selector(|| "new-mark".to_owned())
            .flex()
            .items_center()
            .gap_3()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(tr("New").to_uppercase())
            .child(div().flex_1().h(px(1.)).bg(color.opacity(0.5)))
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Message;

    use super::first_missed;

    fn said(from_user: bool, text: &str) -> Message {
        Message {
            from_user,
            text: text.to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        }
    }

    #[test]
    fn the_first_reply_that_came_or_grew_is_missed() {
        let talk = [
            said(true, "a"),
            said(false, "Lo"),
            said(true, "b"),
            said(false, "c"),
        ];
        let missed = |read_to: &Message| first_missed(&talk, read_to).map(|m| m.text.as_str());
        assert_eq!(missed(&said(true, "a")), Some("Lo"));
        // What the reader wrote is not news to them.
        assert_eq!(missed(&said(false, "Lo")), Some("c"));
        // A reply that was still being written.
        assert_eq!(missed(&said(false, "L")), Some("Lo"));
        assert_eq!(missed(&said(false, "c")), None);
        assert_eq!(missed(&said(false, "gone")), None);
    }
}
