// Recalling what was sent with the arrow keys follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/native-chat/drafts/native-chat-sent-prompt-history.ts
//   src/renderer/src/components/native-chat/drafts/use-native-chat-composer-recall.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Up in an empty field of a chat brings back what was sent before, and Down goes forward again.

use gpui_kit::*;
use orcxide_core::Message;

use crate::workbench::Workbench;

/// What was recalled: its place among what was sent, and its text. Recall lasts while the field holds that text.
pub(in crate::workbench) type Position = (usize, String);

/// What was sent, the oldest first. One that was sent twice in a row is one.
fn sent(messages: &[Message]) -> Vec<&str> {
    let asked = messages.iter().filter(|m| m.from_user && m.aside.is_none());
    let mut sent: Vec<&str> = asked
        .filter(|m| !crate::google::setup::cards::told_by_a_card(&m.text))
        .map(|m| m.text.trim())
        .filter(|text| !text.is_empty())
        .collect();
    sent.dedup();
    sent
}

/// What a step back or forward makes of the field, and where recall then stands; nothing where the key is the
/// field's own. Recall begins only in an empty field and ends past the newest with an empty one.
fn step(
    sent: &[&str],
    at: Option<&Position>,
    field: &str,
    back: bool,
) -> Option<(Option<Position>, String)> {
    let active = at
        .filter(|(_, text)| text == field)
        .and_then(|(place, text)| {
            (sent.get(*place) == Some(&text.as_str()))
                .then_some(*place)
                .or_else(|| sent.iter().rposition(|one| one == text))
        });
    let next = match active {
        None if back && field.is_empty() => sent.len().checked_sub(1)?,
        None => return None,
        Some(at) if back => at.checked_sub(1)?,
        Some(at) => at + 1,
    };
    Some(sent.get(next).map_or_else(
        || (None, String::new()),
        |&text| (Some((next, text.to_owned())), text.to_owned()),
    ))
}

impl Workbench {
    /// Take Up (`back`) or Down in the field of the chat for what was sent; false when the key moves the cursor.
    pub(in crate::workbench) fn recall(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = self.chat.as_ref() else {
            return false;
        };
        let input = chat.composer.input.read(cx);
        let (field, cursor) = (input.value(), input.cursor());
        // Within a text of several lines the arrows move the cursor, up to its first and last line.
        let beside = if back {
            field.get(..cursor)
        } else {
            field.get(cursor..)
        };
        if beside.is_some_and(|beside| beside.contains('\n')) {
            return false;
        }
        let sent = sent(&chat.messages);
        let Some((at, words)) = step(&sent, chat.composer.recall.as_ref(), &field, back) else {
            return false;
        };
        let input = chat.composer.input.clone();
        if let Some(composer) = self.composer_mut() {
            composer.recall = at;
            composer.offered.clear();
        }
        input.update(cx, |input, cx| {
            input.set_value(words.clone(), window, cx);
            input.set_selected_range(words.len()..words.len(), cx);
        });
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn up_goes_back_from_an_empty_field_and_down_returns_to_it() {
        let sent = ["one", "two"];
        let (at, words) = step(&sent, None, "", true).expect("back");
        assert_eq!(words, "two");
        let (older, words) = step(&sent, at.as_ref(), "two", true).expect("older");
        assert_eq!(words, "one");
        assert_eq!(step(&sent, older.as_ref(), "one", true), None);
        let (newer, _) = step(&sent, older.as_ref(), "one", false).expect("newer");
        let (end, words) = step(&sent, newer.as_ref(), "two", false).expect("past the newest");
        assert_eq!((end, words.as_str()), (None, ""));
        // What was typed or changed is the field's own.
        assert_eq!(step(&sent, None, "draft", true), None);
        assert_eq!(step(&sent, at.as_ref(), "two changed", true), None);
        assert_eq!(step(&sent, None, "", false), None);
    }
}
