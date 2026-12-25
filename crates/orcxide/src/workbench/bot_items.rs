// The items of a bot on its page follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/items/BotItemsSection.tsx
//   src/renderer/src/components/bots/items/BotItemView.tsx
//   src/renderer/src/components/bots/items/BotItemQuickReplyRows.tsx
//   src/renderer/src/components/bots/BotFolderRow.tsx (how many need you)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot is doing for its owner: what needs an answer first, the answers, and the workers it started. What the
//! owner says is given to the chat that asked, or to a new one when that is gone.

use std::fs;
use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use orcxide_core::{Bot, Item, ItemAnswer, ItemQuestion, ItemStatus};

use super::Workbench;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::i18n::{tr, trf};
use crate::status::Status;

fn status_name(status: ItemStatus) -> &'static str {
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

impl Workbench {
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

    pub(super) fn chat_of(&self, chat: Option<&PathBuf>) -> To {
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
        } else if Status::parse(&said) == Some(Status::Waiting) {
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
        let to = self.chat_of(chat);
        let here = self.bot_here().filter(|bot| bot.folder == folder).cloned();
        // What is of a chat that is gone goes to the Home Chat, in the home that is shown.
        let waits = match (&to, &here) {
            (To::Later, _) | (To::Gone, None) => true,
            (To::Gone, Some(bot)) => matches!(self.home_chat_of(bot), To::Later),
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
            (To::Pane(view), _) => view.read(cx).say(&said),
            (_, Some(bot)) => {
                self.say_to_home(&bot, &said, window, cx);
            }
            _ => {}
        }
    }

