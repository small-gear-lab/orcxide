// The cards follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/bots/look-around/bot-look-around-off-note.ts
//   src/shared/bots/tools/bot-tool-added-card-view.ts
//   src/shared/bot-memory-lines.ts
//   src/shared/bots/soul-memory/bot-memory-updated-note.ts
//   src/main/bots/soul-memory/bot-turn-memory-receipt.ts
//   src/shared/bots/create/bot-import-cards.ts
//   src/shared/bots/connectors/bot-connector-offer.ts
//   src/renderer/src/components/native-chat/automation-run/NativeChatAutomationSavedRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What stands among the messages of a bot's chats and is no part of the conversation.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hasher as _};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{memory_facts, read_memory, redact_secrets};

const FILE: &str = ".cards.json";
/// What a card says in place of a value that looks secret.
pub const HIDDEN_VALUE: &str = "value hidden";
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
    /// "Not now" was pressed.
    #[serde(default)]
    pub dismissed: bool,
    /// What the card's action was taken on, once it was: items of a plan, by where they stand in it.
    #[serde(default)]
    pub sent: Option<Vec<usize>>,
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
    /// A turn of the chat changed what its bot remembers: the facts that are new and gone, the topic notes that
    /// changed, and whether anything else in MEMORY.md did.
    Memory {
        added: Vec<String>,
        removed: Vec<String>,
        topics: Vec<String>,
        other: bool,
    },
    /// What the chat's bot would bring over from another app, for its owner to choose from.
    ImportPlan(ImportPlan),
    /// What an import brought over.
    ImportDone(ImportDone),
    /// The chat's bot asks to have `service` connected, for GitHub perhaps for one repository.
    Connector {
        service: String,
        workspace: Option<String>,
    },
    /// A card of the chat's bot's setup of Google, which draws from that bot's run `run`; only the newest copy
    /// of a card acts.
    GoogleSetup {
        run: String,
        card: String,
        copy: u32,
    },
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
            content.cards.push(ChatCard {
                id,
                at,
                chat,
                card,
                dismissed: false,
                sent: None,
            });
            let extra = content.cards.len().saturating_sub(MOST);
            content.cards.drain(..extra);
            Ok(id)
        })
    }

    /// Change the card `id`, where it is still kept.
    ///
    /// # Errors
    ///
    /// When nothing can be written.
    pub fn change(&self, id: u64, change: impl FnOnce(&mut ChatCard)) -> Result<(), String> {
        crate::kept::change(&self.file, |content: &mut Content| {
            if let Some(card) = content.cards.iter_mut().find(|card| card.id == id) {
                change(card);
            }
            Ok(())
        })
    }
}

/// What a bot would bring over from another app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPlan {
    pub app: String,
    pub name: String,
    /// The old bot was imported before.
    #[serde(default)]
    pub again: bool,
    pub items: Vec<PlanItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    /// `comes`, `changed`, `already` or `stays`.
    pub group: String,
    pub what: String,
    pub to: Option<String>,
    pub why: String,
}

impl PlanItem {
    /// Whether the owner chooses if it is brought over.
    #[must_use]
    pub fn comes(&self) -> bool {
        matches!(self.group.as_str(), "comes" | "changed")
    }
}

impl ImportPlan {
    /// What the owner answers who leaves out the items at `left_out`.
    #[must_use]
    pub fn answer(&self, left_out: &[usize]) -> String {
        let items = self.items.iter().enumerate();
        let (dropped, kept): (Vec<_>, Vec<_>) = items
            .filter(|(_, item)| item.comes())
            .partition(|(at, _)| left_out.contains(at));
        if dropped.is_empty() {
            return "Import all of it.".to_owned();
        }
        let these = if kept.len() == 1 { "it" } else { "these" };
        let dropped: Vec<&str> = dropped.iter().map(|(_, i)| i.what.as_str()).collect();
        format!("Import {these}, but leave out: {}.", dropped.join("; "))
    }
}

/// What an import brought over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportDone {
    pub app: String,
    pub name: String,
    pub created: Vec<Created>,
    pub stayed: Vec<String>,
    /// How many automations were made paused.
    pub paused: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    /// `soul`, `memory`, `abilities`, `automations`, `tools` or `other`.
    pub kind: String,
    pub what: String,
    pub detail: Option<String>,
}

/// The memory of a bot as a turn of one of its chats found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySnapshot {
    memory: String,
    /// The topic notes by name, each by a print of what it says.
    topics: BTreeMap<String, u64>,
}

