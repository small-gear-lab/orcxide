//! Telling an owner once that how bots work is theirs to change: a card for who already used workers or items when
//! the choices came, else a sentence from the bot at the first of each.
//!
//! Ported from Orca (`src/shared/bots/settings/bot-work-intro.ts`, `bot-work-choice-texts.ts` and
//! `src/main/runtime/rpc/methods/bots/work-intro.ts` at commit ff0a65441).
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use orcxide_core::Bots;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Topic {
    CodeWork,
    Questions,
}

impl Topic {
    const ALL: [Self; 2] = [Self::CodeWork, Self::Questions];

    const fn words(self) -> &'static str {
        match self {
            Self::CodeWork => {
                "I started a worker agent for this, so you can keep chatting with me. If you would rather have me do \
                 the work myself, you can change that in Settings → Bots."
            }
            Self::Questions => {
                "I also added this question to Needs you, so it does not get lost. You can turn that off in \
                 Settings → Bots."
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intro {
    /// The card is owed.
    pub card: bool,
    /// What was told, or chosen by the owner themselves.
    pub told: Vec<Topic>,
}

/// The topics the owner already chose themselves.
fn chosen(bots: &Bots) -> Vec<Topic> {
    let (defaults, bots) = (bots.work_choices(), bots.list());
    Topic::ALL
        .into_iter()
        .filter(|topic| match topic {
            Topic::CodeWork => {
                !defaults.use_workers || bots.iter().any(|b| b.settings.work.use_workers.is_some())
            }
            Topic::Questions => {
                !defaults.track_tasks || bots.iter().any(|b| b.settings.work.track_tasks.is_some())
            }
        })
        .collect()
}

fn keep(file: &Path, intro: &Intro) -> bool {
    serde_json::to_string(intro).is_ok_and(|text| std::fs::write(file, text).is_ok())
}

/// What was decided of the intro, deciding it the first time: the card for an owner whose bot already used a worker
/// or an item, and none for who has chosen. `None` when it cannot be read now.
pub fn decide(bots: &Bots, used_workers: impl FnOnce() -> bool) -> Option<Intro> {
    let file = bots.work_intro_file();
    let saved: Option<Intro> = match std::fs::read_to_string(&file) {
        Ok(text) => Some(serde_json::from_str(&text).ok()?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let chosen = chosen(bots);
    let next = match &saved {
        Some(saved) if chosen.iter().all(|topic| saved.told.contains(topic)) => {
            return Some(saved.clone());
        }
        Some(saved) => {
            let mut told = saved.told.clone();
            told.extend(chosen.iter().filter(|topic| !saved.told.contains(topic)));
            Intro { card: false, told }
        }
        None => {
            let used = chosen.is_empty()
                && !bots.list().is_empty()
                && (!bots.items().list().ok()?.is_empty() || used_workers());
            Intro {
                card: used,
                told: chosen,
            }
        }
    };
    // With nothing to decide yet, a later look may find a use: a first use is told by the bot itself.
    keep(&file, &next).then_some(next)
}

/// The card was answered: nothing more is said of either.
pub fn dismiss(bots: &Bots) {
    keep(
        &bots.work_intro_file(),
        &Intro {
            card: false,
            told: Topic::ALL.to_vec(),
        },
    );
}

/// What the bot in `folder` is to say once of `topic`, in the chat that reports in `status`: only in a turn of the
/// owner, one sentence in a turn.
pub fn tip(bots: &Bots, folder: &str, status: &Path, topic: Topic) -> Option<String> {
    let intro = decide(bots, || false)?;
    if intro.card || intro.told.contains(&topic) {
        return None;
    }
    let work = bots
        .get(folder)
        .ok()?
        .settings
        .work
        .over(bots.work_choices());
    let way = match topic {
        Topic::CodeWork => work.use_workers,
        Topic::Questions => work.track_tasks,
    };
    if !way || !crate::turns::take_sentence(status) {
        return None;
    }
    let mut told = intro.told;
    told.push(topic);
    keep(&bots.work_intro_file(), &Intro { card: false, told }).then(|| {
        format!(
            "Say this once in your answer to your owner, in their language: \"{}\"",
            topic.words()
        )
    })
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotSettings, Bots};

    use super::{Topic, decide, dismiss, tip};
    use crate::turns::{mark_typed, open_turn};

    #[test]
    fn a_bot_says_it_once_in_a_turn_of_the_owner() {
        let root = std::env::temp_dir().join(format!("orcxide-intro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let bot = bots
            .create(
                "Rex",
                BotSettings {
                    agent: "claude".to_owned(),
                    model: None,
                    effort: None,
                    work: orcxide_core::OwnWork::default(),
                    directory: None,
                    permissions: None,
                    project: None,
                    paused: false,
                    muted: false,
                    notifications: orcxide_core::BotNotifications::default(),
                    secret_grants: Vec::new(),
                    items_stale: None,
                },
            )
            .expect("a bot");
        let status = root.join("one.status");
        open_turn(&status);
        assert_eq!(tip(&bots, &bot.folder, &status, Topic::CodeWork), None);
        mark_typed(&status);
        open_turn(&status);
        let said = tip(&bots, &bot.folder, &status, Topic::CodeWork).expect("said");
        assert!(said.contains("I started a worker agent"), "{said}");
        // One sentence in an answer.
        assert_eq!(tip(&bots, &bot.folder, &status, Topic::Questions), None);
        mark_typed(&status);
        open_turn(&status);
        assert_eq!(tip(&bots, &bot.folder, &status, Topic::CodeWork), None);
        assert!(tip(&bots, &bot.folder, &status, Topic::Questions).is_some());
        dismiss(&bots);
        assert_eq!(decide(&bots, || true).expect("read").told.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
