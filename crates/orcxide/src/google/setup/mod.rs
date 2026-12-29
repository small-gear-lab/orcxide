// A bot's setup of Google, ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/google/google-setup-run.ts
//   src/shared/google/google-console-setup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One bot's setup of Google on this computer: which path, where each step stands and who did it, the account, and the
//! owner's answers to its cards. The bot moves it with `bot google-setup`; the cards draw from it.

pub mod blocker;
pub mod cards;
pub mod console;
pub mod key;
pub mod runs;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Host;
use super::scopes::Choice;
#[cfg(test)]
use super::scopes::Service;

/// Longest note or error that is kept.
pub const NOTE_MAX: usize = 500;

/// The steps, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    /// Which Google account, and whether it is of work or personal.
    Account,
    Project,
    Apis,
    /// The sign-in screen, which holds the policy box.
    Branding,
    /// A personal app's home page, privacy link and domain, so that it can be published.
    Links,
    Publish,
    /// The Desktop client and its key file.
    Client,
    /// The owner's own sign-in with the new app.
    Connect,
}

impl Step {
    pub const ALL: [Self; 8] = [
        Self::Account,
        Self::Project,
        Self::Apis,
        Self::Branding,
        Self::Links,
        Self::Publish,
        Self::Client,
        Self::Connect,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Project => "project",
            Self::Apis => "apis",
            Self::Branding => "branding",
            Self::Links => "links",
            Self::Publish => "publish",
            Self::Client => "client",
            Self::Connect => "connect",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|step| step.name() == name)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    #[default]
    Pending,
    Active,
    /// Waiting on the person: a box only they may tick, or a step handed to them.
    NeedsUser,
    Done,
    Failed,
    Skipped,
}

impl Status {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::NeedsUser => "needs-user",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    pub const fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Skipped)
    }
}

/// Who did a step, or asks for a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    Bot,
    User,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepState {
    pub status: Status,
    pub by: Option<By>,
    /// In milliseconds since 1970.
    pub at: i64,
    /// What the person needs to do, or what went wrong, in the bot's words.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// The bot clicks through Google Cloud.
    DoItForMe,
    /// The person clicks in orcxide's browser; the bot only reads the page.
    GuideHere,
    /// The person's own browser, one step card at a time.
    GuideBrowser,
    /// From an owner's start until the path card is answered; the person clicks.
    #[default]
    Unchosen,
}

impl Mode {
    pub const CHOICES: [Self; 3] = [Self::DoItForMe, Self::GuideHere, Self::GuideBrowser];

    pub const fn name(self) -> &'static str {
        match self {
            Self::DoItForMe => "do-it-for-me",
            Self::GuideHere => "guide-here",
            Self::GuideBrowser => "guide-browser",
            Self::Unchosen => "unchosen",
        }
    }

    pub fn chosen(name: &str) -> Option<Self> {
        Self::CHOICES.into_iter().find(|mode| mode.name() == name)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    #[default]
    Running,
    Done,
    Failed,
    Cancelled,
}

impl RunState {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Work,
    Personal,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::Personal => "personal",
        }
    }
}

/// The cards an owner answers, recorded as `google-setup/<card>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Asked {
    Path,
    Account,
    Kind,
    Services,
    Step,
}

