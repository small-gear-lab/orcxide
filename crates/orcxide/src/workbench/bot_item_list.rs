// The list of the items of a bot follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/bots/bot-item-groups.ts (the groups, their order, which start folded, how many rows show)
//   src/shared/bots/items/bot-items-search.ts
//   src/renderer/src/components/bots/items/BotItemsList.tsx
//   src/renderer/src/components/bots/items/BotItemSelectionPill.tsx
//   src/renderer/src/components/bots/items/BotItemsFilter.tsx
//   src/renderer/src/components/bots/items/BotItemStatusNoteDialog.tsx
//   src/renderer/src/components/bots/items/BotItemStaleCancelConfirm.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The items of a bot in groups that fold, with a search, a filter, and several picked to be moved at once.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use orcxide_core::{Bot, Item, ItemStatus, link_pull};

use super::Workbench;
use super::bot_items::{Picking, status_name};
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::past::time_ago;
use super::side::Side;
use crate::i18n::{tr, trf};

/// Rows a group shows before "Show N more".
const ROWS: usize = 5;

/// The groups, in the order they are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Group {
    NeedsYou,
    InProgress,
    Waiting,
    Planned,
    Snoozed,
    Stale,
    Closed,
}

impl Group {
    const ALL: [Self; 7] = [
        Self::NeedsYou,
        Self::InProgress,
        Self::Waiting,
        Self::Planned,
        Self::Snoozed,
        Self::Stale,
        Self::Closed,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::NeedsYou => "group-needs-you",
            Self::InProgress => "group-in-progress",
            Self::Waiting => "group-waiting",
            Self::Planned => "group-planned",
            Self::Snoozed => "group-snoozed",
            Self::Stale => "group-stale",
            Self::Closed => "group-closed",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::NeedsYou => status_name(ItemStatus::NeedsYou),
            Self::InProgress => status_name(ItemStatus::InProgress),
            Self::Waiting => status_name(ItemStatus::Waiting),
            Self::Planned => status_name(ItemStatus::Planned),
            Self::Snoozed => tr("Snoozed"),
            Self::Stale => tr("Stale"),
            Self::Closed => tr("Closed"),
        }
    }

    const fn folded_at_first(self) -> bool {
        matches!(
            self,
            Self::Planned | Self::Snoozed | Self::Stale | Self::Closed
        )
    }
}

/// The group of an item; `open` says whether work is still open for it.
fn group_of(item: &Item, days: Option<u32>, now: i64, open: impl FnOnce() -> bool) -> Group {
    if !item.status.open() {
        Group::Closed
    } else if item.snoozed(now) {
        Group::Snoozed
    } else if item.stale(now, days) && !open() {
        Group::Stale
    } else {
        match item.status {
            ItemStatus::NeedsYou => Group::NeedsYou,
            ItemStatus::InProgress => Group::InProgress,
            ItemStatus::Waiting => Group::Waiting,
            _ => Group::Planned,
        }
    }
}

/// Whether the title or `#number` of an item holds what is searched for.
fn found(item: &Item, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    item.title.to_lowercase().contains(&query) || format!("#{}", item.number).contains(&query)
}

/// What is chosen about the list of the items of one bot.
pub(super) struct ItemList {
    search: Entity<InputState>,
    needs_only: bool,
    /// The groups that were folded or unfolded by hand.
    folded: HashMap<Group, bool>,
    /// How many rows a group shows beyond the first ones.
    more: HashMap<Group, usize>,
    selected: BTreeSet<u64>,
    /// The row picked last, from which Shift picks a run.
    anchor: Option<u64>,
    /// The items that are to wait, while it is asked what they wait on.
    pub(super) noting: Option<Vec<u64>>,
    pub(super) note: Entity<InputState>,
    /// The files that go with the next comment.
    pub(super) files: Vec<PathBuf>,
    /// The day and time that are being chosen for a snooze.
    pub(super) picking: Option<Picking>,
    _events: Subscription,
}

impl ItemList {
    /// The field of the search.
    #[cfg(test)]
    pub(super) fn search_field(&self) -> Entity<InputState> {
        self.search.clone()
    }
}

impl Workbench {
    pub(super) fn new_item_list(window: &mut Window, cx: &mut Context<Self>) -> ItemList {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search items…")));
        let events = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let note = Self::enter_input(Self::set_waiting, window, cx);
        note.update(cx, |input, cx| {
            input.set_placeholder(tr("Waiting on"), window, cx);
        });
        ItemList {
            search,
            needs_only: false,
            folded: HashMap::new(),
            more: HashMap::new(),
            selected: BTreeSet::new(),
            anchor: None,
            noting: None,
            note,
            files: Vec::new(),
            picking: None,
            _events: events,
        }
    }

