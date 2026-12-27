//! The choice among what enabled plugins bring for the look of the window: colors of each mode, and pictures of
//! files.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::config::Config;
use crate::i18n::tr;
use crate::plugins::{self, Mode};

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

impl Workbench {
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
