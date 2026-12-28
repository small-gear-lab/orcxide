//! On a page: the list of saved logins under a sign-in field, and the offer to save one that worked. Both are drawn
//! by the window, where the page can neither see nor press them.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-guest-service.ts`, `browser-password-save-prompts.ts`,
//! `browser-password-picker-keyboard.ts` and `src/renderer/src/components/browser-pane/passwords/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Workbench, length};
use crate::browser::passwords::login::{Decision, Outcome, Saved, Succeeded, decide};
use crate::browser::passwords::watcher::{Event, Field, Role, Watcher};
use crate::browser::passwords::{Entry, Vaults, host_of, origin};
use crate::browser::route;
use crate::i18n::tr;
use crate::workbench::dialog::button;

/// How long after the list shows a press on it is taken, so that a page cannot put a field under the pointer.
const CLICK_GUARD: Duration = Duration::from_millis(500);
/// How long an offer to save stays.
const OFFER_TIME: Duration = Duration::from_mins(5);

/// What a tab says, with its id.
type Events = (
    async_channel::Sender<(String, Event)>,
    async_channel::Receiver<(String, Event)>,
);

/// The connections that look after the passwords of the tabs that were looked at.
#[derive(Clone)]
pub(super) struct Listening {
    watchers: Arc<Mutex<BTreeMap<String, Watcher>>>,
    events: Events,
}

impl Default for Listening {
    fn default() -> Self {
        Self {
            watchers: Arc::default(),
            events: async_channel::unbounded(),
        }
    }
}

impl Listening {
    pub(super) fn drop_of(&self, gone: &[String]) {
        let mut watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        watchers.retain(|tab, _| !gone.contains(tab));
    }

    /// Look after the tab `tab` of the browser of `profile`.
    pub(super) fn to(&self, profile: &Path, tab: &str) {
        // As Orca, a page that is reached through an SSH host has no part in the passwords of this computer.
        if route::is_routed(profile) {
            return;
        }
        let mut watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        if !watchers.contains_key(tab)
            && let Ok(watcher) = Watcher::watch(profile, tab, self.events.0.clone())
        {
            watchers.insert(tab.to_owned(), watcher);
        }
    }
}

/// The list under a field.
struct Picker {
    tab: String,
    field: Field,
    /// The logins of the origin of the page, and then those of its site.
    logins: Vec<(Entry, bool)>,
    /// The one that the keys are on, once the Down arrow went into the list.
    selected: Option<usize>,
    shown_at: Instant,
}

/// An offer to save a login, or to update one.
struct Offer {
    id: u64,
    profile: String,
    origin: String,
    /// The entry whose password is updated; a new login without one.
    entry: Option<String>,
    username: Entity<InputState>,
    password: String,
    open: bool,
}

#[derive(Default)]
pub(super) struct Page {
    picker: Option<Picker>,
    /// One for each tab: a newer login replaces one that was not answered.
    offers: BTreeMap<String, Offer>,
    /// Which question about a field is the newest.
    looked: u64,
}

/// What is to be offered for a login that worked, read from the vault.
struct Found {
    origin: String,
    username: String,
    password: String,
    entry: Option<String>,
}

fn look(vaults: &Vaults, profile: &str, login: &Succeeded) -> Option<Found> {
    let password = login.capture.secret()?.to_owned();
    let (entries, never) = vaults.list(profile).ok()?;
    if never.contains(&login.origin) {
        return None;
    }
    let saved: Vec<Saved> = origin::matching(&entries, &login.origin)
        .0
        .into_iter()
        .filter_map(|entry| {
            Some(Saved {
                id: entry.id.clone(),
                username: entry.username.clone(),
                password: vaults.password(profile, &entry.id).ok()?,
            })
        })
        .collect();
    let (username, entry) = match decide(
        login.username.as_deref(),
        &password,
        login.capture.form.kind,
        &saved,
    ) {
        Decision::Nothing(used) => {
            if let Some(id) = used {
                // When it was last used is only for the order of the list.
                let _ = vaults.mark_used(profile, &id);
            }
            return None;
        }
        Decision::Save(username) => (username, None),
        Decision::Update { id, username } => (username, Some(id)),
    };
    Some(Found {
        origin: login.origin.clone(),
        username,
        password,
        entry,
    })
}