    /// Move items to a status: Waiting asks what on first, and Canceled and Done over open work ask before.
    pub(super) fn ask_move(
        &mut self,
        numbers: Vec<u64>,
        status: ItemStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<Item> = self
            .bots
            .items
            .iter()
            .filter(|item| numbers.contains(&item.number))
            .cloned()
            .collect();
        if status == ItemStatus::Waiting {
            // Waiting again on one Waiting item edits what it waits on.
            let was = match items.as_slice() {
                [only] => only.wait.clone(),
                _ => String::new(),
            };
            if let Some(page) = self.page_mut() {
                page.list.noting = Some(numbers);
                let note = page.list.note.clone();
                note.update(cx, |note, cx| {
                    note.set_value(was, window, cx);
                    note.focus(window, cx);
                });
            }
            cx.notify();
            return;
        }
        let mut open = Vec::new();
        if !status.open() {
            for item in &items {
                open.extend(self.open_work(item));
            }
        }
        let canceled = status == ItemStatus::Canceled;
        if !canceled && open.is_empty() {
            self.move_items(&numbers, status, None, window, cx);
            return;
        }
        let mut lines: Vec<Line> = items
            .iter()
            .map(|item| Line::Item(format!("#{} {}", item.number, item.title)))
            .collect();
        lines.extend(open.into_iter().map(Line::Item));
        let count = numbers.len().to_string();
        let first = numbers.first().map_or_default(u64::to_string);
        let (title, id, label) = match (canceled, numbers.len()) {
            (true, 1) => (
                trf("Cancel item #{}?", &[&first]),
                "cancel-item",
                "Cancel item",
            ),
            (true, _) => (
                trf("Cancel {} items?", &[&count]),
                "cancel-item",
                "Cancel items",
            ),
            (false, 1) => (
                trf("Item #{} still has open work attached", &[&first]),
                "done-item",
                "Done",
            ),
            (false, _) => (
                trf("{} items with open work", &[&count]),
                "done-item",
                "Done",
            ),
        };
        let choice = Choice::new(id, label, canceled, move |this, window, cx| {
            this.move_items(&numbers, status, None, window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn move_items(
        &mut self,
        numbers: &[u64],
        status: ItemStatus,
        note: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let done = store
            .items()
            .move_to(numbers, status, note, Timestamp::now().as_second());
        if let Some(page) = self.page_mut() {
            if done.is_ok() {
                page.list.selected.clear();
                page.list.noting = None;
            }
            page.problem = done.err();
        }
        self.follow_items(window, cx);
        cx.notify();
    }

    fn set_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, page)) = self.page_here() else {
            return;
        };
        let Some(numbers) = page.list.noting.clone() else {
            return;
        };
        let note = page.list.note.read(cx).value().trim().to_owned();
        self.move_items(&numbers, ItemStatus::Waiting, Some(&note), window, cx);
    }

    /// Pick an item, or let it go; with Shift, all between it and the one picked last.
    fn pick_item(&mut self, number: u64, shift: bool, listed: &[u64], cx: &mut Context<Self>) {
        let Some(page) = self.page_mut() else {
            return;
        };
        let list = &mut page.list;
        let place = |n: u64| listed.iter().position(|&other| other == n);
        let from = list.anchor.filter(|_| shift).and_then(place);
        if let (Some(from), Some(to)) = (from, place(number)) {
            let run = &listed[from.min(to)..=from.max(to)];
            list.selected.extend(run.iter().copied());
        } else if !list.selected.remove(&number) {
            list.selected.insert(number);
        }
        list.anchor = Some(number);
        cx.notify();
    }

    fn ask_cancel_stale(
        &mut self,
        stale: &[Item],
        days: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let numbers: Vec<u64> = stale.iter().map(|item| item.number).collect();
        let mut lines: Vec<Line> = stale
            .iter()
            .map(|item| Line::Item(format!("#{} {}", item.number, item.title)))
            .collect();
        let reason = trf("No activity for {} days.", &[&days.to_string()]);
        lines.push(Line::Item(trf(
            "Reason sent to the bot: “{}” Nothing is deleted.",
            &[&reason],
        )));
        let title = trf("Cancel {} stale items?", &[&numbers.len().to_string()]);
        let cancel = Choice::new(
            "cancel-stale",
            "Cancel all",
            true,
            move |this, window, cx| {
                if let Some(store) = this.bots.shown() {
                    let now = Timestamp::now().as_second();
                    let done = store.items().cancel_stale(&numbers, days, now);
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

    /// What is asked before items wait.
    fn waiting_card(list: &ItemList, numbers: &[u64], cx: &Context<Self>) -> Div {
        let title = match numbers.len() {
            1 => tr("What is this item waiting on?").to_owned(),
            count => trf("What are {} items waiting on?", &[&count.to_string()]),
        };
        let keep = button("wait-keep", tr("Cancel"), false, cx)
            .debug_selector(|| "wait-keep".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(page) = this.page_mut() {
                    page.list.noting = None;
                }
                cx.notify();
            }));
        let set = button("wait-set", tr("Set Waiting"), true, cx)
            .debug_selector(|| "wait-set".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.set_waiting(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(Input::new(&list.note).small())
            .child(div().flex().justify_end().gap_1().child(keep).child(set))
    }

    /// The statuses the picked items can be moved to.
    fn selection_bar(list: &ItemList, cx: &Context<Self>) -> Div {
        let numbers: Vec<u64> = list.selected.iter().copied().collect();
        let count = trf("{} selected", &[&numbers.len().to_string()]);
        let moves = Self::move_buttons("pill", &numbers, None, cx);
        let clear = button("clear-selection", tr("Clear selection"), false, cx)
            .debug_selector(|| "clear-selection".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(page) = this.page_mut() {
                    page.list.selected.clear();
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(count)
                    .child(clear),
            )
            .child(moves)
    }

    /// "Move to" and a button for each status but `not`.
    pub(super) fn move_buttons(
        of: &'static str,
        numbers: &[u64],
        not: Option<ItemStatus>,
        cx: &Context<Self>,
    ) -> Div {
        let statuses = [
            (ItemStatus::Planned, "planned"),
            (ItemStatus::InProgress, "in-progress"),
            (ItemStatus::Waiting, "waiting"),
            (ItemStatus::NeedsYou, "needs-you"),
            (ItemStatus::Done, "done"),
            (ItemStatus::Canceled, "canceled"),
        ];
        let buttons = statuses
            .into_iter()
            // Waiting again edits what is waited on.
            .filter(|&(status, _)| Some(status) != not || status == ItemStatus::Waiting)
            .map(|(status, key)| {
                let words = if status == ItemStatus::Waiting {
                    tr("Waiting…")
                } else {
                    status_name(status)
                };
                let numbers = numbers.to_vec();
                button(SharedString::from(format!("{of}-{key}")), words, false, cx)
                    .debug_selector(move || format!("{of}-{key}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_move(numbers.clone(), status, window, cx);
                    }))
            });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_xs()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Move to")),
            )
            .children(buttons)
    }

    /// The items of the bot in their groups, and then its workers.
    #[allow(clippy::too_many_lines)]
    pub(super) fn item_rows(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let list = &page.list;
        let days = bot.settings.stale_days();
        let now = Timestamp::now().as_second();
        let query = list.search.read(cx).value().trim().to_owned();
        let all: Vec<&Item> = self
            .bots
            .items
            .iter()
            .filter(|item| item.bot == bot.folder)
            .collect();
        let needing = all
            .iter()
            .filter(|i| i.status == ItemStatus::NeedsYou && !i.snoozed(now))
            .count();
        let mut grouped: HashMap<Group, Vec<&Item>> = HashMap::new();
        for &item in &all {
            let open = || !self.open_work(item).is_empty();
            let group = group_of(item, days, now, open);
            let filtered = list.needs_only && item.status != ItemStatus::NeedsYou;
            if !filtered && (query.is_empty() || found(item, &query)) {
                grouped.entry(group).or_default().push(item);
            }
        }
        for (group, items) in &mut grouped {
            if *group == Group::Snoozed {
                items.sort_by_key(|item| (item.snoozed_until, std::cmp::Reverse(item.number)));
            } else {
                // Those with news stand first.
                let seen = self.items_seen_of(&bot.folder);
                items.sort_by_key(|item| {
                    let news = item.changed_by_others_since(seen);
                    std::cmp::Reverse((news, item.touched(now), item.number))
                });
            }
        }
        // The rows as they are listed, for picking a run of them.
        let listed: Vec<u64> = Group::ALL
            .iter()
            .filter_map(|group| grouped.get(group))
            .flatten()
            .map(|item| item.number)
            .collect();

        let groups = Group::ALL.into_iter().filter_map(|group| {
            let items = grouped.get(&group)?;
            let searching = !query.is_empty();
            let holds_open = items.iter().position(|i| Some(i.number) == page.item_open);
            let folded = list
                .folded
                .get(&group)
                .copied()
                .unwrap_or_else(|| group.folded_at_first());
            let folded = folded && !searching && holds_open.is_none() && !list.needs_only;
            let mut shown = ROWS + list.more.get(&group).copied().unwrap_or_default();
            shown = shown.max(holds_open.map_or(0, |at| at + 1));
            // One row is never hidden behind "Show 1 more".
            if searching || items.len() == shown + 1 {
                shown = items.len();
            }
            let title = if folded {
                format!("{} {}", group.name(), items.len())
            } else {
                group.name().to_owned()
            };
            let head = div()
                .id(group.id())
                .debug_selector(move || group.id().to_owned())
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(
                    Icon::new(if folded {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size_3(),
                )
                .child(title)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = this.page_mut() {
                        page.list.folded.insert(group, !folded);
                    }
                    cx.notify();
                }));
            let cancel = (group == Group::Stale)
                .then_some(days)
                .flatten()
                .map(|days| {
                    let stale: Vec<Item> = items.iter().map(|&item| item.clone()).collect();
                    button("cancel-stale-items", tr("Cancel all"), false, cx)
                        .debug_selector(|| "cancel-stale-items".to_owned())
                        .text_xs()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_cancel_stale(&stale, days, window, cx);
                        }))
                });
            let head = div()
                .flex()
                .justify_between()
                .items_center()
                .pt_2()
                .child(head)
                .children(cancel);
            let rows = (!folded).then(|| {
                let rows = items.iter().take(shown);
                rows.map(|item| self.item_row(bot, item, page, &listed, cx))
                    .collect::<Vec<_>>()
            });
            let hidden = items.len().saturating_sub(shown);
            let more =
                (!folded && !searching && (hidden > 0 || shown > ROWS && items.len() > ROWS + 1))
                    .then(|| {
                        let words = if hidden > 0 {
                            trf("Show {} more", &[&hidden.to_string()])
                        } else {
                            tr("Show fewer").to_owned()
                        };
                        let id = SharedString::from(format!("more-{}", group.id()));
                        div()
                            .id(id)
                            .debug_selector(move || format!("more-{}", group.id()))
                            .px_2()
                            .text_xs()
                            .text_color(muted)
                            .cursor_pointer()
                            .child(words)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(page) = this.page_mut() {
                                    if hidden > 0 {
                                        *page.list.more.entry(group).or_default() += hidden;
                                    } else {
                                        page.list.more.remove(&group);
                                    }
                                }
                                cx.notify();
                            }))
                    });
            Some(
                div()
                    .child(head)
                    .children(rows.into_iter().flatten())
                    .children(more),
            )
        });
        let groups: Vec<Div> = groups.collect();
        let none = groups.is_empty().then(|| {
            let words = if !query.is_empty() {
                trf("No items match “{}”.", &[&query])
            } else if list.needs_only {
                tr("Nothing needs you.").to_owned()
            } else {
                trf(
                    "No items yet. When {} takes something on, it shows up here.",
                    &[&bot.name],
                )
            };
            div().text_xs().text_color(muted).child(words)
        });
        let needs_only = button(
            "needs-you-only",
            format!("{} {needing}", tr("Needs you only")),
            list.needs_only,
            cx,
        )
        .debug_selector(|| "needs-you-only".to_owned())
        .text_xs()
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(page) = this.page_mut() {
                page.list.needs_only = !page.list.needs_only;
            }
            cx.notify();
        }));
        let head = div()
            .flex()
            .justify_between()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(tr("Items")),
            )
            .children((!all.is_empty()).then_some(needs_only));
        let search = (!all.is_empty()).then(|| Input::new(&list.search).small());
        let noting = list
            .noting
            .as_ref()
            .map(|numbers| Self::waiting_card(list, numbers, cx));
        let selection = (!list.selected.is_empty()).then(|| Self::selection_bar(list, cx));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .children(search)
            .children(selection)
            .children(noting)
            .children(none)
            .child(
                div()
                    .children(groups)
                    .children(Self::worker_rows_of(page, cx)),
            )
    }

    /// The mark as the list of the items of `bot` was opened; what changed since has a dot while it stays open.
    fn items_seen_of(&self, bot: &str) -> i64 {
        let looked = self.bots.items_looked.as_ref();
        looked
            .filter(|(folder, _)| folder == bot)
            .map_or(i64::MAX, |&(_, seen)| seen)
    }

    /// Move the mark of the items that are on screen; it is let go when they are not.
    pub(super) fn look_at_items(&mut self) {
        let shown = matches!(self.shown_side(), Some(Side::BotHome));
        let folder = self
            .bot_here()
            .filter(|_| shown)
            .map(|bot| bot.folder.clone());
        let Some((folder, store)) = folder.zip(self.bots.shown()) else {
            self.bots.items_looked = None;
            return;
        };
        match store.items().look(&folder, Timestamp::now().as_second()) {
            Ok(before) => {
                if self
                    .bots
                    .items_looked
                    .as_ref()
                    .is_none_or(|(of, _)| *of != folder)
                {
                    self.bots.items_looked = Some((folder, before));
                }
            }
            Err(error) => eprintln!("orcxide: items: {error}"),
        }
    }

    fn item_row(
        &self,
        bot: &Bot,
        item: &Item,
        page: &BotPage,
        listed: &[u64],
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let number = item.number;
        let needs = item.status == ItemStatus::NeedsYou;
        let selected = page.list.selected.contains(&number);
        let stepped: Rc<[u64]> = Rc::from(listed);
        let listed = listed.to_vec();
        let pick = div()
            .id(("pick", number))
            .debug_selector(move || format!("pick-{number}"))
            .flex_none()
            .size_3p5()
            .mt_0p5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .children(selected.then(|| Icon::new(IconName::Check).size_3()))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.pick_item(number, event.modifiers().shift, &listed, cx);
            }));
        let now = u64::try_from(Timestamp::now().as_second()).unwrap_or_default();
        let age = time_ago(u64::try_from(item.updated).unwrap_or_default(), now);
        let side = if item.assigned_owner {
            format!("{} · {age}", tr("You"))
        } else {
            age
        };
        let head = div()
            .id(("item", number))
            .debug_selector(move || format!("item-{number}"))
            .flex()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().sidebar_accent))
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(pick)
            .child(div().text_color(muted).child(format!("#{number}")))
            .children(
                item.changed_by_others_since(self.items_seen_of(&bot.folder))
                    .then(|| {
                        div()
                            .debug_selector(move || format!("item-new-{number}"))
                            .flex_none()
                            .mt_1p5()
                            .size_1p5()
                            .rounded_full()
                            .bg(cx.theme().primary)
                    }),
            )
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
                    .child(side),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_item(number, window, cx);
            }));
        // The open item says it below, so the row says it only while it is folded.
        let folded = page.item_open != Some(number);
        let head = if folded {
            Self::item_hover_card(item, head, cx)
        } else {
            head.into_any_element()
        };
        let waits = (folded && item.status == ItemStatus::Waiting).then(|| {
            div()
                .px_2()
                .text_xs()
                .text_color(muted)
                .truncate()
                .child(item.wait.clone())
        });
        let chips = item.links.iter().any(|link| link_pull(link).is_some());
        let chips = chips.then(|| self.link_chips(item, "row", cx));
        let open = (page.item_open == Some(number))
            .then(|| self.bot_item_view(bot, item, page, &stepped, cx));
        div()
            .child(head)
            .children(waits)
            .children(chips)
            .children(open)
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, found, group_of};
    use orcxide_core::{Item, ItemStatus};

    #[test]
    fn an_item_is_in_the_group_of_what_is_true_of_it() {
        let day = 24 * 3600;
        let item = |status, updated| Item {
            number: 12,
            title: "Ship the Release".to_owned(),
            status,
            updated,
            ..Item::default()
        };
        let group = |item: &Item, days, open| group_of(item, days, 10 * day, || open);
        let old = item(ItemStatus::Waiting, day);
        assert_eq!(group(&old, Some(5), false), Group::Stale);
        // Open work keeps it where it is, and so does never.
        assert_eq!(group(&old, Some(5), true), Group::Waiting);
        assert_eq!(group(&old, None, false), Group::Waiting);
        assert_eq!(group(&old, Some(14), false), Group::Waiting);
        assert_eq!(
            group(&item(ItemStatus::NeedsYou, day), Some(5), false),
            Group::NeedsYou
        );
        assert_eq!(
            group(&item(ItemStatus::Done, day), Some(5), false),
            Group::Closed
        );
        let mut snoozed = old.clone();
        snoozed.snoozed_until = Some(11 * day);
        assert_eq!(group(&snoozed, Some(5), false), Group::Snoozed);
        assert!(found(&old, " the rel"));
        assert!(found(&old, "#1"));
        assert!(!found(&old, "13"));
    }
}
