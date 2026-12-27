//! The profiles of the browser in the settings: which one is used, new ones, their cookies and their removal.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c, what is shown and said:
//! `src/renderer/src/components/settings/browser/profiles/BrowserSessionCookiesSection.tsx`, `BrowserProfileRow.tsx`,
//! `BrowserNewProfileDialog.tsx` and `use-profile-cookie-clear.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;

use super::{Workbench, managed};
use crate::browser::cookies::{self, GoogleClear, Read};
use crate::browser::profiles::{self, DEFAULT, Profile};
use crate::browser::{owner, profile_directory, profile_roots, session};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

#[derive(Default)]
pub(in crate::workbench) struct Page {
    /// Where the profiles are, when it is not where they are for the person: for tests.
    pub(in crate::workbench) roots: Option<(PathBuf, Vec<PathBuf>)>,
    /// The field for the name of a new profile, while one is asked for.
    adding: Option<(Entity<InputState>, Subscription)>,
    /// What came of what was last asked.
    said: Option<String>,
}

/// The browser the configuration names, which says where its profiles are.
pub(in crate::workbench) fn browser_program() -> Option<String> {
    Config::load()
        .ok()
        .and_then(|config| config.browser.program)
}

impl Workbench {
    pub(in crate::workbench) fn profile_roots_shown(&self) -> Option<(PathBuf, Vec<PathBuf>)> {
        let roots = self.settings.profiles.roots.clone();
        roots.or_else(|| profile_roots(browser_program().as_deref()).ok())
    }

