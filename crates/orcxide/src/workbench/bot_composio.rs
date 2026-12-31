// The Composio card of a bot follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/bots/composio/ComposioKeyControl.tsx
//   src/renderer/src/components/bots/composio/ComposioKeyForm.tsx
//   src/renderer/src/components/bots/composio/ComposioCatalog.tsx
//   src/renderer/src/components/bots/composio/BotComposioAppRow.tsx
//   src/renderer/src/components/bots/composio/composio-remove-key-confirm.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Composio for one bot: the owner's key, the apps it can be connected to, and its sign-ins.

use std::time::Duration;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::bot_settings::{group, row};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::composio::{self, Api, CURATED, Connection, Error, Store, ToolApp};
use crate::i18n::{tr, trf};

/// How often a sign-in that is waited for is looked for, and how many times.
const LOOK: Duration = Duration::from_secs(3);
const LOOKS: u32 = 200;

/// What the card of the shown bot holds.
#[derive(Default)]
pub(super) struct ComposioCard {
    /// The keyring was asked.
    read: bool,
    /// The last characters of the saved key.
    hint: Option<String>,
    /// The field of a key, while one is asked for.
    key: Option<Entity<InputState>>,
    search: Option<Entity<InputState>>,
    /// What a search found, in the place of the apps that are offered first.
    found: Option<Vec<ToolApp>>,
    connections: Vec<Connection>,
    /// The app whose sign-in is waited for, its address, and the number of the wait.
    waiting: Option<(String, String, u64)>,
    waits: u64,
    busy: bool,
    problem: Option<String>,
}

fn hint_of(key: &str) -> String {
    let from = key.char_indices().rev().nth(3).map_or(0, |(at, _)| at);
    key[from..].to_owned()
}

fn said(error: &Error) -> String {
    match error {
        Error::KeyRejected => {
            tr("Composio no longer accepts the saved key. Paste a new one.").to_owned()
        }
        Error::NeedsOwnSignIn => {
            tr("This app needs a sign-in that you set up in Composio first, under Auth Configs.")
                .to_owned()
        }
        other => other.to_string(),
    }
}

fn app_name(slug: &str, found: Option<&[ToolApp]>) -> String {
    CURATED
        .iter()
        .find(|(one, _, _)| *one == slug)
        .map(|(_, name, _)| (*name).to_owned())
        .or_else(|| {
            let found = found?.iter().find(|app| app.slug == slug)?;
            Some(found.name.clone())
        })
        .unwrap_or_else(|| slug.to_owned())
}

fn note(words: String, cx: &App) -> Div {
    div()
        .px_2()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(words)
}

impl Workbench {
    fn composio_api(&self, key: &str) -> Api {
        Api::at(&self.bots.composio_api, key)
    }

    fn set_composio(
        &mut self,
        folder: &str,
        set: impl FnOnce(&mut ComposioCard),
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.bots.pages.get_mut(folder) {
            set(&mut page.composio);
            cx.notify();
        }
    }

    /// Read the key and the sign-ins of the bot whose page is shown, once.
    pub(super) fn read_bot_composio(&mut self, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        if self.page_mut().is_none_or(|page| page.composio.read) {
            return;
        }
        self.set_composio(&bot.folder, |card| card.read = true, cx);
        self.load_composio(bot, cx);
    }

