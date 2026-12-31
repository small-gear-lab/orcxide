// The items of a bot on its page follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/items/BotItemsSection.tsx
//   src/renderer/src/components/bots/items/BotItemAssigneeMenu.tsx
//   src/renderer/src/components/bots/items/BotItemActivityList.tsx
//   src/renderer/src/components/bots/items/BotItemSnoozeDialog.tsx
//   src/renderer/src/components/bots/items/BotItemLinkChips.tsx
//   src/renderer/src/components/bots/items/BotItemView.tsx
//   src/renderer/src/components/bots/items/BotItemQuickReplyRows.tsx
//   src/renderer/src/components/bots/BotFolderRow.tsx (how many need you)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One item of a bot: what it asks and the answers, its activity, its files and links, and what the owner can do
//! with it. What the owner says is given to the chat that asked, or to a new one when that is gone.

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::{Calendar, CalendarEvent, CalendarState, Date};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use orcxide_core::{
    Bot, ChatResults, Item, ItemAnswer, ItemQuestion, ItemStatus, Owed, OwedChat, is_image,
    link_issue, link_pull,
};

use super::Workbench;
use super::bot_field;
use super::bot_page::BotPage;
use super::dialog::button;
use super::past::time_ago;
use crate::github::Gh;
use crate::github::items::Checks;
use crate::i18n::{tr, trf};
use crate::link_facts::{self, Fact, PullState};
use crate::status::{Status, conversation};

/// The key under which the draft of the comment on an item is kept.
fn item_draft(number: u64) -> String {
    format!("item:{number}")
}

/// Where the keys of an open item act, also from its comment box.
pub(super) const ITEM_CONTEXT: &str = "(BotItem > Input) || BotItem";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(bot_item, [BotItemBack, BotItemPrevious, BotItemNext]);
}
pub(super) use keys::{BotItemBack, BotItemNext, BotItemPrevious};

/// The item `step` rows on from `number`, none past an end of the list.
fn neighbour(listed: &[u64], number: u64, step: isize) -> Option<u64> {
    let at = listed.iter().position(|&listed| listed == number)?;
    listed.get(at.checked_add_signed(step)?).copied()
}

/// After this long, what GitHub said of a link is asked again.
const FACT_AGE: Duration = Duration::from_secs(120);

/// The day and the time of day that are being chosen for a snooze.
pub(super) struct Picking {
    calendar: Entity<CalendarState>,
    /// Past midnight.
    minutes: i64,
    _events: Subscription,
}

/// What a time is picked for.
#[derive(Debug, Clone)]
pub(super) enum Snoozed {
    Item(u64),
    Thread(String),
}

impl Picking {
    /// Tomorrow at nine, to be changed.
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let today = TimeZone::system().to_datetime(Timestamp::now()).date();
        let tomorrow = today.saturating_add(1.day());
        let calendar = cx.new(|cx| {
            let mut calendar = CalendarState::new(window, cx);
            calendar.set_date(Date::Single(Some(tomorrow)), window, cx);
            calendar
        });
        let events = cx.subscribe(&calendar, |_, _, _: &CalendarEvent, cx| cx.notify());
        Self {
            calendar,
            minutes: 9 * 60,
            _events: events,
        }
    }
}

pub(super) fn status_name(status: ItemStatus) -> &'static str {
    match status {
        ItemStatus::Planned => tr("Planned"),
        ItemStatus::InProgress => tr("In progress"),
        ItemStatus::Waiting => tr("Waiting"),
        ItemStatus::NeedsYou => tr("Needs you"),
        ItemStatus::Done => tr("Done"),
        ItemStatus::Canceled => tr("Canceled"),
    }
}

/// How a worker is, by the name the orchestration gives it.
fn worker_status(name: &str) -> &'static str {
    match name {
        "dispatched" => tr("In progress"),
        "completed" => tr("Done"),
        "failed" | "circuit_broken" => tr("Failed"),
        _ => tr("Planned"),
    }
}

/// Where what the owner said goes.
pub(super) enum To {
    /// The chat that asked, in this tab of this workspace.
    Pane(Entity<crate::terminal_view::TerminalView>),
    /// It asks to be allowed something: nothing is typed into that.
    Later,
    Gone,
}

/// Whether the bot of `item` has asked its owner since the items `before` were read.
fn newly_asks(before: &[orcxide_core::Item], item: &orcxide_core::Item) -> bool {
    let was = before
        .iter()
        .find(|b| b.bot == item.bot && b.number == item.number);
    item.status == ItemStatus::NeedsYou
        // A move of the owner is no question of the bot.
        && item.events.last().is_some_and(|event| !event.owner)
        && was.is_none_or(|was| {
            was.status != ItemStatus::NeedsYou || was.questions != item.questions
        })
}

/// What an item waits on while a usage limit holds its workers.
fn limit_words(at: i64, goes_on: bool) -> String {
    let when = jiff::Timestamp::from_second(at).map_or_default(|at| {
        jiff::tz::TimeZone::system()
            .to_datetime(at)
            .strftime("%b %-d, %H:%M")
            .to_string()
    });
    if goes_on {
        format!("It goes on {when}")
    } else {
        format!("Usage resets {when}")
    }
}

