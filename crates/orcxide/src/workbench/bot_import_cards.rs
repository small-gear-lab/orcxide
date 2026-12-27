// The cards of an import follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/native-chat/NativeChatImportPlanCard.tsx
//   src/renderer/src/components/native-chat/NativeChatImportDoneCard.tsx
//   src/renderer/src/components/native-chat/NativeChatOfferActions.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot would bring over from another app, with a tick on each thing the owner chooses, and what it brought.

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, ChatCard, ChatCards, Created, ImportDone, ImportPlan, PlanItem};

use super::Workbench;
use super::bot_cards::Card;
use super::bot_home::one_line;
use super::bot_items::To;
use super::bot_page::PageView;
use super::dialog::button;
use crate::i18n::{tr, trf};

const GROUPS: [(&str, &str); 4] = [
    ("comes", "Comes over"),
    ("changed", "Comes over with changes"),
    ("already", "Already here"),
    ("stays", "Stays in {}"),
];

impl Workbench {
    /// Type `words` into the chat of a card, as its owner's answer; false, with why, when they did not get there.
    pub(super) fn answer_card(
        &mut self,
        card: &ChatCard,
        words: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if let To::Pane(view) = self.chat_of(Some(&card.chat), cx)
            && view.read(cx).say(&self.reader(None), &one_line(words))
        {
            return true;
        }
        self.sidebar
            .report(tr("Couldn't send that to the bot. Try again.").to_owned());
        cx.notify();
        false
    }

    /// Keep what became of a card.
    pub(super) fn change_card(
        &mut self,
        folder: &str,
        id: u64,
        change: impl FnOnce(&mut ChatCard),
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bots.list.iter().find(|bot| bot.folder == folder) else {
            return;
        };
        if let Err(error) = ChatCards::new(&bot.home).change(id, change) {
            self.sidebar.report(error);
        }
        self.read_cards();
        cx.notify();
    }

