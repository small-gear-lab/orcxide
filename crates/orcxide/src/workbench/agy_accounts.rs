// The saved accounts of Antigravity follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/accounts/providers/AntigravityAccountsSection.tsx
//   src/renderer/src/components/status-bar/accounts/AntigravitySwitcherMenu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The accounts of Antigravity, in the settings and on its usage card. `agy` has one sign-in, so they are not kept in
//! folders as those of the other agents are.

use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*};
use orcxide_core::{Agy, AgyAccount, AgyState, SecretTools};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::i18n::{tr, trf};

pub(super) struct AgyShown {
    /// Where the sign-in and the saved accounts are; none where they are not to be touched.
    pub(super) of: Option<Agy>,
    state: Option<AgyState>,
    busy: bool,
    said: Option<SharedString>,
}

impl Default for AgyShown {
    fn default() -> Self {
        Self {
            // Tests must not touch the sign-in of whoever runs them.
            of: Agy::of_user(SecretTools::default()).filter(|_| !cfg!(test)),
            state: None,
            busy: false,
            said: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum AgyDo {
    List,
    Save,
    Select(String),
    Remove(String),
}

fn label(account: &AgyAccount) -> String {
    account
        .email
        .clone()
        .unwrap_or_else(|| tr("Saved Google account").to_owned())
}

impl Workbench {
    /// Read or change the accounts, off the window: the keyring may take its time.
    pub(super) fn agy_accounts(&mut self, wanted: AgyDo, cx: &mut Context<Self>) {
        let shown = &mut self.settings.accounts.agy;
        let Some(agy) = shown.of.clone() else {
            return;
        };
        // One change at a time: two would write over each other.
        if std::mem::replace(&mut shown.busy, true) {
            return;
        }
        cx.notify();
        let asked = cx.background_spawn(async move {
            match wanted {
                AgyDo::List => agy.state(),
                AgyDo::Save => agy.save_current(),
                AgyDo::Select(id) => agy.select(&id),
                AgyDo::Remove(id) => agy.remove(&id),
            }
        });
        cx.spawn(async move |this, cx| {
            let answered = asked.await;
            let _ = this.update(cx, |this, cx| {
                let shown = &mut this.settings.accounts.agy;
                shown.busy = false;
                match answered {
                    Ok(state) => {
                        shown.state = Some(state);
                        shown.said = None;
                    }
                    Err(error) => shown.said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_to_remove_agy(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = vec![
            Line::Text(name),
            Line::Warning(
                tr("The saved sign-in of this account is deleted from the keyring. To use it again, sign in with agy and save it again.")
                    .to_owned(),
            ),
        ];
        let remove = Choice::new(
            "account-remove-confirm",
            "Remove account",
            true,
            move |this, _, cx| {
                this.agy_accounts(AgyDo::Remove(id.clone()), cx);
            },
        );
        let title = tr("Remove account").to_owned();
        let asked = Confirmation::new(title, lines, vec![remove], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn agy_row(&self, at: usize, account: &AgyAccount, cx: &Context<Self>) -> Stateful<Div> {
        let active = self
            .settings
            .accounts
            .agy
            .state
            .as_ref()
            .is_some_and(|state| state.active.as_ref() == Some(&account.id));
        let id = account.id.clone();
        div()
            .id(("agy-account", at))
            .debug_selector(move || format!("agy-account-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .px_1()
            .py_1()
            .rounded_md()
            .when(active, |row| row.bg(cx.theme().muted))
            .when(!active, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.agy_accounts(AgyDo::Select(id.clone()), cx);
                    }))
            })
            .child(
                div()
                    .w_4()
                    .flex_none()
                    .children(active.then(|| Icon::new(IconName::Check).size_3p5())),
            )
            .child(div().flex_1().min_w_0().truncate().child(label(account)))
    }

    /// What agy is signed in to but is not saved, the saved accounts, and why the last thing failed.
    fn agy_rows(&self, removable: bool, cx: &Context<Self>) -> Vec<gpui_kit::AnyElement> {
        let shown = &self.settings.accounts.agy;
        let muted = cx.theme().muted_foreground;
        let mut rows = Vec::new();
        let Some(state) = &shown.state else {
            return rows;
        };
        for (at, account) in state.accounts.iter().enumerate() {
            let row = self.agy_row(at, account, cx);
            let (id, name) = (account.id.clone(), label(account));
            let remove = removable.then(|| {
                div()
                    .id(("agy-remove", at))
                    .debug_selector(move || format!("agy-remove-{at}"))
                    .px_1()
                    .cursor_pointer()
                    .child(tr("Remove"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ask_to_remove_agy(id.clone(), name.clone(), window, cx);
                    }))
            });
            rows.push(row.children(remove).into_any_element());
        }
        if let Some(email) = state.signed_in.as_ref().filter(|_| state.active.is_none()) {
            let email = email
                .clone()
                .unwrap_or_else(|| tr("Saved Google account").to_owned());
            rows.push(
                div()
                    .px_1()
                    .text_color(muted)
                    .child(trf("agy's login right now: {}", &[&email]))
                    .into_any_element(),
            );
        }
        rows
    }

    /// The part of the section of the settings.
    pub(super) fn agy_card(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let shown = &self.settings.accounts.agy;
        shown.of.as_ref()?;
        let title = "Antigravity";
        let matches = ["antigravity", "agy"]
            .iter()
            .any(|word| word.contains(sought))
            || tr("Accounts").to_lowercase().contains(sought);
        if !matches {
            return None;
        }
        let save = button("agy-save", tr("Save current account"), false, cx)
            .id("agy-save")
            .debug_selector(|| "agy-save".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.agy_accounts(AgyDo::Save, cx)));
        let refresh = button("agy-refresh", tr("Refresh accounts"), false, cx)
            .id("agy-refresh")
            .debug_selector(|| "agy-refresh".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.agy_accounts(AgyDo::List, cx)));
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(trf("{} accounts", &[title])),
                        )
                        .child(div().flex().gap_2().child(refresh).child(save)),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child(tr("Use agy in a terminal to sign in on this host.")),
                )
                .children(
                    shown
                        .said
                        .clone()
                        .map(|said| div().text_color(cx.theme().danger).child(said)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(self.agy_rows(true, cx)),
                ),
        )
    }

    /// The saved accounts on the usage card of Antigravity.
    pub(super) fn agy_switcher(&self, cx: &Context<Self>) -> Option<Div> {
        let shown = &self.settings.accounts.agy;
        let saved = shown.state.as_ref().is_some_and(|s| !s.accounts.is_empty());
        let manage = if saved {
            tr("Manage Accounts…")
        } else {
            tr("Add another account…")
        };
        shown.of.as_ref()?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .children(saved.then(|| {
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Accounts"))
                }))
                .children(self.agy_rows(false, cx))
                .children(
                    shown
                        .said
                        .clone()
                        .map(|said| div().text_color(cx.theme().danger).child(said)),
                )
                .child(
                    div()
                        .id("account-manage")
                        .debug_selector(|| "account-manage".to_owned())
                        .px_1()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(cx.theme().muted))
                        .child(manage)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.rates.open = None;
                            this.open_settings_at(super::settings::Section::Accounts, window, cx);
                        })),
                ),
        )
    }
}
