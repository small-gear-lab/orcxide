// The cards that connect a service follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/native-chat/NativeChatConnectorOfferCard.tsx
//   src/renderer/src/components/native-chat/NativeChatGoogleOfferCard.tsx
//   src/renderer/src/components/bots/connectors/bot-connector-descriptions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Connect a service": GitHub, which the bot watches with `gh`, and Google, signed in to with an OAuth client of
//! the owner's.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, ChatCard};

use super::Workbench;
use super::bot_cards::Card;
use super::bot_page::PageView;
use super::confirm::{self, Confirmation, Line};
use super::dialog::button;
use super::side::Side;
use crate::chat_apps::App;
use crate::google::Host;
use crate::google::store::Access;
use crate::i18n::{tr, trf};

/// A sign-in to Google that was started from a card.
pub(super) enum SignIn {
    Waiting,
    Failed(String),
}

/// How the service of a card stands for its bot.
struct Standing {
    connected: bool,
    title: String,
    /// Where it is connected.
    places: Option<String>,
    /// What the button says; none when nothing more can be done from the card.
    action: Option<&'static str>,
}

impl Workbench {
    pub(super) fn connector_card(
        &self,
        bot: &Bot,
        card: &ChatCard,
        service: &str,
        workspace: Option<&str>,
        cx: &Context<Self>,
    ) -> Option<Card> {
        let google = match service {
            "telegram" => return Some(self.telegram_offer(bot, card, cx)),
            "github" => false,
            "google" => true,
            _ => return None,
        };
        let standing = if google {
            self.google_standing(bot)
        } else {
            self.github_standing(bot, workspace)
        };
        let muted = cx.theme().muted_foreground;
        let id = card.id;
        let icon = if google {
            IconName::Mail
        } else {
            IconName::Github
        };
        let status = standing.connected.then_some("Connected");
        let heading = tr("Connect a service").to_owned();
        let described = (!standing.connected).then(|| {
            tr(if google {
                "Let the bot read your Gmail and Calendar, and start automations on new mail."
            } else {
                "Hand the bot work with a /orcxide line in a comment, and start automations on GitHub events."
            })
        });
        let as_you = (!standing.connected && !google)
            .then(|| tr("It can also work in GitHub as you, through your gh login."));
        let sign_in = google
            .then(|| self.bots.sign_ins.get(&bot.folder))
            .flatten()
            .filter(|_| !standing.connected);
        let waiting = matches!(sign_in, Some(SignIn::Waiting));
        let action = standing.action.filter(|_| !waiting).map(|label| {
            let (bot, asked) = (bot.clone(), card.clone());
            button(
                SharedString::from(format!("card-connect-{id}")),
                trf(label, &[if google { "Google" } else { "GitHub" }]),
                !standing.connected,
                cx,
            )
            .debug_selector(move || format!("card-connect-{id}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                if google {
                    this.connect_google(&bot, &asked, window, cx);
                } else {
                    this.go_to_bot_page(&bot.folder, window, cx);
                    this.show_page(PageView::GitHub, window, cx);
                }
            }))
        });
        let not_now = (!standing.connected)
            .then(|| Self::not_now(bot, card, cx))
            .flatten();
        let actions = (action.is_some() || not_now.is_some()).then(|| {
            div()
                .flex()
                .justify_end()
                .gap_2()
                .children(not_now)
                .children(action)
        });
        let line = |text: String| div().text_sm().child(text);
        let element = Self::framed_card(icon, heading, standing.title, status, cx)
            .debug_selector(move || format!("card-connector-{id}"))
            .children(described.map(|text| line(text.to_owned())))
            .children(as_you.map(|text| div().text_xs().text_color(muted).child(text)))
            .children(
                standing
                    .places
                    .map(|places| div().text_xs().text_color(muted).child(places)),
            )
            .when(waiting, |d| {
                d.child(line(tr("Waiting for the browser…").to_owned()))
            })
            .when_some(sign_in, |d, sign_in| match sign_in {
                SignIn::Failed(why) => d.child(line(why.clone()).text_color(cx.theme().danger)),
                SignIn::Waiting => d,
            })
            .children(actions)
            .into_any_element();
        Some(Card {
            at: card.at,
            waits: !standing.connected && !card.dismissed,
            element,
        })
    }

    /// The card that leads to connecting a chat app.
    fn telegram_offer(&self, bot: &Bot, card: &ChatCard, cx: &Context<Self>) -> Card {
        let claimed = self
            .chat_connections()
            .and_then(|connections| connections.of(&bot.folder, App::Telegram))
            .filter(|connection| connection.owner.is_some());
        let connected = claimed.is_some();
        let id = card.id;
        let title = claimed.map_or_else(
            || "Telegram".to_owned(),
            |connection| format!("Telegram · @{}", connection.handle),
        );
        let action = (!connected).then(|| {
            let folder = bot.folder.clone();
            button(
                SharedString::from(format!("card-connect-{id}")),
                trf("Connect {}", &["Telegram"]),
                true,
                cx,
            )
            .debug_selector(move || format!("card-connect-{id}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.go_to_bot_page(&folder, window, cx);
                this.side = Some(Side::BotConnectors);
                this.refresh_side(window, cx);
                this.ask_telegram_token(window, cx);
            }))
        });
        let not_now = (!connected).then(|| Self::not_now(bot, card, cx)).flatten();
        let status = connected.then_some("Connected");
        let element = Self::framed_card(
            IconName::Send,
            tr("Connect a service").to_owned(),
            title,
            status,
            cx,
        )
        .debug_selector(move || format!("card-connector-{id}"))
        .children((!connected).then(|| {
            div().text_sm().child(tr(
                "Chat with the bot from Telegram groups, forum topics, and direct messages.",
            ))
        }))
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .children(not_now)
                .children(action),
        )
        .into_any_element();
        Card {
            at: card.at,
            waits: !connected && !card.dismissed,
            element,
        }
    }

    fn google_standing(&self, bot: &Bot) -> Standing {
        let account = Host::of_user()
            .ok()
            .and_then(|host| host.used_by(&bot.folder));
        // Connecting lets everyone who can ask the bot use it, which is said before.
        let askers = self
            .bots
            .shown()
            .and_then(|store| store.github().get(&bot.folder).ok())
            .filter(|record| record.on)
            .map_or_default(|record| record.people);
        let warning = (account.is_none() && !askers.is_empty()).then(|| {
            trf(
                "{} will be able to have {} read and send your email, calendar and files.",
                &[&askers.join(", "), &bot.name],
            )
        });
        Standing {
            connected: account.is_some(),
            title: account
                .as_ref()
                .map_or_else(|| "Google".to_owned(), |a| format!("Google · {a}")),
            places: warning,
            action: account.is_none().then_some("Connect {}"),
        }
    }

    fn github_standing(&self, bot: &Bot, workspace: Option<&str>) -> Standing {
        let store = self.bots.shown();
        let record = store.and_then(|store| store.github().get(&bot.folder).ok());
        let repositories = record
            .filter(|record| record.on)
            .map_or_default(|record| record.repositories);
        let added = !repositories.is_empty();
        let connected = added
            && workspace
                .is_none_or(|wanted| repositories.iter().any(|r| r.eq_ignore_ascii_case(wanted)));
        let action = if connected || added {
            "Add repositories"
        } else {
            "Connect {}"
        };
        Standing {
            connected,
            title: workspace.map_or_else(|| "GitHub".to_owned(), |w| format!("GitHub · {w}")),
            places: connected.then(|| repositories.join(", ")),
            action: Some(action),
        }
    }

    /// Turn Google on for the bot, with an account of this computer; sign one in first when there is none, with the
    /// OAuth client of the owner, which is asked for when there is none either.
    fn connect_google(
        &mut self,
        bot: &Bot,
        card: &ChatCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ready = Host::of_user().and_then(|host| {
            let signed = !host.store.accounts()?.is_empty();
            Ok((signed, host.store.client()?.is_some()))
        });
        match ready {
            Ok((true, _)) => self.turn_google_on(bot, card, cx),
            Ok((false, true)) => self.sign_in_to_google(bot.clone(), card.clone(), None, cx),
            Ok((false, false)) => self.ask_google_app(bot, card, window, cx),
            Err(why) => {
                let failed = SignIn::Failed(why);
                self.bots.sign_ins.insert(bot.folder.clone(), failed);
                cx.notify();
            }
        }
    }

    /// Before a setup starts: the team's file, or an app of the owner's own that the bot helps to make.
    fn ask_google_app(
        &mut self,
        bot: &Bot,
        card: &ChatCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = vec![
            Line::Text(tr("Self hosted").to_owned()),
            Line::Text(tr("Your own Google app.").to_owned()),
        ];
        let (of, asked) = (bot.clone(), card.clone());
        let import = confirm::Choice::new(
            "google-app-import",
            "Import file",
            false,
            move |_, window, cx| Self::pick_google_client(&of, &asked, window, cx),
        );
        let of = bot.clone();
        let go = confirm::Choice::new("google-app-continue", "Continue", false, {
            move |this, window, cx| {
                this.start_google_setup(&of, "add-connector", false, window, cx);
            }
        });
        let title = tr("Connect Google").to_owned();
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![import, go], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn turn_google_on(&mut self, bot: &Bot, card: &ChatCard, cx: &mut Context<Self>) {
        let turned = Host::of_user().and_then(|host| {
            host.store
                .set_bot(&bot.folder, Some(Access { accounts: None }))?;
            Ok(host.used_by(&bot.folder))
        });
        match turned {
            Ok(account) => {
                self.bots.sign_ins.remove(&bot.folder);
                let account = account.unwrap_or_default();
                self.answer_card(card, &trf("Use {} for Google.", &[&account]), cx);
            }
            Err(why) => {
                let failed = SignIn::Failed(why);
                self.bots.sign_ins.insert(bot.folder.clone(), failed);
            }
        }
        cx.notify();
    }

    /// Ask for the OAuth client of the owner, then sign in with it.
    fn pick_google_client(bot: &Bot, card: &ChatCard, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Open").into()),
        });
        let (bot, card) = (bot.clone(), card.clone());
        cx.spawn_in(window, async move |this, cx| {
            let file: Option<PathBuf> = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(file) = file {
                let _ = this.update(cx, |this, cx| {
                    this.sign_in_to_google(bot, card, Some(file), cx);
                });
            }
        })
        .detach();
    }

    fn sign_in_to_google(
        &mut self,
        bot: Bot,
        card: ChatCard,
        client: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.bots
            .sign_ins
            .insert(bot.folder.clone(), SignIn::Waiting);
        cx.notify();
        let (send, address) = async_channel::bounded::<String>(1);
        let done = cx.background_spawn(async move {
            let host = Host::of_user()?;
            if let Some(client) = client {
                let client = std::fs::read_to_string(client).map_err(|error| error.to_string())?;
                host.import_client(&client)?;
            }
            let signing = host.sign_in(None, None)?;
            let _ = send.send_blocking(signing.page.clone());
            // Nothing is pasted here: the browser of this computer comes back to it.
            let (_pasted, lines) = std::sync::mpsc::channel();
            signing.finish(&lines, &mut |_| {})
        });
        cx.spawn(async move |this, cx| {
            if let Ok(address) = address.recv().await {
                let _ = this.update(cx, |_, cx| cx.open_url(&address));
            }
            let outcome = done.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(_) => this.turn_google_on(&bot, &card, cx),
                Err(why) => {
                    let failed = SignIn::Failed(why);
                    this.bots.sign_ins.insert(bot.folder.clone(), failed);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
