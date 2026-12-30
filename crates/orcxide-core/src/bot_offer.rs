// A new bot that a bot proposes follows Orca (https://github.com/stablyai/orca), commit 51bdb5677:
//   src/shared/bots/create/bot-proposal.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot proposes in its chat and its owner accepts or not: a new bot. Nothing is made until the owner says so.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = ".offers.json";
/// The offers that are kept, the newest.
const MOST: usize = 50;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BotOffer {
    pub id: u64,
    pub at: i64,
    /// The file the chat that offered reports in.
    pub chat: Option<PathBuf>,
    pub name: String,
    pub purpose: String,
    pub agent: String,
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub template: Option<String>,
    pub watches: String,
    pub does: String,
    pub reports: String,
    /// The folder of the bot made from it.
    pub created: Option<String>,
    /// The proposer named the agent; else it is its own.
    pub asked: bool,
    /// The workspaces the new bot is to take over.
    pub worktrees: Vec<OfferedWorktree>,
    /// How many of them it took over when it was made.
    pub took: usize,
}

/// As many workspaces as one proposal hands over.
pub const HANDED_WORKSPACES_MAX: usize = 20;

/// A workspace that a proposal hands to the new bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferedWorktree {
    pub path: PathBuf,
    pub name: String,
}

impl BotOffer {
    /// Check the texts that a card shows.
    ///
    /// # Errors
    ///
    /// Which text is missing or too long.
    pub fn check(&self) -> Result<(), String> {
        let text = |name: &str, value: &str, least: usize, most: usize| {
            let long = value.trim().chars().count();
            if long < least || long > most {
                return Err(format!("--{name}: {least} to {most} characters"));
            }
            Ok(())
        };
        text("purpose", &self.purpose, 1, 1000)?;
        text("watches", &self.watches, 0, 300)?;
        text("does", &self.does, 0, 500)?;
        text("reports", &self.reports, 0, 200)
    }

    /// The `SOUL.md` that the bot begins with.
    #[must_use]
    pub fn soul(&self, name: &str) -> String {
        let mut soul = format!("# {name}\n\n{}\n", self.purpose.trim());
        let work: Vec<String> = [
            ("Watches", &self.watches),
            ("Does", &self.does),
            ("Reports", &self.reports),
        ]
        .into_iter()
        .filter(|(_, text)| !text.trim().is_empty())
        .map(|(label, text)| format!("- {label}: {}", text.trim()))
        .collect();
        if !work.is_empty() {
            let _ = write!(soul, "\n## How I work\n\n{}\n", work.join("\n"));
        }
        soul.push_str(
            "\n## Never\n\n- Change anything (comments, labels, pull requests, posts anywhere but here) until my \
             owner says I can. I start by reading and reporting only.\n",
        );
        soul
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Content {
    offers: Vec<BotOffer>,
    next: u64,
}

/// The offers of one bot, in its home.
#[derive(Debug, Clone)]
pub struct BotOffers {
    file: PathBuf,
}

impl BotOffers {
    #[must_use]
    pub fn new(home: &Path) -> Self {
        Self {
            file: home.join(FILE),
        }
    }

    /// # Errors
    ///
    /// When they cannot be read.
    pub fn list(&self) -> Result<Vec<BotOffer>, String> {
        let content: Content = crate::kept::read(&self.file).map_err(|error| error.to_string())?;
        Ok(content.offers)
    }

    /// # Errors
    ///
    /// When a text is not as it has to be, or nothing can be written.
    pub fn add(&self, offer: BotOffer) -> Result<u64, String> {
        offer.check()?;
        crate::kept::change(&self.file, |content: &mut Content| {
            content.next += 1;
            let id = content.next;
            content.offers.push(BotOffer { id, ..offer });
            let excess = content.offers.len().saturating_sub(MOST);
            content.offers.drain(..excess);
            Ok(id)
        })
    }

    /// Record the bot made from the offer.
    ///
    /// # Errors
    ///
    /// When there is no such offer, or nothing can be written.
    pub fn made(&self, id: u64, folder: &str, took: usize) -> Result<(), String> {
        crate::kept::change(&self.file, |content: &mut Content| {
            let offer = content.offers.iter_mut().find(|offer| offer.id == id);
            let offer = offer.ok_or_else(|| crate::words::said("there is no such offer", &[]))?;
            offer.created = Some(folder.to_owned());
            offer.took = took;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{BotOffer, BotOffers};

    #[test]
    fn an_offer_is_checked_kept_and_gives_the_soul() {
        let home = std::env::temp_dir().join(format!("orcxide-offer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("directory");
        let offers = BotOffers::new(&home);
        assert!(offers.add(BotOffer::default()).is_err(), "no purpose");
        let offer = BotOffer {
            name: "nit".to_owned(),
            purpose: "Reviews pull requests.".to_owned(),
            watches: "o/r".to_owned(),
            ..BotOffer::default()
        };
        let id = offers.add(offer).expect("added");
        offers.made(id, "nit", 0).expect("made");
        let kept = offers.list().expect("read").remove(0);
        assert_eq!(kept.created.as_deref(), Some("nit"));
        let soul = kept.soul("nit");
        assert!(
            soul.starts_with(
                "# nit\n\nReviews pull requests.\n\n## How I work\n\n- Watches: o/r\n"
            )
        );
        assert!(soul.contains("## Never"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
