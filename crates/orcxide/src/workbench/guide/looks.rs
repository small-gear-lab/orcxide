// The gallery of looks, the row that imports Ghostty's settings and the language button of the first start are
// ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/onboarding/ThemeStep.tsx, ThemeLookCarousel.tsx, onboarding-theme-looks.ts,
//   GhosttyDiscoveryRow.tsx, OnboardingLanguageSwitcher.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the first start offers beside its steps: looks to pick, the settings of Ghostty, and the language.

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::{Palette, Scheme};

use super::super::Workbench;
use super::super::dialog::button;
use crate::config::Config;
use crate::i18n::{Language, tr};
use crate::plugins::{self, Mode};
use crate::terminal_import::{Places, Source};

/// The community palettes that Orca offers, of each mode.
const DARK: [&str; 9] = [
    "Catppuccin Mocha",
    "Tokyo Night",
    "Dracula",
    "Rose Pine",
    "Gruvbox Dark",
    "One Dark",
    "Everforest Dark",
    "Night Owl",
    "Solarized Dark",
];
const LIGHT: [&str; 7] = [
    "Catppuccin Latte",
    "Rose Pine Dawn",
    "Tokyo Night Light",
    "Gruvbox Light",
    "One Light",
    "Everforest Light",
    "Solarized Light",
];

/// A card of the gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Look {
    /// The colors of orcxide, and the usual ones of the terminal.
    BuiltIn,
    /// The theme of an enabled plugin, as `plugin/theme`.
    Plugin(String),
    /// A palette of the terminal.
    Terminal(&'static str),
}

/// The looks that were chosen when the theme step was entered, or are now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Chosen {
    pub(super) plugin: Option<String>,
    pub(super) dark: String,
    pub(super) light: String,
}

/// What the first start holds for these.
#[derive(Default)]
pub(in crate::workbench) struct Extras {
    pub(super) chosen: Chosen,
    /// What "Set up later" gives back.
    pub(super) before: Option<Chosen>,
    pub(super) plugin_themes: Vec<(String, Mode)>,
    /// The config of Ghostty that was found.
    pub(super) ghostty: Vec<PathBuf>,
    pub(in crate::workbench) ghostty_imported: bool,
    pub(super) language: String,
}

impl Extras {
    /// Those there are when the guide opens.
    pub(super) fn found(config: &Config) -> Self {
        let chosen = Chosen {
            plugin: config.plugin_theme.clone(),
            dark: config.terminal.theme_dark.clone(),
            light: config.terminal.theme_light.clone(),
        };
        Self {
            chosen,
            plugin_themes: plugin_themes(),
            ghostty: Places::of_user().found(Source::Ghostty),
            language: config.language.code().to_owned(),
            ..Self::default()
        }
    }
}

/// The key of the palette of a mode.
const fn palette_key(dark: bool) -> &'static str {
    if dark {
        "terminal.theme_dark"
    } else {
        "terminal.theme_light"
    }
}

const fn usual(dark: bool) -> &'static str {
    if dark {
        Scheme::Dark.theme()
    } else {
        Scheme::Light.theme()
    }
}

impl Workbench {
    fn look_is_chosen(&self, look: &Look, dark: bool) -> bool {
        let chosen = &self.guide.looks.chosen;
        let palette = if dark { &chosen.dark } else { &chosen.light };
        match look {
            Look::BuiltIn => chosen.plugin.is_none() && palette == usual(dark),
            Look::Plugin(name) => chosen.plugin.as_ref() == Some(name),
            Look::Terminal(name) => chosen.plugin.is_none() && palette == name,
        }
    }

    /// Put the colors of the window to those of the theme of a plugin, or to its own.
    fn wear_plugin(&mut self, plugin: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.guide.looks.chosen.plugin.as_deref() == plugin {
            return;
        }
        self.guide.looks.chosen.plugin = plugin.map(str::to_owned);
        self.put_setting("plugin_theme", plugin.map(Into::into), window, cx);
        let theme = plugin.and_then(plugins::theme);
        if let Err(error) = crate::look::set_colors(cx, theme.as_slice()) {
            self.sidebar.report(error);
        }
        let mode = self.guide.theme;
        crate::set_theme(mode, Some(window), cx);
    }

    fn wear_palette(
        &mut self,
        dark: bool,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worn = if dark {
            &mut self.guide.looks.chosen.dark
        } else {
            &mut self.guide.looks.chosen.light
        };
        if worn == name {
            return;
        }
        name.clone_into(worn);
        let value = (name != usual(dark)).then(|| name.into());
        self.put_setting(palette_key(dark), value, window, cx);
    }

