// The card of Telegram in the connectors of a bot follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/bots/telegram/BotTelegramCard.tsx
//   src/renderer/src/components/bots/telegram/BotTelegramSetupSteps.tsx
//   src/renderer/src/components/bots/telegram/telegram-setup-step.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Telegram for one bot: connecting it with a token of `@BotFather`, claiming it with the pair code, who may ask it,
//! and removing it.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::bot_settings::{group, row};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::switch;
use crate::chat_apps::telegram::Api;
use crate::chat_apps::{App, Connection, Connections, Listening, Person};
use crate::cli::{Connected, chat_apps_connect as connect};
use crate::i18n::{tr, trf};

/// What the card of the shown bot holds.
#[derive(Default)]
pub(super) struct TelegramCard {
    pub(super) connection: Option<Connection>,
    /// The field of the token, while it is asked for.
    pub(super) token: Option<Entity<InputState>>,
    pub(super) checking: bool,
    pub(super) problem: Option<String>,
}

impl Workbench {
    pub(super) fn chat_connections(&self) -> Option<Connections> {
        let store = self.bots.store.as_ref()?;
        Some(Connections::new(store, self.bots.keyring.clone()))
    }

    /// Read what Telegram is for the bot whose page is shown.
    pub(super) fn read_bot_telegram(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let read = self
            .chat_connections()
            .and_then(|connections| connections.of(&folder, App::Telegram));
        if let Some(page) = self.page_mut()
            && page.telegram.connection != read
        {
            page.telegram.connection = read;
            cx.notify();
        }
    }

