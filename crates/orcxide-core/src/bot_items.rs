// The items of a bot follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/bots/bot-items.ts (the statuses, the limits)
//   src/main/bots/bot-items-store.ts (the status machine)
//   src/main/bots/bot-items-mail-text.ts (what a bot is told of its owner's answer)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot is doing for its owner and what it needs from them. One list for all bots, so that a number names one
//! item. It is written by the bot through the command line and by the window for the owner, each under a lock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::composer::is_image;

/// Longer text is refused, so that details go in a file the item links.
const TITLE: usize = 200;
const DESCRIPTION: usize = 20_000;
const DONE_MEANS: usize = 2_000;
const TEXT: usize = 8_000;
const WAIT: usize = 200;
/// The most files one comment holds: images and others each, and the size of one, as Orca has them.
const IMAGES: usize = 20;
const FILES: usize = 10;
const FILE_BYTES: u64 = 50 * 1024 * 1024;

/// An open item that nobody touched for this many days, with no open work, is stale; unless the bot says otherwise.
pub const STALE_DAYS: u32 = 5;
/// What the settings of a bot offer for that, and 0 for never.
pub const STALE_CHOICES: [u32; 5] = [3, 5, 7, 14, 0];
const DAY: i64 = 24 * 3600;
/// The furthest a snooze reaches, so that a slip cannot hide an item for years.
const SNOOZE_MAX: i64 = 366 * DAY;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ItemStatus {
    #[default]
    Planned,
    InProgress,
    /// It waits on something outside the bot and its owner.
    Waiting,
    /// It waits on the owner.
    NeedsYou,
    Done,
    Canceled,
}

impl ItemStatus {
    const ALL: [Self; 6] = [
        Self::Planned,
        Self::InProgress,
        Self::Waiting,
        Self::NeedsYou,
        Self::Done,
        Self::Canceled,
    ];

    /// As the command line names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::InProgress => "in-progress",
            Self::Waiting => "waiting",
            Self::NeedsYou => "needs-you",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name() == name)
    }

    #[must_use]
    pub const fn open(self) -> bool {
        !matches!(self, Self::Done | Self::Canceled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemReply {
    pub label: String,
    pub detail: Option<String>,
}

/// One decision that is asked of the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemQuestion {
    pub prompt: String,
    pub options: Vec<ItemReply>,
    /// Which option the bot would take.
    pub recommended: Option<usize>,
    /// Several options may be picked.
    pub multi: bool,
    pub answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemEvent {
    pub at: i64,
    /// The owner, else the bot.
    pub owner: bool,
    /// A comment, or what was done in words.
    pub text: String,
    /// What a comment holds besides its words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub number: u64,
    /// The folder of the bot it is of.
    pub bot: String,
    pub title: String,
    pub description: String,
    pub done_means: String,
    pub status: ItemStatus,
    /// What it waits on.
    pub wait: String,
    /// It waits because a usage limit stopped its workers, and goes back by itself.
    #[serde(default)]
    pub limit_wait: bool,
    /// Those of the last time the owner was asked.
    pub questions: Vec<ItemQuestion>,
    pub links: Vec<String>,
    pub events: Vec<ItemEvent>,
    /// The file the chat that wrote last reports in, which tells it apart from the others.
    pub chat: Option<PathBuf>,
    /// The conversation it was made in for another bot or chat, until a chat of it writes.
    #[serde(default)]
    pub session: Option<String>,
    /// The bot that made it for another, and the file its chat reports in.
    #[serde(default)]
    pub made_by: Option<(String, Option<PathBuf>)>,
    /// What the owner said that has not reached the bot yet.
    pub owed: Vec<String>,
    pub updated: i64,
    /// The owner hid it until then; its status stays.
    pub snoozed_until: Option<i64>,
    /// The owner acts on it rather than the bot, which still holds it.
    #[serde(default)]
    pub assigned_owner: bool,
    /// How often it was written again after it was made.
    #[serde(default)]
    pub changes: u64,
}

impl Item {
    /// What `--expected-version` names: 1 until it is changed.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.changes + 1
    }

    /// Whether it has waited three days and its bot was not asked about this wait.
    // As `bot-item-waiting-check-back.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
    // Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    #[must_use]
    pub fn check_back_due(&self, now: i64) -> bool {
        if self.status != ItemStatus::Waiting
            || self.limit_wait
            || self.snoozed(now)
            || self.assigned_owner
        {
            return false;
        }
        let Some(since) = self.events.iter().rposition(|e| e.text.starts_with("→ ")) else {
            return false;
        };
        now - self.events[since].at >= CHECK_BACK_AFTER
            && !self.events[since..]
                .iter()
                .any(|e| e.text.starts_with(CHECKED_BACK))
    }

    /// Whether the owner hid it until a time that has not come.
    #[must_use]
    pub fn snoozed(&self, now: i64) -> bool {
        self.status.open() && self.snoozed_until.is_some_and(|until| until > now)
    }

    /// When it was last touched: what was done with it last, or when it came back from a snooze.
    #[must_use]
    pub fn touched(&self, now: i64) -> i64 {
        let woke = self.snoozed_until.filter(|&until| until <= now);
        self.updated.max(woke.unwrap_or(self.updated))
    }

    /// Whether it was left alone for `days`; never without them. What needs the owner and what is snoozed never is;
    /// whether work is still open for it is for the caller to see.
    #[must_use]
    pub fn stale(&self, now: i64, days: Option<u32>) -> bool {
        days.is_some_and(|days| {
            self.status.open()
                && self.status != ItemStatus::NeedsYou
                && !self.snoozed(now)
                && now - self.touched(now) >= i64::from(days) * DAY
        })
    }

    /// The questions that still wait for an answer.
    pub fn asked(&self) -> impl Iterator<Item = (usize, &ItemQuestion)> {
        let waiting = self.status == ItemStatus::NeedsYou;
        self.questions
            .iter()
            .enumerate()
            .filter(move |(_, q)| waiting && q.answer.is_none())
    }

    /// When someone but the owner last did something to it; 0 when never.
    #[must_use]
    pub fn others_last(&self) -> i64 {
        let others = self.events.iter().filter(|e| !e.owner);
        others.map(|e| e.at).max().unwrap_or_default()
    }

    /// Whether anyone but the owner did something to it after `seen`.
    #[must_use]
    pub fn changed_by_others_since(&self, seen: i64) -> bool {
        self.events.iter().any(|e| !e.owner && e.at > seen)
    }

    fn note(&mut self, at: i64, owner: bool, text: impl Into<String>) {
        self.events.push(ItemEvent {
            at,
            owner,
            text: text.into(),
            files: Vec::new(),
        });
        self.updated = at;
    }
}

/// What a bot changes of an item; what is not given stays.
#[derive(Debug, Clone, Default)]
pub struct ItemChange {
    pub title: Option<String>,
    pub description: Option<String>,
    pub done_means: Option<String>,
    pub status: Option<ItemStatus>,
    pub wait: Option<String>,
    pub reason: Option<String>,
    pub comment: Option<String>,
    pub questions: Vec<ItemQuestion>,
    pub links: Vec<String>,
}

fn within(what: &str, text: &str, most: usize) -> Result<(), String> {
    if text.chars().count() > most {
        return Err(crate::words::said(
            "{} is at most {} characters",
            &[what, &most.to_string()],
        ));
    }
    Ok(())
}

impl ItemChange {
    const fn fields(&self) -> bool {
        self.title.is_some() || self.description.is_some() || self.done_means.is_some()
    }

    fn check(&self) -> Result<(), String> {
        let title = self.title.as_deref();
        if title.is_some_and(|title| title.trim().is_empty()) {
            return Err(crate::words::said("an item has a title", &[]));
        }
        within("the title", title.unwrap_or_default(), TITLE)?;
        let text = |text: &Option<String>| text.clone().unwrap_or_default();
        within("the description", &text(&self.description), DESCRIPTION)?;
        within("done-means", &text(&self.done_means), DONE_MEANS)?;
        within("what it waits on", &text(&self.wait), WAIT)?;
        within("a comment", &text(&self.comment), TEXT)?;
        within("a reason", &text(&self.reason), TEXT)?;
        if !self.questions.is_empty() && self.status != Some(ItemStatus::NeedsYou) {
            return Err("--ask goes with --status needs-you".to_owned());
        }
        for question in &self.questions {
            if question.prompt.trim().is_empty() {
                return Err("--ask needs its question".to_owned());
            }
            within("a question", &question.prompt, TITLE)?;
        }
        Ok(())
    }

    fn apply(self, item: &mut Item, at: i64) -> Result<(), String> {
        self.check()?;
        let reopened = !item.status.open()
            && self.status.is_some_and(ItemStatus::open)
            && self.reason.is_none();
        if !item.status.open() && (self.fields() || self.status.is_some()) && !reopened {
            return Err(format!(
                "item {} is closed: reopen it with --status planned or in-progress",
                item.number
            ));
        }
        match self.status {
            Some(ItemStatus::Waiting) if self.wait.as_deref().unwrap_or(&item.wait).is_empty() => {
                return Err("--status waiting needs --note '<what it waits on>'".to_owned());
            }
            Some(ItemStatus::Canceled) if self.reason.is_none() => {
                return Err("canceling needs --reason".to_owned());
            }
            _ => {}
        }
        if let Some(title) = self.title {
            title.trim().clone_into(&mut item.title);
        }
        if let Some(description) = self.description {
            item.description = description;
        }
        if let Some(done_means) = self.done_means {
            item.done_means = done_means;
        }
        if let Some(status) = self.status {
            if status != item.status {
                item.note(at, false, format!("→ {}", status.name()));
            }
            // A new set of questions replaces any earlier ones.
            if status != ItemStatus::NeedsYou || !self.questions.is_empty() {
                item.questions = self.questions;
            }
            item.status = status;
            // What asks the owner is not to stay hidden.
            if status == ItemStatus::NeedsYou || !status.open() {
                item.snoozed_until = None;
            }
        }
        if let Some(wait) = self.wait {
            item.wait = wait;
        }
        if item.status != ItemStatus::Waiting {
            item.wait.clear();
        }
        for text in [self.reason, self.comment].into_iter().flatten() {
            item.note(at, false, text);
        }
        for link in self.links {
            if !item.links.contains(&link) {
                item.links.push(link);
            }
        }
        item.updated = at;
        Ok(())
    }
}

/// What the owner answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemAnswer {
    /// A quick reply to the question with that place.
    Pick(usize, String),
    /// Their own words, which close what was still asked.
    Words(String),
}

