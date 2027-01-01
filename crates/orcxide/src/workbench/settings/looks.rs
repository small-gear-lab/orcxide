//! The choice among what enabled plugins bring for the look of the window: colors of each mode, and pictures of
//! files.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::config::{CardStyle, Config};
use crate::i18n::tr;
use crate::plugins::{self, Mode};
use crate::status::Status;

/// What is chosen among.
#[derive(Debug, Clone, Copy)]
pub(super) enum Looks {
    Theme(Mode),
    Icons,
    /// The colors of the code in one mode.
    EditorTheme(Mode),
}

/// The values that can be written, each with what it is called; the first is what is built in.
fn choices(looks: Looks) -> Vec<(Option<String>, String)> {
    if let Looks::EditorTheme(_) = looks {
        let mut choices = vec![
            (None, tr("Same as app theme").to_owned()),
            (Some("light".to_owned()), tr("Light").to_owned()),
            (Some("dark".to_owned()), tr("Dark").to_owned()),
        ];
        // One of either mode can be chosen, as in Orca.
        for plugin in plugins::enabled() {
            let themes = plugin.manifest.themes.into_iter();
            choices.extend(themes.map(|theme| {
                let value = format!("{}/{}", plugin.name, theme.name);
                (Some(value), theme.name)
            }));
        }
        return choices;
    }
    let built_in = match looks {
        // An empty name stands against the theme that is chosen for both modes.
        Looks::Theme(_) => Some(String::new()),
        Looks::Icons | Looks::EditorTheme(_) => None,
    };
    let mut choices = vec![(built_in, tr("Built-in").to_owned())];
    for plugin in plugins::enabled() {
        let names: Vec<String> = match looks {
            Looks::Theme(mode) => {
                let themes = plugin.manifest.themes.into_iter();
                themes.filter(|t| t.mode == mode).map(|t| t.name).collect()
            }
            Looks::EditorTheme(_) => Vec::new(),
            Looks::Icons => {
                let themes = plugin.manifest.icon_themes.into_iter();
                themes.map(|t| t.title).collect()
            }
        };
        choices.extend(names.into_iter().map(|name| {
            let value = format!("{}/{name}", plugin.name);
            (Some(value), name)
        }));
    }
    choices
}

fn chosen(looks: Looks, config: &Config) -> String {
    match looks {
        Looks::Icons => config.icon_theme.clone(),
        Looks::EditorTheme(Mode::Light) => config.editor_theme_light.clone(),
        Looks::EditorTheme(Mode::Dark) => config.editor_theme_dark.clone(),
        Looks::Theme(mode) => {
            let own = match mode {
                Mode::Light => &config.plugin_theme_light,
                Mode::Dark => &config.plugin_theme_dark,
            };
            own.clone().or_else(|| {
                let either = config.plugin_theme.as_deref()?;
                let theme = plugins::theme(either)?;
                (theme.mode == mode).then(|| either.to_owned())
            })
        }
    }
    .unwrap_or_default()
}

/// A made-up workspace card in `style`.
fn sample(style: CardStyle, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let review = || {
        Icon::new(IconName::GitPullRequest)
            .size_3p5()
            .text_color(crate::look::git_color('A', cx))
    };
    let done = || crate::look::status_mark(Status::Done, cx);
    let classic = style == CardStyle::Classic;
    let lane = match style {
        CardStyle::Classic => Some(done()),
        CardStyle::PrFocused => Some(review().into_any_element()),
        CardStyle::Minimal => None,
    };
    let title = div().flex_1().child(tr("Fix checkout total"));
    let end = (style == CardStyle::Minimal).then(|| {
        let marks = div().flex().items_center().gap_1();
        marks.child(review()).child(done())
    });
    let second = if classic {
        "fix-checkout-total · PR #1"
    } else {
        "storefront"
    };
    let chosen = SharedString::from(format!("card-style-sample-{}", style.code()));
    div()
        .debug_selector(move || chosen.to_string())
        .w(px(280.))
        .flex()
        .gap_2()
        .px_2()
        .py_1p5()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().sidebar_accent)
        .children(lane)
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(title)
                        .children(end),
                )
                .child(div().text_xs().text_color(muted).child(second)),
        )
}

impl Workbench {
    /// The designs of a workspace card, and a made-up card in the chosen one behind "Preview".
    // Ported from Orca (https://github.com/stablyai/orca), commit 219953a35e:
    //   src/renderer/src/components/settings/appearance/WorktreeCardStyleSetting.tsx
    //   src/renderer/src/components/sidebar/workspace-card/template/WorktreeCardStyleSample.tsx
    // Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
    pub(super) fn card_style_control(
        &self,
        key: &'static str,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let chosen = config.appearance.card_style;
        let values = CardStyle::ALL.map(|style| (style.code(), tr(style.name())));
        let open = self.settings.card_preview;
        let preview = Button::new("card-style-preview")
            .debug_selector(|| "card-style-preview".into())
            .outline()
            .xsmall()
            .label(tr("Preview"))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.settings.card_preview ^= true;
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(preview)
                    .child(super::segments(key, &values, chosen.code(), fixed, cx)),
            )
            .children(open.then(|| sample(chosen, cx)))
    }

    /// The segments of one of the choices that plugins add to.
    pub(super) fn looks_control(
        key: &'static str,
        looks: Looks,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let chosen = chosen(looks, config);
        let segments = choices(looks)
            .into_iter()
            .enumerate()
            .map(|(at, (value, said))| {
                let on = value.as_deref().unwrap_or_default() == chosen;
                div()
                    .id((key, at))
                    .debug_selector(move || format!("{key}-{at}"))
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .when(on, |segment| {
                        segment
                            .bg(cx.theme().secondary)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!fixed, |segment| {
                        segment.cursor_pointer().on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                let value = value.clone().map(Into::into);
                                this.put_setting(key, value, window, cx);
                            },
                        ))
                    })
                    .child(said)
            });
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .max_w_96()
            .gap_0p5()
            .p_0p5()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .children(segments)
    }
}