    fn answer_item(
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
    fn say_in(input: &Entity<InputState>, asked: bool, window: &mut Window, cx: &mut App) {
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
        if words.is_empty() && !picked.is_empty() {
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
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn finish_item(&mut self, number: u64, status: ItemStatus, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let done = store
            .items()
            .close(number, status, Timestamp::now().as_second());
        if let Some(page) = self.page_mut() {
            page.problem = done.err();
        }
        cx.notify();
    }

    /// The workers that still run for an item.
    fn running_for(&self, item: &Item) -> Vec<String> {
        let store = self.bots.automations.as_ref();
        store.map_or_default(|store| crate::cli::running_workers(store, &item.links))
    }

    /// Done closes at once, unless workers still run for the item: then they are named first.
    fn ask_done_item(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let number = item.number;
        let running = self.running_for(item);
        if running.is_empty() {
            self.finish_item(number, ItemStatus::Done, cx);
            self.follow_items(window, cx);
            return;
        }
        let mut lines = vec![Line::Item(item.title.clone())];
        lines.extend(running.into_iter().map(Line::Item));
        let done = Choice::new("done-item", "Done", false, move |this, window, cx| {
            this.finish_item(number, ItemStatus::Done, cx);
            this.follow_items(window, cx);
        });
        let title = trf("Item #{} still has workers running", &[&number.to_string()]);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![done], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn ask_cancel_stale(&mut self, stale: &[Item], window: &mut Window, cx: &mut Context<Self>) {
        let numbers: Vec<u64> = stale.iter().map(|item| item.number).collect();
        let mut lines: Vec<Line> = stale
            .iter()
            .map(|item| Line::Item(format!("#{} {}", item.number, item.title)))
            .collect();
        lines.push(Line::Item(tr("Nothing is deleted.").to_owned()));
        let title = trf("Cancel {} stale items?", &[&numbers.len().to_string()]);
        let cancel = Choice::new(
            "cancel-stale",
            "Cancel all",
            true,
            move |this, window, cx| {
                if let Some(store) = this.bots.shown() {
                    let done = store
                        .items()
                        .cancel_stale(&numbers, Timestamp::now().as_second());
                    if let Some(page) = this.page_mut() {
                        page.problem = done.err();
                    }
                }
                this.follow_items(window, cx);
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![cancel], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn snooze_item(&mut self, number: u64, until: Option<i64>, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let done = store
            .items()
            .snooze(number, until, Timestamp::now().as_second());
        if let Some(page) = self.page_mut() {
            page.problem = done.err();
        }
        self.read_items();
        cx.notify();
    }

    fn ask_cancel_item(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let number = item.number;
        let mut lines = vec![Line::Item(item.title.clone())];
        lines.extend(self.running_for(item).into_iter().map(Line::Item));
        let cancel = Choice::new(
            "cancel-item",
            "Cancel item",
            true,
            move |this, window, cx| {
                this.finish_item(number, ItemStatus::Canceled, cx);
                this.follow_items(window, cx);
            },
        );
        let title = trf("Cancel item #{}?", &[&number.to_string()]);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![cancel], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn toggle_item(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.asks(number);
        let Some(page) = self.page_mut() else {
            return;
        };
        page.item_open = (page.item_open != Some(number)).then_some(number);
        page.picked.clear();
        let input = page.item_input.clone();
        Self::say_in(&input, asked, window, cx);
        input.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    /// The open items of the bot, what needs the owner first, and then its workers.
    pub(super) fn item_rows(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let heading = |text: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(tr(text))
        };
        let mut items: Vec<&Item> = self
            .bots
            .items
            .iter()
            .filter(|item| item.bot == bot.folder && item.status.open())
            .collect();
        items.sort_by_key(|item| item.status != ItemStatus::NeedsYou);
        let now = Timestamp::now().as_second();
        let (snoozed, items): (Vec<&Item>, Vec<&Item>) =
            items.into_iter().partition(|item| item.snoozed(now));
        let (stale, items): (Vec<&Item>, Vec<&Item>) = items
            .into_iter()
            .partition(|item| item.stale(now) && self.running_for(item).is_empty());
        let none = (items.is_empty() && snoozed.is_empty() && stale.is_empty()).then(|| {
            div().text_xs().text_color(muted).child(trf(
                "No items yet. When {} takes something on, it shows up here.",
                &[&bot.name],
            ))
        });
        let row = |item| Self::item_row(bot, item, page, cx);
        let rows = items.into_iter().map(row);
        let snoozed = (!snoozed.is_empty()).then(|| {
            let rows = snoozed.into_iter().map(row);
            div().pt_2().child(heading("Snoozed")).children(rows)
        });
        let stale = (!stale.is_empty()).then(|| {
            let all: Vec<Item> = stale.iter().map(|&item| item.clone()).collect();
            let cancel = button("cancel-stale-items", tr("Cancel all"), false, cx)
                .debug_selector(|| "cancel-stale-items".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_cancel_stale(&all, window, cx);
                }));
            let head = div()
                .flex()
                .justify_between()
                .child(heading("Stale"))
                .child(cancel);
            div()
                .pt_2()
                .child(head)
                .children(stale.into_iter().map(row))
        });
        let workers = (!page.workers.is_empty()).then(|| {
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
            div().pt_2().child(heading("Workers")).children(rows)
        });
        div()
            .flex()
            .flex_col()
            .child(heading("Items"))
            .children(none)
            .child(
                div()
                    .id("bot-items")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(rows)
                    .children(snoozed)
                    .children(stale)
                    .children(workers),
            )
    }

    /// The times an item can be hidden until, or the way back from that.
    fn snooze_row(item: &Item, cx: &Context<Self>) -> Div {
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
        row.child(label).children(presets)
    }

    fn item_row(bot: &Bot, item: &Item, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let number = item.number;
        let needs = item.status == ItemStatus::NeedsYou;
        let head = div()
            .id(("item", number))
            .debug_selector(move || format!("item-{number}"))
            .flex()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().text_color(muted).child(format!("#{number}")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(item.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(if needs { cx.theme().warning } else { muted })
                    .child(status_name(item.status)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_item(number, window, cx);
            }));
        let open =
            (page.item_open == Some(number)).then(|| Self::bot_item_view(bot, item, page, cx));
        div().child(head).children(open)
    }

    fn bot_item_view(bot: &Bot, item: &Item, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let number = item.number;
        let detail = |text: String| div().text_xs().text_color(muted).child(text);
        let done_means = (!item.done_means.is_empty())
            .then(|| detail(format!("{}: {}", tr("Done means"), item.done_means)));
        let activity = item.events.iter().map(|event| {
            let who = if event.owner {
                tr("You").to_owned()
            } else {
                bot.name.clone()
            };
            detail(format!("{who}: {}", event.text))
        });
        let questions = item
            .asked()
            .map(|asked| Self::question_rows(number, asked, page, cx));
        let shown = item.clone();
        let snooze = Self::snooze_row(item, cx);
        let actions = div()
            .flex()
            .justify_end()
            .gap_1()
            .child(
                button("item-cancel", tr("Cancel item"), false, cx)
                    .debug_selector(|| "item-cancel".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_cancel_item(&shown, window, cx);
                    })),
            )
            .child(
                button("item-done", tr("Done"), false, cx)
                    .debug_selector(|| "item-done".to_owned())
                    .on_click(cx.listener({
                        let shown = item.clone();
                        move |this, _, window, cx| this.ask_done_item(&shown, window, cx)
                    })),
            )
            .child(
                button("item-comment", tr("Comment"), true, cx)
                    .debug_selector(|| "item-comment".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_item_words(window, cx);
                    })),
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .when(!item.description.is_empty(), |view| {
                view.child(div().text_xs().child(item.description.clone()))
            })
            .children(done_means)
            .when(!item.wait.is_empty(), |view| {
                view.child(detail(item.wait.clone()))
            })
            .children(item.links.iter().cloned().map(detail))
            .children(activity)
            .children(questions)
            .child(snooze)
            .child(Input::new(&page.item_input).small())
            .child(actions)
    }

    /// One question that waits, with its quick replies.
    fn question_rows(
        number: u64,
        (at, question): (usize, &ItemQuestion),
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
                    button(id, said, picked, cx)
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