/// What the bot is told of an answer.
fn told(item: &Item, said: &str, answered: bool) -> String {
    let did = if answered {
        "Your owner answered your question, and the item is In progress again: carry on with that answer."
    } else {
        "Your owner commented on the item."
    };
    format!(
        "Item #{} \"{}\": {said} [orcxide: {did}]",
        item.number, item.title
    )
}

/// How long an item waits, with nothing set to wake its bot, before the bot is asked about it once.
const CHECK_BACK_AFTER: i64 = 3 * 24 * 60 * 60;
/// How the event of that asking starts.
const CHECKED_BACK: &str = "Waited 3 days";

/// Why a stale item is canceled.
#[must_use]
pub fn stale_reason(days: u32) -> String {
    format!("No activity for {days} days.")
}

/// The words with the files as the agents read them, `@path`.
fn with_references(words: &str, files: &[PathBuf]) -> String {
    let mut said = words.to_owned();
    for file in files {
        let path = file.display().to_string();
        let reference = if path.contains(char::is_whitespace) {
            format!("@\"{path}\"")
        } else {
            format!("@{path}")
        };
        if !said.is_empty() {
            said.push(' ');
        }
        said.push_str(&reference);
    }
    said
}

/// The pull request or issue a link names, as `owner/repo` and its number.
fn numbered<'a>(link: &'a str, prefix: &str, path: &str) -> Option<(&'a str, u64)> {
    let link = link.trim();
    let digits = |n: &str| n.parse::<u64>().ok().filter(|&n| n > 0);
    let named = |repo: &str| {
        let mut parts = repo.split('/');
        let fine = |part: Option<&str>| {
            part.is_some_and(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
            })
        };
        fine(parts.next()) && fine(parts.next()) && parts.next().is_none()
    };
    if let Some(rest) = link
        .strip_prefix("https://github.com/")
        .or_else(|| link.strip_prefix("http://github.com/"))
    {
        let (repo, rest) = rest.split_once(path)?;
        let number = rest.split(['/', '?', '#']).next()?;
        return named(repo).then_some(repo).zip(digits(number));
    }
    let rest = link.strip_prefix(prefix).unwrap_or(link);
    let (repo, number) = rest.split_once('#')?;
    // Without its prefix, `owner/repo#n` is a pull request.
    if prefix != "pr:" && !link.starts_with(prefix) {
        return None;
    }
    named(repo).then_some(repo).zip(digits(number))
}