    fn set_telegram(&mut self, set: impl FnOnce(&mut TelegramCard), cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            set(&mut page.telegram);
        }
        cx.notify();
    }

    pub(super) fn ask_telegram_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = cx.new(|cx| InputState::new(window, cx).masked(true));
        token.update(cx, |field, cx| field.focus(window, cx));
        self.set_telegram(
            |card| {
                card.token = Some(token);
                card.problem = None;
            },
            cx,
        );
    }

    fn connect_typed_token(&mut self, window: &Window, cx: &mut Context<Self>) {
        let typed = self.page_mut().and_then(|page| {
            let field = page.telegram.token.as_ref()?;
            Some(field.read(cx).value().trim().to_owned())
        });
        if let Some(token) = typed.filter(|token| !token.is_empty()) {
            self.connect_telegram(token, false, window, cx);
        }
    }

    fn connect_telegram(
        &mut self,
        token: String,
        replace: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(bot), Some(connections)) = (self.bot_here().cloned(), self.chat_connections())
        else {
            return;
        };
        let api = Api::at(&self.bots.telegram_api, &token);
        self.set_telegram(
            |card| {
                card.checking = true;
                card.problem = None;
            },
            cx,
        );
        let (of, kept) = (bot.clone(), token.clone());
        let asking =
            cx.background_spawn(async move { connect(&connections, &of, &api, &kept, replace) });
        cx.spawn_in(window, async move |this, cx| {
            let answer = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let folder = bot.folder.clone();
                if let Some(page) = this.bots.pages.get_mut(&folder) {
                    page.telegram.checking = false;
                    match &answer {
                        Ok(Connected::Done) => page.telegram.token = None,
                        Ok(Connected::Webhook { .. }) => {}
                        Err(error) => page.telegram.problem = Some(error.clone()),
                    }
                }
                // Asked only while that bot is still the one that is shown.
                if let Ok(Connected::Webhook { url, username }) = &answer
                    && this.bot_here().is_some_and(|here| here.folder == folder)
                {
                    this.ask_telegram_webhook(&bot, username, url, token, window, cx);
                }
                this.read_bot_telegram(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_telegram_webhook(
        &mut self,
        bot: &Bot,
        username: &str,
        url: &str,
        token: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = vec![Line::Warning(trf(
            "This Telegram bot already delivers updates to {}. Disconnect that webhook to connect it to {}?",
            &[url, &bot.name],
        ))];
        let go = Choice::new(
            "telegram-webhook",
            "Disconnect webhook & connect",
            true,
            move |this, window, cx| this.connect_telegram(token.clone(), true, window, cx),
        );
        let title = trf("Disconnect the webhook of @{}?", &[username]);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn ask_remove_telegram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Some(connection) = self
            .chat_connections()
            .and_then(|connections| connections.of(&bot.folder, App::Telegram))
        else {
            return;
        };
        let handle = format!("@{}", connection.handle);
        let lines = vec![Line::Warning(trf(
            "Removing stops new work from Telegram and clears its token from this computer. Who may ask it and which chats continue its conversations are forgotten. It does not delete {} in Telegram.",
            &[&handle],
        ))];
        let go = Choice::new("telegram-remove", "Remove", true, move |this, _, cx| {
            let Some(connections) = this.chat_connections() else {
                return;
            };
            let removed = connections.disconnect(&bot.home, &bot.folder, App::Telegram);
            this.set_telegram(|card| card.problem = removed.err(), cx);
            this.read_bot_telegram(cx);
        });
        let title = trf("Remove {}?", &[&handle]);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn change_chat(&mut self, app: App, act: impl FnOnce(&mut Connection), cx: &mut Context<Self>) {
        let Some(connection) = self.page_mut().and_then(|page| match app {
            App::Telegram => page.telegram.connection.clone(),
            App::Lark => page.lark.connection.clone(),
        }) else {
            return;
        };
        let Some(connections) = self.chat_connections() else {
            return;
        };
        let kept = connections.update(&connection.bot, app, &connection.account, act);
        if let Err(error) = kept {
            let problem = Some(error.to_string());
            if let Some(page) = self.page_mut() {
                match app {
                    App::Telegram => page.telegram.problem = problem,
                    App::Lark => page.lark.problem = problem,
                }
            }
            cx.notify();
        }
        self.read_bot_telegram(cx);
        self.read_bot_lark(cx);
    }

    /// The Telegram part of the connectors of a bot.
    pub(super) fn telegram_card(bot: &Bot, card: &TelegramCard, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let small = move |words: String| div().px_2().text_xs().text_color(muted).child(words);
        let mut content = group(Some("Telegram"), cx).debug_selector(|| "telegram-card".to_owned());
        content = content.children(card.problem.clone().map(|said| {
            div()
                .px_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(said)
        }));
        if let Some(field) = &card.token {
            return content.child(Self::telegram_token(field, card.checking, cx));
        }
        let Some(connection) = &card.connection else {
            return content.child(
                row("telegram-setup", tr("Connect Telegram"), None, cx).on_click(
                    cx.listener(|this, _, window, cx| this.ask_telegram_token(window, cx)),
                ),
            );
        };
        let handle = format!("@{}", connection.handle);
        content = content.child(small(handle.clone()));
        content = content.children(Self::telegram_stopped(connection, &handle, cx));
        if let Some(owner) = &connection.owner {
            content = content
                .child(Self::telegram_how_to_ask(bot, connection, &handle, cx))
                .child(Self::chat_people(bot, connection, owner, cx));
        } else if let Some((code, _)) = &connection.code {
            let url = format!("https://t.me/{}", connection.handle);
            content = content
                .child(small(trf(
                    "Send this to {} in Telegram to finish:",
                    &[&handle],
                )))
                .child(
                    div()
                        .debug_selector(|| "telegram-code".to_owned())
                        .px_2()
                        .child(code.clone()),
                )
                .child(
                    row("telegram-open", trf("Open {}", &[&handle]), None, cx)
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                )
                .child(small(tr("Waiting for your message…").to_owned()));
        }
        content.child(
            row(
                "telegram-remove-row",
                trf("Remove {}…", &[&handle]),
                None,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.ask_remove_telegram(window, cx))),
        )
    }

    fn telegram_how_to_ask(
        bot: &Bot,
        connection: &Connection,
        handle: &str,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let small = move |words: String| div().px_2().text_xs().text_color(muted).child(words);
        div()
            .flex()
            .flex_col()
            .child(small(trf(
                "Direct message {}, or mention it in a group or forum topic. Reply to its messages to continue.",
                &[handle],
            )))
            .child(small(
                tr("Listens while this computer is running.").to_owned(),
            ))
            .children(connection.privacy.then(|| {
                small(trf(
                    "Group privacy is on. For groups, turn it off in @BotFather (/setprivacy) or make {} a group admin.",
                    &[&bot.name],
                ))
            }))
    }

    /// The field of the token.
    fn telegram_token(field: &Entity<InputState>, checking: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let small = move |words: String| div().px_2().text_xs().text_color(muted).child(words);
        let connect = button("telegram-connect", tr("Connect"), true, cx)
            .debug_selector(|| "telegram-connect".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.connect_typed_token(window, cx)));
        let back = button("telegram-back", tr("Cancel"), false, cx).on_click(
            cx.listener(|this, _, _, cx| this.set_telegram(|card| card.token = None, cx)),
        );
        div()
            .flex()
            .flex_col()
            .child(small(
                tr("Create a bot in @BotFather and paste its token.").to_owned(),
            ))
            .child(small(tr("Bot token").to_owned()))
            .child(div().px_2().child(Input::new(field).small()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .child(connect)
                    .child(back)
                    .children(checking.then(|| small(tr("Checking…").to_owned()))),
            )
    }

    /// Why Telegram delivers nothing now, and what to do about it.
    fn telegram_stopped(connection: &Connection, handle: &str, cx: &Context<Self>) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        let small = move |words: String| div().px_2().text_xs().text_color(muted).child(words);
        let (words, again) = match connection.listening {
            Listening::Ok => return None,
            Listening::Conflict => (
                "Another app or computer is polling {}. Stop the other connection, then retry.",
                row("telegram-retry", tr("Retry"), None, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.change_chat(App::Telegram, |c| c.listening = Listening::Ok, cx);
                    },
                )),
            ),
            Listening::Rejected => (
                "Telegram rejected the token for {}. Reconnect to continue.",
                row("telegram-reconnect", tr("Reconnect"), None, cx).on_click(
                    cx.listener(|this, _, window, cx| this.ask_telegram_token(window, cx)),
                ),
            ),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .child(small(trf(words, &[handle])))
                .child(again),
        )
    }

    /// Who owns it, and who else may ask it.
    pub(super) fn chat_people(
        bot: &Bot,
        connection: &Connection,
        owner: &Person,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let small = move |words: String| div().px_2().text_xs().text_color(muted).child(words);
        let app = connection.app;
        let people: Vec<AnyElement> = connection
            .people
            .iter()
            .filter(|person| person.id != owner.id)
            .enumerate()
            .map(|(at, person)| {
                let id = person.id.clone();
                let added = connection.members.contains(&id);
                let name = person.username.as_ref().map_or_else(
                    || person.name.clone(),
                    |username| format!("{} (@{username})", person.name),
                );
                row(format!("{}-person-{at}", app.key()), name, None, cx)
                    .child(switch(added, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.change_chat(
                            app,
                            |c| {
                                if added {
                                    c.members.retain(|one| *one != id);
                                } else {
                                    c.members.push(id);
                                }
                            },
                            cx,
                        );
                    }))
                    .into_any_element()
            })
            .collect();
        let none = people.is_empty().then(|| {
            small(trf(
                "People {} has seen in {} appear here. Ask them to send it a message first.",
                &[&bot.name, app.name()],
            ))
        });
        div()
            .flex()
            .flex_col()
            .child(small(trf("{} is its owner.", &[&owner.name])))
            .child(small(tr("Who can ask").to_owned()))
            .children(none)
            .children(people)
            .child(small(
                tr("Anyone else gets a polite reply to ask you.").to_owned(),
            ))
    }
}
