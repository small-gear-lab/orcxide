// The saved keys and the sign-in of a server follow Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/settings/mcp-servers/McpServerPage.tsx
//   src/renderer/src/components/settings/mcp-servers/McpServerDraftFields.tsx
//   src/main/mcp-servers/mcp-host-list-sign-in.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What orcxide keeps for its own servers beside the settings: the values of their headers or variables, and a
//! sign-in. They are kept as those of a bot's tools are, in a folder of their own, and are never shown again.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::bot_tool_oauth::{Failure, Need, Status, Store, discover};
use crate::bot_tools::{self, Values};
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;

/// The fields of the server whose details are shown.
pub(super) struct Fields {
    of: String,
    pub(super) name: Entity<InputState>,
    pub(super) value: Entity<InputState>,
}

/// A sign-in that runs.
pub(super) struct Signing {
    pub(super) of: String,
    cancel: Arc<AtomicBool>,
}

/// The folder of what is kept for the servers of the settings in `user`.
pub fn home(user: &Path) -> Option<PathBuf> {
    Some(user.parent()?.join("mcp"))
}

/// Keep `values` for `server`; a server with none and no sign-in is not kept.
fn keep(home: &Path, server: &McpServer, values: Values) -> Result<(), String> {
    let kept = bot_tools::read(home)?
        .iter()
        .any(|one| one.name == server.name);
    let signed = bot_tools::sign_ins(home).contains_key(&server.name);
    if !kept {
        bot_tools::add_all(home, vec![(server.clone(), true, values)], &[])?;
    } else if values.is_empty() && !signed {
        bot_tools::remove(home, &server.name)?;
    } else {
        bot_tools::change(home, &server.name, server.clone(), values, &[])?;
    }
    Ok(())
}

/// Whether `name` can be kept for `server`: the name of a header, or of a variable of the environment.
fn named(server: &McpServer, name: &str) -> bool {
    if server.url.is_some() {
        bot_tools::header_name(name)
    } else {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }
}

impl Workbench {
    pub(super) fn mcp_home(&self) -> Option<PathBuf> {
        home(&self.settings_files()?.user)
    }

    /// Where what is kept for the server named `name` lies.
    pub(super) fn mcp_home_of(&self, name: &str) -> Option<PathBuf> {
        let mut servers = self.agents.mcp_servers.iter();
        let added = servers.any(|s| s.name == name && s.plugin.is_some());
        let home = self.mcp_home()?;
        Some(if added {
            crate::mcp_plugins::home(&home)
        } else {
            home
        })
    }

    /// What is kept for the server named `name`.
    pub(super) fn mcp_values(&self, name: &str) -> Values {
        self.mcp_home_of(name)
            .and_then(|home| bot_tools::values(&home, name).ok())
            .unwrap_or_default()
    }

    /// The server as it is checked: with its headers, or started through orcxide, which has what is kept.
    pub(super) fn mcp_checked(&self, server: McpServer) -> (McpServer, Vec<(String, String)>) {
        // A check starts its own, and does not join the one that is shared.
        let server = McpServer {
            shared_process: false,
            ..server
        };
        let Some(home) = self.mcp_home_of(&server.name) else {
            return (server, Vec::new());
        };
        let signed = bot_tools::sign_ins(&home).contains_key(&server.name);
        if server.url.is_some() && !signed {
            let headers = self.mcp_values(&server.name);
            return (server, headers.into_iter().collect());
        }
        let program = std::env::current_exe().map_or_else(
            |_| "orcxide".to_owned(),
            |program| program.display().to_string(),
        );
        (bot_tools::handed(&home, server, &program), Vec::new())
    }

    /// Whether anything is kept for the server that goes with it when it is removed.
    pub(super) fn mcp_keeps(&self, name: &str) -> bool {
        !self.mcp_values(name).is_empty()
            || self
                .mcp_home_of(name)
                .is_some_and(|home| bot_tools::sign_ins(&home).contains_key(name))
    }

    fn mcp_store(&self, name: &str) -> Option<Store> {
        Some(Store {
            curl: self.mcp_curl(),
            secrets: self.prefs.keyring.0.clone(),
            ..Store::of_user(&self.mcp_home_of(name)?)
        })
    }

    /// Move what is kept from `old` to `new`, as its name or definition changes. A sign-in is for one address.
    pub(super) fn carry_mcp(
        &self,
        old: &McpServer,
        new: &McpServer,
        cx: &Context<Self>,
    ) -> Result<(), String> {
        let (Some(home), Some(store)) = (self.mcp_home(), self.mcp_store(&old.name)) else {
            return Ok(());
        };
        if !bot_tools::read(&home)?
            .iter()
            .any(|one| one.name == old.name)
        {
            return Ok(());
        }
        let values = bot_tools::values(&home, &old.name)?;
        let signed = bot_tools::sign_ins(&home).contains_key(&old.name);
        bot_tools::change(&home, &old.name, new.clone(), values, &[])?;
        let (from, to) = (old.name.clone(), new.name.clone());
        let same = old.url == new.url;
        if signed && (from != to || !same) {
            cx.background_spawn(async move {
                let done = if same {
                    store.rename(&from, &to)
                } else {
                    store.forget(&from)
                };
                if let Err(error) = done {
                    eprintln!("orcxide: the sign-in of {from}: {error}");
                }
            })
            .detach();
        }
        Ok(())
    }

