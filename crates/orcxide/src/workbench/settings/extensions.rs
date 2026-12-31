//! "Extensions" in the settings of the browser: those of the profile that is used.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/renderer/src/components/settings/browser/extensions/BrowserExtensionsSection.tsx`, what is shown and said.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::profiles::browser_program;
use crate::browser::extensions::{self, Extension, Source};
use crate::browser::profile_directory;
use crate::browser::profiles::{DEFAULT, Profile};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

impl Workbench {
    /// The directory of the profile `id` of the browser, where its extensions are kept.
    fn extensions_directory(&self, id: &str) -> Result<PathBuf, String> {
        match &self.settings.profiles.roots {
            Some((root, _)) => Ok(root.join(id)),
            None => profile_directory(Some(id), browser_program().as_deref()),
        }
    }

    /// Change what is kept of the extensions of `profile`, and say why it could not be.
    fn change_extensions(
        &mut self,
        profile: &str,
        change: impl FnOnce(&std::path::Path) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let done = self
            .extensions_directory(profile)
            .and_then(|at| change(&at));
        self.settings.profiles.extensions_said = done.err();
        cx.notify();
    }

    /// "Load unpacked": the extension of `folder`, for `profile`.
    pub(in crate::workbench) fn load_unpacked_extension(
        &mut self,
        profile: &str,
        folder: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        self.change_extensions(
            profile,
            |at| extensions::load_unpacked(at, folder).map(|_| ()),
            cx,
        );
    }

    fn pick_unpacked_extension(profile: String, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.load_unpacked_extension(&profile, &folder, cx);
            });
        })
        .detach();
    }

    fn confirm_extension_removal(
        &mut self,
        profile: String,
        extension: &Extension,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = trf("Remove {}?", &[&extension.name]);
        let said = if extension.source == Source::Unpacked {
            tr(
                "It is removed from this browser profile, with its saved data. The folder on disk stays where it is.",
            )
        } else {
            tr("It is removed from this browser profile, with its saved data.")
        };
        let id = extension.id.clone();
        let remove = Choice::new(
            "extension-remove-confirm",
            "Remove",
            true,
            move |this, _, cx| {
                this.change_extensions(&profile, |at| extensions::remove(at, &id), cx);
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(
            title,
            vec![Line::Warning(said.to_owned())],
            vec![remove],
            ticket,
            cx,
        );
        self.ask_confirmation(asked, window, cx);
    }

    /// The card of the extensions of `profile`.
    pub(super) fn extensions_card(
        &self,
        profile: &Profile,
        config: &Config,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let on = config.browser.extensions.unwrap_or(true);
        let directory = self.extensions_directory(&profile.id).ok();
        let listed = directory.as_deref().map_or_else(Vec::new, extensions::list);
        let failures = directory
            .as_deref()
            .map_or_else(Default::default, extensions::failures);
        let load_into = profile.id.clone();
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_40()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Extensions")),
                    )
                    .child(div().text_color(muted).child(trf(
                        "Extensions turned on here run in tabs that use the {} profile.",
                        &[&profile.label],
                    ))),
            )
            .children(on.then(|| {
                button("extension-load", tr("Load unpacked…"), false, cx)
                    .debug_selector(|| "extension-load".to_owned())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        Self::pick_unpacked_extension(load_into.clone(), window, cx);
                    }))
            }))
            .child(
                div()
                    .debug_selector(|| "extensions-switch".to_owned())
                    .child(
                        Switch::new("extensions-switch")
                            .checked(on)
                            .small()
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                let value = toml_edit::Value::from(*checked);
                                this.put_setting("browser.extensions", Some(value), window, cx);
                            })),
                    ),
            );
        let rows = listed.iter().filter(|_| on).enumerate().map(|(at, held)| {
            let failed = failures.get(&held.id).filter(|_| held.enabled);
            Self::extension_row(at, &profile.id, held, failed.map(String::as_str), cx)
        });
        let note = if on && listed.is_empty() {
            Some(tr("No extensions installed."))
        } else if on {
            Some(tr(
                "The first extension of a profile starts with the next start of its browser.",
            ))
        } else {
            None
        };
        div()
            .debug_selector(|| "extensions".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(head)
            .children(self.settings.profiles.extensions_said.clone())
            .children(rows)
            .children(note.map(|note| div().text_xs().text_color(muted).child(note)))
            .into_any_element()
    }

    fn extension_row(
        at: usize,
        profile: &str,
        held: &Extension,
        failed: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let source = match held.source {
            Source::Unpacked => tr("Unpacked"),
            Source::Webstore => tr("Chrome Web Store"),
        };
        let (of_switch, of_reload, of_remove) =
            (profile.to_owned(), profile.to_owned(), profile.to_owned());
        let (id, reload_id, removed) = (held.id.clone(), held.id.clone(), held.clone());
        div()
            .debug_selector(move || format!("extension-{at}"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                Icon::new(IconName::Puzzle)
                    .size_6()
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_40()
                    .child(div().truncate().child(held.name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · {source}", held.version)),
                    )
                    .children(failed.map(|why| {
                        div()
                            .debug_selector(move || format!("extension-failed-{at}"))
                            .text_xs()
                            .text_color(theme.danger)
                            .child(trf("Could not start: {}", &[why]))
                    })),
            )
            .child(
                div()
                    .debug_selector(move || format!("extension-switch-{at}"))
                    .child(
                        Switch::new(("extension-switch", at))
                            .checked(held.enabled)
                            .small()
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                let checked = *checked;
                                this.change_extensions(
                                    &of_switch,
                                    |at| extensions::turn(at, &id, checked),
                                    cx,
                                );
                            })),
                    ),
            )
            .children((held.source == Source::Unpacked).then(|| {
                button(
                    ("extension-reload", at),
                    tr("Reload from folder"),
                    false,
                    cx,
                )
                .debug_selector(move || format!("extension-reload-{at}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_extensions(&of_reload, |at| extensions::reload(at, &reload_id), cx);
                }))
            }))
            .child(
                button(("extension-remove", at), tr("Remove"), false, cx)
                    .debug_selector(move || format!("extension-remove-{at}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_extension_removal(of_remove.clone(), &removed, window, cx);
                    })),
            )
    }
}

/// The profile whose extensions are shown: the one that is used.
pub(super) fn of_used<'a>(listed: &'a [Profile], config: &Config) -> Option<&'a Profile> {
    let used = config.browser.profile.as_deref().unwrap_or(DEFAULT);
    listed.iter().find(|profile| profile.id == used)
}