/// The pull request of a link: `pr:owner/repo#n`, `owner/repo#n` or its address.
#[must_use]
pub fn link_pull(link: &str) -> Option<(&str, u64)> {
    numbered(link, "pr:", "/pull/")
}

/// The issue of a link: `issue:owner/repo#n` or its address.
#[must_use]
pub fn link_issue(link: &str) -> Option<(&str, u64)> {
    numbered(link, "issue:", "/issues/")
}

/// The id of the worker that a link names, with or without `dispatch:`.
#[must_use]
pub fn link_dispatch(link: &str) -> &str {
    link.strip_prefix("dispatch:").unwrap_or(link)
}

/// What the owner noted of an item in Activity, by the time of what others did last.
// As `bot-item-activity-marks.ts` and `activity-inbox-bot-item-marks.ts` of Orca (https://github.com/stablyai/orca),
// commit 219953a35e. Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemMark {
    /// Read up to here.
    pub seen: i64,
    /// Marked unread at this one.
    pub unread: Option<i64>,
    /// Cleared up to here.
    pub cleared: Option<i64>,
}

/// An item that waits for the owner, as Activity lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub item: Item,
    pub unread: bool,
}

/// What the owner does with a row of Activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marking {
    Read,
    Unread,
    Clear,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct List {
    /// By item number.
    #[serde(default)]
    marks: std::collections::BTreeMap<u64, ItemMark>,
    last: u64,
    items: Vec<Item>,
    /// By bot folder, when its owner last looked at the list of its items.
    #[serde(default)]
    seen: std::collections::BTreeMap<String, i64>,
}

/// The file of the items.
#[derive(Debug, Clone)]
pub struct Items {
    file: PathBuf,
    /// A write of this item is refused unless it still has this version.
    expected: Option<(u64, u64)>,
}

impl Items {
    pub(crate) const fn new(file: PathBuf) -> Self {
        Self {
            file,
            expected: None,
        }
    }

    /// These items, writing the item `number` only while it still has the version `version`.
    #[must_use]
    pub const fn expecting(mut self, number: u64, version: u64) -> Self {
        self.expected = Some((number, version));
        self
    }

    fn read(&self) -> io::Result<List> {
        match fs::read(&self.file) {
            // One that cannot be read is not written over.
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(List::default()),
            Err(error) => Err(error),
        }
    }

    fn change<T>(&self, act: impl FnOnce(&mut List) -> Result<T, String>) -> Result<T, String> {
        let failed = |error: io::Error| format!("{}: {error}", self.file.display());
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        let held = File::create(self.file.with_extension("lock")).map_err(failed)?;
        held.lock().map_err(failed)?;
        let mut list = self.read().map_err(failed)?;
        let before = list.items.clone();
        let answer = act(&mut list)?;
        for item in &mut list.items {
            let changed = before
                .iter()
                .any(|old| old.number == item.number && old != item);
            item.changes += u64::from(changed);
        }
        let beside = self.file.with_extension("next");
        let text = serde_json::to_vec(&list).map_err(|error| error.to_string())?;
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            // It holds what was said between the owner and the bot.
            .mode(0o600)
            .open(&beside)
            .and_then(|mut file| file.write_all(&text))
            .and_then(|()| fs::rename(&beside, &self.file))
            .map_err(failed)?;
        Ok(answer)
    }

    fn one<T>(
        &self,
        number: u64,
        act: impl FnOnce(&mut Item) -> Result<T, String>,
    ) -> Result<T, String> {
        self.change(|list| {
            let item = list.items.iter_mut().find(|i| i.number == number);
            let item = item
                .ok_or_else(|| crate::words::said("there is no item {}", &[&number.to_string()]))?;
            if self
                .expected
                .is_some_and(|(of, version)| of == number && item.version() != version)
            {
                // As `bot-items-edits.ts` of Orca says it.
                return Err(format!(
                    "Item {number} changed since you looked. Read it with `orcxide bot item show {number}` and decide whether your update still applies."
                ));
            }
            act(item)
        })
    }

    /// Note at `at` that the owner looks at the items of `bot`, and say when that was last done; 0 when never.
    /// Nothing is written while nothing is newer than the mark.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or written.
    pub fn look(&self, bot: &str, at: i64) -> Result<i64, String> {
        let list = self.read().map_err(|error| error.to_string())?;
        let before = list.seen.get(bot).copied().unwrap_or_default();
        let newer = list
            .items
            .iter()
            .any(|item| item.bot == bot && item.changed_by_others_since(before));
        if newer {
            self.change(|list| {
                list.seen.insert(bot.to_owned(), at);
                Ok(())
            })?;
        }
        Ok(before)
    }