    fn load_composio(&self, bot: Bot, cx: &Context<Self>) {
        let store = Store(self.bots.keyring.clone());
        let base = self.bots.composio_api.clone();
        let user = composio::user_of(&bot.folder);
        let asking = cx.background_spawn(async move {
            let key = store.key()?;
            // A bot without a session has never connected anything.
            let connections = store.session(&bot.home).map_or_else(
                || Ok(Vec::new()),
                |_| Api::at(&base, &key).connections(&user),
            );
            Some((hint_of(&key), connections, bot.folder))
        });
        cx.spawn(async move |this, cx| {
            let Some((hint, connections, folder)) = asking.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.set_composio(
                    &folder,
                    |card| {
                        card.hint = Some(hint);
                        match connections {
                            Ok(connections) => card.connections = connections,
                            Err(error) => card.problem = Some(said(&error)),
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    fn ask_composio_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(tr("Paste your key"))
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        self.set_composio(&folder, |card| card.key = Some(field), cx);
    }

    /// Save the key that is typed; in the place of a saved one only once agreed.
    fn save_composio_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hint) = self.page_mut().and_then(|page| page.composio.hint.clone()) else {
            self.keep_composio_key(cx);
            return;
        };
        let lines = vec![Line::Warning(trf(
            "The saved key ending in {} is replaced on this computer, for every bot. Apps connected in another Composio project stop working.",
            &[&hint],
        ))];
        let go = Choice::new(
            "composio-replace-key",
            "Replace key",
            true,
            |this, _, cx| {
                this.keep_composio_key(cx);
            },
        );
        let title = tr("Replace the Composio key?").to_owned();
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Save the key that is typed, once Composio takes it.
    fn keep_composio_key(&mut self, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let typed = self.page_mut().and_then(|page| {
            let field = page.composio.key.as_ref()?;
            Some(field.read(cx).value().trim().to_owned())
        });
        let Some(key) = typed.filter(|key| !key.is_empty()) else {
            return;
        };
        let api = self.composio_api(&key);
        let store = Store(self.bots.keyring.clone());
        self.set_composio(
            &bot.folder,
            |card| {
                card.busy = true;
                card.problem = None;
            },
            cx,
        );
        let saving = cx.background_spawn(async move {
            api.apps("").map_err(|error| said(&error))?;
            store.save_key(&key)?;
            Ok::<_, String>(hint_of(&key))
        });
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                this.set_composio(
                    &bot.folder,
                    |card| {
                        card.busy = false;
                        match saved {
                            Ok(hint) => {
                                card.hint = Some(hint);
                                card.key = None;
                            }
                            Err(error) => card.problem = Some(error),
                        }
                    },
                    cx,
                );
                this.load_composio(bot, cx);
            });
        })
        .detach();
    }

