// The card of Feishu/Lark in the connectors of a bot and its setup follow Orca (https://github.com/stablyai/orca),
// commit 219953a35e:
//   src/renderer/src/components/bots/lark/BotLarkCard.tsx
//   src/renderer/src/components/bots/lark/BotLarkSetupDialog.tsx
//   src/renderer/src/components/bots/lark/BotLarkSetupSteps.tsx
//   src/renderer/src/components/bots/lark/BotLarkManualStep.tsx
//   src/renderer/src/components/bots/lark/BotLarkManualFinishStep.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Feishu/Lark for one bot: making its app by scanning a code or by hand, claiming it, who may ask it, and removing
//! it.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::bot_settings::{group, row};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::chat_apps::lark::{self, Accounts, Api, Polled, Region, Registration};
use crate::chat_apps::{App, Connection, Listening, Person};
use crate::cli::chat_apps_connect_lark as connect;
use crate::i18n::{tr, trf};

/// Where the calls go, which tests replace.
#[derive(Default, Clone)]
pub(super) struct LarkServers {
    pub(super) api: Option<String>,
    pub(super) accounts: Accounts,
}

impl LarkServers {
    fn api(&self, region: Region, app: &str, secret: &str) -> Api {
        self.api.as_ref().map_or_else(
            || Api::new(region, app, secret),
            |base| Api::at(base, app, secret),
        )
    }
}

/// How far the setup is.
enum Step {
    /// The code is shown and asked about.
    Scan {
        registration: Option<Registration>,
        expired: bool,
    },
    /// The App ID and the App Secret are typed.
    Manual {
        app: Entity<InputState>,
        secret: Entity<InputState>,
    },
}

/// What the card of the shown bot holds.
#[derive(Default)]
pub(super) struct LarkCard {
    pub(super) connection: Option<Connection>,
    setup: Option<(Region, Step)>,
    /// Counts the logins that were started, so that only the latest is asked about.
    started: u64,
    checking: bool,
    pub(super) problem: Option<String>,
}

const fn service(region: Region) -> &'static str {
    match region {
        Region::Feishu => "Feishu",
        Region::Lark => "Lark",
    }
}

fn note(words: String, cx: &gpui_kit::App) -> Div {
    div()
        .px_2()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(words)
}

/// The code as squares, dark on white so that a phone reads it.
fn qr_code(text: &str) -> Option<Div> {
    const SIZE: f32 = 220.;
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let dots: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    let painted = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            #[allow(clippy::cast_precision_loss)]
            let dot = bounds.size.width / width as f32;
            for (at, _) in dots.iter().enumerate().filter(|(_, dark)| **dark) {
                #[allow(clippy::cast_precision_loss)]
                let (x, y) = ((at % width) as f32, (at / width) as f32);
                let origin = bounds.origin + point(dot * x, dot * y);
                window.paint_quad(fill(Bounds::new(origin, size(dot, dot)), black()));
            }
        },
    )
    .size(px(SIZE));
    Some(
        div()
            .debug_selector(|| "lark-qr".to_owned())
            .mx_2()
            .p_3()
            .bg(white())
            .size(px(SIZE + 24.))
            .child(painted),
    )
}

impl Workbench {
    /// Read what Feishu/Lark is for the bot whose page is shown.
    pub(super) fn read_bot_lark(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let read = self
            .chat_connections()
            .and_then(|connections| connections.of(&folder, App::Lark));
        if let Some(page) = self.page_mut()
            && page.lark.connection != read
        {
            page.lark.connection = read;
            cx.notify();
        }
    }