    /// "Not now", which tells the bot so, until it was pressed.
    pub(super) fn not_now(bot: &Bot, card: &ChatCard, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let (folder, card) = (bot.folder.clone(), card.clone());
        let id = card.id;
        (!card.dismissed).then(|| {
            button(
                SharedString::from(format!("card-not-now-{id}")),
                tr("Not now"),
                false,
                cx,
            )
            .debug_selector(move || format!("card-not-now-{id}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.answer_card(&card, tr("Dismiss"), cx) {
                    this.change_card(&folder, id, |card| card.dismissed = true, cx);
                }
            }))
        })
    }

    /// The frame of a card with a head of two lines.
    pub(super) fn framed_card(
        icon: IconName,
        heading: String,
        title: String,
        status: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(Icon::new(icon).size_4().text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_xs().text_color(muted).child(heading))
                            .child(div().font_weight(FontWeight::MEDIUM).child(title)),
                    )
                    .children(status.map(|status| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().success)
                            .child(tr(status))
                    })),
            )
    }

    pub(super) fn import_plan_card(
        &self,
        bot: &Bot,
        card: &ChatCard,
        plan: &ImportPlan,
        cx: &Context<Self>,
    ) -> Card {
        let muted = cx.theme().muted_foreground;
        let id = card.id;
        let key = (bot.folder.clone(), id);
        let comes: Vec<usize> = (0..plan.items.len())
            .filter(|&at| plan.items[at].comes())
            .collect();
        let left_out: BTreeSet<usize> = card.sent.as_ref().map_or_else(
            || self.bots.unticked.get(&key).cloned().unwrap_or_default(),
            |sent| {
                let out = comes.iter().filter(|at| !sent.contains(at));
                out.copied().collect()
            },
        );
        let chosen: Vec<usize> = comes
            .iter()
            .copied()
            .filter(|at| !left_out.contains(at))
            .collect();
        let heading = if plan.again {
            trf("From {}, again", &[&plan.app])
        } else {
            trf("From {}", &[&plan.app])
        };
        let groups = Self::plan_groups(&key, plan, &left_out, card.sent.is_some(), cx);
        let note = match &card.sent {
            None => trf(
                "{} of {} selected · keys and logins are never copied",
                &[&chosen.len().to_string(), &comes.len().to_string()],
            ),
            Some(sent) if sent.len() == 1 => tr("Asked to import 1 item").to_owned(),
            Some(sent) => trf("Asked to import {} items", &[&sent.len().to_string()]),
        };
        let actions = card.sent.is_none().then(|| {
            let answer = plan.answer(&left_out.iter().copied().collect::<Vec<_>>());
            Self::plan_actions(bot, card, chosen, answer, cx)
        });
        let element = Self::framed_card(IconName::Download, heading, plan.name.clone(), None, cx)
            .debug_selector(move || format!("card-plan-{id}"))
            .children(groups)
            .child(div().mt_1().text_xs().text_color(muted).child(note))
            .children(actions)
            .into_any_element();
        Card {
            at: card.at,
            waits: card.sent.is_none() && !card.dismissed,
            element,
        }
    }

    fn plan_groups(
        key: &(String, u64),
        plan: &ImportPlan,
        left_out: &BTreeSet<usize>,
        sent: bool,
        cx: &Context<Self>,
    ) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let row = |at: usize, item: &PlanItem| {
            let ticked = !left_out.contains(&at);
            let tick = if item.comes() {
                Self::plan_tick(key, at, ticked, sent, cx)
            } else {
                div()
                    .flex_none()
                    .w_4()
                    .text_color(muted)
                    .child("–")
                    .into_any_element()
            };
            let what = div()
                .flex()
                .gap_1()
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(item.what.clone()),
                )
                .children(
                    item.to
                        .as_ref()
                        .map(|to| div().text_color(muted).child(format!("→ {to}"))),
                );
            let words = div()
                .flex_1()
                .min_w_0()
                .when(!item.comes() || !ticked, |d| d.text_color(muted))
                .child(what)
                .child(div().text_xs().text_color(muted).child(item.why.clone()));
            div()
                .flex()
                .items_start()
                .gap_2()
                .py_1()
                .child(tick)
                .child(words)
        };
        GROUPS
            .iter()
            .filter_map(|&(group, title)| {
                let items = plan.items.iter().enumerate();
                let rows: Vec<Div> = items
                    .filter(|(_, item)| item.group == group)
                    .map(|(at, item)| row(at, item))
                    .collect();
                let title = if group == "stays" {
                    trf(title, &[&plan.app])
                } else {
                    tr(title).to_owned()
                };
                (!rows.is_empty()).then(|| {
                    div()
                        .mt_2()
                        .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(title))
                        .children(rows)
                })
            })
            .collect()
    }

    /// "Not now" and "Import N items".
    fn plan_actions(
        bot: &Bot,
        card: &ChatCard,
        chosen: Vec<usize>,
        answer: String,
        cx: &Context<Self>,
    ) -> Div {
        let id = card.id;
        let import = if chosen.len() == 1 {
            tr("Import 1 item").to_owned()
        } else {
            trf("Import {} items", &[&chosen.len().to_string()])
        };
        let empty = chosen.is_empty();
        let (folder, asked) = (bot.folder.clone(), card.clone());
        let import = button(
            SharedString::from(format!("card-import-{id}")),
            import,
            !empty,
            cx,
        )
        .debug_selector(move || format!("card-import-{id}"))
        .when(empty, |b| b.opacity(0.5))
        .when(!empty, |b| {
            b.on_click(cx.listener(move |this, _, _, cx| {
                if this.answer_card(&asked, &answer, cx) {
                    let sent = chosen.clone();
                    this.change_card(&folder, id, |card| card.sent = Some(sent), cx);
                }
            }))
        });
        div()
            .flex()
            .justify_end()
            .gap_2()
            .children(Self::not_now(bot, card, cx))
            .child(import)
    }

    fn plan_tick(
        key: &(String, u64),
        at: usize,
        ticked: bool,
        sent: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = key.1;
        let key = key.clone();
        let selector = format!("card-tick-{id}-{at}");
        div()
            .debug_selector(move || selector)
            .child(
                Checkbox::new(SharedString::from(format!("card-tick-{id}-{at}")))
                    .checked(ticked)
                    .disabled(sent)
                    .on_click(cx.listener(move |this, &checked, _, cx| {
                        let left_out = this.bots.unticked.entry(key.clone()).or_default();
                        if checked {
                            left_out.remove(&at);
                        } else {
                            left_out.insert(at);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub(super) fn import_done_card(
        bot: &Bot,
        card: &ChatCard,
        done: &ImportDone,
        cx: &Context<Self>,
    ) -> Card {
        let muted = cx.theme().muted_foreground;
        let id = card.id;
        let created = done.created.iter().enumerate().map(|(at, entry)| {
            let open = Self::opener(&bot.folder, entry, id, at, cx);
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.what.clone()),
                )
                .children(entry.detail.as_ref().map(|detail| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(detail.clone())
                }))
                .child(div().flex_1())
                .children(open)
        });
        let stayed = if done.stayed.is_empty() {
            trf("Nothing in {} was changed.", &[&done.app])
        } else {
            trf(
                "Stayed in {}: {}. Nothing in {} was changed.",
                &[&done.app, &done.stayed.join(", "), &done.app],
            )
        };
        let paused = (done.paused > 0).then(|| {
            trf(
                "Automations are paused so nothing runs twice. Turn them on once the old bot is switched off in {}.",
                &[&done.app],
            )
        });
        let title = trf("{} came over from {}", &[&done.name, &done.app]);
        let heading = tr("Import finished").to_owned();
        let element = Self::framed_card(IconName::Check, heading, title, None, cx)
            .debug_selector(move || format!("card-done-{id}"))
            .children(created)
            .child(div().mt_1().text_xs().text_color(muted).child(stayed))
            .children(paused.map(|said| div().text_xs().text_color(muted).child(said)))
            .into_any_element();
        Card {
            at: card.at,
            waits: false,
            element,
        }
    }

    /// "Open" for what has a place of its own.
    fn opener(
        folder: &str,
        entry: &Created,
        id: u64,
        at: usize,
        cx: &Context<Self>,
    ) -> Option<Button> {
        let view = match entry.kind.as_str() {
            "soul" => Some(PageView::Soul),
            "memory" => Some(PageView::Memory),
            "automations" => None,
            _ => return None,
        };
        let folder = folder.to_owned();
        let open = Button::new(SharedString::from(format!("card-open-{id}-{at}")))
            .debug_selector(move || format!("card-open-{id}-{at}"))
            .link()
            .xsmall()
            .label(tr("Open"));
        Some(open.on_click(cx.listener(move |this, _, window, cx| {
            if let Some(view) = view {
                this.go_to_bot_page(&folder, window, cx);
                this.show_page(view, window, cx);
            } else {
                this.toggle_automations(window, cx);
            }
        })))
    }
}
