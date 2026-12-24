// The items of a bot follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/bots/bot-items.ts (the statuses, the limits)
//   src/main/bots/bot-items-store.ts (the status machine)
//   src/main/bots/bot-items-mail-text.ts (what a bot is told of its owner's answer)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot is doing for its owner and what it needs from them. One list for all bots, so that a number names one
//! item. It is written by the bot through the command line and by the window for the owner, each under a lock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Longer text is refused, so that details go in a file the item links.
const TITLE: usize = 200;
const DESCRIPTION: usize = 20_000;
const DONE_MEANS: usize = 2_000;
const TEXT: usize = 8_000;
const WAIT: usize = 200;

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
    /// Those of the last time the owner was asked.
    pub questions: Vec<ItemQuestion>,
    pub links: Vec<String>,
    pub events: Vec<ItemEvent>,
    /// The file the chat that wrote last reports in, which tells it apart from the others.
    pub chat: Option<PathBuf>,
    /// What the owner said that has not reached the bot yet.
    pub owed: Vec<String>,
    pub updated: i64,
}

impl Item {
    /// The questions that still wait for an answer.
    pub fn asked(&self) -> impl Iterator<Item = (usize, &ItemQuestion)> {
        let waiting = self.status == ItemStatus::NeedsYou;
        self.questions
            .iter()
            .enumerate()
            .filter(move |(_, q)| waiting && q.answer.is_none())
    }

    fn note(&mut self, at: i64, owner: bool, text: impl Into<String>) {
        self.events.push(ItemEvent {
            at,
            owner,
            text: text.into(),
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
        return Err(format!("{what} is at most {most} characters"));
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
            return Err("an item has a title".to_owned());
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

#[derive(Debug, Default, Serialize, Deserialize)]
struct List {
    last: u64,
    items: Vec<Item>,
}

/// The file of the items.
#[derive(Debug, Clone)]
pub struct Items {
    file: PathBuf,
}

impl Items {
    pub(crate) const fn new(file: PathBuf) -> Self {
        Self { file }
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
        let answer = act(&mut list)?;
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
            act(item.ok_or_else(|| format!("there is no item {number}"))?)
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
            return Err("an item has a title".to_owned());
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
                return Err(format!("item {number} is of another bot"));
            }
            item.chat = chat.or_else(|| item.chat.take());
            change.apply(item, at)
        })
    }

    /// Take down what the owner answers; it is owed to the bot once nothing more is asked.
    ///
    /// # Errors
    ///
    /// When there is nothing such to answer, or the file cannot be written.
    pub fn answer(&self, number: u64, answer: ItemAnswer, at: i64) -> Result<(), String> {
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
                ItemAnswer::Words(words) => {
                    let words = words.trim();
                    if words.is_empty() {
                        return Err("say something".to_owned());
                    }
                    within("a comment", words, TEXT)?;
                    item.note(at, true, words);
                    let needed = item.status == ItemStatus::NeedsYou;
                    item.owed.push(told(item, words, needed));
                }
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
                return Err(format!("item {number} is closed"));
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

    /// Take what is owed to the bot of an item, to give it; whoever asks first gets it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn take_owed(&self, number: u64) -> Result<Vec<String>, String> {
        self.one(number, |item| Ok(std::mem::take(&mut item.owed)))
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
}