impl MemorySnapshot {
    /// # Errors
    ///
    /// When `MEMORY.md` cannot be read.
    pub fn read(home: &Path) -> io::Result<Self> {
        let entries = std::fs::read_dir(home.join("memory"));
        let topics = entries
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let file = entry.path();
                let note = file.extension().is_some_and(|e| e == "md") && file.is_file();
                let text = note.then(|| std::fs::read(file).ok()).flatten()?;
                let mut print = DefaultHasher::new();
                print.write(&text);
                Some((name, print.finish()))
            })
            .collect();
        let memory = read_memory(home)?;
        Ok(Self { memory, topics })
    }

    /// The card of what changed up to `after`; none when nothing did.
    #[must_use]
    pub fn receipt(&self, after: &Self) -> Option<CardKind> {
        let added = only(&after.memory, &self.memory);
        let removed = only(&self.memory, &after.memory);
        let names = self.topics.keys().chain(after.topics.keys());
        let mut topics: Vec<String> = names
            .filter(|name| self.topics.get(*name) != after.topics.get(*name))
            .map(|name| shown_value(&format!("memory/{name}")))
            .collect();
        topics.sort();
        topics.dedup();
        let other = others(&self.memory) != others(&after.memory);
        let changed = other || !(added.is_empty() && removed.is_empty() && topics.is_empty());
        changed.then_some(CardKind::Memory {
            added,
            removed,
            topics,
            other,
        })
    }
}

/// A value as a card keeps it: what looks secret is not written down.
fn shown_value(value: &str) -> String {
    if redact_secrets(value) != value || value.to_ascii_lowercase().contains("[redacted") {
        HIDDEN_VALUE.to_owned()
    } else {
        value.to_owned()
    }
}

/// A fact's identity: its words, spacing aside.
fn key(words: &str) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The facts that `from` states and `other` does not.
fn only(from: &str, other: &str) -> Vec<String> {
    let there: HashSet<String> = memory_facts(other).iter().map(|f| key(&f.text)).collect();
    let facts = memory_facts(from).into_iter();
    facts
        .filter(|fact| !there.contains(&key(&fact.text)))
        .map(|fact| shown_value(&fact.text))
        .collect()
}

/// The lines that state no fact, blank ones aside.
fn others(memory: &str) -> Vec<&str> {
    let facts: HashSet<usize> = memory_facts(memory).iter().map(|f| f.line).collect();
    memory
        .lines()
        .enumerate()
        .filter(|(at, line)| !facts.contains(at) && !line.trim().is_empty())
        .map(|(_, line)| line.trim())
        .collect()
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

    #[test]
    fn a_turn_is_told_by_the_facts_and_notes_it_changed() {
        let home = std::env::temp_dir().join(format!("orcxide-turn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("memory")).expect("made");
        let write = |name: &str, text: &str| std::fs::write(home.join(name), text).expect("kept");
        write("MEMORY.md", "# Memory\n- Likes tea\n- Old  news\n");
        write("memory/trips.md", "Kyoto\n");
        let before = MemorySnapshot::read(&home).expect("read");
        assert_eq!(before.receipt(&before), None);
        write(
            "MEMORY.md",
            "# Memory\n- 2026-01-02: Likes tea\n- Old news\n",
        );
        let same = MemorySnapshot::read(&home).expect("read");
        assert_eq!(
            before.receipt(&same),
            None,
            "a date and spacing are no change"
        );
        write(
            "MEMORY.md",
            "# Notes\n- Likes tea\n- password: hunter2hunter2\n",
        );
        write("memory/trips.md", "Nara\n");
        let after = MemorySnapshot::read(&home).expect("read");
        assert_eq!(
            before.receipt(&after),
            Some(CardKind::Memory {
                added: vec![HIDDEN_VALUE.to_owned()],
                removed: vec!["Old  news".to_owned()],
                topics: vec!["memory/trips.md".to_owned()],
                other: true,
            })
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_answer_to_a_plan_names_what_is_left_out() {
        let item = |group: &str, what: &str| PlanItem {
            group: group.to_owned(),
            what: what.to_owned(),
            to: None,
            why: "so".to_owned(),
        };
        let plan = ImportPlan {
            app: "OpenClaw".to_owned(),
            name: "Molty".to_owned(),
            again: false,
            items: vec![
                item("comes", "Soul"),
                item("changed", "Brief"),
                item("stays", "Discord"),
                item("comes", "Notes"),
            ],
        };
        assert_eq!(plan.answer(&[]), "Import all of it.");
        assert_eq!(plan.answer(&[1]), "Import these, but leave out: Brief.");
        assert_eq!(
            plan.answer(&[1, 3]),
            "Import it, but leave out: Brief; Notes."
        );
    }
}