    /// The items that wait for the owner at `at` and were not cleared, the last changed first. One is unread when
    /// someone else moved it after both the owner's last look at the list of its bot and their read of the item.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn waiting(&self, at: i64) -> io::Result<Vec<Waiting>> {
        let list = self.read()?;
        let mut waiting: Vec<Waiting> = list
            .items
            .iter()
            .filter(|item| item.status == ItemStatus::NeedsYou && !item.snoozed(at))
            .filter_map(|item| {
                let mark = list.marks.get(&item.number).copied().unwrap_or_default();
                let latest = item.others_last();
                if mark.cleared.is_some_and(|cleared| latest <= cleared) {
                    return None;
                }
                let seen = list.seen.get(&item.bot).copied().unwrap_or_default();
                let unread = mark.unread == Some(latest) || latest > seen.max(mark.seen);
                Some(Waiting {
                    item: item.clone(),
                    unread,
                })
            })
            .collect();
        waiting.sort_by_key(|w| std::cmp::Reverse((w.item.updated, w.item.number)));
        Ok(waiting)
    }

    /// Note what the owner did with the row of the item `number`.
    ///
    /// # Errors
    ///
    /// When there is no such item, or the file cannot be written.
    pub fn mark(&self, number: u64, marking: Marking) -> Result<(), String> {
        self.change(|list| {
            let item = list.items.iter().find(|i| i.number == number);
            let latest = item
                .ok_or_else(|| crate::words::said("there is no item {}", &[&number.to_string()]))?
                .others_last();
            let mark = list.marks.entry(number).or_default();
            match marking {
                Marking::Read => {
                    mark.seen = mark.seen.max(latest);
                    mark.unread = None;
                }
                Marking::Unread => mark.unread = Some(latest),
                // A hidden row keeps no bell.
                Marking::Clear => {
                    mark.unread = None;
                    mark.cleared = mark.cleared.max(Some(latest));
                }
            }
            Ok(())
        })
    }

    /// All items, the last changed first.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn list(&self) -> io::Result<Vec<Item>> {
        let mut items = self.read()?.items;
        items.sort_by_key(|item| std::cmp::Reverse((item.updated, item.number)));
        Ok(items)
    }

    /// Make an item of `bot`, and say its number.
    ///
    /// # Errors
    ///
    /// When what is given cannot be an item, or the file cannot be written.
    pub fn add(
        &self,
        bot: &str,
        change: ItemChange,
        chat: Option<PathBuf>,
        at: i64,
    ) -> Result<u64, String> {
        if change.title.is_none() {
            return Err(crate::words::said("an item has a title", &[]));
        }
        self.change(|list| {
            list.last += 1;
            let mut item = Item {
                number: list.last,
                bot: bot.to_owned(),
                chat,
                ..Item::default()
            };
            item.note(at, false, "added this item");
            change.apply(&mut item, at)?;
            list.items.push(item);
            Ok(list.last)
        })
    }

    /// Make an item of `bot` as `maker` asks: a bot (the same one, for another of its chats) and the file its chat
    /// reports in. `session` is the chat it is for, when not the Home Chat.
    ///
    /// # Errors
    ///
    /// As [`Items::add`].
    pub fn add_for(
        &self,
        bot: &str,
        change: ItemChange,
        session: Option<String>,
        maker: (&str, Option<PathBuf>),
        at: i64,
    ) -> Result<u64, String> {
        let number = self.add(bot, change, None, at)?;
        self.one(number, |item| {
            item.session = session;
            item.made_by = Some((maker.0.to_owned(), maker.1));
            Ok(number)
        })
    }

    /// Take out an item that was just made for a request that was then refused, so that no item is left for it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn unmake(&self, number: u64) -> Result<(), String> {
        self.change(|list| {
            list.items.retain(|item| item.number != number);
            Ok(())
        })
    }

    /// The chat that was made for it now reports in `chat`.
    ///
    /// # Errors
    ///
    /// When there is no such item, or the file cannot be written.
    pub fn found_chat(&self, number: u64, chat: PathBuf) -> Result<(), String> {
        self.one(number, |item| {
            item.chat.get_or_insert(chat);
            Ok(())
        })
    }

    /// Take down what the bot that made an item for another says on it, with its files.
    ///
    /// # Errors
    ///
    /// When `maker` did not make it, a file cannot be kept, or the list cannot be written.
    pub fn maker_comment(
        &self,
        maker: &str,
        number: u64,
        words: &str,
        files: &[PathBuf],
        at: i64,
    ) -> Result<(), String> {
        let item = self.list().map_err(|error| error.to_string())?;
        let made = item.iter().any(|item| {
            item.number == number && item.made_by.as_ref().is_some_and(|(by, _)| by == maker)
        });
        if !made {
            return Err(crate::words::said(
                "item {} is of another bot",
                &[&number.to_string()],
            ));
        }
        within("a comment", words, TEXT)?;
        if files.is_empty() {
            self.one(number, |item| {
                item.note(at, false, words);
                Ok(())
            })
        } else {
            let bot = item.iter().find(|item| item.number == number);
            let bot = bot.map_or_default(|item| item.bot.clone());
            self.attach(&bot, number, words, files, at)
        }
    }

    /// Change an item as its bot does.
    ///
    /// # Errors
    ///
    /// When it is not an item of `bot`, the change is refused, or the file cannot be written.
    pub fn set(
        &self,
        bot: &str,
        number: u64,
        change: ItemChange,
        chat: Option<PathBuf>,
        at: i64,
    ) -> Result<(), String> {
        self.one(number, |item| {
            if item.bot != bot {
                return Err(crate::words::said(
                    "item {} is of another bot",
                    &[&number.to_string()],
                ));
            }
            item.chat = chat.or_else(|| item.chat.take());
            // What the bot says of the item takes the place of what orcxide put it in.
            item.limit_wait &= change.status.is_none();
            change.apply(item, at)
        })
    }

    /// Take down what the owner answers; it is owed to the bot once nothing more is asked.
    ///
    /// # Errors
    ///
    /// When there is nothing such to answer, or the file cannot be written.
    pub fn answer(&self, number: u64, answer: ItemAnswer, at: i64) -> Result<(), String> {
        let answer = match answer {
            ItemAnswer::Words(words) => return self.comment(number, &words, &[], at),
            pick @ ItemAnswer::Pick(..) => pick,
        };
        self.one(number, |item| {
            let asked = item.asked().next().is_some();
            match answer {
                ItemAnswer::Pick(place, label) => {
                    let question = item.questions.get_mut(place);
                    let question = question
                        .filter(|q| asked && q.answer.is_none())
                        .ok_or("that question is not asked any more")?;
                    question.answer = Some(label.clone());
                    let prompt = question.prompt.clone();
                    item.note(at, true, format!("{prompt} {label}"));
                    if item.asked().next().is_some() {
                        return Ok(());
                    }
                    let answers = item.questions.iter().filter_map(|q| {
                        let answer = q.answer.as_deref()?;
                        Some(format!("{} → {answer}", q.prompt))
                    });
                    let said = answers.collect::<Vec<_>>().join("; ");
                    item.owed.push(told(item, &said, true));
                }
                ItemAnswer::Words(_) => {}
            }
            if item.status == ItemStatus::NeedsYou {
                item.status = ItemStatus::InProgress;
                item.questions.clear();
            }
            Ok(())
        })
    }

    /// Close an item for the owner, and owe the bot the news.
    ///
    /// # Errors
    ///
    /// When it is closed already, or the file cannot be written.
    pub fn close(&self, number: u64, status: ItemStatus, at: i64) -> Result<(), String> {
        self.one(number, |item| {
            if !item.status.open() || status.open() {
                return Err(crate::words::said(
                    "item {} is closed",
                    &[&number.to_string()],
                ));
            }
            item.status = status;
            item.questions.clear();
            item.note(at, true, format!("→ {}", status.name()));
            let said = format!("your owner marked it {}.", status.name());
            item.owed.push(format!(
                "Item #{number} \"{}\": {said} [orcxide: If work on it is still running, stop it.]",
                item.title
            ));
            Ok(())
        })
    }

    /// Put an item whose workers a usage limit stopped on `wait`, or, with none, back In progress when it was put
    /// there so. Whether it moved.
    ///
    /// # Errors
    ///
    /// When there is no such item, or the file cannot be written.
    // As `bot-item-usage-limit-wait.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c)
    // 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    pub fn usage_limit_wait(&self, number: u64, wait: Option<&str>, at: i64) -> Result<(), String> {
        self.one(number, |item| {
            match wait {
                Some(wait)
                    if item.status == ItemStatus::InProgress
                        || (item.limit_wait && item.wait != wait) =>
                {
                    item.status = ItemStatus::Waiting;
                    wait.clone_into(&mut item.wait);
                    item.limit_wait = true;
                    item.note(
                        at,
                        false,
                        format!("→ {}: {wait}", ItemStatus::Waiting.name()),
                    );
                }
                None if item.limit_wait && item.status == ItemStatus::Waiting => {
                    item.status = ItemStatus::InProgress;
                    item.wait.clear();
                    item.limit_wait = false;
                    item.note(at, false, format!("→ {}", ItemStatus::InProgress.name()));
                }
                _ => {}
            }
            Ok(())
        })
    }

    /// Hide an open item for the owner until `until`, or show it again without one.
    ///
    /// # Errors
    ///
    /// When it is closed, the time is not to come within a year, or the file cannot be written.
    pub fn snooze(&self, number: u64, until: Option<i64>, at: i64) -> Result<(), String> {
        self.one(number, |item| {
            if !item.status.open() {
                return Err(crate::words::said(
                    "item {} is closed",
                    &[&number.to_string()],
                ));
            }
            if until.is_some_and(|until| until <= at || until > at + SNOOZE_MAX) {
                return Err(crate::words::said(
                    "snooze until a time to come, within a year",
                    &[],
                ));
            }
            item.snoozed_until = until;
            let did = if until.is_some() {
                "snoozed this"
            } else {
                "unsnoozed this"
            };
            item.note(at, true, did);
            Ok(())
        })
    }

    /// Cancel for the owner those of `numbers` that are still stale after `days`, and owe their bots the reason.
    /// Nothing is deleted.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn cancel_stale(&self, numbers: &[u64], days: u32, at: i64) -> Result<(), String> {
        self.change(|list| {
            let stale = list
                .items
                .iter_mut()
                .filter(|item| numbers.contains(&item.number) && item.stale(at, Some(days)));
            for item in stale {
                let reason = stale_reason(days);
                item.status = ItemStatus::Canceled;
                item.note(at, true, format!("→ canceled: {reason}"));
                item.owed.push(format!(
                    "Item #{} \"{}\": your owner canceled it. {reason} [orcxide: If work on it is still running, stop \
                     it.]",
                    item.number, item.title
                ));
            }
            Ok(())
        })
    }

    /// Move items to a status for the owner, all or none, and owe their bots the news. A move to Waiting needs what
    /// is waited on.
    ///
    /// # Errors
    ///
    /// When one is not there, what is waited on is not one short line, or the file cannot be written.
    pub fn move_to(
        &self,
        numbers: &[u64],
        status: ItemStatus,
        note: Option<&str>,
        at: i64,
    ) -> Result<(), String> {
        let wait = if status == ItemStatus::Waiting {
            let note = note.map_or_default(str::trim);
            if note.is_empty() {
                return Err(crate::words::said("Say what it waits on.", &[]));
            }
            if note.chars().count() > WAIT || note.chars().any(char::is_control) {
                return Err(crate::words::said(
                    "Keep what it waits on to one line, up to {} characters.",
                    &[&WAIT.to_string()],
                ));
            }
            note
        } else {
            ""
        };
        self.change(|list| {
            for &number in numbers {
                let item = list.items.iter_mut().find(|i| i.number == number);
                let item = item.ok_or_else(|| crate::words::said("there is no item {}", &[&number.to_string()]))?;
                if item.status == status && item.wait == wait {
                    continue;
                }
                let was = item.status;
                item.status = status;
                wait.clone_into(&mut item.wait);
                item.snoozed_until = None;
                if status != ItemStatus::NeedsYou {
                    item.questions.clear();
                }
                let on = if wait.is_empty() {
                    String::new()
                } else {
                    format!(": {wait}")
                };
                item.note(at, true, format!("→ {}{on}", status.name()));
                let next = if !status.open() {
                    "If work on it is still running, stop it."
                } else if item.assigned_owner || (was == status && status == ItemStatus::Waiting) {
                    // Nothing for the bot to do with it.
                    continue;
                } else if status == ItemStatus::Waiting {
                    "A Waiting item waits on what its note says: leave it until that happens, and don't start work on \
                     it."
                } else {
                    "Pick a moved item up from there."
                };
                item.owed.push(format!(
                    "Item #{number} \"{}\": your owner marked it {}{on}. [orcxide: {next}]",
                    item.title,
                    status.name()
                ));
            }
            Ok(())
        })
    }

    /// Give an open item to the owner to act on. The bot keeps it and is not woken.
    ///
    /// # Errors
    ///
    /// When it is closed, or of another bot than `from`, or the file cannot be written.
    pub fn assign_owner(&self, from: Option<&str>, number: u64, at: i64) -> Result<(), String> {
        self.one(number, |item| {
            if from.is_some_and(|from| from != item.bot) {
                return Err(crate::words::said(
                    "item {} is of another bot",
                    &[&number.to_string()],
                ));
            }
            if !item.status.open() {
                return Err(crate::words::said(
                    "item {} is closed",
                    &[&number.to_string()],
                ));
            }
            if !item.assigned_owner {
                item.assigned_owner = true;
                item.owed.clear();
                item.note(at, from.is_none(), "assigned this to the owner");
            }
            Ok(())
        })
    }

    /// Put what the owner says on an item, with files, and owe it to the bot.
    ///
    /// # Errors
    ///
    /// When there is nothing to say, a file cannot be taken, or the file of the items cannot be written.
    pub fn comment(
        &self,
        number: u64,
        words: &str,
        files: &[PathBuf],
        at: i64,
    ) -> Result<(), String> {
        let kept = self.keep(number, files)?;
        let words = words.trim();
        if words.is_empty() && kept.is_empty() {
            return Err(crate::words::said("say something", &[]));
        }
        within("a comment", words, TEXT)?;
        self.one(number, |item| {
            let needed = item.status == ItemStatus::NeedsYou;
            item.note(at, true, words);
            let said = with_references(words, &kept);
            item.owed.push(told(item, &said, needed));
            if let Some(event) = item.events.last_mut() {
                event.files = kept;
            }
            item.snoozed_until = None;
            if needed {
                item.status = ItemStatus::InProgress;
                item.questions.clear();
            }
            Ok(())
        })
    }

    /// Copy files beside the items, where only the owner can read them.
    ///
    /// # Errors
    ///
    /// When they are too many or too large, or one cannot be read.
    pub fn keep(&self, number: u64, files: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        let folder = self.file.with_extension("files").join(number.to_string());
        keep_files(&folder, files, "a comment")
    }

    /// Put a comment of the bot with files on an item.
    ///
    /// # Errors
    ///
    /// When it is not an item of `bot`, a file cannot be taken, or the file of the items cannot be written.
    pub fn attach(
        &self,
        bot: &str,
        number: u64,
        words: &str,
        files: &[PathBuf],
        at: i64,
    ) -> Result<(), String> {
        within("a comment", words, TEXT)?;
        if !self
            .list()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|i| i.number == number && i.bot == bot)
        {
            return Err(crate::words::said(
                "item {} is not of this bot",
                &[&number.to_string()],
            ));
        }
        let kept = self.keep(number, files)?;
        self.one(number, |item| {
            item.note(at, false, words);
            if let Some(event) = item.events.last_mut() {
                event.files = kept;
            }
            Ok(())
        })
    }

    /// Keep that an item that was just reassigned belongs to the conversation `session` of its new bot.
    ///
    /// # Errors
    ///
    /// When there is no such item, or the file cannot be written.
    pub fn move_chat(&self, number: u64, session: String) -> Result<(), String> {
        self.one(number, |item| {
            item.session = Some(session);
            Ok(())
        })
    }

    /// Give an open item of `from`, or of any bot for the owner, to the bot `to`, and owe that one the news.
    ///
    /// # Errors
    ///
    /// When it is closed, of another bot, or of `to` already, or the file cannot be written.
    pub fn reassign(
        &self,
        from: Option<&str>,
        number: u64,
        to: &str,
        note: Option<&str>,
        at: i64,
    ) -> Result<(), String> {
        let note = note.map_or_default(str::trim);
        within("a note", note, TEXT)?;
        self.one(number, |item| {
            if from.is_some_and(|from| from != item.bot) {
                return Err(crate::words::said("item {} is of another bot", &[&number.to_string()]));
            }
            if !item.status.open() {
                return Err(crate::words::said("item {} is closed", &[&number.to_string()]));
            }
            if item.bot == to && !item.assigned_owner {
                return Err(crate::words::said("item {} is of that bot already", &[&number.to_string()]));
            }
            to.clone_into(&mut item.bot);
            item.assigned_owner = false;
            // Neither the chat nor what it asked goes along.
            item.chat = None;
            item.session = None;
            if item.status == ItemStatus::NeedsYou {
                item.status = ItemStatus::Planned;
            }
            item.questions.clear();
            item.snoozed_until = None;
            item.note(at, from.is_none(), format!("reassigned this to {to}"));
            if !note.is_empty() {
                item.note(at, from.is_none(), note);
            }
            item.owed = vec![format!(
                "Item #{number} \"{}\" was given to you. {note} [orcxide: It is yours now: see it with \
                 \"$ORCXIDE_CLI\" bot item show {number}.]",
                item.title
            )];
            Ok(())
        })
    }

    /// Ask the bot, once, about an item that has waited three days; whoever calls it says that nothing else wakes
    /// the bot.
    ///
    /// # Errors
    ///
    /// When there is no such item, or the file cannot be written.
    pub fn check_back(&self, number: u64, at: i64) -> Result<(), String> {
        self.one(number, |item| {
            if !item.check_back_due(at) {
                return Ok(());
            }
            let on = if item.wait.is_empty() {
                String::new()
            } else {
                format!(" on \"{}\"", item.wait)
            };
            item.owed.push(format!(
                "Item #{} \"{}\": it has waited 3 days{on} with nothing set to wake you. [orcxide: Check it, then \
                 set a wait, move it, or close it.]",
                item.number, item.title
            ));
            item.note(
                at,
                false,
                format!("{CHECKED_BACK}{on} with nothing set to wake you."),
            );
            Ok(())
        })
    }

    /// Take what is owed to the bot of an item, to give it; whoever asks first gets it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn take_owed(&self, number: u64) -> Result<Vec<String>, String> {
        self.one(number, |item| Ok(std::mem::take(&mut item.owed)))
    }

    /// Owe again what was taken and could not be given, before what has been owed since.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn owe_again(&self, number: u64, words: Vec<String>) -> Result<(), String> {
        self.one(number, |item| {
            let since = std::mem::replace(&mut item.owed, words);
            item.owed.extend(since);
            Ok(())
        })
    }

    /// Cancel what is open of a bot that is deleted.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn cancel_all(&self, bot: &str, at: i64) -> Result<(), String> {
        if !self.file.is_file() {
            return Ok(());
        }
        self.change(|list| {
            for item in list.items.iter_mut().filter(|i| i.bot == bot) {
                item.owed.clear();
                if item.status.open() {
                    item.status = ItemStatus::Canceled;
                    item.questions.clear();
                    item.note(at, true, "→ canceled");
                }
            }
            Ok(())
        })
    }
}

