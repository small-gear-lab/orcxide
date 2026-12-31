// The fields of a group chat and of an item follow Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/bots/groups/BotGroupChat.tsx
//   src/renderer/src/components/bots/items/comments/BotItemCommentBox.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The fields in which a group is written to and an item is commented on: of several lines, sent by Enter, with what
//! is written kept until it is sent, and in a group with the names of its bots offered at an "@".

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use crate::i18n::tr;

/// A field of up to eight lines that Enter sends; Shift+Enter breaks the line.
pub(super) fn bot_field(
    placeholder: &str,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Entity<TextareaState> {
    let placeholder = placeholder.to_owned();
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder(placeholder)
            .auto_grow(1, 8)
            .submit_on_enter(true)
    })
}

impl Workbench {
    /// The field of a group or of an item that the keys go to.
    pub(super) fn focused_bot_field(
        &self,
        window: &Window,
        cx: &App,
    ) -> Option<Entity<TextareaState>> {
        let item = self.page_here().map(|(_, page)| &page.item_input);
        let rooms = std::iter::once(&self.bots.room).chain(self.bots.popped.values());
        let mut fields = item
            .into_iter()
            .chain(rooms.filter_map(|r| r.input.as_ref()));
        fields
            .find(|field| field.read(cx).focus_handle(cx).is_focused(window))
            .cloned()
    }
}

/// The microphone beside such a field, where voice dictation is on.
pub(super) fn mic_button(
    id: &'static str,
    field: &Entity<TextareaState>,
    listening: Option<bool>,
    cx: &Context<Workbench>,
) -> Option<Button> {
    let listening = listening?;
    let label = if listening {
        "Stop dictation"
    } else {
        "Start voice input"
    };
    let field = field.clone();
    Some(
        Button::new(id)
            .debug_selector(move || id.to_owned())
            .icon(IconName::Mic)
            .ghost()
            .small()
            .selected(listening)
            .tooltip(tr(label))
            .on_click(cx.listener(move |this, _, window, cx| {
                field.update(cx, |field, cx| field.focus(window, cx));
                this.click_dictation(window, cx);
            })),
    )
}

/// Whether the event of a field asks to send what it holds.
pub(super) const fn sends(event: &InputEvent) -> bool {
    matches!(event, InputEvent::PressEnter { shift: false, .. })
}

/// The "@" that is being written before `cursor`, with where it begins: at the start or after a space.
pub(super) fn mention_at(value: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = value.get(..cursor)?;
    let at = before.rfind('@')?;
    let starts = before[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    let query = &before[at + 1..];
    (starts && !query.contains('\n') && query.chars().count() <= 64).then_some((at, query))
}

/// The names among `names` that begin as `query` does, or have a word that does.
pub(super) fn offered<'a>(names: &[&'a str], query: &str) -> Vec<&'a str> {
    let query = query.to_lowercase();
    let fits = |name: &str| {
        let name = name.to_lowercase();
        name.starts_with(&query) || name.split_whitespace().any(|w| w.starts_with(&query))
    };
    // A name that is written whole is not offered again, so that Enter sends.
    let whole = names.iter().any(|name| name.to_lowercase() == query);
    if whole {
        return Vec::new();
    }
    names.iter().copied().filter(|name| fits(name)).collect()
}

/// What was written under each key and not sent.
#[derive(Debug, Default)]
pub(super) struct Drafts {
    file: Option<PathBuf>,
    kept: BTreeMap<String, String>,
}

impl Drafts {
    /// The drafts as `file` has them.
    pub(super) fn read(&mut self, file: PathBuf) {
        if self.file.as_ref() == Some(&file) {
            return;
        }
        let read = std::fs::read_to_string(&file).ok();
        self.kept = read
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        self.file = Some(file);
    }

    pub(super) fn get(&self, key: &str) -> &str {
        self.kept.get(key).map_or("", String::as_str)
    }

    /// Keep `text` under `key`; nothing written is forgotten.
    pub(super) fn keep(&mut self, key: &str, text: &str) {
        let changed = if text.trim().is_empty() {
            self.kept.remove(key).is_some()
        } else {
            self.kept.insert(key.to_owned(), text.to_owned()).as_deref() != Some(text)
        };
        let Some(file) = self.file.as_ref().filter(|_| changed) else {
            return;
        };
        let written = serde_json::to_string(&self.kept)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(file, text));
        if let Err(error) = written {
            eprintln!("orcxide: {}: {error}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Drafts, mention_at, offered};

    #[test]
    fn a_name_is_offered_at_an_at_sign_until_it_is_written_whole() {
        assert_eq!(mention_at("ask @Sc", 7), Some((4, "Sc")));
        assert_eq!(mention_at("@", 1), Some((0, "")));
        assert_eq!(mention_at("a@b.com", 7), None);
        let names = ["Scout", "Release Bot"];
        assert_eq!(offered(&names, "sc"), ["Scout"]);
        assert_eq!(offered(&names, "bot"), ["Release Bot"]);
        assert_eq!(offered(&names, ""), names);
        assert_eq!(offered(&names, "scout"), [] as [&str; 0]);
        assert_eq!(offered(&names, "scout, look"), [] as [&str; 0]);
    }

    #[test]
    fn a_draft_is_kept_until_it_is_empty() {
        let file = std::env::temp_dir().join(format!("orcxide-drafts-{}", std::process::id()));
        let mut drafts = Drafts::default();
        drafts.read(file.clone());
        drafts.keep("item:1", "half a thought");
        let mut again = Drafts::default();
        again.read(file.clone());
        assert_eq!(again.get("item:1"), "half a thought");
        again.keep("item:1", " ");
        let mut after = Drafts::default();
        after.read(file.clone());
        assert_eq!(after.get("item:1"), "");
        let _ = std::fs::remove_file(file);
    }
}
