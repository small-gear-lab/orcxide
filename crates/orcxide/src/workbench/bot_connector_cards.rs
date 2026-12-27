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
use super::dialog::button;
use crate::google::Google;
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
            "github" => false,
            "google" => true,
            _ => return None,
        };
        let standing = if google {
            Self::google_standing(bot)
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
                    Self::pick_google_client(&bot, &asked, window, cx);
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

    fn google_standing(bot: &Bot) -> Standing {
        let account = Google::of_user(&bot.home).account();
        Standing {
            connected: account.is_some(),
            title: account
                .as_ref()
                .map_or_else(|| "Google".to_owned(), |a| format!("Google · {a}")),
            places: None,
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

    /// Ask for the OAuth client of the owner, then sign the bot in with it.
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
                let _ = this.update(cx, |this, cx| this.sign_in_to_google(bot, card, file, cx));
            }
        })
        .detach();
    }

    fn sign_in_to_google(
        &mut self,
        bot: Bot,
        card: ChatCard,
        client: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.bots
            .sign_ins
            .insert(bot.folder.clone(), SignIn::Waiting);
        cx.notify();
        let google = Google::of_user(&bot.home);
        let begun = cx.background_spawn(async move {
            let client = std::fs::read_to_string(client).map_err(|error| error.to_string())?;
            google.begin(&client)
        });
        cx.spawn(async move |this, cx| {
            let outcome = match begun.await {
                Ok(attempt) => {
                    let address = attempt.authorization.clone();
                    let _ = this.update(cx, |_, cx| cx.open_url(&address));
                    cx.background_spawn(async move { attempt.wait() }).await
                }
                Err(why) => Err(why),
            };
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(account) => {
                        this.bots.sign_ins.remove(&bot.folder);
                        this.answer_card(&card, &trf("Use {} for Google.", &[&account]), cx);
                    }
                    Err(why) => {
                        this.bots
                            .sign_ins
                            .insert(bot.folder.clone(), SignIn::Failed(why));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