impl Workbench {
    /// Tell the owner of what a bot has newly asked, under its "Needs permission" switch, and take back what was
    /// told of an item that no longer waits for them.
    // As `bot-item-question-notice.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
    // Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    fn tell_questions(&mut self, window: &Window, cx: &Context<Self>) {
        let items = &self.bots.items;
        let waits = |number| {
            items
                .iter()
                .any(|i| i.number == number && i.status == ItemStatus::NeedsYou)
        };
        self.attention.announced.retire_items(waits);
        let asked = self.bots.newly_asked.as_mut().map(std::mem::take);
        for number in asked.unwrap_or_default() {
            let Some(item) = self.bots.items.iter().find(|i| i.number == number) else {
                continue;
            };
            let Some(bot) = self.bots.list.iter().find(|b| b.folder == item.bot) else {
                continue;
            };
            let settings = &bot.settings;
            let wanted = !settings.paused
                && !settings.muted
                && settings.notifications.needs_permission
                && self.notifications.enabled;
            if !wanted {
                continue;
            }
            let question = item.asked().next().map(|(_, asked)| asked);
            let line =
                question.map_or_default(|asked| super::bot_cards::question_line(&asked.prompt));
            let mut body = format!("#{number} {}", item.title);
            if !line.is_empty() {
                body = format!("{body} · {line}");
            }
            let title = trf("{} asked you", &[&bot.name]);
            let home = bot.home.clone();
            self.notify_of_item(number, home, title, body, window, cx);
        }
    }

    /// Owe a bot a question about each item that waited three days with no automation set to wake it. A paused bot is
    /// left alone.
    fn check_back_on_waits(&mut self) {
        let now = jiff::Timestamp::now().as_second();
        let active = |bot: &str| {
            let mut bots = self.bots.list.iter();
            bots.any(|b| b.folder == bot && !b.settings.paused)
        };
        let woken = |links: &[String]| {
            let store = self.bots.automations.as_ref();
            store.is_some_and(|store| !link_facts::active_waits(store, links).is_empty())
        };
        let due: Vec<u64> = self
            .bots
            .items
            .iter()
            .filter(|item| item.check_back_due(now) && active(&item.bot) && !woken(&item.links))
            .map(|item| item.number)
            .collect();
        let Some(store) = self.bots.shown().filter(|_| !due.is_empty()) else {
            return;
        };
        for number in due {
            if let Err(error) = store.items().check_back(number, now) {
                self.sidebar.report(error);
            }
        }
        self.read_items();
    }

    /// Read the items again; whether they changed.
    pub(super) fn read_items(&mut self) -> bool {
        let Some(store) = self.bots.shown() else {
            return false;
        };
        let items = match store.items().list() {
            Ok(items) => items,
            Err(error) => {
                eprintln!("orcxide: the items of the bots: {error}");
                return false;
            }
        };
        let changed = items != self.bots.items;
        match &mut self.bots.newly_asked {
            Some(told) => {
                let asked = items
                    .iter()
                    .filter(|item| newly_asks(&self.bots.items, item));
                told.extend(asked.map(|item| item.number));
            }
            None => self.bots.newly_asked = Some(Vec::new()),
        }
        self.bots.items = items;
        if changed {
            self.read_bot_rows();
        }
        changed
    }

    /// How many items of the bot in `folder` wait for the owner.
    pub(super) fn need_you(&self, folder: &str) -> usize {
        self.bots
            .items
            .iter()
            .filter(|item| {
                item.bot == folder
                    && item.status == ItemStatus::NeedsYou
                    && !item.snoozed(Timestamp::now().as_second())
            })
            .count()
    }

    /// Read the items, and give the bots what they are owed.
    pub(super) fn follow_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_items() {
            cx.notify();
        }
        self.tell_questions(window, cx);
        self.look_at_items();
        self.check_back_on_waits();
        self.wait_out_limits();
        self.read_facts(cx);
        self.find_chats_of_made_items();
        let owed: Vec<(u64, String, Option<PathBuf>)> = self
            .bots
            .items
            .iter()
            .filter(|item| !item.owed.is_empty())
            .map(|item| (item.number, item.bot.clone(), item.chat.clone()))
            .collect();
        for (number, folder, chat) in owed {
            self.give_owed(number, &folder, chat.as_ref(), window, cx);
        }
    }

    /// Put an item whose every live worker stopped at a usage limit on Waiting, and take it back In progress once
    /// one goes on.
    fn wait_out_limits(&mut self) {
        if self.is_secondary() {
            return;
        }
        let (Some(store), Some(work)) = (self.bots.shown(), self.bots.automations.as_ref()) else {
            return;
        };
        let now = jiff::Timestamp::now().as_second();
        let items = self.bots.items.iter();
        let items = items.filter(|i| {
            i.status == ItemStatus::InProgress || (i.limit_wait && i.status == ItemStatus::Waiting)
        });
        let mut moves: Vec<(u64, Option<String>)> = Vec::new();
        for item in items {
            let workers = crate::cli::live_worker_files(work, &item.links);
            // When each stopped worker is to go on; none as soon as one is not stopped.
            let stops: Option<Vec<(i64, bool)>> = workers
                .iter()
                .map(|file| {
                    let pane = self.panes.iter().find(|(_, pane)| {
                        file.is_some() && pane.status_file.as_ref() == file.as_ref()
                    })?;
                    self.limit_stop(*pane.0).filter(|&(at, _)| at > now)
                })
                .collect();
            let wait = stops
                .and_then(|stops| stops.into_iter().min())
                .map(|(at, goes_on)| limit_words(at, goes_on));
            let moving = wait.as_ref().map_or(item.limit_wait, |wait| {
                item.status == ItemStatus::InProgress || &item.wait != wait
            });
            if moving {
                moves.push((item.number, wait));
            }
        }
        if moves.is_empty() {
            return;
        }
        for (number, wait) in moves {
            if let Err(error) = store.items().usage_limit_wait(number, wait.as_deref(), now) {
                self.sidebar.report(error);
            }
        }
        self.read_items();
    }

    /// Give the items that were made for another chat the file that chat reports in, once it is there, and leave what
    /// they owe before that to that chat.
    fn find_chats_of_made_items(&mut self) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let waiting: Vec<(u64, String, String, bool)> = self
            .bots
            .items
            .iter()
            .filter(|item| item.chat.is_none())
            .filter_map(|item| {
                let session = item.session.clone()?;
                Some((
                    item.number,
                    item.bot.clone(),
                    session,
                    !item.owed.is_empty(),
                ))
            })
            .collect();
        let (mut changed, mut failed) = (false, Vec::new());
        for (number, folder, session, owes) in waiting {
            let file = self.panes.values().find_map(|pane| {
                let file = pane.status_file.as_ref()?;
                (conversation(file)? == session).then(|| file.clone())
            });
            let done = if let Some(file) = file {
                store.items().found_chat(number, file)
            } else if let Some(bot) = self.bots.list.iter().find(|bot| bot.folder == folder)
                && owes
                && !self.is_secondary()
            {
                store.items().take_owed(number).and_then(|owed| {
                    let words = owed.join(" ");
                    if words.is_empty() {
                        return Ok(());
                    }
                    ChatResults::new(&bot.home)
                        .owe_to(Owed {
                            key: format!("item:{number}"),
                            words,
                            chat: Some(OwedChat::Session(session.clone())),
                        })
                        .map_err(|error| error.to_string())
                })
            } else {
                continue;
            };
            if let Err(error) = done {
                failed.push(error);
            }
            changed = true;
        }
        for error in failed {
            self.sidebar.report(error);
        }
        if changed {
            self.read_items();
        }
    }

    pub(super) fn chat_of(&self, chat: Option<&PathBuf>, cx: &App) -> To {
        let Some(file) = chat else {
            return To::Gone;
        };
        let Some(pane) = self
            .panes
            .values()
            .find(|pane| pane.status_file.as_ref() == Some(file))
        else {
            return To::Gone;
        };
        let said = fs::read_to_string(file).unwrap_or_default();
        // After its agent ended a shell is there, which would run what is typed.
        if said.is_empty() || said.starts_with("exited") {
            To::Gone
        } else if Status::parse(&said) == Some(Status::Waiting)
            // Also one that is starting, or that left its shell without saying so.
            || !pane.view.read(cx).read_by(&self.reader(None))
        {
            To::Later
        } else {
            To::Pane(pane.view.clone())
        }
    }

    fn give_owed(
        &mut self,
        number: u64,
        folder: &str,
        chat: Option<&PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = self.chat_of(chat, cx);
        let here = self.bot_here().filter(|bot| bot.folder == folder).cloned();
        // What is of a chat that is gone goes to the Home Chat, in the home that is shown.
        let waits = match (&to, &here) {
            (To::Later, _) | (To::Gone, None) => true,
            (To::Gone, Some(bot)) => matches!(self.home_chat_of(bot, cx), To::Later),
            (To::Pane(_), _) => false,
        };
        if waits {
            return;
        }
        let Some(store) = self.bots.shown() else {
            return;
        };
        // Another window may have given it by now.
        let owed = store.items().take_owed(number).unwrap_or_default();
        self.read_items();
        if owed.is_empty() {
            return;
        }
        // One line, so that no part of it is entered by itself.
        let said: String = owed.join(" ").chars().filter(|c| !c.is_control()).collect();
        match (to, here) {
            (To::Pane(view), _) => {
                if !view.read(cx).say(&self.reader(None), &said) {
                    // It stopped reading just now: what it is owed stays so.
                    if let Some(store) = self.bots.shown()
                        && let Err(error) = store.items().owe_again(number, owed)
                    {
                        self.sidebar.report(error);
                    }
                    self.read_items();
                }
            }
            (_, Some(bot)) => {
                self.say_to_home(&bot, &said, window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn answer_item(
        &mut self,
        number: u64,
        answer: ItemAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(store) = self.bots.shown() else {
            return false;
        };
        let done = store
            .items()
            .answer(number, answer, Timestamp::now().as_second());
        let ok = done.is_ok();
        if let Some(page) = self.page_mut() {
            page.problem = done.err();
        }
        self.follow_items(window, cx);
        // With nothing asked any more, the field asks for no option.
        let asked = self.asks(number);
        if let Some(page) = self.page_here().map(|(_, page)| page.item_input.clone()) {
            Self::say_in(&page, asked, window, cx);
        }
        cx.notify();
        ok
    }

    fn asks(&self, number: u64) -> bool {
        let mut items = self.bots.items.iter();
        items.any(|item| item.number == number && item.asked().next().is_some())
    }

    /// What the field of an item says while it is empty.
    fn say_in(input: &Entity<TextareaState>, asked: bool, window: &mut Window, cx: &mut App) {
        let words = if asked {
            tr("Reply or pick an option")
        } else {
            tr("Add a comment…")
        };
        input.update(cx, |input, cx| input.set_placeholder(words, window, cx));
    }

    /// Send what is typed, or else the options that are picked, to the item that is open.
    pub(super) fn send_item_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, page)) = self.page_here() else {
            return;
        };
        let Some(number) = page.item_open else {
            return;
        };
        let input = page.item_input.clone();
        let words = input.read(cx).value().trim().to_owned();
        let picked = page.picked.clone();
        let files = page.list.files.clone();
        if !files.is_empty() {
            let Some(store) = self.bots.shown() else {
                return;
            };
            let done = store
                .items()
                .comment(number, &words, &files, Timestamp::now().as_second());
            let sent = done.is_ok();
            if let Some(page) = self.page_mut() {
                page.problem = done.err();
                if sent {
                    page.list.files.clear();
                }
            }
            if sent {
                self.clear_item_field(&input, number, window, cx);
            }
            self.follow_items(window, cx);
            cx.notify();
        } else if words.is_empty() && !picked.is_empty() {
            let question = picked[0].0;
            let labels: Vec<&str> = picked
                .iter()
                .filter(|(q, _)| *q == question)
                .map(|(_, label)| label.as_str())
                .collect();
            let answer = ItemAnswer::Pick(question, labels.join(", "));
            if self.answer_item(number, answer, window, cx)
                && let Some(page) = self.page_mut()
            {
                page.picked.retain(|(q, _)| *q != question);
            }
        } else if !words.is_empty()
            && self.answer_item(number, ItemAnswer::Words(words), window, cx)
        {
            self.clear_item_field(&input, number, window, cx);
        }
    }

    /// Empty the field of the item `number`, whose words were sent.
    fn clear_item_field(
        &mut self,
        input: &Entity<TextareaState>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.bots.drafts.keep(&item_draft(number), "");
    }

    /// Read what was written and not sent, for the fields that keep it.
    pub(super) fn read_drafts(&mut self) {
        if let Some(file) = self.bots.shown().map(orcxide_core::Bots::drafts_file) {
            self.bots.drafts.read(file);
        }
    }

    /// Keep what is written of the item that is open.
    pub(super) fn keep_item_draft(&mut self, cx: &App) {
        let Some((_, page)) = self.page_here() else {
            return;
        };
        let Some(number) = page.item_open else {
            return;
        };
        let text = page.item_input.read(cx).value().to_string();
        self.read_drafts();
        self.bots.drafts.keep(&item_draft(number), &text);
    }

    /// The work that is still open for an item: workers that run, waits that will wake the bot, and pull requests
    /// that were last seen open.
    pub(super) fn open_work(&self, item: &Item) -> Vec<String> {
        let mut open = Vec::new();
        if let Some(store) = self.bots.automations.as_ref() {
            open = crate::cli::running_workers(store, &item.links);
            open.extend(link_facts::active_waits(store, &item.links));
        }
        let pulls = item.links.iter().filter_map(|link| {
            let (repo, number) = link_pull(link)?;
            match self.bots.linked.get(link)?.0 {
                Some(Fact::Pull { state, .. }) if state.open() => {
                    Some(format!("{repo}#{number} ({})", state.name()))
                }
                _ => None,
            }
        });
        open.extend(pulls);
        open
    }

    /// Ask GitHub about the pull requests and issues that the items of the shown bot link.
    pub(super) fn read_facts(&mut self, cx: &Context<Self>) {
        if self.bots.reading_facts {
            return;
        }
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let now = Instant::now();
        let mut links: Vec<String> = self
            .bots
            .items
            .iter()
            .filter(|item| item.bot == folder && item.status.open())
            .flat_map(|item| &item.links)
            .filter(|link| link_pull(link).is_some() || link_issue(link).is_some())
            .filter(|link| {
                let read = self.bots.linked.get(*link);
                read.is_none_or(|(_, at)| now.duration_since(*at) >= FACT_AGE)
            })
            .cloned()
            .collect();
        links.sort();
        links.dedup();
        let Some(directory) = self.bot_here().map(|bot| bot.home.clone()) else {
            return;
        };
        if links.is_empty() {
            return;
        }
        let gh = Gh::new(&self.gh_program, directory);
        self.bots.reading_facts = true;
        let read = cx.background_spawn(async move {
            links
                .into_iter()
                .map(|link| {
                    let fact = link_facts::read(&gh, &link);
                    (link, fact)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.bots.reading_facts = false;
                let now = Instant::now();
                for (link, fact) in read {
                    this.bots.linked.insert(link, (fact, now));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The pull requests and issues of an item, each a chip that opens it.
    pub(super) fn link_chips(&self, item: &Item, of: &'static str, cx: &Context<Self>) -> Div {
        let number = item.number;
        let chips = item.links.iter().enumerate().filter_map(|(at, link)| {
            let (repo, n, path) = link_pull(link)
                .map(|(repo, n)| (repo, n, "pull"))
                .or_else(|| link_issue(link).map(|(repo, n)| (repo, n, "issues")))?;
            let fact = self
                .bots
                .linked
                .get(link)
                .and_then(|(fact, _)| fact.as_ref());
            let kind = if path == "pull" {
                tr("PR")
            } else {
                tr("Issue")
            };
            let mut words = vec![format!("{kind} #{n}")];
            let mut failed = false;
            match fact {
                Some(Fact::Pull { state, checks, .. }) => {
                    words.push(
                        match state {
                            PullState::Open => tr("Open"),
                            PullState::Draft => tr("Draft"),
                            PullState::Merged => tr("Merged"),
                            PullState::Closed => tr("Closed"),
                        }
                        .to_owned(),
                    );
                    failed = matches!(checks, Checks::Failed);
                    let checks = match checks {
                        Checks::None => None,
                        Checks::Passed => Some(tr("Checks passed")),
                        Checks::Running => Some(tr("Checks running")),
                        Checks::Failed => Some(tr("Checks failed")),
                    };
                    words.extend(checks.map(str::to_owned));
                }
                Some(Fact::Issue { open, .. }) => {
                    words.push(if *open { tr("Open") } else { tr("Closed") }.to_owned());
                }
                None => {}
            }
            let url = format!("https://github.com/{repo}/{path}/{n}");
            let id = SharedString::from(format!("chip-{of}-{number}-{at}"));
            Some(
                div()
                    .id(id.clone())
                    .debug_selector(move || id.to_string())
                    .px_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .cursor_pointer()
                    .when(failed, |chip| chip.text_color(cx.theme().danger))
                    .child(words.join(" · "))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
        });
        div().flex().flex_wrap().gap_1().px_2().children(chips)
    }

    /// Take files to go with the next comment on the open item.
    pub(super) fn attach_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(page) = self.page_mut() else {
            return;
        };
        for file in files {
            if !page.list.files.contains(&file) {
                page.list.files.push(file);
            }
        }
        cx.notify();
    }

    fn pick_files(cx: &Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(files))) = chosen.await {
                this.update(cx, |this, cx| this.attach_files(files, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn snooze_item(&mut self, number: u64, until: Option<i64>, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let done = store
            .items()
            .snooze(number, until, Timestamp::now().as_second());
        if let Some(page) = self.page_mut() {
            if done.is_ok() {
                page.list.picking = None;
            }
            page.problem = done.err();
        }
        self.read_items();
        cx.notify();
    }

    /// Show a calendar and a time, to snooze until then.
    fn choose_time(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picking = Picking::new(window, cx);
        if let Some(page) = self.page_mut() {
            page.list.picking = Some(picking);
        }
        cx.notify();
    }

    /// The time that is being picked for `of`.
    fn picking_of(&mut self, of: &Snoozed) -> Option<&mut Picking> {
        match of {
            Snoozed::Item(_) => self.page_mut().and_then(|p| p.list.picking.as_mut()),
            Snoozed::Thread(key) => self.kept.threads.picking_of(key),
        }
    }

    pub(super) fn toggle_item(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.asks(number);
        let Some(page) = self.page_mut() else {
            return;
        };
        page.item_open = (page.item_open != Some(number)).then_some(number);
        // The keys of the item act from within it.
        if page.item_open.is_some() {
            page.item_focus.focus(window, cx);
        }
        page.picked.clear();
        page.marked = None;
        page.list.files.clear();
        page.list.picking = None;
        let input = page.item_input.clone();
        let open = page.item_open;
        Self::say_in(&input, asked, window, cx);
        self.read_drafts();
        let draft =
            open.map_or_default(|number| self.bots.drafts.get(&item_draft(number)).to_owned());
        input.update(cx, |input, cx| input.set_value(draft, window, cx));
        cx.notify();
    }

    pub(super) fn worker_rows_of(page: &BotPage, cx: &Context<Self>) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        (!page.workers.is_empty()).then(|| {
            let rows = page.workers.iter().map(|(title, status, _)| {
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .child(div().truncate().child(title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(worker_status(status)),
                    )
            });
            div()
                .pt_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .child(tr("Workers")),
                )
                .children(rows)
        })
    }

    /// The times an item can be hidden until, or the way back from that.
    fn snooze_row(item: &Item, page: &BotPage, cx: &Context<Self>) -> Div {
        let number = item.number;
        let zone = TimeZone::system();
        let now = Timestamp::now();
        let row = div().flex().flex_wrap().items_center().gap_1();
        if item.snoozed(now.as_second()) {
            let back = button("item-unsnooze", tr("Unsnooze"), false, cx)
                .debug_selector(|| "item-unsnooze".to_owned())
                .on_click(cx.listener(move |this, _, _, cx| this.snooze_item(number, None, cx)));
            let until = item
                .snoozed_until
                .and_then(|at| Timestamp::from_second(at).ok());
            let until =
                until.map_or_default(|at| zone.to_datetime(at).strftime("%F %R").to_string());
            return row.child(trf("Snoozed until {}", &[&until])).child(back);
        }
        let label = div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(tr("Snooze"));
        let presets = snooze_presets(zone.to_datetime(now), &zone)
            .into_iter()
            .map(|(id, words, until)| {
                button(id, words, false, cx)
                    .debug_selector(move || id.to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.snooze_item(number, Some(until), cx);
                    }))
            });
        let custom = button("snooze-custom", tr("Custom time"), false, cx)
            .debug_selector(|| "snooze-custom".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.choose_time(window, cx)));
        let row = row.child(label).children(presets).child(custom);
        match &page.list.picking {
            Some(picking) => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(row)
                .child(Self::time_picker(&Snoozed::Item(number), picking, cx)),
            None => row,
        }
    }

    /// A calendar, a time of day in quarter hours, and the button that snoozes until then.
    pub(super) fn time_picker(of: &Snoozed, picking: &Picking, cx: &Context<Self>) -> Div {
        let step = |key: &'static str, words: &'static str, by: i64, cx: &Context<Self>| {
            let of = of.clone();
            button(key, words, false, cx)
                .debug_selector(move || key.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(picking) = this.picking_of(&of) {
                        picking.minutes = (picking.minutes + by).rem_euclid(24 * 60);
                        cx.notify();
                    }
                }))
        };
        let minutes = picking.minutes;
        let until = match picking.calendar.read(cx).date() {
            Date::Single(Some(day)) => TimeZone::system()
                .to_timestamp(day.at(0, 0, 0, 0).saturating_add(minutes.minutes()))
                .ok()
                .map(Timestamp::as_second),
            _ => None,
        };
        let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
        let target = of.clone();
        let set = button("snooze-until", tr("Snooze"), true, cx)
            .debug_selector(|| "snooze-until".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(until) = until else {
                    return;
                };
                match &target {
                    Snoozed::Item(number) => this.snooze_item(*number, Some(until), cx),
                    Snoozed::Thread(key) => {
                        let until = u64::try_from(until).unwrap_or(0) * 1000;
                        this.snooze_thread(key, Some(until), cx);
                    }
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Calendar::new(&picking.calendar).small())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(tr("Time"))
                    .child(step("hour-back", "−1h", -60, cx))
                    .child(step("quarter-back", "−15m", -15, cx))
                    .child(time)
                    .child(step("quarter-on", "+15m", 15, cx))
                    .child(step("hour-on", "+1h", 60, cx)),
            )
            .child(div().flex().justify_end().child(set))
    }

    /// What happened with an item, in the order it did: what was said and done, and when its workers started and
    /// ended, as their own records say.
    fn item_activity(&self, bot: &Bot, item: &Item, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let now = u64::try_from(Timestamp::now().as_second()).unwrap_or_default();
        let ago = |at: i64| time_ago(u64::try_from(at).unwrap_or_default(), now);
        let line = |text: String| div().text_xs().text_color(muted).child(text);
        let number = item.number;
        let mut entries: Vec<(i64, Div)> = item
            .events
            .iter()
            .enumerate()
            .map(|(n, event)| {
                let who = if event.owner {
                    tr("You").to_owned()
                } else {
                    bot.name.clone()
                };
                let said = line(format!("{who}: {} · {}", event.text, ago(event.at)));
                let files = event.files.iter().enumerate().map(|(m, file)| {
                    let id = SharedString::from(format!("file-{number}-{n}-{m}"));
                    let name = file
                        .file_name()
                        .map_or_default(|name| name.to_string_lossy().into_owned());
                    let shown = if is_image(file) {
                        img(file.clone())
                            .max_w(px(220.))
                            .max_h(px(140.))
                            .into_any_element()
                    } else {
                        div().text_xs().underline().child(name).into_any_element()
                    };
                    let file = file.clone();
                    div()
                        .id(id.clone())
                        .debug_selector(move || id.to_string())
                        .cursor_pointer()
                        .child(shown)
                        .on_click(move |_, _, cx| cx.open_with_system(&file))
                });
                (event.at, div().child(said).children(files))
            })
            .collect();
        if let Some(store) = self.bots.automations.as_ref() {
            for worker in crate::cli::linked_workers(store, &item.links) {
                let title = &worker.title;
                if let Some(at) = worker.started {
                    let words = trf("Worker started: {}", &[title]);
                    entries.push((at, div().child(line(format!("{words} · {}", ago(at))))));
                }
                if let Some(at) = worker.ended {
                    let words = if worker.failed {
                        let failed = trf("Worker failed: {}", &[title]);
                        match &worker.reason {
                            Some(reason) => format!("{failed} — {reason}"),
                            None => failed,
                        }
                    } else {
                        trf("Worker done: {}", &[title])
                    };
                    entries.push((at, div().child(line(format!("{words} · {}", ago(at))))));
                }
            }
        }
        // Stable, so that what happened at once stays as it was written.
        entries.sort_by_key(|&(at, _)| at);
        entries.into_iter().map(|(_, entry)| entry).collect()
    }

    /// Who acts on an item, with the others it can be given to.
    fn assignee_row(&self, bot: &Bot, item: &Item, cx: &Context<Self>) -> Div {
        let number = item.number;
        let name = if item.assigned_owner {
            tr("You").to_owned()
        } else {
            bot.name.clone()
        };
        let give = |id: String, words: String, to: Option<String>, cx: &Context<Self>| {
            let selector = id.clone();
            button(SharedString::from(id), words, false, cx)
                .debug_selector(move || selector)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.give_item(number, to.as_deref(), window, cx);
                }))
        };
        let owner = (!item.assigned_owner)
            .then(|| give("assign-you".to_owned(), tr("You").to_owned(), None, cx));
        let bots = self
            .bots
            .list
            .iter()
            .filter(|other| other.folder != bot.folder || item.assigned_owner)
            .map(|other| {
                let id = format!("assign-{}", other.folder);
                give(id, other.name.clone(), Some(other.folder.clone()), cx)
            });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_xs()
            .child(trf("Assignee: {}", &[&name]))
            .children(owner)
            .children(bots)
    }

    /// Give an item to a bot, or to the owner without one.
    fn give_item(
        &mut self,
        number: u64,
        to: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let now = Timestamp::now().as_second();
        let done = to.map_or_else(
            || store.items().assign_owner(None, number, now),
            |to| store.items().reassign(None, number, to, None, now),
        );
        if let Some(page) = self.page_mut() {
            page.problem = done.err();
        }
        self.follow_items(window, cx);
        cx.notify();
    }

    /// Back to the items, and on to the one before or after in the list.
    fn item_keys(view: Div, number: u64, listed: &Rc<[u64]>, cx: &Context<Self>) -> Div {
        let (before, after) = (listed.clone(), listed.clone());
        view.on_action(cx.listener(move |this, _: &BotItemBack, window, cx| {
            this.toggle_item(number, window, cx);
        }))
        .on_action(cx.listener(move |this, _: &BotItemPrevious, window, cx| {
            if let Some(other) = neighbour(&before, number, -1) {
                this.toggle_item(other, window, cx);
            }
        }))
        .on_action(cx.listener(move |this, _: &BotItemNext, window, cx| {
            if let Some(other) = neighbour(&after, number, 1) {
                this.toggle_item(other, window, cx);
            }
        }))
    }

    /// The place of the open item in the list, and the arrows to the ones around it.
    fn item_stepper(number: u64, listed: &[u64], cx: &Context<Self>) -> Div {
        let at = listed.iter().position(|&listed| listed == number);
        let arrow = |id: &'static str, icon: IconName, label: &'static str, step: isize| {
            let other = neighbour(listed, number, step);
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(label))
                .disabled(other.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(other) = other {
                        this.toggle_item(other, window, cx);
                    }
                }))
        };
        let place = at.map(|at| {
            let (at, all) = ((at + 1).to_string(), listed.len().to_string());
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{at} / {all}"))
        });
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .children(place)
            .child(arrow(
                "item-previous",
                IconName::ChevronUp,
                "Previous item",
                -1,
            ))
            .child(arrow("item-next", IconName::ChevronDown, "Next item", 1))
    }

    pub(super) fn bot_item_view(
        &self,
        bot: &Bot,
        item: &Item,
        page: &BotPage,
        listed: &Rc<[u64]>,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let number = item.number;
        let detail = |text: String| div().text_xs().text_color(muted).child(text);
        let done_means = (!item.done_means.is_empty())
            .then(|| detail(format!("{}: {}", tr("Done means"), item.done_means)));
        let activity = self.item_activity(bot, item, cx);
        let questions = Self::asked_rows(item, page, cx);
        let open = item.status.open();
        let snooze = open.then(|| Self::snooze_row(item, page, cx));
        let assignee = open.then(|| self.assignee_row(bot, item, cx));
        let moves = Self::move_buttons("move", &[number], Some(item.status), cx);
        let chosen = page.list.files.iter().enumerate().map(|(at, file)| {
            let file = file.clone();
            let name = file
                .file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned());
            let id = SharedString::from(format!("unattach-{at}"));
            div()
                .id(id.clone())
                .debug_selector(move || id.to_string())
                .text_xs()
                .cursor_pointer()
                .child(format!("{name} ×"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = this.page_mut() {
                        page.list.files.retain(|other| *other != file);
                    }
                    cx.notify();
                }))
        });
        let actions = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_1()
            .child(
                button("item-attach", tr("Attach…"), false, cx)
                    .debug_selector(|| "item-attach".to_owned())
                    .on_click(cx.listener(|_, _, _, cx| Self::pick_files(cx))),
            )
            .children(open.then(|| {
                button("item-cancel", tr("Cancel item"), false, cx)
                    .debug_selector(|| "item-cancel".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_move(vec![number], ItemStatus::Canceled, window, cx);
                    }))
            }))
            .children(open.then(|| {
                button("item-done", tr("Done"), false, cx)
                    .debug_selector(|| "item-done".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_move(vec![number], ItemStatus::Done, window, cx);
                    }))
            }))
            .child(
                button("item-comment", tr("Comment"), true, cx)
                    .debug_selector(|| "item-comment".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_item_words(window, cx);
                    })),
            );
        let others = item
            .links
            .iter()
            .filter(|link| link_pull(link).is_none() && link_issue(link).is_none());
        div()
            .key_context("BotItem")
            .track_focus(&page.item_focus)
            .map(|view| Self::item_keys(view, number, listed, cx))
            .map(|view| Self::item_answer_keys(view, number, cx))
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .child(Self::item_stepper(number, listed, cx))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach_files(paths.paths().to_vec(), cx);
            }))
            .when(!item.description.is_empty(), |view| {
                view.child(div().text_xs().child(item.description.clone()))
            })
            .children(done_means)
            .when(!item.wait.is_empty(), |view| {
                view.child(detail(item.wait.clone()))
            })
            .child(self.link_chips(item, "view", cx))
            .children(others.cloned().map(detail))
            .children(assignee)
            .children(activity)
            .children(questions)
            .child(moves)
            .children(snooze)
            .child(self.comment_box(page, cx))
            .children(chosen)
            .child(actions)
    }

    /// The questions of `item` that wait.
    fn asked_rows(item: &Item, page: &BotPage, cx: &Context<Self>) -> Vec<Div> {
        let rows = item.asked().enumerate().map(|(nth, asked)| {
            // The keys answer the first that waits.
            let marked = page.marked.filter(|_| nth == 0);
            Self::question_rows(item.number, asked, marked, page, cx)
        });
        rows.collect()
    }

    fn comment_box(&self, page: &BotPage, cx: &Context<Self>) -> Div {
        let pasted = cx.weak_entity();
        // A pasted picture or file goes with the comment, as an attached one does.
        let input = Textarea::new(&page.item_input)
            .small()
            .on_paste(move |item, _, cx| {
                let attached = pasted.update(cx, |this, cx| {
                    let files = this.clipboard_files(item, cx);
                    let found = !files.is_empty();
                    this.attach_files(files, cx);
                    found
                });
                attached.unwrap_or(false)
            });
        let listening = self.composer_controls().dictation;
        let mic = bot_field::mic_button("item-dictate", &page.item_input, listening, cx);
        div()
            .debug_selector(|| "item-comment-box".to_owned())
            .flex()
            .items_end()
            .gap_1()
            .child(div().flex_1().min_w_0().child(input))
            .children(mic)
    }

    /// One question that waits, with its quick replies.
    fn question_rows(
        number: u64,
        (at, question): (usize, &ItemQuestion),
        marked: Option<usize>,
        page: &BotPage,
        cx: &Context<Self>,
    ) -> Div {
        let detail = |text: String| {
            let muted = cx.theme().muted_foreground;
            div().text_xs().text_color(muted).child(text)
        };
        let options = question.options.iter().enumerate().map(|(n, option)| {
            let label = option.label.clone();
            let picked = page.picked.contains(&(at, label.clone()));
            let multi = question.multi;
            let said = if question.recommended == Some(n) {
                format!("{label} · {}", tr("Recommended"))
            } else {
                label.clone()
            };
            let id = SharedString::from(format!("option-{number}-{at}-{n}"));
            div()
                .child(
                    button(id, said, picked || marked == Some(n), cx)
                        .debug_selector(move || format!("option-{at}-{n}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !multi {
                                let answer = ItemAnswer::Pick(at, label.clone());
                                this.answer_item(number, answer, window, cx);
                            } else if let Some(page) = this.page_mut() {
                                let pick = (at, label.clone());
                                match page.picked.iter().position(|p| *p == pick) {
                                    Some(found) => drop(page.picked.remove(found)),
                                    None => page.picked.push(pick),
                                }
                                cx.notify();
                            }
                        })),
                )
                .children(option.detail.clone().map(detail))
        });
        div()
            .pt_1()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(question.prompt.clone()),
            )
            .children(options)
    }
}

