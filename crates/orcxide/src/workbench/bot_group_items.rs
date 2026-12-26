// The items beside a group chat follow Orca (https://github.com/stablyai/orca), commit 9e2ada721:
//   src/renderer/src/components/bots/groups/BotGroupItemsPanel.tsx
//   src/renderer/src/components/bots/groups/BotGroupItemsFilteredEmpty.tsx
//   src/shared/bots/groups/bot-group-items-scope.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The open items of the members of a group, beside its room.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use orcxide_core::{Group, Item, ItemStatus};

use super::Workbench;
use super::bot_items::status_name;
use super::dialog::button;
use super::side::Side;
use crate::i18n::{tr, trf};

/// The groups of the list, in their order.
const ORDER: [ItemStatus; 4] = [
    ItemStatus::NeedsYou,
    ItemStatus::InProgress,
    ItemStatus::Waiting,
    ItemStatus::Planned,
];

/// Which items are listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Listed {
    /// Those of the members wherever they were written, and not only in the chats of this group.
    pub(super) everywhere: bool,
    pub(super) needs_you: bool,
    /// The folder of the one member whose items are listed.
    pub(super) bot: Option<String>,
}

/// The open items of the members that `listed` keeps, grouped by their status.
fn listed_items<'a>(group: &Group, items: &'a [Item], listed: &Listed, now: i64) -> Vec<&'a Item> {
    let mut kept: Vec<&Item> = items
        .iter()
        .filter(|item| item.status.open() && !item.snoozed(now))
        .filter(|item| group.member(&item.bot).is_some())
        .filter(|item| listed.everywhere || item.chat.as_deref().is_some_and(|c| group.has_chat(c)))
        .filter(|item| !listed.needs_you || item.status == ItemStatus::NeedsYou)
        .filter(|item| listed.bot.as_ref().is_none_or(|bot| *bot == item.bot))
        .collect();
    kept.sort_by_key(|item| ORDER.iter().position(|s| *s == item.status));
    kept
}

impl Workbench {
    /// Go to an item of a bot, on its page.
    fn open_group_item(
        &mut self,
        id: u64,
        folder: &str,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bots.popped.contains_key(&id) {
            let folder = folder.to_owned();
            self.in_main_window(window, cx, move |this, window, cx| {
                this.open_group_item(0, &folder, number, window, cx);
            });
            return;
        }
        self.open_bot(folder, window, cx);
        self.side = Some(Side::BotHome);
        if self.open_bot_page(window, cx)
            && self.page_mut().is_some_and(|p| p.item_open != Some(number))
        {
            self.toggle_item(number, window, cx);
        }
        cx.notify();
    }

    fn change_listed(&mut self, id: u64, change: impl FnOnce(&mut Listed), cx: &mut Context<Self>) {
        change(&mut self.room_mut(id).listed);
        cx.notify();
    }

    /// The filters of the panel.
    fn group_item_filters(&self, group: &Group, cx: &Context<Self>) -> Div {
        let id = group.id;
        let listed = &self.room(id).listed;
        let chip = |id: &'static str, label: &str, on: bool| {
            button(id, label.to_owned(), on, cx).debug_selector(move || id.to_owned())
        };
        let members = group
            .members
            .iter()
            .filter_map(|m| self.bot_in(&m.bot))
            .enumerate()
            .map(|(index, bot)| {
                let folder = bot.folder.clone();
                let on = listed.bot.as_ref() == Some(&folder);
                button(("items-of", index), bot.name.clone(), on, cx)
                    .debug_selector(move || format!("items-of-{index}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let folder = folder.clone();
                        this.change_listed(id, |listed| listed.bot = (!on).then_some(folder), cx);
                    }))
            });
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                chip("items-group", tr("This group"), !listed.everywhere).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.change_listed(id, |listed| listed.everywhere = false, cx);
                    },
                )),
            )
            .child(
                chip("items-everywhere", tr("Everywhere"), listed.everywhere).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.change_listed(id, |listed| listed.everywhere = true, cx);
                    }),
                ),
            )
            .child(
                chip("items-needs-you", tr("Needs you only"), listed.needs_you).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.change_listed(id, |listed| listed.needs_you = !listed.needs_you, cx);
                    }),
                ),
            )
            .children(members)
    }

    /// Why nothing is listed.
    fn nothing_listed(&self, group: &Group, cx: &Context<Self>) -> Div {
        let id = group.id;
        let listed = &self.room(id).listed;
        let named = listed.bot.as_ref().and_then(|f| self.bot_in(f));
        let said = match (named, listed.needs_you) {
            (Some(bot), true) => trf("Nothing from {} needs you", &[&bot.name]),
            (Some(bot), false) => trf("No items from {}", &[&bot.name]),
            (None, true) if listed.everywhere => tr("Nothing needs you.").to_owned(),
            (None, true) => trf("Nothing needs you in {}", &[&group.name]),
            (None, false) => tr("No items from this group yet").to_owned(),
        };
        let filtered = listed.needs_you || listed.bot.is_some();
        let offer = if filtered {
            Some(tr("Clear filters"))
        } else {
            (!listed.everywhere).then(|| tr("Show everywhere"))
        };
        let offered = offer.map(|label| {
            Button::new("items-offer")
                .debug_selector(|| "items-offer".to_owned())
                .label(label)
                .ghost()
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_listed(
                        id,
                        |listed| {
                            if filtered {
                                *listed = Listed::default();
                            } else {
                                listed.everywhere = true;
                            }
                        },
                        cx,
                    );
                }))
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .text_color(cx.theme().muted_foreground)
            .child(said)
            .children(offered)
    }

    pub(super) fn group_items(&self, group: &Group, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let id = group.id;
        let now = Timestamp::now().as_second();
        let items = listed_items(group, &self.bots.items, &self.room(group.id).listed, now);
        let empty = items.is_empty().then(|| self.nothing_listed(group, cx));
        let mut last = None;
        let rows = items.into_iter().flat_map(|item| {
            let head = (last != Some(item.status)).then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .pt_1()
                    .child(status_name(item.status))
                    .into_any_element()
            });
            last = Some(item.status);
            let (folder, number) = (item.bot.clone(), item.number);
            let owner = self.bot_in(&folder).map_or_default(|b| b.name.clone());
            let row = div()
                .id(("group-item", number))
                .debug_selector(move || format!("group-item-{number}"))
                .flex()
                .gap_2()
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(item.title.clone()),
                )
                .child(div().flex_none().text_xs().text_color(muted).child(owner))
                .when(item.status == ItemStatus::NeedsYou, |row| {
                    row.text_color(cx.theme().warning)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_group_item(id, &folder, number, window, cx);
                }))
                .into_any_element();
            head.into_iter().chain([row])
        });
        let rows: Vec<AnyElement> = rows.collect();
        div()
            .id("group-items")
            .debug_selector(|| "group-items".to_owned())
            .flex()
            .flex_col()
            .flex_none()
            .w(px(280.))
            .overflow_y_scroll()
            .gap_1()
            .p_2()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(self.group_item_filters(group, cx))
            .children(empty)
            .children(rows)
    }
}