    fn set_lark(&mut self, set: impl FnOnce(&mut LarkCard), cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            set(&mut page.lark);
        }
        cx.notify();
    }

    /// Start to make an app by scanning a code.
    pub(super) fn scan_lark(&mut self, region: Region, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let mut number = 0;
        self.set_lark(
            |card| {
                card.started += 1;
                number = card.started;
                card.problem = None;
                card.setup = Some((
                    region,
                    Step::Scan {
                        registration: None,
                        expired: false,
                    },
                ));
            },
            cx,
        );
        let accounts = self.bots.lark.accounts.clone();
        cx.spawn(async move |this, cx| {
            let name = bot.name.clone();
            let asked = accounts.clone();
            let begun = cx
                .background_spawn(async move { asked.begin(region, &name) })
                .await;
            let mut registration = match begun {
                Ok(registration) => registration,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.lark_login_failed(&bot.folder, number, &error.to_string(), cx);
                    });
                    return;
                }
            };
            loop {
                // The card may be gone, closed or showing a later code.
                let shown = registration.clone();
                let wanted = this.update(cx, |this, cx| {
                    let Some(card) = this.lark_login(&bot.folder, number) else {
                        return false;
                    };
                    card.setup = Some((
                        region,
                        Step::Scan {
                            registration: Some(shown),
                            expired: false,
                        },
                    ));
                    cx.notify();
                    true
                });
                if !matches!(wanted, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(registration.interval).await;
                let (asked, about) = (accounts.clone(), registration.clone());
                let polled = cx.background_spawn(async move { asked.poll(&about) }).await;
                match polled {
                    // A passing failure: ask again.
                    Ok(Polled::Pending) | Err(_) => {}
                    Ok(Polled::OnLark) => registration.ask = Region::Lark,
                    Ok(other) => {
                        let _ = this.update(cx, |this, cx| {
                            this.lark_login_ended(&bot, number, other, cx);
                        });
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// The card of the bot in `folder`, while it still waits for the login `number`.
    fn lark_login(&mut self, folder: &str, number: u64) -> Option<&mut LarkCard> {
        let card = &mut self.bots.pages.get_mut(folder)?.lark;
        let scanning = matches!(card.setup, Some((_, Step::Scan { .. })));
        (scanning && card.started == number).then_some(card)
    }

    fn lark_login_failed(&mut self, folder: &str, number: u64, why: &str, cx: &mut Context<Self>) {
        if let Some(card) = self.lark_login(folder, number) {
            card.setup = None;
            card.problem = Some(trf("Could not connect to {}.", &["Feishu / Lark"]) + " " + why);
            cx.notify();
        }
    }

    fn lark_login_ended(&mut self, bot: &Bot, number: u64, how: Polled, cx: &mut Context<Self>) {
        match how {
            Polled::Done {
                app,
                secret,
                region,
                owner,
            } => {
                if self.lark_login(&bot.folder, number).is_some() {
                    self.connect_lark(region, app, secret, owner, cx);
                }
            }
            Polled::Expired => {
                if let Some(card) = self.lark_login(&bot.folder, number)
                    && let Some((_, Step::Scan { expired, .. })) = &mut card.setup
                {
                    *expired = true;
                    cx.notify();
                }
            }
            Polled::Denied => {
                let why = tr("Sign-in was cancelled. Scan again or set up manually.").to_owned();
                if let Some(card) = self.lark_login(&bot.folder, number) {
                    card.setup = None;
                    card.problem = Some(why);
                    cx.notify();
                }
            }
            Polled::Failed(why) => self.lark_login_failed(&bot.folder, number, &why, cx),
            Polled::Pending | Polled::OnLark => {}
        }
    }

    fn type_lark_credentials(
        &mut self,
        region: Region,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.new(|cx| InputState::new(window, cx).placeholder("cli_…"));
        let secret = cx.new(|cx| InputState::new(window, cx).masked(true));
        app.update(cx, |field, cx| field.focus(window, cx));
        self.set_lark(
            |card| {
                card.problem = None;
                card.setup = Some((region, Step::Manual { app, secret }));
            },
            cx,
        );
    }

    fn connect_typed_lark(&mut self, cx: &mut Context<Self>) {
        let typed = self.page_mut().and_then(|page| {
            let Some((region, Step::Manual { app, secret })) = &page.lark.setup else {
                return None;
            };
            let value = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
            Some((*region, value(app), value(secret)))
        });
        if let Some((region, app, secret)) = typed
            && !app.is_empty()
            && !secret.is_empty()
        {
            self.connect_lark(region, app, secret, None, cx);
        }
    }

    fn connect_lark(
        &mut self,
        region: Region,
        app: String,
        secret: String,
        owner: Option<Person>,
        cx: &mut Context<Self>,
    ) {
        let (Some(bot), Some(connections)) = (self.bot_here().cloned(), self.chat_connections())
        else {
            return;
        };
        let api = self.bots.lark.api(region, &app, &secret);
        self.set_lark(
            |card| {
                card.checking = true;
                card.problem = None;
            },
            cx,
        );
        let folder = bot.folder.clone();
        let asking = cx.background_spawn(async move {
            connect(&connections, &bot, &api, region, &app, &secret, owner)
        });
        cx.spawn(async move |this, cx| {
            let answer = asking.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(page) = this.bots.pages.get_mut(&folder) {
                    page.lark.checking = false;
                    match answer {
                        Ok(()) => page.lark.setup = None,
                        Err(error) => page.lark.problem = Some(error),
                    }
                }
                this.read_bot_lark(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_remove_lark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Some(connection) = self
            .chat_connections()
            .and_then(|connections| connections.of(&bot.folder, App::Lark))
        else {
            return;
        };
        let name = service(Region::of(connection.region.as_deref().unwrap_or_default()));
        let lines = vec![Line::Warning(trf(
            "Removing stops new work from {} and clears the App Secret from this computer. Who may ask it and which chats continue its conversations are forgotten. It does not delete the app {} there.",
            &[name, &connection.account],
        ))];
        let go = Choice::new("lark-remove", "Remove", true, move |this, _, cx| {
            let Some(connections) = this.chat_connections() else {
                return;
            };
            let removed = connections.disconnect(&bot.home, &bot.folder, App::Lark);
            this.set_lark(|card| card.problem = removed.err(), cx);
            this.read_bot_lark(cx);
        });
        let title = trf("Remove {}?", &[&connection.handle]);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The Feishu/Lark part of the connectors of a bot.
    pub(super) fn lark_card(bot: &Bot, card: &LarkCard, cx: &Context<Self>) -> Div {
        let mut content =
            group(Some("Feishu / Lark"), cx).debug_selector(|| "lark-card".to_owned());
        content = content.children(card.problem.clone().map(|said| {
            div()
                .px_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(said)
        }));
        if let Some((region, step)) = &card.setup {
            return content.child(Self::lark_setup(*region, step, card.checking, cx));
        }
        let Some(connection) = &card.connection else {
            return content.children([Region::Feishu, Region::Lark].map(|region| {
                row(
                    format!("lark-scan-{}", region.key()),
                    trf("Connect {}", &[service(region)]),
                    None,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.scan_lark(region, cx)))
            }));
        };
        let region = Region::of(connection.region.as_deref().unwrap_or_default());
        let name = service(region);
        content = content.child(note(format!("{} · {name}", connection.handle), cx));
        if connection.listening == Listening::Rejected {
            content = content
                .child(note(
                    trf(
                        "Those credentials were not accepted by {}. Check the App ID, App Secret, and region.",
                        &[name],
                    ),
                    cx,
                ))
                .child(
                    row("lark-reconnect", tr("Reconnect"), None, cx).on_click(cx.listener(
                        move |this, _, window, cx| this.type_lark_credentials(region, window, cx),
                    )),
                );
        }
        if let Some(owner) = &connection.owner {
            content = content
                .child(note(
                    trf(
                        "Direct message {}, or mention it in a group it is in.",
                        &[&connection.handle],
                    ),
                    cx,
                ))
                .child(note(
                    tr("Listens while this computer is running.").to_owned(),
                    cx,
                ))
                .child(Self::chat_people(bot, connection, owner, cx));
        } else if let Some((code, _)) = &connection.code {
            content = content.child(Self::lark_finish(region, &connection.handle, code, cx));
        }
        content.child(
            row(
                "lark-remove-row",
                trf("Remove {}…", &[&connection.handle]),
                None,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.ask_remove_lark(window, cx))),
        )
    }

    /// What is left to do in the developer console, and the message that claims the app.
    fn lark_finish(region: Region, bot: &str, code: &str, cx: &Context<Self>) -> Div {
        let name = service(region);
        let steps = [
            tr("Events & Callbacks → Event configuration: set Subscription mode to \"Receive events through persistent connection\", then Verify and Save.").to_owned(),
            tr("Add Events: add the message event im.message.receive_v1.").to_owned(),
            tr("Version Management & Release: create a version and publish.").to_owned(),
        ];
        let copied = code.to_owned();
        div()
            .flex()
            .flex_col()
            .child(note(trf("Finish in {}", &[name]), cx))
            .children(steps.into_iter().map(|step| note(step, cx)))
            .child(
                row("lark-console", trf("Open {} Console", &[name]), None, cx)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(region.console()))),
            )
            .child(note(
                trf(
                    "Send this message in a direct message to {} in {} so orcxide knows you own the app.",
                    &[bot, name],
                ),
                cx,
            ))
            .child(
                div()
                    .debug_selector(|| "lark-code".to_owned())
                    .px_2()
                    .child(code.to_owned()),
            )
            .child(
                row("lark-copy-code", tr("Copy pairing message"), None, cx).on_click(cx.listener(
                    move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    },
                )),
            )
            .child(note(tr("Waiting for your message…").to_owned(), cx))
    }

    fn lark_setup(region: Region, step: &Step, checking: bool, cx: &Context<Self>) -> Div {
        let name = service(region);
        let cancel = button("lark-back", tr("Cancel"), false, cx)
            .debug_selector(|| "lark-back".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.set_lark(|card| card.setup = None, cx)));
        let content = div().flex().flex_col().gap_1();
        match step {
            Step::Scan {
                registration,
                expired,
            } => {
                let content = match registration {
                    _ if *expired => content
                        .child(note(tr("Link expired.").to_owned(), cx))
                        .child(
                            row("lark-new-code", tr("Get a new code"), None, cx).on_click(
                                cx.listener(move |this, _, _, cx| this.scan_lark(region, cx)),
                            ),
                        ),
                    Some(registration) => {
                        let (open, copy) = (registration.url.clone(), registration.url.clone());
                        content
                            .child(note(
                                trf("Scan with the {} app, or open it in your browser.", &[name]),
                                cx,
                            ))
                            .children(qr_code(&registration.url))
                            .child(
                                row("lark-open", tr("Open in browser"), None, cx)
                                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&open))),
                            )
                            .child(row("lark-copy", tr("Copy link"), None, cx).on_click(
                                cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                }),
                            ))
                            .child(note(tr("Waiting for scan…").to_owned(), cx))
                    }
                    None => content.child(note(tr("Checking…").to_owned(), cx)),
                };
                content
                    .child(
                        row("lark-manual", tr("Set up manually"), None, cx).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.type_lark_credentials(region, window, cx);
                            },
                        )),
                    )
                    .child(div().flex().px_2().child(cancel))
            }
            Step::Manual { app, secret } => {
                let connect = button("lark-connect", tr("Connect"), true, cx)
                    .debug_selector(|| "lark-connect".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.connect_typed_lark(cx)));
                content
                    .child(note(
                        trf(
                            "In the {} Developer Console, create a custom app or use an existing one. Enable Bot under Add Features, batch-import the permissions, then paste the App ID and App Secret from Credentials & Basic Info.",
                            &[name],
                        ),
                        cx,
                    ))
                    .child(
                        row(
                            "lark-console",
                            trf("Open {} Developer Console", &[name]),
                            None,
                            cx,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(region.console()))),
                    )
                    .child(
                        row("lark-scopes", tr("Copy permissions JSON"), None, cx).on_click(
                            cx.listener(|_, _, _, cx| {
                                let json = lark::permissions_json();
                                cx.write_to_clipboard(ClipboardItem::new_string(json));
                            }),
                        ),
                    )
                    .child(note("App ID".to_owned(), cx))
                    .child(div().px_2().child(Input::new(app).small()))
                    .child(note("App Secret".to_owned(), cx))
                    .child(div().px_2().child(Input::new(secret).small()))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .px_2()
                            .child(connect)
                            .child(cancel)
                            .children(checking.then(|| note(tr("Checking…").to_owned(), cx))),
                    )
            }
        }
    }
}