    /// Forget what is kept for a server that is removed, and end its sign-in.
    pub(super) fn forget_mcp(&mut self, name: &str, cx: &Context<Self>) {
        let (Some(home), Some(store)) = (self.mcp_home(), self.mcp_store(name)) else {
            return;
        };
        let signed = bot_tools::sign_ins(&home).contains_key(name);
        if let Err(error) = bot_tools::remove(&home, name) {
            self.settings.mcp.say(error);
        }
        if signed {
            let name = name.to_owned();
            cx.background_spawn(async move {
                if let Err(error) = store.forget(&name) {
                    eprintln!("orcxide: the sign-in of {name}: {error}");
                }
            })
            .detach();
        }
    }

    pub(super) fn mcp_fields(name: &str, window: &mut Window, cx: &mut Context<Self>) -> Fields {
        Fields {
            of: name.to_owned(),
            name: cx.new(|cx| InputState::new(window, cx).placeholder(tr("Name"))),
            value: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(tr("Value"))
            }),
        }
    }

    fn write_values(&mut self, server: &McpServer, values: Values, cx: &mut Context<Self>) {
        let Some(home) = self.mcp_home() else {
            return;
        };
        self.settings.mcp.changed(&server.name);
        match keep(&home, server, values) {
            Ok(()) => self.note_stale_chats(cx),
            Err(error) => self.settings.mcp.say(error),
        }
        cx.notify();
    }

    /// Keep the values that a server brought from where it was.
    pub(super) fn keep_moved(
        &mut self,
        server: &McpServer,
        values: Values,
        cx: &mut Context<Self>,
    ) {
        if !values.is_empty() {
            self.write_values(server, values, cx);
        }
    }

    /// Ask before a saved value is replaced or removed.
    fn ask_to_lose(
        &mut self,
        server: McpServer,
        lost: &str,
        values: Values,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = if server.url.is_some() {
            "The saved values of these headers are lost: {}"
        } else {
            "The saved values of these variables are lost: {}"
        };
        let title = trf("Save the changes to {}?", &[&server.name]);
        let lines = vec![Line::Warning(trf(message, &[lost]))];
        let save = Choice::new("replace-values", "Save", true, move |this, _, cx| {
            this.write_values(&server, values.clone(), cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![save], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Save what the two fields say.
    fn save_value(&mut self, server: McpServer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.settings.mcp.fields else {
            return;
        };
        let (name_field, value_field) = (fields.name.clone(), fields.value.clone());
        let name = name_field.read(cx).value().trim().to_owned();
        let value = value_field.read(cx).value().to_string();
        if !named(&server, &name) || value.is_empty() {
            let wrong = tr("Enter a valid name and value for every row, or remove the row.");
            self.settings.mcp.say(wrong.to_owned());
            cx.notify();
            return;
        }
        for field in [name_field, value_field] {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        let mut values = self.mcp_values(&server.name);
        // Headers are told apart whatever their letters' case.
        let old = values
            .keys()
            .find(|old| **old == name || (server.url.is_some() && old.eq_ignore_ascii_case(&name)));
        let old = old.cloned();
        if let Some(old) = &old {
            values.remove(old);
        }
        values.insert(name, value);
        match old {
            Some(old) => self.ask_to_lose(server, &old, values, window, cx),
            None => self.write_values(&server, values, cx),
        }
    }

    /// Ask the app at the address of `server` whether it wants a sign-in that orcxide can make, and offer it then.
    pub(super) fn find_mcp_sign_in(
        &self,
        server: McpServer,
        then: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let (Some(url), Some(home), Some(store)) = (
            server.url.clone(),
            self.mcp_home_of(&server.name),
            self.mcp_store(&server.name),
        ) else {
            return;
        };
        if bot_tools::sign_ins(&home).contains_key(&server.name) {
            return;
        }
        let need = cx.background_spawn(async move {
            let curl: Vec<&str> = store.curl.iter().map(String::as_str).collect();
            discover(&url, &curl)
        });
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(need.await, Ok(Need::OAuth(_))) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let values = this.mcp_values(&server.name);
                let kept = bot_tools::read(&home)
                    .is_ok_and(|kept| kept.iter().any(|one| one.name == server.name));
                let added = if kept {
                    Ok(())
                } else {
                    bot_tools::add_all(&home, vec![(server.clone(), true, values)], &[]).map(drop)
                };
                let said = added.and_then(|()| {
                    bot_tools::set_sign_in(&home, &server.name, Some(Status::SignedOut))
                });
                match said {
                    Err(error) => this.settings.mcp.say(error),
                    Ok(()) if then => this.sign_in_server(&server, window, cx),
                    Ok(()) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Register with the app, open its page in the browser and wait for it to come back.
    pub(super) fn sign_in_server(
        &mut self,
        server: &McpServer,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(url), Some(store)) = (server.url.clone(), self.mcp_store(&server.name)) else {
            return;
        };
        if self.settings.mcp.signing.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let name = server.name.clone();
        self.settings.mcp.signing = Some(Signing {
            of: name.clone(),
            cancel: Arc::clone(&cancel),
        });
        cx.notify();
        let begun = cx.background_spawn(async move { store.begin(&name, &url) });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match begun.await {
                Ok(attempt) => {
                    let address = attempt.authorization.clone();
                    if cancel.load(Ordering::Relaxed)
                        || this.update(cx, |_, cx| cx.open_url(&address)).is_err()
                    {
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
                if !cancel.load(Ordering::Relaxed) {
                    this.settings.mcp.signing = None;
                    if let Err(failure) = outcome {
                        this.settings.mcp.say(failure.words());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn cancel_server_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(signing) = self.settings.mcp.signing.take() {
            signing.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn ask_to_sign_out_server(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Sign out of {}?", &[&name]);
        let lines = vec![Line::Warning(trf(
            "{} can’t use it until you sign in again.",
            &["orcxide"],
        ))];
        let out = Choice::new(
            "sign-out-server",
            "Sign out",
            true,
            move |this, window, cx| {
                let (Some(home), Some(store)) = (this.mcp_home_of(&name), this.mcp_store(&name))
                else {
                    return;
                };
                let name = name.clone();
                let done = cx.background_spawn({
                    let name = name.clone();
                    async move { store.sign_out(&name) }
                });
                cx.spawn_in(window, async move |this, cx| {
                    let done = done.await;
                    let _ = this.update(cx, |this, cx| {
                        let said = done.and_then(|()| {
                            bot_tools::set_sign_in(&home, &name, Some(Status::SignedOut))
                        });
                        if let Err(error) = said {
                            this.settings.mcp.say(error);
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![out], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// How the sign-in of `server` stands, with what can be done about it.
    fn server_sign_in(&self, server: &McpServer, cx: &Context<Self>) -> Option<Div> {
        let home = self.mcp_home_of(&server.name)?;
        let status = *bot_tools::sign_ins(&home).get(&server.name)?;
        let signing = self.settings.mcp.signing.as_ref();
        let (name, signed_in) = (server.name.clone(), server.clone());
        let press = |id: &'static str, said: &'static str| {
            button(id, tr(said), false, cx).debug_selector(move || id.to_owned())
        };
        let (line, act) = if signing.is_some_and(|signing| signing.of == server.name) {
            let cancel = press("mcp-cancel-sign-in", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.cancel_server_sign_in(cx)));
            ("Finish in browser", cancel)
        } else if matches!(status, Status::SignedIn | Status::Limited) {
            let out = press("mcp-sign-out", "Sign out").on_click(cx.listener(
                move |this, _, window, cx| this.ask_to_sign_out_server(name.clone(), window, cx),
            ));
            ("Signed in", out)
        } else {
            let line = if status == Status::Lost {
                "Sign in again"
            } else {
                "Needs sign-in"
            };
            let act = press("mcp-sign-in", "Sign in").on_click(
                cx.listener(move |this, _, window, cx| this.sign_in_server(&signed_in, window, cx)),
            );
            (line, act)
        };
        let line = div()
            .flex_1()
            .text_color(cx.theme().muted_foreground)
            .child(tr(line));
        Some(div().flex().items_center().gap_2().child(line).child(act))
    }

    /// The headers or variables that are kept for `server`, the fields that keep one more, and its sign-in.
    pub(super) fn keys_of(&self, server: &McpServer, cx: &Context<Self>) -> Option<Div> {
        // What a plugin adds keeps its definition; only its sign-in is the user's.
        if server.plugin.is_some() {
            return self.server_sign_in(server, cx);
        }
        let fields = self.settings.mcp.fields.as_ref()?;
        if fields.of != server.name {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let heading = if server.url.is_some() {
            "Headers"
        } else {
            "Variables"
        };
        let values = self.mcp_values(&server.name);
        let rows = values.keys().enumerate().map(|(at, name)| {
            let (server, name) = (server.clone(), name.clone());
            let mut left = values.clone();
            left.remove(&name);
            let remove = div()
                .id(("mcp-key-remove", at))
                .debug_selector(move || format!("mcp-key-remove-{at}"))
                .px_1()
                .cursor_pointer()
                .child(tr("Remove"));
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().truncate().child(name.clone()))
                .child(div().text_color(muted).child(tr("Saved")))
                .child(remove.on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_to_lose(server.clone(), &name, left.clone(), window, cx);
                })))
        });
        let saved = server.clone();
        let add = div()
            .flex()
            .gap_2()
            .child(div().flex_1().child(Input::new(&fields.name).small()))
            .child(div().flex_1().child(Input::new(&fields.value).small()))
            .child(
                button("mcp-key-save", tr("Save"), false, cx)
                    .debug_selector(|| "mcp-key-save".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.save_value(saved.clone(), window, cx);
                    })),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(heading)))
                .children(rows)
                .child(add)
                .children(self.server_sign_in(server, cx)),
        )
    }
}