/// Copy the files given with `what` into `folder`, which only the owner can read.
pub fn keep_files(folder: &Path, files: &[PathBuf], what: &str) -> Result<Vec<PathBuf>, String> {
    let images = files.iter().filter(|file| is_image(file)).count();
    if images > IMAGES || files.len() - images > FILES {
        return Err(crate::words::said(
            "{} holds up to {} images and {} other files",
            &[what, &IMAGES.to_string(), &FILES.to_string()],
        ));
    }
    for file in files {
        let found = fs::metadata(file).map_err(|error| format!("{}: {error}", file.display()))?;
        if !found.is_file() || found.len() > FILE_BYTES {
            return Err(crate::words::said(
                "{}: not a file of at most 50 MB",
                &[&file.display().to_string()],
            ));
        }
    }
    if files.is_empty() {
        return Ok(Vec::new());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut kept = Vec::new();
    for file in files {
        let name = file
            .file_name()
            .ok_or_else(|| crate::words::said("a file has a name", &[]))?;
        let mut n = 1;
        let target = loop {
            let target = if n == 1 {
                folder.join(name)
            } else {
                folder.join(format!("{n}-{}", name.to_string_lossy()))
            };
            let made = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&target);
            match made {
                Ok(mut into) => {
                    File::open(file)
                        .and_then(|mut from| io::copy(&mut from, &mut into))
                        .map_err(|error| format!("{}: {error}", file.display()))?;
                    break target;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => n += 1,
                Err(error) => return Err(format!("{}: {error}", target.display())),
            }
        };
        kept.push(target);
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(name: &str) -> Items {
        let file = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        drop(fs::remove_file(&file));
        Items::new(file)
    }

    fn titled(title: &str) -> ItemChange {
        ItemChange {
            title: Some(title.to_owned()),
            ..ItemChange::default()
        }
    }

    fn status(status: ItemStatus) -> ItemChange {
        ItemChange {
            status: Some(status),
            ..ItemChange::default()
        }
    }

    fn question(prompt: &str) -> ItemQuestion {
        ItemQuestion {
            prompt: prompt.to_owned(),
            ..ItemQuestion::default()
        }
    }

    #[test]
    fn a_write_that_expects_an_older_version_is_refused() {
        let items = items("item-version");
        let made = items.add("scout", titled("Ship"), None, 1).expect("made");
        let version = || items.list().expect("read")[0].version();
        assert_eq!(version(), 1);
        let again = || items.clone().expecting(made, 1);
        again()
            .set("scout", made, titled("Ship it"), None, 2)
            .expect("as read");
        assert_eq!(version(), 2);
        let refused = again().set("scout", made, titled("No"), None, 3);
        assert!(refused.is_err_and(|error| error.contains("changed since you looked")));
        assert_eq!(items.list().expect("read")[0].title, "Ship it");
    }

    #[test]
    fn what_others_did_is_new_until_the_list_was_looked_at() {
        let items = items("items-seen");
        let change = ItemChange {
            title: Some("Ship".to_owned()),
            ..ItemChange::default()
        };
        items.add("scout", change, None, 10).expect("added");
        let new = |seen| items.list().expect("read")[0].changed_by_others_since(seen);
        assert_eq!(items.look("scout", 20), Ok(0));
        assert!(new(0) && !new(20));
        assert_eq!(
            items.look("scout", 30),
            Ok(20),
            "nothing newer keeps the mark"
        );
        items.comment(1, "Mine", &[], 40).expect("said");
        assert!(!new(20), "what the owner does is not news");
    }

    #[test]
    fn an_item_that_waited_three_days_is_asked_about_once() {
        let root = std::env::temp_dir().join(format!("orcxide-check-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let items = Items::new(root.join("items.json"));
        let change = ItemChange {
            title: Some("Ship".to_owned()),
            status: Some(ItemStatus::Waiting),
            wait: Some("CI".to_owned()),
            ..ItemChange::default()
        };
        let number = items.add("scout", change, None, 0).expect("add");
        let item = || items.list().expect("read").remove(0);
        assert!(!item().check_back_due(CHECK_BACK_AFTER - 1));
        assert!(item().check_back_due(CHECK_BACK_AFTER));
        items.check_back(number, CHECK_BACK_AFTER).expect("asked");
        assert!(item().owed[0].contains("waited 3 days on \"CI\""));
        assert!(!item().check_back_due(CHECK_BACK_AFTER * 3));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_question_waits_for_its_answer_and_the_bot_is_owed_it() {
        let items = items("items-ask");
        let n = items.add("scout", titled("Ship"), None, 1).expect("added");
        let mut ask = status(ItemStatus::NeedsYou);
        ask.questions = vec![question("Merge?"), question("Today?")];
        assert!(items.set("other", n, ask.clone(), None, 2).is_err());
        items.set("scout", n, ask, None, 2).expect("asked");
        items
            .answer(n, ItemAnswer::Pick(0, "Yes".to_owned()), 3)
            .expect("picked");
        // Each waits for its own answer.
        let item = &items.list().expect("read")[0];
        assert_eq!(item.status, ItemStatus::NeedsYou);
        assert_eq!(item.asked().count(), 1);
        assert_eq!(item.owed, Vec::<String>::new());
        assert!(
            items
                .answer(n, ItemAnswer::Pick(0, "No".to_owned()), 3)
                .is_err()
        );
        items
            .answer(n, ItemAnswer::Pick(1, "No".to_owned()), 4)
            .expect("picked");
        assert_eq!(
            items.list().expect("read")[0].status,
            ItemStatus::InProgress
        );
        let owed = items.take_owed(n).expect("owed");
        assert!(owed[0].contains("Merge? → Yes; Today? → No"), "{}", owed[0]);
        assert_eq!(items.take_owed(n).expect("none"), Vec::<String>::new());
    }

    #[test]
    fn the_statuses_say_what_they_need() {
        let items = items("items-status");
        assert!(items.add("a", ItemChange::default(), None, 0).is_err());
        assert!(items.add("a", titled(&"x".repeat(201)), None, 0).is_err());
        let n = items.add("a", titled("One"), None, 0).expect("added");
        let set = |change| items.set("a", n, change, None, 1);
        assert!(set(status(ItemStatus::Waiting)).is_err());
        assert!(set(status(ItemStatus::Canceled)).is_err());
        items.close(n, ItemStatus::Done, 2).expect("closed");
        assert!(items.close(n, ItemStatus::Canceled, 2).is_err());
        // A closed one is changed only by opening it again.
        assert!(set(titled("Two")).is_err());
        set(status(ItemStatus::InProgress)).expect("reopened");
        items.cancel_all("a", 3).expect("canceled");
        let item = &items.list().expect("read")[0];
        assert_eq!(item.status, ItemStatus::Canceled);
        assert_eq!(item.owed, Vec::<String>::new());
    }

    #[test]
    fn a_waiting_item_is_unread_until_read_and_gone_once_cleared_until_others_move_it() {
        let items = items("items-marks");
        let asked = |number, at| {
            let change = ItemChange {
                status: Some(ItemStatus::NeedsYou),
                ..ItemChange::default()
            };
            items.one(number, |item| {
                item.status = change.status.expect("status");
                item.note(at, false, "asked");
                Ok(())
            })
        };
        let change = ItemChange {
            title: Some("pick".to_owned()),
            ..ItemChange::default()
        };
        let number = items.add("rex", change, None, 10).expect("added");
        assert_eq!(items.waiting(11).expect("read"), Vec::new());
        asked(number, 20).expect("asked");
        let unread = || {
            let waiting = items.waiting(100).expect("read");
            waiting.iter().map(|w| w.unread).collect::<Vec<_>>()
        };
        assert_eq!(unread(), [true]);
        items.mark(number, Marking::Read).expect("read");
        assert_eq!(unread(), [false]);
        items.mark(number, Marking::Unread).expect("unread");
        assert_eq!(unread(), [true]);
        items.mark(number, Marking::Clear).expect("cleared");
        assert_eq!(unread(), Vec::<bool>::new());
        asked(number, 30).expect("asked again");
        assert_eq!(unread(), [true]);
        // A look at the list of the bot reads it too.
        items.look("rex", 40).expect("looked");
        assert_eq!(unread(), [false]);
    }

    #[test]
    fn a_snoozed_item_is_not_stale_and_only_stale_ones_are_canceled() {
        let file = std::env::temp_dir().join(format!("orcxide-stale-{}.json", std::process::id()));
        let _ = fs::remove_file(&file);
        let items = Items::new(file.clone());
        let add = |title: &str| {
            let change = ItemChange {
                title: Some(title.to_owned()),
                ..ItemChange::default()
            };
            items.add("scout", change, None, 0).expect("added")
        };
        let (old, hidden) = (add("old"), add("hidden"));
        let now = i64::from(STALE_DAYS) * DAY;
        assert!(items.snooze(hidden, Some(now - 1), now).is_err());
        items.snooze(hidden, Some(now + DAY), 1).expect("snoozed");
        items
            .cancel_stale(&[old, hidden], STALE_DAYS, now)
            .expect("canceled");
        let all = items.list().expect("read");
        let of = |number| all.iter().find(|i| i.number == number).expect("item");
        assert_eq!(of(old).status, ItemStatus::Canceled);
        assert!(of(old).owed[0].contains("No activity for 5 days."));
        assert_eq!(of(hidden).status, ItemStatus::Planned);
        // Its age counts from when it came back.
        assert!(!of(hidden).stale(now + 2 * DAY, Some(STALE_DAYS)));
        assert!(of(hidden).stale(now + DAY + i64::from(STALE_DAYS) * DAY, Some(STALE_DAYS)));

        assert!(
            items
                .reassign(Some("rex"), hidden, "rex", None, now)
                .is_err()
        );
        items
            .reassign(Some("scout"), hidden, "rex", Some("Yours."), now)
            .expect("reassigned");
        let given = items.list().expect("read").remove(0);
        assert_eq!((given.bot.as_str(), given.snoozed_until), ("rex", None));
        assert!(given.owed[0].contains("was given to you. Yours."));
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(file.with_extension("lock"));
    }

    #[test]
    fn the_owner_moves_several_items_and_gives_one_to_themselves() {
        let root = std::env::temp_dir().join(format!("orcxide-item-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let items = Items::new(root.join("items.json"));
        let add = |title: &str| {
            let change = ItemChange {
                title: Some(title.to_owned()),
                ..ItemChange::default()
            };
            items.add("scout", change, None, 1).expect("added")
        };
        let (one, two) = (add("One"), add("Two"));
        assert_eq!(
            items.move_to(&[one], ItemStatus::Waiting, Some("  "), 2),
            Err("Say what it waits on.".to_owned())
        );
        // All or none.
        assert!(items.move_to(&[one, 9], ItemStatus::Done, None, 2).is_err());
        items
            .move_to(&[one, two], ItemStatus::Waiting, Some("CI"), 2)
            .expect("waiting");
        let of = |number| {
            let all = items.list().expect("read");
            all.into_iter().find(|i| i.number == number).expect("there")
        };
        assert_eq!(of(one).wait, "CI");
        assert!(of(two).owed[0].contains("marked it waiting: CI."));
        items.take_owed(one).expect("taken");
        items.assign_owner(None, one, 3).expect("assigned");
        items
            .move_to(&[one], ItemStatus::InProgress, None, 4)
            .expect("moved");
        assert!(of(one).assigned_owner && of(one).owed.is_empty());
        assert_eq!(of(one).wait, "");
        items
            .reassign(None, one, "scout", None, 5)
            .expect("given back");
        assert!(!of(one).assigned_owner);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_files_of_a_comment_are_kept_beside_the_items() {
        let root = std::env::temp_dir().join(format!("orcxide-item-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let shot = root.join("shot.png");
        std::fs::write(&shot, "p").expect("file");
        let items = Items::new(root.join("items.json"));
        let change = ItemChange {
            title: Some("One".to_owned()),
            ..ItemChange::default()
        };
        let one = items.add("scout", change, None, 1).expect("added");
        // One that cannot be read posts nothing.
        let missing = [shot.clone(), root.join("gone")];
        assert!(items.comment(one, "look", &missing, 2).is_err());
        assert_eq!(items.list().expect("read")[0].events.len(), 1);
        items
            .comment(one, "look", std::slice::from_ref(&shot), 2)
            .expect("said");
        items
            .comment(one, "", std::slice::from_ref(&shot), 3)
            .expect("again");
        let item = items.list().expect("read").remove(0);
        let kept = root.join("items.files").join(one.to_string());
        assert_eq!(item.events[1].files, [kept.join("shot.png")]);
        assert_eq!(item.events[2].files, [kept.join("2-shot.png")]);
        let said = format!("look @{}", kept.join("shot.png").display());
        assert!(item.owed[0].contains(&said), "{}", item.owed[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_names_a_pull_request_an_issue_or_a_worker() {
        for link in ["pr:o/r#7", "o/r#7", "https://github.com/o/r/pull/7/files"] {
            assert_eq!(super::link_pull(link), Some(("o/r", 7)), "{link}");
            assert_eq!(super::link_issue(link), None, "{link}");
        }
        for link in ["issue:o/r#8", "https://github.com/o/r/issues/8#c"] {
            assert_eq!(super::link_issue(link), Some(("o/r", 8)), "{link}");
            assert_eq!(super::link_pull(link), None, "{link}");
        }
        for link in [
            "ctx_1",
            "docs/a#1.md",
            "o/r#x",
            "https://example.com/o/r/pull/7",
        ] {
            assert_eq!(super::link_pull(link), None, "{link}");
        }
        assert_eq!(super::link_dispatch("dispatch:ctx_1"), "ctx_1");
    }

    #[test]
    fn a_usage_limit_makes_an_item_wait_and_takes_it_back() {
        let items = items("limit-wait");
        let title = ItemChange {
            title: Some("Ship".to_owned()),
            ..ItemChange::default()
        };
        let number = items.add("scout", title, None, 1).expect("added");
        let item = || items.list().expect("read").remove(0);
        items
            .usage_limit_wait(number, Some("It goes on"), 2)
            .expect("moved");
        // Only an item that is In progress is moved.
        assert_eq!(item().status, ItemStatus::Planned);
        let working = ItemChange {
            status: Some(ItemStatus::InProgress),
            ..ItemChange::default()
        };
        items.set("scout", number, working, None, 3).expect("set");
        items
            .usage_limit_wait(number, Some("It goes on"), 4)
            .expect("moved");
        assert_eq!(
            (item().status, item().wait.as_str()),
            (ItemStatus::Waiting, "It goes on")
        );
        assert!(!item().check_back_due(CHECK_BACK_AFTER * 2));
        items.usage_limit_wait(number, None, 5).expect("back");
        assert_eq!(item().status, ItemStatus::InProgress);
    }
}
