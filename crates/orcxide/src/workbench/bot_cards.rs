// The cards of bots in a chat follow Orca (https://github.com/stablyai/orca), commit 51bdb5677:
//   src/renderer/src/components/native-chat/NativeChatBotCreateOfferCard.tsx (at commit 544803b9c3fb)
//   src/renderer/src/components/native-chat/NativeChatCardFrame.tsx (at commit 544803b9c3fb)
//   src/renderer/src/components/native-chat/NativeChatBotNeedsYouCard.tsx
//   src/renderer/src/components/native-chat/NativeChatBotItemStatusRow.tsx
//   src/shared/bots/create/bot-create-offer-view.ts (the wording)
//   src/renderer/src/components/bots/home-chat/BotTurnedOffLine.tsx (at commit 7873f6ff7)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The cards of a chat of a bot: a new bot it proposes, its items that the chat wrote last, and what else the bot
//! keeps for the chat. A click on an item opens it, which is where its questions are answered.

use std::path::Path;

use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    AGENTS, Bot, BotOffer, BotOffers, CardKind, ChatCard, ChatCards, HomeChat, Item, ItemStatus,
    Template,
};

use super::Workbench;
use super::bot_items::status_name;
use super::dialog::button;
use super::side::Side;
use super::sidebar::avatar_of;
use crate::i18n::{tr, translated, trf};