    fn ask_remove_composio_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = vec![Line::Warning(
            tr("The Composio key is cleared from this computer, and every bot's Composio apps stop working until a key is added again. Your app sign-ins are kept at Composio.").to_owned(),
        )];
        let go = Choice::new("composio-remove-key", "Remove", true, |this, _, cx| {
            let removed = Store(this.bots.keyring.clone()).remove_key();
            // Every bot reads it again.
            for page in this.bots.pages.values_mut() {
                page.composio = ComposioCard::default();
            }
            if let (Err(error), Some(page)) = (removed, this.page_mut()) {
                page.composio.problem = Some(error);
            }
            this.read_bot_composio(cx);
            cx.notify();
        });
        let title = tr("Remove the Composio key?").to_owned();
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn type_composio_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let field =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search Composio’s apps")));
        field.update(cx, |field, cx| field.focus(window, cx));
        self.set_composio(&folder, |card| card.search = Some(field), cx);
    }

    fn search_composio(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let typed = self.page_mut().and_then(|page| {
            let field = page.composio.search.as_ref()?;
            Some(field.read(cx).value().trim().to_owned())
        });
        let search = typed.unwrap_or_default();
        if search.is_empty() {
            self.set_composio(&folder, |card| card.found = None, cx);
            return;
        }
        let (store, base) = (
            Store(self.bots.keyring.clone()),
            self.bots.composio_api.clone(),
        );
        let asking = cx.background_spawn(async move {
            let key = store.key().ok_or_else(|| said(&Error::KeyRejected))?;
            Api::at(&base, &key)
                .apps(&search)
                .map_err(|error| said(&error))
        });
        cx.spawn(async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                this.set_composio(
                    &folder,
                    |card| match found {
                        Ok(found) => card.found = Some(found),
                        Err(error) => card.problem = Some(error),
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Give the bot its Composio tool, open the app's sign-in and wait for it.
    fn connect_composio_app(&mut self, app: String, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let store = Store(self.bots.keyring.clone());
        let base = self.bots.composio_api.clone();
        self.set_composio(
            &bot.folder,
            |card| {
                card.busy = true;
                card.problem = None;
            },
            cx,
        );
        let (of, wanted) = (bot.clone(), app.clone());
        let asking = cx.background_spawn(async move {
            let key = store.key().ok_or_else(|| said(&Error::KeyRejected))?;
            let api = Api::at(&base, &key);
            let session = composio::ensure_session(&api, &store, &of.home, &of.folder)?;
            crate::bot_tools::keep_composio(&of.home, &session.url)?;
            api.connect_link(&session.id, &wanted)
                .map_err(|error| said(&error))
        });
        cx.spawn(async move |this, cx| {
            let link = asking.await;
            let mut wait = 0;
            let opened = this.update(cx, |this, cx| {
                let link = match link {
                    Ok(link) => link,
                    Err(error) => {
                        this.set_composio(
                            &bot.folder,
                            |card| {
                                card.busy = false;
                                card.problem = Some(error);
                            },
                            cx,
                        );
                        return false;
                    }
                };
                cx.open_url(&link);
                this.set_composio(
                    &bot.folder,
                    |card| {
                        card.busy = false;
                        card.waits += 1;
                        wait = card.waits;
                        card.waiting = Some((app.clone(), link.clone(), wait));
                    },
                    cx,
                );
                true
            });
            if !matches!(opened, Ok(true)) {
                return;
            }
            for _ in 0..LOOKS {
                cx.background_executor().timer(LOOK).await;
                let asked = this.update(cx, |this, cx| {
                    // Cancelled, or another app is waited for now.
                    let still = this.bots.pages.get(&bot.folder).is_some_and(|page| {
                        page.composio.waiting.as_ref().is_some_and(|w| w.2 == wait)
                    });
                    let store = Store(this.bots.keyring.clone());
                    let base = this.bots.composio_api.clone();
                    let user = composio::user_of(&bot.folder);
                    still.then(|| {
                        cx.background_spawn(async move {
                            Api::at(&base, &store.key()?).connections(&user).ok()
                        })
                    })
                });
                let Ok(Some(asked)) = asked else {
                    return;
                };
                let Some(connections) = asked.await else {
                    continue;
                };
                let done = connections.iter().any(|c| c.app == app && c.is_active());
                let _ = this.update(cx, |this, cx| {
                    this.set_composio(
                        &bot.folder,
                        |card| {
                            card.connections = connections;
                            if done {
                                card.waiting = None;
                            }
                        },
                        cx,
                    );
                });
                if done {
                    return;
                }
            }
        })
        .detach();
    }

    fn ask_disconnect_composio_app(
        &mut self,
        app: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let name = app_name(
            &app,
            self.page_mut().and_then(|p| p.composio.found.as_deref()),
        );
        let lines = vec![Line::Warning(trf(
            "{} can no longer use {}: its sign-in is deleted at Composio.",
            &[&bot.name, &name],
        ))];
        let title = trf("Disconnect {}?", &[&name]);
        let go = Choice::new(
            "composio-disconnect",
            "Disconnect",
            true,
            move |this, _, cx| {
                this.disconnect_composio_app(&bot, app.clone(), cx);
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn disconnect_composio_app(&self, bot: &Bot, app: String, cx: &Context<Self>) {
        let (store, base) = (
            Store(self.bots.keyring.clone()),
            self.bots.composio_api.clone(),
        );
        let (user, bot) = (composio::user_of(&bot.folder), bot.clone());
        let asking = cx.background_spawn(async move {
            let key = store.key().ok_or_else(|| said(&Error::KeyRejected))?;
            let api = Api::at(&base, &key);
            let all = api.connections(&user).map_err(|error| said(&error))?;
            all.iter()
                .filter(|c| c.app == app)
                .try_for_each(|c| api.disconnect(&c.id))
                .map_err(|error| said(&error))
        });
        cx.spawn(async move |this, cx| {
            let answer = asking.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = answer {
                    this.set_composio(&bot.folder, |card| card.problem = Some(error), cx);
                }
                this.load_composio(bot, cx);
            });
        })
        .detach();
    }

    /// The Composio part of the connectors of a bot.
    pub(super) fn composio_card(card: &ComposioCard, cx: &Context<Self>) -> Div {
        let mut content = group(Some("Composio"), cx).debug_selector(|| "composio-card".to_owned());
        content = content.children(card.problem.clone().map(|said| {
            div()
                .px_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(said)
        }));
        if let Some(field) = &card.key {
            return content.child(Self::composio_key_form(field, card.busy, cx));
        }
        let Some(hint) = &card.hint else {
            return content
                .child(note(
                    tr("Your Composio project key lets your bots use the apps you connect there. It stays on this computer; bots never see it.").to_owned(),
                    cx,
                ))
                .child(
                    row("composio-add-key", tr("Add your Composio key"), None, cx).on_click(
                        cx.listener(|this, _, window, cx| this.ask_composio_key(window, cx)),
                    ),
                )
                .child(
                    row("composio-get-key", tr("Get a key"), None, cx).on_click(cx.listener(
                        |_, _, _, cx| cx.open_url("https://dashboard.composio.dev"),
                    )),
                );
        };
        content = content.child(note(trf("Composio key · ends in {}", &[hint]), cx));
        content = match &card.search {
            Some(field) => content.child(
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .child(div().flex_1().child(Input::new(field).small()))
                    .child(
                        button("composio-search-go", tr("Search"), false, cx)
                            .debug_selector(|| "composio-search-go".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.search_composio(cx))),
                    ),
            ),
            None => content.child(
                row("composio-search", tr("Search Composio’s apps"), None, cx).on_click(
                    cx.listener(|this, _, window, cx| this.type_composio_search(window, cx)),
                ),
            ),
        };
        content = content.children(Self::composio_apps(card, cx));
        content
            .child(
                row("composio-change-key", tr("Replace key"), None, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_composio_key(window, cx))),
            )
            .child(
                row(
                    "composio-remove-key-row",
                    tr("Remove the Composio key…"),
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ask_remove_composio_key(window, cx);
                })),
            )
            .child(note(
                tr("Your app sign-ins are held by Composio.").to_owned(),
                cx,
            ))
    }

    fn composio_key_form(field: &Entity<InputState>, busy: bool, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(note(tr("Composio API key").to_owned(), cx))
            .child(div().px_2().child(Input::new(field).small()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .child(
                        button("composio-save-key", tr("Add key"), true, cx)
                            .debug_selector(|| "composio-save-key".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_composio_key(window, cx);
                            })),
                    )
                    .child(
                        button("composio-cancel-key", tr("Cancel"), false, cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(page) = this.page_mut() {
                                    page.composio.key = None;
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .children(busy.then(|| note(tr("Checking…").to_owned(), cx))),
            )
    }

    /// A row for each app that is connected, then for each that can be.
    fn composio_apps(card: &ComposioCard, cx: &Context<Self>) -> Vec<AnyElement> {
        let found = card.found.as_deref();
        let offered: Vec<String> = found.map_or_else(
            || {
                CURATED
                    .iter()
                    .map(|(slug, _, _)| (*slug).to_owned())
                    .collect()
            },
            |found| found.iter().map(|app| app.slug.clone()).collect(),
        );
        let mut slugs: Vec<String> = card.connections.iter().map(|c| c.app.clone()).collect();
        slugs.sort();
        slugs.dedup();
        for slug in offered {
            if !slugs.contains(&slug) {
                slugs.push(slug);
            }
        }
        let mut rows = Vec::new();
        if found.is_some_and(<[ToolApp]>::is_empty) {
            rows.push(
                note(tr("Composio has no app of that name.").to_owned(), cx).into_any_element(),
            );
        }
        for slug in slugs {
            let name = app_name(&slug, found);
            let of_app: Vec<&Connection> =
                card.connections.iter().filter(|c| c.app == slug).collect();
            let active = of_app.iter().find(|c| c.is_active());
            let waiting = card.waiting.as_ref().filter(|w| w.0 == slug);
            let line = match (active, waiting) {
                (_, Some(_)) => {
                    tr("Waiting for you to finish signing in, in your browser").to_owned()
                }
                (Some(c), None) => c.label.as_ref().map_or_else(
                    || tr("Connected").to_owned(),
                    |label| trf("Connected as {}", &[label]),
                ),
                (None, None) if !of_app.is_empty() => tr("Needs you to sign in again").to_owned(),
                (None, None) => CURATED
                    .iter()
                    .find(|(one, _, _)| *one == slug)
                    .map_or_else(String::new, |(_, _, line)| tr(line).to_owned()),
            };
            let app = slug.clone();
            let title = if line.is_empty() {
                name
            } else {
                format!("{name} — {line}")
            };
            let element = row(format!("composio-app-{slug}"), title, None, cx).on_click({
                let (connected, waiting) = (active.is_some(), waiting.is_some());
                cx.listener(move |this, _, window, cx| {
                    if connected {
                        this.ask_disconnect_composio_app(app.clone(), window, cx);
                    } else if waiting {
                        // Pressing again stops the wait.
                        if let Some(page) = this.page_mut() {
                            page.composio.waiting = None;
                        }
                        cx.notify();
                    } else {
                        this.connect_composio_app(app.clone(), cx);
                    }
                })
            });
            rows.push(element.into_any_element());
        }
        rows
    }
}
