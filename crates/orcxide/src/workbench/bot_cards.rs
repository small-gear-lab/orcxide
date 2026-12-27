// The cards of bots in a chat follow Orca (https://github.com/stablyai/orca), commit 51bdb5677:
//   src/renderer/src/components/native-chat/NativeChatBotCreateOfferCard.tsx
//   src/renderer/src/components/native-chat/NativeChatBotNeedsYouCard.tsx
//   src/renderer/src/components/native-chat/NativeChatBotItemStatusRow.tsx
//   src/shared/bots/create/bot-create-offer-view.ts (the wording)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The cards of a chat of a bot: a new bot it proposes, and its items that the chat wrote last. A click on an item
//! opens it, which is where its questions are answered.

use std::path::Path;

use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::*;
use orcxide_core::{Bot, BotOffer, BotOffers, Item, ItemStatus, Template};

use super::Workbench;
use super::bot_items::status_name;
use super::dialog::button;
use super::side::Side;
use crate::i18n::{tr, trf};

/// A card and when what it shows happened.
pub(super) struct Card {
    pub(super) at: i64,
    /// The owner has something to do about it.
    pub(super) waits: bool,
    pub(super) element: AnyElement,
}

fn frame(id: String, cx: &App) -> Div {
    div()
        .debug_selector(move || id)
        .flex_none()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
}

impl Workbench {
    /// The cards of the chat that reports in `status`.
    pub(super) fn chat_cards(&self, status: &Path, cx: &Context<Self>) -> Vec<Card> {
        let mut cards = Vec::new();
        for bot in &self.bots.list {
            let offers = self.bots.offers.get(&bot.folder).into_iter().flatten();
            for offer in offers.filter(|offer| offer.chat.as_deref() == Some(status)) {
                cards.push(self.offer_card(bot, offer, cx));
            }
        }
        let items = self.bots.items.iter();
        for item in items.filter(|item| item.chat.as_deref() == Some(status)) {
            if item.status.open() {
                cards.push(Self::item_card(item, cx));
            }
        }
        cards.sort_by_key(|card| card.at);
        cards
    }