/// A card and when what it shows happened.
pub(super) struct Card {
    pub(super) at: i64,
    /// The owner has something to do about it.
    pub(super) waits: bool,
    pub(super) element: AnyElement,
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
            let kept = self.bots.cards.get(&bot.folder).into_iter().flatten();
            for card in kept.filter(|card| card.chat == status) {
                cards.extend(Self::kept_card(card, cx));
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
        let made = offer.created.as_ref();
        let made = made.map(|folder| self.bots.list.iter().find(|bot| &bot.folder == folder));
        let created = made.flatten();
        let taken = self.bots.list.iter().any(|bot| bot.name == offer.name);
        // The state beside the kind of the card, the note under the purpose, and the button.
        let (state, note, action) = match made {
            Some(Some(created)) => {
                let action = Self::open_offered(id, created, cx);
                (Some((tr("Created"), true)), None, Some(action))
            }
            Some(None) => (Some((tr("Created, then deleted"), false)), None, None),
            None if taken => {
                let note = trf("You already have a bot named {}.", &[&offer.name]);
                (None, Some(note), None)
            }
            None => (None, None, Some(Self::create_offered(&bot.folder, id, cx))),
        };
        let avatar = created.map_or_else(
            || {
                let initial = offer.name.chars().next().unwrap_or('?');
                div()
                    .flex_none()
                    .size_8()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(cx.theme().muted)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(initial.to_uppercase().to_string())
            },
            |created| div().flex_none().child(avatar_of(created, px(32.))),
        );
        let heading = div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(tr("New bot"))
            .children(state.map(|(state, good)| {
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(good, |state| state.text_color(cx.theme().success))
                    .child(state)
            }));
        let agent = AGENTS.iter().find(|agent| agent.id == offer.agent);
        let agent = agent.map_or(offer.agent.as_str(), |agent| agent.name);
        let agent = offer.model.as_deref().unwrap_or(agent);
        let open = self.bots.open_offer.as_ref();
        let open = open.is_some_and(|(of, offer)| *of == bot.folder && *offer == id);
        let body = div()
            .flex_1()
            .min_w_0()
            .child(heading)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(created.map_or_else(|| offer.name.clone(), |bot| bot.name.clone())),
            )
            .child(div().text_xs().text_color(muted).child(agent.to_owned()))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .when(!open, |purpose| purpose.line_clamp(2))
                    .child(offer.purpose.clone()),
            )
            .children(note.map(|note| div().text_xs().text_color(muted).child(note)))
            .children(Self::offer_details(&bot.folder, offer, open, cx));
        let element = div()
            .debug_selector(move || format!("offer-{id}"))
            .flex_none()
            .flex()
            .flex_col()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().flex().gap_3().p_3().child(avatar).child(body))
            .children(action.map(|action| {
                div()
                    .flex()
                    .justify_end()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(action)
            }))
            .into_any_element();
        Card {
            at: offer.at,
            waits: offer.created.is_none() && !taken,
            element,
        }
    }

    fn open_offered(id: u64, created: &Bot, cx: &Context<Self>) -> Stateful<Div> {
        let home = created.folder.clone();
        button(
            SharedString::from(format!("offer-open-{id}")),
            tr("Open"),
            false,
            cx,
        )
        .debug_selector(move || format!("offer-open-{id}"))
        .on_click(cx.listener(move |this, _, window, cx| {
            let found = this.bots.list.iter().find(|bot| bot.folder == home);
            if let Some(found) = found.cloned() {
                this.open_home_chat(&found, window, cx);
            }
        }))
    }

    fn create_offered(proposer: &str, id: u64, cx: &Context<Self>) -> Stateful<Div> {
        let proposer = proposer.to_owned();
        button(
            SharedString::from(format!("offer-create-{id}")),
            tr("Create bot"),
            true,
            cx,
        )
        .debug_selector(move || format!("offer-create-{id}"))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.accept_bot_offer(&proposer, id, cx);
        }))
    }

    /// "Details" and what it unfolds; opening one card's closes the others.
    fn offer_details(
        proposer: &str,
        offer: &BotOffer,
        open: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        let template = offer.template.as_deref().and_then(Template::with_id);
        let facts = [
            ("Watches", offer.watches.clone()),
            ("Does", offer.does.clone()),
            ("Reports", offer.reports.clone()),
            (
                "Template",
                template.map_or_default(|t| tr(t.name).to_owned()),
            ),
        ];
        let facts: Vec<(&'static str, String)> = facts
            .into_iter()
            .filter(|(_, text)| !text.is_empty())
            .collect();
        if facts.is_empty() {
            return None;
        }
        let id = offer.id;
        let folder = proposer.to_owned();
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let toggle = div()
            .id(SharedString::from(format!("offer-details-{id}")))
            .debug_selector(move || format!("offer-details-{id}"))
            .flex()
            .items_center()
            .gap_1()
            .mt_1()
            .text_xs()
            .text_color(muted)
            .cursor_pointer()
            .child(tr("Details"))
            .child(Icon::new(chevron).size_3())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bots.open_offer = (!open).then(|| (folder.clone(), id));
                cx.notify();
            }));
        let rows = facts.into_iter().map(|(label, text)| {
            div()
                .flex()
                .gap_3()
                .child(div().flex_none().w_20().text_color(muted).child(tr(label)))
                .child(div().flex_1().min_w_0().child(text))
        });
        Some(div().flex().flex_col().child(toggle).when(open, |details| {
            details.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .mt_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .children(rows),
            )
        }))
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
        self.read_cards();
        cx.notify();
    }

    /// The line of a routine that failed looks or tidy-ups turned off.
    fn kept_card(card: &ChatCard, cx: &Context<Self>) -> Option<Card> {
        let text = match &card.card {
            CardKind::LookOff { count: 1 } => {
                tr("Look around turned off: the last 1 look failed. Turn it back on in Settings.")
                    .to_owned()
            }
            CardKind::LookOff { count } => trf(
                "Look around turned off: the last {} looks failed. Turn it back on in Settings.",
                &[&count.to_string()],
            ),
            CardKind::TidyOff { count: 1, error } => trf(
                "Tidy-up turned off: the last 1 tidy-up failed. {}",
                &[translated(error)],
            ),
            CardKind::TidyOff { count, error } => trf(
                "Tidy-up turned off: the last {} tidy-ups failed. {}",
                &[&count.to_string(), translated(error)],
            ),
            CardKind::Unknown => return None,
        };
        let id = card.id;
        let element = div()
            .debug_selector(move || format!("turned-off-{id}"))
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element();
        Some(Card {
            at: card.at,
            waits: false,
            element,
        })
    }

    /// Keep a card for the Home Chat of the bot whose home is `home`; nothing when it has none yet.
    pub(super) fn note_in_home_chat(
        &mut self,
        home: &Path,
        card: CardKind,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = HomeChat::read(home).and_then(|home| home.tab) else {
            return;
        };
        let now = jiff::Timestamp::now().as_second();
        if let Err(error) = ChatCards::new(home).add(now, chat, card) {
            eprintln!("orcxide: {error}");
        }
        self.read_cards();
        cx.notify();
    }

    /// Read again what the chats of the bots show; whether it changed.
    pub(super) fn read_cards(&mut self) -> bool {
        let kept: std::collections::HashMap<_, _> = self
            .bots
            .list
            .iter()
            .filter_map(|bot| {
                let cards = ChatCards::new(&bot.home).list();
                let cards = cards
                    .inspect_err(|error| eprintln!("orcxide: the cards of {}: {error}", bot.name))
                    .ok()?;
                (!cards.is_empty()).then(|| (bot.folder.clone(), cards))
            })
            .collect();
        let changed = kept != self.bots.cards;
        self.bots.cards = kept;
        let offers = self.read_offers();
        offers || changed
    }

    /// Read what each bot has proposed.
    fn read_offers(&mut self) -> bool {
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