impl Asked {
    pub const ALL: [Self; 5] = [
        Self::Path,
        Self::Account,
        Self::Kind,
        Self::Services,
        Self::Step,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Account => "account",
            Self::Kind => "kind",
            Self::Services => "services",
            Self::Step => "step",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|card| card.name() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub values: Vec<String>,
    pub at: i64,
    /// Typed in the chat and recorded by the bot, not clicked on the card.
    #[serde(default)]
    pub typed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMissed {
    pub at: i64,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub id: String,
    /// The folder of the bot.
    pub bot: String,
    pub state: RunState,
    pub mode: Mode,
    /// "Let me do this one": the person does this step, whatever the mode.
    pub person_step: Option<Step>,
    pub steps: BTreeMap<Step, StepState>,
    pub account: Option<String>,
    /// The accounts signed in on the setup page, as the bot read them.
    pub accounts: Vec<String>,
    pub kind: Option<Kind>,
    pub services: Option<Vec<Choice>>,
    pub project_id: Option<String>,
    /// Started over an app that was on this computer: only a key saved after the start is this setup's.
    pub new_app: bool,
    /// The browser tab the setup runs in.
    pub browser_page_id: Option<String>,
    pub answers: BTreeMap<Asked, Answer>,
    pub last_error: Option<String>,
    /// The key was seen not to arrive; the owner's card then offers to make another or import one.
    pub key_missed: Option<KeyMissed>,
    /// The newest copy written of each card, so that only it acts.
    pub card_copies: BTreeMap<String, u32>,
    /// The chat that each card was written to.
    pub card_chats: BTreeMap<String, std::path::PathBuf>,
    pub started_at: i64,
    pub updated_at: i64,
    /// Raised on every change.
    pub revision: u64,
}

impl Run {
    pub fn running(&self) -> bool {
        self.state == RunState::Running
    }

    pub fn status(&self, step: Step) -> Status {
        self.steps.get(&step).map_or(Status::Pending, |s| s.status)
    }

    /// The first step that is neither done nor skipped.
    pub fn current(&self) -> Option<Step> {
        Step::ALL.into_iter().find(|&s| !self.status(s).finished())
    }

    /// Whether the person, not the bot, does this step.
    pub fn person_does(&self, step: Step) -> bool {
        self.mode != Mode::DoItForMe || self.person_step == Some(step)
    }

    /// Whether the step waits on the person: handed to them, or theirs and under way.
    pub fn persons_turn(&self, step: Step) -> bool {
        let status = self.status(step);
        status == Status::NeedsUser || status == Status::Active && self.person_does(step)
    }

    /// Whether a key could still arrive: the client is not made yet.
    pub fn awaits_key(&self) -> bool {
        self.running() && !self.status(Step::Client).finished()
    }

    /// Whether the owner's turn is picking a path, so that the path card is the waiting one.
    pub fn awaits_path(&self) -> bool {
        self.awaits_key()
            && self.key_missed.is_none()
            && !self.answers.contains_key(&Asked::Path)
            && self.mode != Mode::DoItForMe
            && !Step::ALL
                .into_iter()
                .any(|step| step != Step::Connect && self.persons_turn(step))
    }
}

impl Host {
    /// The app and accounts of this computer, as a setup reads them.
    pub fn setup_view(&self) -> Result<blocker::View, String> {
        Ok(blocker::View {
            client: self.store.client()?,
            accounts: self.store.accounts()?,
            client_gone: false,
        })
    }

    /// Whether Google no longer knows the saved app: an exchange of a made-up code fails as `invalid_grant` for a live
    /// client and `invalid_client` for one that was removed. Nobody is signed in by it.
    pub fn client_gone(&self) -> bool {
        let Ok(Some(client)) = self.store.client() else {
            return false;
        };
        let asked = self.post_form(
            &self.ends.token,
            &[
                ("grant_type", "authorization_code"),
                ("code", "orcxide-key-check"),
                ("redirect_uri", "http://127.0.0.1"),
                ("client_id", &client.id),
                ("client_secret", &client.secret),
            ],
        );
        asked.is_ok_and(|(_, body)| {
            matches!(
                body["error"].as_str(),
                Some("invalid_client" | "deleted_client" | "disabled_client")
            )
        })
    }

    /// The same view after Google was asked again about each account and the app; what was kept stands where Google
    /// cannot be reached.
    pub fn checked_setup_view(&self) -> Result<blocker::View, String> {
        for account in self.store.accounts()? {
            if account.ended.is_none() {
                let _ = self.recheck(&account.email);
            }
        }
        let mut view = self.setup_view()?;
        view.client_gone = self.client_gone();
        Ok(view)
    }
}
