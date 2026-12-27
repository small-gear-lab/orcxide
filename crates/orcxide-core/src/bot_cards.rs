// The cards follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/bots/look-around/bot-look-around-off-note.ts
//   src/shared/bots/tools/bot-tool-added-card-view.ts
//   src/renderer/src/components/native-chat/automation-run/NativeChatAutomationSavedRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What stands among the messages of a bot's chats and is no part of the conversation.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = ".cards.json";
/// As many as are kept; the oldest go first.
const MOST: usize = 100;

/// One thing a chat of a bot shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCard {
    #[serde(default)]
    pub id: u64,
    pub at: i64,
    /// The status file of the chat that shows it.
    pub chat: PathBuf,
    pub card: CardKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardKind {
    /// Failed looks turned Look around off.
    LookOff { count: u32 },
    /// Failed tidy-ups turned the tidy-up off.
    TidyOff { count: u32, error: String },
    /// The chat's agent created or edited the automation of this name.
    Automation { name: String, updated: bool },
    /// The chat's bot gave the bot in `bot` this tool.
    Tool { bot: String, name: String },
    /// A kind that a newer orcxide left.
    #[serde(other)]
    Unknown,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Content {
    cards: Vec<ChatCard>,
    next: u64,
}

/// The cards of one bot, in its home.
#[derive(Debug, Clone)]
pub struct ChatCards {
    file: PathBuf,
}

impl ChatCards {
    #[must_use]
    pub fn new(home: &Path) -> Self {
        Self {
            file: home.join(FILE),
        }
    }

    /// # Errors
    ///
    /// When they cannot be read.
    pub fn list(&self) -> io::Result<Vec<ChatCard>> {
        Ok(crate::kept::read::<Content>(&self.file)?.cards)
    }

    /// Keep a card for the chat that reports in `chat`.
    ///
    /// # Errors
    ///
    /// When nothing can be written.
    pub fn add(&self, at: i64, chat: PathBuf, card: CardKind) -> Result<u64, String> {
        crate::kept::change(&self.file, |content: &mut Content| {
            content.next += 1;
            let id = content.next;
            content.cards.push(ChatCard { id, at, chat, card });
            let extra = content.cards.len().saturating_sub(MOST);
            content.cards.drain(..extra);
            Ok(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_cards_are_kept_and_a_later_kind_does_not_break_them() {
        let home = std::env::temp_dir().join(format!("orcxide-cards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let cards = ChatCards::new(&home);
        assert_eq!(cards.list().expect("none"), Vec::new());
        for at in 0..=MOST {
            let at = i64::try_from(at).expect("small");
            cards
                .add(at, PathBuf::from("chat"), CardKind::LookOff { count: 3 })
                .expect("added");
        }
        let kept = cards.list().expect("read");
        assert_eq!(kept.len(), MOST);
        assert_eq!((kept[0].id, kept[0].at), (2, 1));
        let later = r#"{"cards":[{"id":1,"at":1,"chat":"c","card":{"kind":"later","more":1}}]}"#;
        std::fs::write(home.join(FILE), later).expect("written");
        assert_eq!(cards.list().expect("read")[0].card, CardKind::Unknown);
        let _ = std::fs::remove_dir_all(&home);
    }
}