    fn offer_card(&self, bot: &Bot, offer: &BotOffer, cx: &Context<Self>) -> Card {
        let muted = cx.theme().muted_foreground;
        let id = offer.id;
        let line = |label: &'static str, text: &str| {
            (!text.is_empty()).then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{label}: {text}"))
            })
        };
        let made = offer.created.as_ref();
        let made = made.map(|folder| self.bots.list.iter().find(|bot| &bot.folder == folder));
        let taken = self.bots.list.iter().any(|bot| bot.name == offer.name);
        let folder = bot.folder.clone();
        let (state, action) = match made {
            Some(Some(created)) => {
                let home = created.folder.clone();
                let open = button(
                    SharedString::from(format!("offer-open-{id}")),
                    trf("Open {}", &[&created.name]),
                    false,
                    cx,
                )
                .debug_selector(move || format!("offer-open-{id}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let found = this.bots.list.iter().find(|bot| bot.folder == home);
                    if let Some(found) = found.cloned() {
                        this.open_home_chat(&found, window, cx);
                    }
                }));
                (Some(tr("Created").to_owned()), Some(open))
            }
            Some(None) => (Some(tr("Created, then deleted").to_owned()), None),
            None if taken => (
                Some(trf("You already have a bot named {}.", &[&offer.name])),
                None,
            ),
            None => {
                let create = button(
                    SharedString::from(format!("offer-create-{id}")),
                    tr("Create bot"),
                    true,
                    cx,
                )
                .debug_selector(move || format!("offer-create-{id}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.accept_bot_offer(&folder, id, cx);
                }));
                (None, Some(create))
            }
        };
        let waits = offer.created.is_none() && !taken;
        let element = frame(format!("offer-{id}"), cx)
            .child(div().text_xs().text_color(muted).child(tr("New bot")))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(offer.name.clone()),
            )
            .child(offer.purpose.clone())
            .children(line(tr("Watches"), &offer.watches))
            .children(line(tr("Does"), &offer.does))
            .children(line(tr("Reports"), &offer.reports))
            .child(div().text_xs().text_color(muted).child(format!(
                "{} · {}",
                trf("Proposed by {}", &[&bot.name]),
                trf("Runs on {}", &[&offer.agent])
            )))
            .children(state.map(|state| div().text_xs().child(state)))
            .children(action.map(|action| div().flex().child(action)))
            .into_any_element();
        Card {
            at: offer.at,
            waits,
            element,
        }
    }

    /// "Create bot": nothing was made before this.
    fn accept_bot_offer(&mut self, proposer: &str, id: u64, cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let proposer = self.bots.list.iter().find(|bot| bot.folder == proposer);
        let Some(proposer) = proposer.cloned() else {
            return;
        };
        let offers = BotOffers::new(&proposer.home);
        let offer = offers
            .list()
            .ok()
            .into_iter()
            .flatten()
            .find(|o| o.id == id);
        let Some(offer) = offer.filter(|offer| offer.created.is_none()) else {
            return;
        };
        let mut settings = proposer.settings;
        settings.agent.clone_from(&offer.agent);
        settings.model.clone_from(&offer.model);
        // What is the proposer's alone stays with it.
        settings.directory = None;
        settings.project = None;
        settings.permissions = None;
        settings.paused = false;
        settings.muted = false;
        settings.items_stale = None;
        let template = offer.template.as_deref().and_then(Template::with_id);
        let made = template.map_or_else(
            || {
                store
                    .create_with(&offer.name, settings.clone(), |name| offer.soul(name))
                    .map_err(|error| error.to_string())
            },
            |template| {
                let automations = self.bots.automations.as_ref();
                crate::bot_template::make(
                    store,
                    automations,
                    &offer.name,
                    settings.clone(),
                    &offer.purpose,
                    template,
                    &[],
                )
            },
        );
        match made.and_then(|made| offers.made(id, &made.folder)) {
            Ok(()) => {}
            Err(error) => self.sidebar.report(error),
        }
        self.read_bots();
        self.read_offers();
        cx.notify();
    }

    /// Read what each bot has proposed.
    pub(super) fn read_offers(&mut self) -> bool {
        let offers: std::collections::HashMap<_, _> = self
            .bots
            .list
            .iter()
            .filter_map(|bot| {
                let offers = BotOffers::new(&bot.home).list();
                let offers = offers
                    .inspect_err(|error| eprintln!("orcxide: the offers of {}: {error}", bot.name))
                    .ok()?;
                (!offers.is_empty()).then(|| (bot.folder.clone(), offers))
            })
            .collect();
        let changed = offers != self.bots.offers;
        self.bots.offers = offers;
        changed
    }

    /// An item as the chat that wrote it last has it: what it asks while it waits, else its title and status.
    fn item_card(item: &Item, cx: &Context<Self>) -> Card {
        let number = item.number;
        let waits = item.status == ItemStatus::NeedsYou;
        let asked: Vec<String> = item
            .asked()
            .map(|(_, question)| question_line(&question.prompt))
            .collect();
        let rows: Vec<Div> = if asked.is_empty() {
            vec![Self::item_status_row(item, cx)]
        } else {
            asked
                .into_iter()
                .map(|asked| Self::needs_you_row(asked, cx))
                .collect()
        };
        let element = div()
            .id(SharedString::from(format!("card-item-{number}")))
            .debug_selector(move || format!("card-item-{number}"))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .cursor_pointer()
            .children(rows)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_asked_item(number, window, cx);
            }))
            .into_any_element();
        Card {
            at: item.updated,
            waits,
            element,
        }
    }

    fn card_row(cx: &App) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
    }

    fn open_mark(cx: &App) -> Icon {
        Icon::new(IconName::ExternalLink).text_color(cx.theme().muted_foreground)
    }

    fn needs_you_row(asked: String, cx: &App) -> Div {
        let color = cx.theme().warning;
        Self::card_row(cx)
            .child(div().flex_none().size_2p5().rounded_full().bg(color))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(tr("Needs you")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(asked),
            )
            .child(Self::open_mark(cx))
    }

    fn item_status_row(item: &Item, cx: &App) -> Div {
        Self::card_row(cx)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(item.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("· {}", status_name(item.status))),
            )
            .child(div().flex_1())
            .child(Self::open_mark(cx))
    }

    /// Show an item of the bot whose chat this is.
    fn open_asked_item(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.side = Some(Side::BotHome);
        if self.open_bot_page(window, cx)
            && self.page_mut().is_some_and(|p| p.item_open != Some(number))
        {
            self.toggle_item(number, window, cx);
        }
        cx.notify();
    }
}

/// The first line of a question that has words, without what marks it as Markdown.
fn question_line(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or_default();
    let line = line.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
    line.replace("**", "").replace('`', "")
}