    pub(super) fn wear_look(
        &mut self,
        look: &Look,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match look {
            Look::BuiltIn => {
                self.wear_plugin(None, window, cx);
                self.wear_palette(dark, usual(dark), window, cx);
            }
            Look::Plugin(name) => self.wear_plugin(Some(name), window, cx),
            Look::Terminal(name) => {
                self.wear_plugin(None, window, cx);
                self.wear_palette(dark, name, window, cx);
            }
        }
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    /// Give back the looks that were there when the theme step was entered.
    pub(super) fn wear_again(
        &mut self,
        before: &Chosen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wear_plugin(before.plugin.as_deref(), window, cx);
        self.wear_palette(true, &before.dark, window, cx);
        self.wear_palette(false, &before.light, window, cx);
    }

    /// The cards of the looks of the mode that the window is in.
    pub(super) fn gallery(&self, cx: &Context<Self>) -> Div {
        let dark = cx.theme().is_dark();
        let mode = if dark { Mode::Dark } else { Mode::Light };
        let plugins = self
            .guide
            .looks
            .plugin_themes
            .iter()
            .filter(|(_, theme_mode)| *theme_mode == mode)
            .map(|(name, _)| {
                let (plugin, theme) = name.split_once('/').unwrap_or(("", name));
                (
                    Look::Plugin(name.clone()),
                    theme.to_owned(),
                    plugin.to_owned(),
                )
            });
        let palettes: &[&'static str] = if dark { &DARK } else { &LIGHT };
        let community = palettes.iter().map(|&name| {
            let look = Look::Terminal(name);
            (look, name.to_owned(), tr("Community").to_owned())
        });
        let built_in = (
            Look::BuiltIn,
            "orcxide".to_owned(),
            tr("Built-in").to_owned(),
        );
        let cards = std::iter::once(built_in)
            .chain(plugins)
            .chain(community)
            .enumerate()
            .map(|(number, (look, label, source))| {
                let palette = match &look {
                    Look::Terminal(name) => Palette::theme(name),
                    Look::BuiltIn | Look::Plugin(_) => None,
                }
                .unwrap_or_else(|| Palette::of(if dark { Scheme::Dark } else { Scheme::Light }));
                let chosen = self.look_is_chosen(&look, dark);
                let selector = format!("look-{label}");
                let color = |color: orcxide_terminal::Rgb| {
                    rgb(u32::from_be_bytes([0, color.r, color.g, color.b]))
                };
                let swatches = ["red", "green", "yellow", "blue", "magenta", "cyan"]
                    .into_iter()
                    .filter_map(|name| palette.get(name))
                    .map(move |swatch| div().size_2().rounded_full().bg(color(swatch)));
                div()
                    .id(("look", number))
                    .debug_selector(move || selector)
                    .w(px(164.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(if chosen {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .when(chosen, |card| card.bg(cx.theme().secondary))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_2()
                            .rounded_md()
                            .bg(color(palette.background()))
                            .text_color(color(palette.foreground()))
                            .text_xs()
                            .child("$ orcxide")
                            .child(div().flex().gap_1().children(swatches)),
                    )
                    .child(div().truncate().child(label))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(source),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.wear_look(&look, dark, window, cx);
                    }))
            });
        div().flex().flex_wrap().gap_2().children(cards)
    }

    /// The offer to import Ghostty's settings, when it has some.
    pub(super) fn ghostty_row(&self, cx: &Context<Self>) -> Option<Div> {
        if self.guide.looks.ghostty.is_empty() {
            return None;
        }
        let said = if self.guide.looks.ghostty_imported {
            "Imported from Ghostty."
        } else {
            "Ghostty config detected."
        };
        let import = button("guide-ghostty", tr("Import"), false, cx)
            .debug_selector(|| "guide-ghostty".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                let files = this.guide.looks.ghostty.clone();
                this.offer_import(Source::Ghostty, &files, window, cx);
            }));
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().child(tr(said)))
                .child(import),
        )
    }

    /// The button that changes the language: its word is not translated, so that it is found in any.
    pub(super) fn language_button(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new("guide-language")
            .debug_selector(|| "guide-language".to_owned())
            .ghost()
            .small()
            .label("Language")
            .dropdown_menu(move |mut menu, _, cx| {
                let now = workbench
                    .upgrade()
                    .map(|this| this.read(cx).guide.looks.language.clone());
                for &code in Language::CODES {
                    let workbench = workbench.clone();
                    menu = menu.item(
                        PopupMenuItem::new(language_name(code))
                            .checked(now.as_deref() == Some(code))
                            .on_click(move |_, window, cx| {
                                let _ = workbench.update(cx, |this, cx| {
                                    this.choose_language(code, window, cx);
                                });
                            }),
                    );
                }
                menu
            })
    }

    pub(super) fn choose_language(
        &mut self,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        code.clone_into(&mut self.guide.looks.language);
        self.put_setting("language", Some(code.into()), window, cx);
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }
}

/// A language as those who speak it call it.
fn language_name(code: &str) -> SharedString {
    match code {
        "system" => tr("System").into(),
        "en" => "English".into(),
        "de" => "Deutsch".into(),
        "es" => "Español".into(),
        "fr" => "Français".into(),
        "ja" => "日本語".into(),
        "ko" => "한국어".into(),
        "pt" => "Português".into(),
        "ru" => "Русский".into(),
        "tr" => "Türkçe".into(),
        "zh" => "简体中文".into(),
        "zh-Hant" => "繁體中文".into(),
        other => other.to_owned().into(),
    }
}

/// The themes of the enabled plugins, as `plugin/theme`, with their modes.
fn plugin_themes() -> Vec<(String, Mode)> {
    if cfg!(test) {
        return Vec::new();
    }
    plugins::enabled()
        .into_iter()
        .flat_map(|plugin| {
            let name = plugin.name;
            let themes = plugin.manifest.themes.into_iter();
            themes.map(move |theme| (format!("{name}/{}", theme.name), theme.mode))
        })
        .collect()
}
