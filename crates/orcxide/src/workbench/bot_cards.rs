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

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    AGENTS, Bot, BotOffer, BotOffers, BotSettings, CardKind, ChatCard, ChatCards, HomeChat, Item,
    ItemStatus, Template, models,
};

use super::Workbench;
use super::bot_items::status_name;
use super::bots::OfferEdit;
use super::dialog::button;
use super::side::Side;
use super::sidebar::avatar_of;
use crate::i18n::{tr, translated, trf};

/// What the card of an offer says of how it stands.
struct OfferShown {
    /// Beside the kind of the card, and whether it is good news.
    state: Option<(String, bool)>,
    note: Option<String>,
    /// The agent that was asked for cannot be started here.
    unavailable: bool,
}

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
                cards.extend(self.kept_card(bot, card, cx));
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
                let action = Self::rename_offered(&bot.folder, id, cx);
                (None, Some(note), Some(action))
            }
            None => {
                let ready = self.offered_agent_is_here(offer);
                let action = Self::create_offered(&bot.folder, id, ready, cx);
                (None, takes_over(offer), Some(action))
            }
        };
        let unavailable = made.is_none() && !taken && !self.offered_agent_is_here(offer);
        let state = state.map(|(state, good)| {
            let state = if created.is_some() {
                created_line(offer)
            } else {
                state.to_owned()
            };
            (state, good)
        });
        let avatar = Self::offer_avatar(offer, created, cx);
        let shown = OfferShown {
            state,
            note,
            unavailable,
        };
        let body = self.offer_body(bot, offer, created, shown, cx);
        // Edit, under the pointer, while the bot is still to be made.
        let edit = (made.is_none() && !taken).then(|| Self::edit_offered(&bot.folder, id, cx));
        let group = SharedString::from(format!("offer-{id}"));
        let element = div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .debug_selector(move || format!("offer-{id}"))
            .flex_none()
            .flex()
            .flex_col()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().flex().gap_3().p_3().child(avatar).child(body))
            .children(edit.map(|edit| {
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    .invisible()
                    .group_hover(group, Styled::visible)
                    .child(edit)
            }))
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

    fn offer_avatar(offer: &BotOffer, created: Option<&Bot>, cx: &Context<Self>) -> Div {
        created.map_or_else(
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
        )
    }

    /// What the card of an offer says, beside its avatar.
    fn offer_body(
        &self,
        bot: &Bot,
        offer: &BotOffer,
        created: Option<&Bot>,
        shown: OfferShown,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let id = offer.id;
        let OfferShown {
            state,
            note,
            unavailable,
        } = shown;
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
        let agent_name = agent_name(&offer.agent);
        let mut agent = offer.model.clone().unwrap_or_else(|| agent_name.to_owned());
        if let Some(effort) = &offer.effort {
            agent = format!("{agent} · {}", orcxide_core::effort_name(effort));
        }
        let like = if offer.asked {
            trf("Runs on {}", &[agent_name])
        } else {
            trf("Runs on {}, like {}", &[agent_name, &bot.name])
        };
        let open = self.bots.open_offer.as_ref();
        let open = open.is_some_and(|(of, offer)| *of == bot.folder && *offer == id);
        div()
            .flex_1()
            .min_w_0()
            .child(heading)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(created.map_or_else(|| offer.name.clone(), |bot| bot.name.clone())),
            )
            .child(
                div().flex().child(
                    div()
                        .id(SharedString::from(format!("offer-agent-{id}")))
                        .text_xs()
                        .text_color(muted)
                        .child(agent)
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(like.clone())
                                .build(window, cx)
                        }),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .when(!open, |purpose| purpose.line_clamp(2))
                    .child(offer.purpose.clone()),
            )
            .children(
                created
                    .and_then(|_| takeover_line(offer))
                    .into_iter()
                    .chain(note)
                    .map(|note| div().text_xs().text_color(muted).child(note)),
            )
            .children(unavailable.then(|| {
                let warning = "Asks for {} · it is not installed. Edit to pick an agent.";
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(trf(warning, &[agent_name]))
            }))
            .children(Self::offer_details(&bot.folder, offer, open, cx))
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

    fn edit_offered(proposer: &str, id: u64, cx: &Context<Self>) -> Stateful<Div> {
        let proposer = proposer.to_owned();
        div()
            .id(SharedString::from(format!("offer-edit-{id}")))
            .debug_selector(move || format!("offer-edit-{id}"))
            .p_1()
            .rounded_md()
            .bg(cx.theme().secondary)
            .cursor_pointer()
            .child(Icon::new(IconName::Pencil).size_3p5())
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tr("Edit")).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.edit_offer(&proposer, id, window, cx);
            }))
    }

    fn rename_offered(proposer: &str, id: u64, cx: &Context<Self>) -> Stateful<Div> {
        let proposer = proposer.to_owned();
        button(
            SharedString::from(format!("offer-rename-{id}")),
            tr("Rename"),
            false,
            cx,
        )
        .debug_selector(move || format!("offer-rename-{id}"))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.edit_offer(&proposer, id, window, cx);
        }))
    }

    /// Whether the agent that the offer names can be started here; its proposer's own is taken as it is.
    fn offered_agent_is_here(&self, offer: &BotOffer) -> bool {
        !offer.asked
            || self
                .bot_launches()
                .iter()
                .any(|launch| launch.key.as_deref() == Some(offer.agent.as_str()))
    }

    fn create_offered(proposer: &str, id: u64, ready: bool, cx: &Context<Self>) -> Stateful<Div> {
        let proposer = proposer.to_owned();
        button(
            SharedString::from(format!("offer-create-{id}")),
            tr("Create bot"),
            true,
            cx,
        )
        .debug_selector(move || format!("offer-create-{id}"))
        .when(!ready, |create| create.opacity(0.5))
        .on_click(cx.listener(move |this, _, window, cx| {
            if ready {
                this.accept_bot_offer(&proposer, id, window, cx);
            }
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
        let taken_over: Vec<&str> = offer.worktrees.iter().map(|w| w.name.as_str()).collect();
        let facts = [
            ("Watches", offer.watches.clone()),
            ("Does", offer.does.clone()),
            ("Reports", offer.reports.clone()),
            ("Takes over", taken_over.join(", ")),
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
    fn accept_bot_offer(
        &mut self,
        proposer: &str,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        let Some((proposer, offer)) = self.waiting_offer(proposer, id) else {
            return;
        };
        let settings = offered_settings(&proposer, &offer);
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
        match made {
            Ok(made) => {
                self.read_bots();
                let mut took = 0;
                // Its first turn takes the workspaces over, behind what is shown.
                if let Some((words, paths)) = self.offered_workspaces(&offer) {
                    let started = self.in_home(&made.home, window, cx, |this, window, cx| {
                        this.start_home_chat(&made, Some(&words), window, cx)
                    });
                    if started {
                        took = paths.len();
                        for path in paths {
                            self.keep_handed(&path, &made.folder);
                        }
                    }
                }
                self.offer_was_made(&proposer, id, &made.folder, took);
            }
            Err(error) => self.sidebar.report(error),
        }
        self.read_bots();
        self.read_cards();
        cx.notify();
    }

    /// The offer `id` of the bot in `proposer`, while no bot was made from it.
    fn waiting_offer(&self, proposer: &str, id: u64) -> Option<(Bot, BotOffer)> {
        let proposer = self.bots.list.iter().find(|bot| bot.folder == proposer)?;
        let offers = BotOffers::new(&proposer.home).list().ok()?;
        let offer = offers.into_iter().find(|offer| offer.id == id)?;
        offer.created.is_none().then(|| (proposer.clone(), offer))
    }

    pub(super) fn offer_was_made(&mut self, proposer: &Bot, id: u64, folder: &str, took: usize) {
        if let Err(error) = BotOffers::new(&proposer.home).made(id, folder, took) {
            self.sidebar.report(error);
        }
    }

    /// What tells the new bot of the workspaces it is to take over, and which they are; those that are gone are
    /// left out.
    pub(super) fn offered_workspaces(&self, offer: &BotOffer) -> Option<(String, Vec<PathBuf>)> {
        let there = offer.worktrees.iter().filter(|w| w.path.is_dir());
        let paths: Vec<PathBuf> = there.map(|w| w.path.clone()).collect();
        let words: Vec<String> = paths
            .iter()
            .map(|path| self.hand_over_words(path, ""))
            .collect();
        (!paths.is_empty()).then(|| (words.join("\n"), paths))
    }

    /// "Edit" and "Rename": the dialog of a new bot, filled in with what is proposed.
    fn edit_offer(&mut self, proposer: &str, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((proposer, offer)) = self.waiting_offer(proposer, id) else {
            return;
        };
        self.ask_new_bot(window, cx);
        let template = offer.template.as_deref().and_then(Template::with_id);
        self.choose_template(template, window, cx);
        if let Some(field) = &self.sidebar.field {
            let input = field.input.clone();
            let name = offer.name.clone();
            input.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        if let Some(input) = self.bots.purpose.clone() {
            let purpose = offer.purpose.clone();
            input.update(cx, |input, cx| input.set_value(purpose, window, cx));
        }
        self.sidebar.agent = self
            .bot_launches()
            .into_iter()
            .find(|launch| launch.key.as_deref() == Some(offer.agent.as_str()))
            .map(|launch| launch.name);
        self.sidebar.model = offer.model.as_deref().and_then(|model| {
            let agent = AGENTS.iter().find(|agent| agent.id == offer.agent)?;
            let known = models(agent.id).iter();
            known.map(|m| m.id).find(|&id| id == model)
        });
        let origin = template.map_or_else(
            || trf("Proposed by {}", &[&proposer.name]),
            |template| {
                trf(
                    "From {}, proposed by {}",
                    &[tr(template.name), &proposer.name],
                )
            },
        );
        let lines = [&offer.watches, &offer.does, &offer.reports].map(|text| {
            let text = text.clone();
            cx.new(|cx| {
                let mut line = TextareaState::new(window, cx).auto_grow(1, 4);
                line.set_value(text, window, cx);
                line
            })
        });
        self.bots.offer_edit = Some(OfferEdit {
            proposer: proposer.folder,
            id,
            origin,
            lines,
            opened: Vec::new(),
        });
        let opened = self.offer_draft(cx);
        if let Some(edit) = &mut self.bots.offer_edit {
            edit.opened = opened;
        }
        cx.notify();
    }

    /// What the dialog of an edited offer holds now.
    pub(super) fn offer_draft(&self, cx: &Context<Self>) -> Vec<String> {
        let name = self.sidebar.field.as_ref();
        let name = name.map_or_default(|field| field.input.read(cx).value().to_string());
        let purpose = self.bots.purpose.as_ref();
        let purpose = purpose.map_or_default(|input| input.read(cx).value().to_string());
        let lines = self.bots.offer_edit.iter().flat_map(|edit| &edit.lines);
        let lines = lines.map(|line| line.read(cx).value().to_string());
        [
            name,
            purpose,
            self.sidebar.agent.clone().unwrap_or_default(),
            self.sidebar.model.unwrap_or_default().to_owned(),
            format!("{:?}", self.bots.permissions),
            self.bots.template.map_or("", |t| t.id).to_owned(),
        ]
        .into_iter()
        .chain(lines)
        .collect()
    }

    /// The line of a routine that failed looks or tidy-ups turned off.
    fn kept_card(&self, bot: &Bot, card: &ChatCard, cx: &Context<Self>) -> Option<Card> {
        let text = match &card.card {
            CardKind::Automation { name, updated } => {
                return Some(self.automation_card(bot, card, name, *updated, cx));
            }
            CardKind::Tool { bot: of, name } => return self.tool_card(card, of, name, cx),
            CardKind::Memory { .. } => return self.memory_card(bot, card, cx),
            CardKind::Connector { service, workspace } => {
                return self.connector_card(bot, card, service, workspace.as_deref(), cx);
            }
            CardKind::GoogleSetup { .. } => return self.setup_card(bot, card, cx),
            CardKind::ImportPlan(plan) => return Some(self.import_plan_card(bot, card, plan, cx)),
            CardKind::ImportDone(done) => return Some(Self::import_done_card(bot, card, done, cx)),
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
    /// Open the item that a chat links, in the home of its bot.
    pub(super) fn open_linked_item(
        &mut self,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let home = self
            .bots
            .items
            .iter()
            .find(|item| item.number == number)
            .and_then(|item| self.bots.list.iter().find(|bot| bot.folder == item.bot))
            .map(|bot| bot.home.clone());
        if let Some(home) = home {
            self.in_home(&home, window, cx, |this, window, cx| {
                this.open_asked_item(number, window, cx);
            });
        }
    }

    pub(super) fn open_asked_item(
        &mut self,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
pub(super) fn question_line(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or_default();
    let line = line.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
    line.replace("**", "").replace('`', "")
}

/// The settings of a bot made from an offer: the proposer's, without what is its alone.
pub(super) fn offered_settings(proposer: &Bot, offer: &BotOffer) -> BotSettings {
    let mut settings = proposer.settings.clone();
    settings.agent.clone_from(&offer.agent);
    settings.model.clone_from(&offer.model);
    settings.effort.clone_from(&offer.effort);
    settings.directory = None;
    settings.project = None;
    settings.permissions = None;
    settings.paused = false;
    settings.muted = false;
    settings.items_stale = None;
    settings
}

pub(super) fn agent_name(id: &str) -> &str {
    let agent = AGENTS.iter().find(|agent| agent.id == id);
    agent.map_or(id, |agent| agent.name)
}

/// "Takes over 2 workspaces", over a proposal that hands some over.
fn takes_over(offer: &BotOffer) -> Option<String> {
    match offer.worktrees.len() {
        0 => None,
        1 => Some(tr("Takes over 1 workspace").to_owned()),
        count => Some(trf("Takes over {} workspaces", &[&count.to_string()])),
    }
}

/// How the taking over went, under a card whose state already says that the bot was made.
fn takeover_line(offer: &BotOffer) -> Option<String> {
    let count = offer.worktrees.len();
    let (taken, all) = (offer.took.to_string(), count.to_string());
    Some(match offer.took {
        _ if count == 0 => return None,
        0 if count == 1 => tr("Asked to take over 1 workspace").to_owned(),
        0 => trf("Asked to take over {} workspaces", &[&all]),
        took if took < count => trf("Took over {} of {} workspaces", &[&taken, &all]),
        _ if count == 1 => tr("Took over 1 workspace").to_owned(),
        _ => trf("Took over {} workspaces", &[&all]),
    })
}

fn created_line(offer: &BotOffer) -> String {
    let count = offer.worktrees.len();
    let (taken, all) = (offer.took.to_string(), count.to_string());
    match offer.took {
        _ if count == 0 => tr("Created").to_owned(),
        0 if count == 1 => tr("Created · asked to take over 1 workspace").to_owned(),
        0 => trf("Created · asked to take over {} workspaces", &[&all]),
        took if took < count => trf("Created · took over {} of {} workspaces", &[&taken, &all]),
        _ if count == 1 => tr("Created · took over 1 workspace").to_owned(),
        _ => trf("Created · took over {} workspaces", &[&all]),
    }
}