    pub(super) fn profile_cards(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some((root, old)) = self.profile_roots_shown() else {
            return Vec::new();
        };
        let Some(files) = &self.settings.files else {
            return Vec::new();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let fixed = managed(&files.managed, "browser.profile");
        let used = config.browser.profile.unwrap_or_else(|| DEFAULT.to_owned());
        let listed = profiles::list(&root, &old);
        let muted = cx.theme().muted_foreground;
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Session & cookies")),
                    )
                    .child(
                        div()
                            .text_color(muted)
                            .child(tr("Select a default profile for new browser tabs.")),
                    ),
            )
            .child(
                button("profile-add", tr("Add profile"), false, cx)
                    .debug_selector(|| "profile-add".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_profile_name(window, cx))),
            );
        let adding = self.settings.profiles.adding.as_ref().map(|(input, _)| {
            div()
                .debug_selector(|| "profile-name".to_owned())
                .child(Input::new(input))
        });
        let rows = listed.iter().enumerate().map(|(at, profile)| {
            let summary = self.refresh_summary(&profile.id);
            let refresh = summary.is_some().then(|| self.refreshing(&profile.id));
            let source = summary.or_else(|| profiles::source(&root, &profile.id));
            Self::profile_row(at, profile, source, refresh, profile.id == used, fixed, cx)
        });
        let active = listed.iter().find(|profile| profile.id == used);
        let clear = active.map(|active| Self::cookies_row(active.clone(), cx));
        let google = active.map(|active| Self::google_row(active.clone(), cx));
        vec![
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .child(head)
                .children(adding)
                .children(self.settings.profiles.said.clone())
                .children(self.refresh_notice(cx))
                .children(rows)
                .child(self.sign_in_suggestion_row(cx))
                .children(clear)
                .children(google)
                .into_any_element(),
        ]
    }

    fn profile_row(
        at: usize,
        profile: &Profile,
        source: Option<String>,
        // Whether "Refresh" is under way; none where there is nothing to refresh.
        refresh: Option<bool>,
        active: bool,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (id, chosen) = (profile.id.clone(), profile.clone());
        let small = |name: &'static str, label: &'static str, cx: &Context<Self>| {
            button((name, at), tr(label), false, cx).debug_selector(move || format!("{name}-{at}"))
        };
        let import = profile.clone();
        div()
            .id(("profile", at))
            .debug_selector(move || format!("profile-{at}"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .when(active, |row| row.bg(theme.accent))
            .when(!fixed && !active, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_profile(&id, window, cx);
                    }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_40()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(profile.label.clone())
                            .when(active, |name| {
                                name.child(
                                    div().text_color(theme.muted_foreground).child(tr("Active")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(source.unwrap_or_else(|| tr("No cookies imported").to_owned())),
                    ),
            )
            .children(refresh.map(|busy| {
                let id = profile.id.clone();
                let label = if busy { "Refreshing…" } else { "Refresh" };
                small("profile-refresh", label, cx).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.refresh_cookies(&id, false, cx);
                }))
            }))
            .child(small("profile-import", "Import", cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_browser_import(import.clone(), None, window, cx);
                },
            )))
            .when(profile.id != DEFAULT, |row| {
                row.child(
                    small("profile-remove", "Remove profile", cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.confirm_profile_removal(chosen.clone(), window, cx);
                        },
                    )),
                )
            })
    }

    fn cookies_row(active: Profile, cx: &Context<Self>) -> Div {
        let said = trf(
            "Signs you out of every site in {} on this computer.",
            &[&active.label],
        );
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr("Cookies")))
                    .child(div().text_color(cx.theme().muted_foreground).child(said)),
            )
            .child(
                button("profile-clear", tr("Clear cookies…"), false, cx)
                    .debug_selector(|| "profile-clear".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_cookie_clear(active.clone(), window, cx);
                    })),
            )
    }

    fn use_profile(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let new = (id != DEFAULT).then(|| id.into());
        self.write_setting("browser.profile", new, window, cx);
    }

    fn ask_profile_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Profile name")));
        let entered = cx.subscribe_in(&input, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let name = input.read(cx).value().to_string();
                this.add_profile(&name, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.settings.profiles.adding = Some((input, entered));
        cx.notify();
    }

    fn add_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((root, old)) = self.profile_roots_shown() else {
            return;
        };
        let said = match profiles::create(&root, &old, name) {
            Ok(made) => {
                self.settings.profiles.adding = None;
                trf("Profile “{}” created.", &[&made.label])
            }
            Err(error) => error,
        };
        self.settings.profiles.said = Some(said);
        cx.notify();
    }

    fn confirm_profile_removal(
        &mut self,
        profile: Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Remove profile “{}”?", &[&profile.label]);
        let mut lines = vec![Line::Warning(
            tr(
                "Its cookies and logins, browsing history, site data and zoom are deleted. This cannot be undone.",
            )
            .to_owned(),
        )];
        if self.settings.passwords.vaults.has_vault(&profile.id) {
            lines.push(Line::Warning(
                tr("Its saved passwords, notes and never-save sites are deleted too.").to_owned(),
            ));
        }
        let remove = Choice::new(
            "profile-remove-confirm",
            "Remove profile",
            true,
            move |this, window, cx| {
                this.forget_imports(&profile.id, true);
                this.remove_profile(profile.clone(), window, cx);
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn remove_profile(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, old)) = self.profile_roots_shown() else {
            return;
        };
        let active = self.settings.files.as_ref().is_some_and(|files| {
            Config::load_from(Some(&files.user), &files.managed)
                .is_ok_and(|c| c.browser.profile.as_ref() == Some(&profile.id))
        });
        let id = profile.id.clone();
        let vaults = self.settings.passwords.vaults.clone();
        self.settings.passwords.changed();
        let done = cx.background_spawn(async move {
            profiles::remove(&root, &old, &id)?;
            // The vault goes with its profile; one that was never made is gone already.
            if vaults.has_vault(&id) && vaults.delete(&id).is_err() {
                return Err(tr("Could not delete password data").to_owned());
            }
            Ok(trf("Profile “{}” removed.", &[&profile.label]))
        });
        self.after_profile_work(done, window, cx);
        if active {
            self.use_profile(DEFAULT, window, cx);
        }
    }

    fn confirm_cookie_clear(
        &mut self,
        profile: Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Clear cookies in {} on this computer?", &[&profile.label]);
        let lines = vec![Line::Warning(
            tr("This signs you out of every site in this profile. Other profiles and hosts keep their cookies.")
                .to_owned(),
        )];
        let clear = Choice::new(
            "profile-clear-confirm",
            "Clear",
            true,
            move |this, window, cx| {
                this.forget_imports(&profile.id, false);
                this.clear_cookies(profile.clone(), window, cx);
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![clear], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn clear_cookies(&mut self, profile: Profile, window: &Window, cx: &mut Context<Self>) {
        let done = cx.background_spawn(async move {
            let program = browser_program();
            let directory = profile_directory(Some(&profile.id), program.as_deref());
            let cleared = directory.and_then(|directory| {
                owner::held_by_this_process(&directory)?;
                let mut session = session(&directory, program.as_deref())?;
                session.of_browser("Storage.clearCookies", &json!({}))
            });
            match cleared {
                Ok(_) => Ok(trf(
                    "Cleared cookies in {} on this computer.",
                    &[&profile.label],
                )),
                Err(error) => Err(format!(
                    "{} {error}",
                    trf(
                        "Couldn't clear cookies in {} on this computer. Try again.",
                        &[&profile.label]
                    )
                )),
            }
        });
        self.after_profile_work(done, window, cx);
    }

    fn confirm_google_clear(
        &mut self,
        profile: Profile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Clear Google cookies from {}?", &[&profile.label]);
        let lines = vec![Line::Warning(
            tr("You'll be signed out of Google in Orcxide's browser for this profile. Other sites stay signed in.")
                .to_owned(),
        )];
        let clear = Choice::new(
            "profile-google-confirm",
            "Clear",
            true,
            move |this, window, cx| this.clear_google_cookies(profile.clone(), window, cx),
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![clear], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn clear_google_cookies(&mut self, profile: Profile, window: &Window, cx: &mut Context<Self>) {
        let done = cx.background_spawn(async move {
            let program = browser_program();
            let cleared =
                profile_directory(Some(&profile.id), program.as_deref()).and_then(|directory| {
                    owner::held_by_this_process(&directory)?;
                    session(&directory, program.as_deref())?.clear_google_cookies()
                });
            let label = [profile.label.as_str()];
            match cleared {
                Ok(GoogleClear::Cleared) => Ok(trf("Google cookies cleared from {}.", &label)),
                Ok(GoogleClear::Empty) => Ok(trf("No Google cookies to clear in {}.", &label)),
                Ok(GoogleClear::Remaining) => Err(trf(
                    "Some Google cookies couldn't be removed from {}. Try again.",
                    &label,
                )),
                Err(_) => Err(trf(
                    "Couldn't check {}'s Google cookies. Try again.",
                    &label,
                )),
            }
        });
        self.after_profile_work(done, window, cx);
    }

    /// "Suggest importing logins on sign-in pages".
    fn sign_in_suggestion_row(&self, cx: &Context<Self>) -> Div {
        let on = self
            .browser_config()
            .is_ok_and(|config| config.suggest_sign_in_import.unwrap_or(true));
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Suggest importing logins on sign-in pages")),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(tr(
                        "On sign-in pages, offer to import newer cookies for that site from another local browser.",
                    ))),
            )
            .child(
                div()
                    .debug_selector(|| "sign-in-suggest".to_owned())
                    .child(
                        Switch::new("sign-in-suggest")
                            .checked(on)
                            .small()
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                let value = toml_edit::Value::from(*checked);
                                let key = "browser.suggest_sign_in_import";
                                this.put_setting(key, Some(value), window, cx);
                            })),
                    ),
            )
    }

    fn google_row(active: Profile, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr("Google cookies")))
                    .child(div().text_color(cx.theme().muted_foreground).child(tr(
                        "Orcxide skips device-bound Google cookies. For sign-in problems, clear Google cookies in the active profile and sign in again. Other sites stay signed in.",
                    ))),
            )
            .child(
                button("profile-google", tr("Clear Google cookies…"), false, cx)
                    .debug_selector(|| "profile-google".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_google_clear(active.clone(), window, cx);
                    })),
            )
    }

    /// Whether what is sought in the settings finds the profiles, by Orca's words for them or a profile's name.
    pub(super) fn profiles_sought(&self, sought: &str) -> bool {
        const WORDS: [&str; 16] = [
            "Suggest importing logins on sign-in pages",
            "Session & cookies",
            "Import cookies to reuse logins from Chrome, Edge or other browsers.",
            "Google cookies",
            "google",
            "sign-in",
            "browser",
            "cookies",
            "session",
            "import",
            "auth",
            "login",
            "chrome",
            "edge",
            "arc",
            "profile",
        ];
        let found = |said: &str| said.to_lowercase().contains(sought);
        WORDS.iter().any(|word| found(tr(word)))
            || self.profile_roots_shown().is_some_and(|(root, old)| {
                profiles::list(&root, &old)
                    .iter()
                    .any(|profile| found(&profile.label))
            })
    }

    pub(in crate::workbench) fn pick_cookie_file(
        profile: Profile,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(file) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.import_cookie_file_into(&profile, file, window, cx);
            });
        })
        .detach();
    }

    fn import_cookie_file_into(
        &mut self,
        profile: &Profile,
        file: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let id = profile.id.clone();
        let done = cx.background_spawn(async move {
            let program = browser_program();
            let directory = profile_directory(Some(&id), program.as_deref())?;
            let read: Read = cookies::read_file(&file)?;
            owner::held_by_this_process(&directory)?;
            let mut session = session(&directory, program.as_deref())?;
            let refused = session.set_cookies(&read.cookies);
            let count = (read.cookies.len() - refused).to_string();
            let mut said = trf("Imported {} cookies from file.", &[&count]);
            let left = read.skipped + refused;
            if left > 0 {
                let left = trf("{} cookies skipped.", &[&left.to_string()]);
                said = format!("{said} {left}");
            }
            Ok(said)
        });
        self.after_profile_work(done, window, cx);
    }

    /// Say what came of `done`, one thing at a time.
    fn after_profile_work(
        &mut self,
        done: Task<Result<String, String>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.profiles.said = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.profiles.said = Some(done.unwrap_or_else(|error| error));
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
impl Workbench {
    pub(in crate::workbench) fn profiles_under(&mut self, root: PathBuf) {
        self.settings.profiles.roots = Some((root, Vec::new()));
    }
}