impl Workbench {
    pub(super) fn listen_for_passwords(&self, window: &Window, cx: &Context<Self>) {
        let events = self.browser.listening.passwords.events.1.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok((tab, event)) = events.recv().await {
                let heard = this.update_in(cx, |this, window, cx| {
                    this.password_event(tab, event, window, cx);
                });
                if heard.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn password_event(
        &mut self,
        tab: String,
        event: Event,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let own = |picker: &Picker| picker.tab == tab;
        match event {
            Event::Focused(field) => self.offer_logins(tab, *field, cx),
            Event::Blurred(token) => {
                self.browser.passwords.looked += 1;
                self.browser
                    .passwords
                    .picker
                    .take_if(|picker| own(picker) && picker.field.token == token);
            }
            Event::Left => {
                self.browser.passwords.looked += 1;
                self.browser.passwords.picker.take_if(|picker| own(picker));
            }
            Event::Login(Outcome::Succeeded(login)) => {
                self.offer_to_save(tab, *login, window, cx);
            }
            Event::Login(Outcome::Retracted) => {
                self.browser.passwords.offers.remove(&tab);
            }
            Event::Filled(entry) => {
                let vaults = self.settings.passwords.vaults.clone();
                let Some(profile) = self.profile_of_tab(&tab) else {
                    return;
                };
                cx.background_spawn(async move {
                    // When it was last used is only for the order of the list.
                    let _ = vaults.mark_used(&profile.id, &entry);
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// Show the saved logins of the page under the field that has the keys.
    fn offer_logins(&mut self, tab: String, field: Field, cx: &Context<Self>) {
        self.browser.passwords.looked += 1;
        self.browser.passwords.picker = None;
        let looked = self.browser.passwords.looked;
        // A new password is not one that is saved.
        if field.role == Role::NewPassword {
            return;
        }
        let Some(profile) = self.profile_of_tab(&tab) else {
            return;
        };
        let vaults = self.settings.passwords.vaults.clone();
        // Where nothing was saved the keyring is left alone.
        if !vaults.has_vault(&profile.id) {
            return;
        }
        let of = field.origin.clone();
        let logins = cx.background_spawn(async move {
            let (entries, _) = vaults.list(&profile.id).ok()?;
            let (exact, same) = origin::matching(&entries, &of);
            let exact = exact.into_iter().map(|entry| (entry.clone(), true));
            let same = same.into_iter().map(|entry| (entry.clone(), false));
            Some(exact.chain(same).collect::<Vec<_>>())
        });
        cx.spawn(async move |this, cx| {
            let logins = logins.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.browser.passwords.looked == looked && !logins.is_empty() {
                    this.browser.passwords.picker = Some(Picker {
                        tab,
                        field,
                        logins,
                        selected: None,
                        shown_at: cx.background_executor().now(),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Fill the login at `at` of the list into the field it was opened for.
    fn fill_login(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(picker) = self.browser.passwords.picker.take() else {
            return;
        };
        let (Some((entry, _)), Some(profile)) =
            (picker.logins.get(at), self.profile_of_tab(&picker.tab))
        else {
            return;
        };
        let vaults = self.settings.passwords.vaults.clone();
        let (id, username) = (entry.id.clone(), entry.username.clone());
        let listening = self.browser.listening.passwords.clone();
        cx.background_spawn(async move {
            let Ok(password) = vaults.password(&profile.id, &id) else {
                return;
            };
            let watchers = listening
                .watchers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(watcher) = watchers.get(&picker.tab) {
                // To the document that was offered it, which alone can take it.
                watcher.fill(
                    picker.field.document,
                    picker.field.token,
                    id,
                    Some(username).filter(|name| !name.is_empty()),
                    password,
                );
            }
        })
        .detach();
        cx.notify();
    }

    /// Take a key of the list of saved logins: Down goes into it, and Escape closes it.
    pub(super) fn key_in_logins(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let shown = self.browser.shown.clone();
        let Some(picker) = &mut self.browser.passwords.picker else {
            return false;
        };
        let held = stroke.modifiers;
        if picker.tab != shown || held.control || held.alt || held.shift || held.platform {
            return false;
        }
        let last = picker.logins.len().saturating_sub(1);
        match (stroke.key.as_str(), picker.selected) {
            ("down", None) => picker.selected = Some(0),
            ("down", Some(at)) => picker.selected = Some((at + 1).min(last)),
            ("up", Some(at)) => picker.selected = Some(at.saturating_sub(1)),
            ("enter" | "space", Some(at)) => self.fill_login(at, cx),
            ("escape", _) => {
                self.browser.passwords.picker = None;
                cx.notify();
                // The page hears it too, unless the keys were in the list.
                return false;
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn offer_to_save(&self, tab: String, login: Succeeded, window: &Window, cx: &Context<Self>) {
        let off = self
            .browser_config()
            .is_ok_and(|config| config.passwords_offer_to_save == Some(false));
        let Some(profile) = self.profile_of_tab(&tab) else {
            return;
        };
        if off {
            return;
        }
        let vaults = self.settings.passwords.vaults.clone();
        let of = profile.id.clone();
        let found = cx.background_spawn(async move { look(&vaults, &of, &login) });
        cx.spawn_in(window, async move |this, cx| {
            let Some(found) = found.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let username =
                    cx.new(|cx| InputState::new(window, cx).default_value(found.username));
                let id = this.next_id();
                this.browser.passwords.offers.insert(
                    tab.clone(),
                    Offer {
                        id,
                        profile: profile.id,
                        origin: found.origin,
                        entry: found.entry,
                        username,
                        password: found.password,
                        open: true,
                    },
                );
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(OFFER_TIME).await;
                    let _ = this.update(cx, |this, cx| {
                        let offers = &mut this.browser.passwords.offers;
                        offers.retain(|_, offer| offer.id != id);
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            });
        })
        .detach();
    }

    /// The offer of the tab that is shown.
    fn shown_offer(&self) -> Option<&Offer> {
        self.browser.passwords.offers.get(&self.browser.shown)
    }

    /// "Save password" in the toolbar.
    pub(super) fn password_chip(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let offer = self.shown_offer()?;
        let label = if offer.entry.is_some() {
            tr("Update password")
        } else {
            tr("Save password")
        };
        Some(
            button("password-chip", label, false, cx)
                .debug_selector(|| "password-chip".to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    let shown = this.browser.shown.clone();
                    if let Some(offer) = this.browser.passwords.offers.get_mut(&shown) {
                        offer.open = !offer.open;
                        cx.notify();
                    }
                })),
        )
    }

    /// "Not now", "Never for this site" or "Save".
    fn answer_offer(&mut self, save: Option<bool>, cx: &mut Context<Self>) {
        let shown = self.browser.shown.clone();
        let Some(offer) = self.browser.passwords.offers.remove(&shown) else {
            return;
        };
        cx.notify();
        let Some(save) = save else {
            return;
        };
        let username = offer.username.read(cx).value().trim().to_owned();
        let vaults = self.settings.passwords.vaults.clone();
        let done = cx.background_spawn(async move {
            if !save {
                vaults.add_never(&offer.profile, &offer.origin)
            } else if let Some(id) = offer.entry {
                vaults.change(&offer.profile, &id, None, Some(&offer.password), None)
            } else {
                vaults
                    .add(&offer.profile, &offer.origin, &username, &offer.password)
                    .map(drop)
            }
        });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.passwords.changed();
                if done.is_err() {
                    this.browser.said = Some(tr("Could not save this password.").into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The offer, over the top right of the page; it does not take the keys.
    pub(super) fn password_offer(&self, cx: &Context<Self>) -> Option<Div> {
        let offer = self.shown_offer().filter(|offer| offer.open)?;
        let theme = cx.theme();
        let update = offer.entry.is_some();
        let title = if update {
            tr("Update password?")
        } else {
            tr("Save password?")
        };
        let answer = |id: &'static str,
                      label: &'static str,
                      primary: bool,
                      save: Option<bool>,
                      cx: &Context<Self>| {
            button(id, tr(label), primary, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| this.answer_offer(save, cx)))
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .when(!update, |buttons| {
                buttons.child(answer(
                    "password-never",
                    "Never for this site",
                    false,
                    Some(false),
                    cx,
                ))
            })
            .child(answer("password-not-now", "Not now", false, None, cx))
            .child(answer(
                "password-keep",
                if update { "Update" } else { "Save" },
                true,
                Some(true),
                cx,
            ));
        Some(
            div()
                .debug_selector(|| "password-offer".to_owned())
                .occlude()
                .absolute()
                .top_2()
                .right_2()
                .w(px(320.))
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .shadow_md()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(host_of(&offer.origin).to_owned()),
                )
                .child(tr("Username"))
                .child(Input::new(&offer.username).disabled(update))
                .child(tr("Password"))
                .child(div().child("••••••••"))
                .child(buttons),
        )
    }

    /// The saved logins, under the field that they can be filled into.
    pub(super) fn password_dropdown(&self, cx: &Context<Self>) -> Option<Div> {
        let picker = self.browser.passwords.picker.as_ref()?;
        if picker.tab != self.browser.shown || self.open_dialog().is_some() {
            return None;
        }
        let (_, size) = self.browser.picture.as_ref()?;
        let (left, top) = self.browser.placed();
        let field = &picker.field;
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = {
            let width = field.viewport_width as f32;
            let scale = if width > 0. {
                length(size.0) / width
            } else {
                1.
            };
            let below = (field.rect.y + field.rect.height) as f32;
            (
                (field.rect.x as f32).mul_add(scale, left),
                below.mul_add(scale, top) + 4.,
            )
        };
        let theme = cx.theme();
        let other = picker.logins.iter().position(|(_, exact)| !exact);
        let heading = |text: &'static str| {
            div()
                .px_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let mut rows = Vec::new();
        if other != Some(0) {
            rows.push(heading(tr("Saved logins")));
        }
        for (at, (entry, exact)) in picker.logins.iter().enumerate() {
            if other == Some(at) {
                rows.push(heading(tr("Other logins on this site")));
            }
            let name = if entry.username.is_empty() {
                tr("(no username)").to_owned()
            } else {
                entry.username.clone()
            };
            let host = (!exact).then(|| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(host_of(&entry.origin).to_owned())
            });
            let row = div()
                .id(("login", at))
                .debug_selector(move || format!("login-{at}"))
                .px_2()
                .py_1()
                .cursor_pointer()
                .hover(|row| row.bg(theme.accent))
                .when(picker.selected == Some(at), |row| row.bg(theme.accent))
                .child(div().truncate().child(name))
                .children(host)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let shown = this.browser.passwords.picker.as_ref();
                    let now = cx.background_executor().now();
                    if shown.is_some_and(|p| now.duration_since(p.shown_at) >= CLICK_GUARD) {
                        this.fill_login(at, cx);
                    }
                }));
            rows.push(div().child(row));
        }
        Some(
            div()
                .debug_selector(|| "password-dropdown".to_owned())
                .occlude()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(288.))
                .flex()
                .flex_col()
                .py_1()
                .bg(theme.background)
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .shadow_md()
                .children(rows),
        )
    }
}

/// What the tests of the window hand in and look at, without a browser.
#[cfg(test)]
impl Workbench {
    pub(in crate::workbench) fn hear_of_passwords(
        &mut self,
        event: Event,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.browser.shown.clone();
        self.password_event(tab, event, window, cx);
    }

    /// Whether the offer updates, and its username.
    pub(in crate::workbench) fn password_offered(&self, cx: &App) -> Option<(bool, String)> {
        let offer = self.shown_offer()?;
        let username = offer.username.read(cx).value().to_string();
        Some((offer.entry.is_some(), username))
    }

    pub(in crate::workbench) fn answer_password_offer(
        &mut self,
        save: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.answer_offer(save, cx);
    }

    /// The usernames of the list under a field, and the one that the keys are on.
    pub(in crate::workbench) fn password_list_shown(&self) -> Option<(Vec<String>, Option<usize>)> {
        let picker = self.browser.passwords.picker.as_ref()?;
        let names = picker.logins.iter();
        let names = names.map(|(entry, _)| entry.username.clone()).collect();
        Some((names, picker.selected))
    }

    pub(in crate::workbench) fn key_for_passwords(
        &mut self,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.key_in_logins(&Keystroke::parse(key).expect("a key"), cx)
    }
}
