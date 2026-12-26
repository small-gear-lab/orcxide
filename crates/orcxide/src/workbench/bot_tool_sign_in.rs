// The sign-in of a bot's tool in its settings follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/tools/bot-tool-sign-in-action.ts
//   src/shared/bots/tools/bot-tool-sign-in-face.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Signing a bot in to a tool: the row says how it stands, the sign-in opens in the browser and is waited for, and
//! signing out asks first.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use crate::bot_tool_oauth::{Failure, Need, Status, Store, discover};
use crate::bot_tools;
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;

/// A sign-in that runs.
#[derive(Clone)]
pub(super) struct Signing {
    /// The page of the browser, once the app has given it.
    page: Option<String>,
    cancel: Arc<AtomicBool>,
}

impl Workbench {
    pub(super) fn sign_in_store(&self, bot: &Bot) -> Store {
        Store {
            secrets: self.prefs.keyring.0.clone(),
            ..Store::of_user(&bot.home)
        }
    }

    /// Ask the app at the address of `name` whether it wants a sign-in that orcxide can make, and offer it then.
    pub(super) fn find_sign_in(&self, bot: &Bot, name: &str, window: &Window, cx: &Context<Self>) {
        let tools = bot_tools::read(&bot.home).unwrap_or_default();
        let found = tools.into_iter().find(|tool| tool.name == name);
        let Some(url) = found.and_then(|tool| tool.url) else {
            return;
        };
        if bot_tools::sign_ins(&bot.home).contains_key(name) {
            return;
        }
        let curl = self.sign_in_store(bot).curl;
        let need = cx.background_spawn(async move {
            let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
            discover(&url, &curl)
        });
        let (bot, name) = (bot.clone(), name.to_owned());
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(need.await, Ok(Need::OAuth(_))) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let said = bot_tools::set_sign_in(&bot.home, &name, Some(Status::SignedOut));
                this.after_extras(&bot, said, cx);
            });
        })
        .detach();
    }

    fn signing_of(&mut self, folder: &str, name: &str) -> Option<Signing> {
        let page = self.bots.pages.get_mut(folder)?;
        page.extras.signing.get(name).cloned()
    }

    /// Register with the app, open its page in the browser and wait for it to come back.
    fn connect_tool(&mut self, name: &str, window: &Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let tools = bot_tools::read(&bot.home).unwrap_or_default();
        let found = tools.into_iter().find(|tool| tool.name == name);
        let Some(url) = found.and_then(|tool| tool.url) else {
            return;
        };
        let store = self.sign_in_store(&bot);
        let cancel = Arc::new(AtomicBool::new(false));
        let Some(page) = self.page_mut() else {
            return;
        };
        if page.extras.signing.contains_key(name) {
            return;
        }
        page.extras.said = None;
        page.extras.signing.insert(
            name.to_owned(),
            Signing {
                page: None,
                cancel: Arc::clone(&cancel),
            },
        );
        cx.notify();
        let tool = name.to_owned();
        let begun = cx.background_spawn(async move { store.begin(&tool, &url) });
        let name = name.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match begun.await {
                Ok(attempt) => {
                    let address = attempt.authorization.clone();
                    let ours = this.update(cx, |this, cx| {
                        let ours = this
                            .signing_of(&bot.folder, &name)
                            .filter(|signing| Arc::ptr_eq(&signing.cancel, &cancel));
                        if ours.is_some()
                            && let Some(page) = this.bots.pages.get_mut(&bot.folder)
                            && let Some(signing) = page.extras.signing.get_mut(&name)
                        {
                            signing.page = Some(address.clone());
                            cx.open_url(&address);
                            cx.notify();
                        }
                        ours.is_some()
                    });
                    if !matches!(ours, Ok(true)) {
                        return;
                    }
                    let cancelled = Arc::clone(&cancel);
                    // A thread of its own: the wait can take minutes, and the pool is for what is soon done.
                    let (done, outcome) = async_channel::bounded(1);
                    std::thread::spawn(move || done.send_blocking(attempt.wait(&cancelled)));
                    outcome.recv().await.unwrap_or(Err(Failure::Cancelled))
                }
                Err(failure) => Err(failure),
            };
            let _ = this.update(cx, |this, cx| {
                let cancelled = cancel.load(Ordering::Relaxed);
                if let Some(page) = this.bots.pages.get_mut(&bot.folder) {
                    let ours = page.extras.signing.get(&name);
                    if ours.is_some_and(|signing| Arc::ptr_eq(&signing.cancel, &cancel)) {
                        page.extras.signing.remove(&name);
                    }
                    if !cancelled {
                        page.extras.said = outcome.err().map(|failure| failure.words());
                    }
                    page.extras.checked.remove(&name);
                }
                this.read_extras(&bot);
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_sign_in(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut()
            && let Some(signing) = page.extras.signing.remove(name)
        {
            signing.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// End what is kept of the sign-ins of `names` and ask the apps to end them. It does not wait for them.
    pub(super) fn forget_sign_ins(&self, bot: &Bot, names: Vec<String>, cx: &Context<Self>) {
        if names.is_empty() {
            return;
        }
        let store = self.sign_in_store(bot);
        cx.background_spawn(async move {
            for name in names {
                if let Err(error) = store.forget(&name) {
                    eprintln!("orcxide: the sign-in of {name}: {error}");
                }
            }
        })
        .detach();
    }

    fn ask_sign_out(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let title = trf("Sign out of {}?", &[name]);
        let lines = vec![Line::Warning(trf(
            "{} can’t use it until you sign in again.",
            &[&bot.name],
        ))];
        let name = name.to_owned();
        let out = Choice::new(
            "sign-out-tool",
            "Sign out",
            true,
            move |this, window, cx| {
                let store = this.sign_in_store(&bot);
                let (bot, name) = (bot.clone(), name.clone());
                let done = cx.background_spawn({
                    let name = name.clone();
                    async move { store.sign_out(&name) }
                });
                cx.spawn_in(window, async move |this, cx| {
                    let done = done.await;
                    let _ = this.update(cx, |this, cx| {
                        let said = done.and_then(|()| {
                            bot_tools::set_sign_in(&bot.home, &name, Some(Status::SignedOut))
                        });
                        this.after_extras(&bot, said, cx);
                    });
                })
                .detach();
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![out], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// How the sign-in of `tool` stands, with what can be done about it; nothing for a tool that orcxide does not
    /// sign in to.
    pub(super) fn sign_in_row(
        tool: &McpServer,
        at: usize,
        page: &BotPage,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let status = *page.extras.sign_ins.get(&tool.name)?;
        let signing = page.extras.signing.get(&tool.name);
        let button = |id: &'static str, label: &'static str| {
            Button::new((id, at))
                .label(tr(label))
                .xsmall()
                .debug_selector(move || format!("{id}-{at}"))
        };
        let name = tool.name.clone();
        let (line, buttons) = if let Some(signing) = signing {
            let again = signing.page.clone().map(|page| {
                button("open-sign-in", "Open page again")
                    .on_click(move |_, _, cx| cx.open_url(&page))
            });
            let cancel = button("cancel-sign-in", "Cancel")
                .on_click(cx.listener(move |this, _, _, cx| this.cancel_sign_in(&name, cx)));
            let line = if signing.page.is_some() {
                tr("Finish in browser")
            } else {
                tr("Finishing sign-in…")
            };
            (line, again.into_iter().chain([cancel]).collect::<Vec<_>>())
        } else {
            let line = match status {
                Status::SignedOut => tr("Needs sign-in"),
                Status::SignedIn | Status::Limited => tr("Signed in"),
                Status::Lost => tr("Sign in again"),
            };
            let act = if matches!(status, Status::SignedIn | Status::Limited) {
                button("sign-out", "Sign out").on_click(
                    cx.listener(move |this, _, window, cx| this.ask_sign_out(&name, window, cx)),
                )
            } else {
                button("sign-in", "Sign in").on_click(
                    cx.listener(move |this, _, window, cx| this.connect_tool(&name, window, cx)),
                )
            };
            (line, vec![act])
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(line),
                )
                .children(buttons),
        )
    }
}