/// Later today, Tomorrow 9 AM, Monday 9 AM and In a week, without those that are the same time, after Orca
/// (`src/shared/bots/items/bot-item-snooze.ts` at commit 1809e79ac12c, Copyright (c) 2026 Lovecast Inc., MIT
/// License: see `licenses/orca-MIT.txt`).
fn snooze_presets(now: DateTime, zone: &TimeZone) -> Vec<(&'static str, String, i64)> {
    let at = |days: i64, hour: i64| {
        let day = now.date().saturating_add(days.days());
        let from = day.at(0, 0, 0, 0).saturating_add(hour.hours());
        Some(zone.to_timestamp(from).ok()?.as_second())
    };
    let hour = i64::from(now.hour());
    // Past five, six o'clock is too close to be later.
    let later = if hour < 17 {
        (tr("Later today").to_owned(), at(0, 18))
    } else {
        let next = hour + 3 + i64::from(now.minute() > 0);
        (trf("In {} hours", &["3"]), at(0, next))
    };
    let monday = 7 - i64::from(now.weekday().to_monday_zero_offset());
    let all = [
        ("snooze-later", later.0, later.1),
        ("snooze-tomorrow", tr("Tomorrow").to_owned(), at(1, 9)),
        ("snooze-monday", tr("Monday").to_owned(), at(monday, 9)),
        ("snooze-week", tr("In a week").to_owned(), at(7, 9)),
    ];
    let mut found: Vec<(&'static str, String, i64)> = Vec::new();
    for (id, words, until) in all {
        if let Some(until) = until
            && found.iter().all(|(_, _, other)| *other != until)
        {
            found.push((id, words, until));
        }
    }
    found
}

#[cfg(test)]
mod stepping_tests {
    use super::neighbour;

    #[test]
    fn previous_and_next_stop_at_the_ends_of_the_list() {
        let listed = [3, 1, 2];
        assert_eq!(neighbour(&listed, 1, -1), Some(3));
        assert_eq!(neighbour(&listed, 1, 1), Some(2));
        assert_eq!(neighbour(&listed, 3, -1), None);
        assert_eq!(neighbour(&listed, 2, 1), None);
        assert_eq!(neighbour(&listed, 9, 1), None);
    }
}

#[cfg(test)]
mod asked_tests {
    use super::newly_asks;
    use orcxide_core::{Item, ItemEvent, ItemStatus};

    #[test]
    fn a_question_of_the_bot_is_told_once() {
        let event = |owner| ItemEvent {
            at: 1,
            owner,
            text: "asked".to_owned(),
            files: Vec::new(),
        };
        let mut item = Item {
            number: 1,
            status: ItemStatus::NeedsYou,
            events: vec![event(false)],
            ..Item::default()
        };
        assert!(newly_asks(&[], &item));
        assert!(!newly_asks(std::slice::from_ref(&item), &item));
        let before = Item {
            status: ItemStatus::InProgress,
            ..item.clone()
        };
        assert!(newly_asks(std::slice::from_ref(&before), &item));
        // What the owner moved themselves is no news to them.
        item.events.push(event(true));
        assert!(!newly_asks(&[before], &item));
    }
}
