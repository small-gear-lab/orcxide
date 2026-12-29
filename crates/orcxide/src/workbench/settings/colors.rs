// The themes of the terminal and the colors changed in them: the structure, the wording and what choosing a theme does
// follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/settings/terminal/themes/TerminalThemeSections.tsx
//   src/renderer/src/components/settings/terminal/themes/TerminalThemePicker.tsx
//   src/renderer/src/components/settings/terminal/appearance/TerminalWindowSection.tsx
//   src/renderer/src/components/settings/terminal/appearance/terminal-window-color-groups.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which theme the terminal has in the dark and in the light mode, and the colors that are changed in it.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Colorize as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::{Palette, Rgb, Scheme};

use super::{Workbench, managed, segments_of, switch};
use crate::config::{Config, TerminalConfig};
use crate::i18n::{tr, trf};

/// The name of a color in the file, its label and what it is.
type Named = (&'static str, &'static str, &'static str);
/// The colors in the groups of the window.
const GROUPS: [(&str, &[Named]); 3] = [
    (
        "Base",
        &[
            ("foreground", "Foreground", "Main text color"),
            ("background", "Background", "Terminal background color"),
            ("cursor", "Cursor", "Cursor color"),
            (
                "cursor_accent",
                "Cursor text",
                "Color of text under the cursor (block cursor)",
            ),
            (
                "selection_background",
                "Selection background",
                "Background color of selected text",
            ),
            (
                "selection_foreground",
                "Selection foreground",
                "Text color of selected text",
            ),
        ],
    ),
    (
        "ANSI normal",
        &[
            ("black", "Black", "ANSI black color"),
            ("red", "Red", "ANSI red color"),
            ("green", "Green", "ANSI green color"),
            ("yellow", "Yellow", "ANSI yellow color"),
            ("blue", "Blue", "ANSI blue color"),
            ("magenta", "Magenta", "ANSI magenta color"),
            ("cyan", "Cyan", "ANSI cyan color"),
            ("white", "White", "ANSI white color"),
        ],
    ),
    (
        "ANSI bright",
        &[
            ("bright_black", "Bright black", "ANSI bright black color"),
            ("bright_red", "Bright red", "ANSI bright red color"),
            ("bright_green", "Bright green", "ANSI bright green color"),
            ("bright_yellow", "Bright yellow", "ANSI bright yellow color"),
            ("bright_blue", "Bright blue", "ANSI bright blue color"),
            (
                "bright_magenta",
                "Bright magenta",
                "ANSI bright magenta color",
            ),
            ("bright_cyan", "Bright cyan", "ANSI bright cyan color"),
            ("bright_white", "Bright white", "ANSI bright white color"),
        ],
    ),
];

/// The keys of the file for the theme and the changed colors of a slot.
const fn keys(slot: Scheme) -> (&'static str, &'static str) {
    match slot {
        Scheme::Dark => ("terminal.theme_dark", "terminal.colors"),
        Scheme::Light => ("terminal.theme_light", "terminal.colors_light"),
    }
}

/// The words that find this part of the settings.
const SOUGHT: [&str; 5] = [
    "Terminal themes",
    "Theme mode",
    "Dark theme",
    "Light theme",
    "Color overrides",
];

struct Field {
    name: &'static str,
    input: Entity<InputState>,
    picker: Entity<ColorPickerState>,
    _events: [Subscription; 2],
}

#[derive(Default)]
pub(super) struct Colors {
    /// Whose theme and colors are shown.
    slot: Scheme,
    /// The search of the themes, while the list is open.
    themes: Option<(Entity<InputState>, Subscription)>,
    /// A field for each color, while the overrides are open.
    fields: Vec<Field>,
}

impl Colors {
    /// As the settings are opened: the slot of the mode of the window, everything closed.
    pub(super) fn opened(mode: Scheme) -> Self {
        Self {
            slot: mode,
            ..Self::default()
        }
    }
}

fn hsla(color: Rgb) -> Hsla {
    rgb(color.to_u32()).into()
}

fn hex(color: Rgb) -> String {
    format!("#{:06x}", color.to_u32())
}

/// What the field of a color says: what is changed, or nothing, and the color that is seen.
fn value(config: &Config, slot: Scheme, name: &str) -> (String, String, Hsla) {
    let (theme, changed) = config.terminal.chosen(slot);
    let theme = config
        .terminal
        .theme(theme, slot)
        .unwrap_or_else(|| Palette::of(slot));
    let usual = theme.get(name).unwrap_or_else(|| theme.foreground());
    let set = changed.get(name).cloned().unwrap_or_default();
    let seen = Rgb::parse(&set).unwrap_or(usual);
    (set, hex(usual), hsla(seen))
}

impl Workbench {
    fn config_of_files(&self) -> Config {
        self.settings
            .files
            .as_ref()
            .and_then(|files| Config::load_from(Some(&files.user), &files.managed).ok())
            .unwrap_or_default()
    }

    /// Open the fields of the colors, or close them.
    fn toggle_overrides(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.colors.fields.is_empty() {
            self.settings.colors.fields.clear();
            cx.notify();
            return;
        }
        let config = self.config_of_files();
        let slot = self.settings.colors.slot;
        self.settings.colors.fields = GROUPS
            .iter()
            .flat_map(|(_, colors)| colors.iter())
            .map(|&(name, ..)| {
                let (set, usual, seen) = value(&config, slot, name);
                let input = cx.new(|cx| {
                    let mut input = InputState::new(window, cx).placeholder(usual);
                    input.set_value(set, window, cx);
                    input
                });
                let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(seen));
                let typed =
                    cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            let typed = input.read(cx).value().trim().to_owned();
                            this.change_color(name, &typed, window, cx);
                        }
                    });
                let chose = cx.subscribe_in(&picker, window, move |this, _, event, window, cx| {
                    let ColorPickerEvent::Change(color) = event;
                    // Without the digits of the transparency, which a color of a theme has not.
                    let color = color.map_or_else(String::new, |color| {
                        color.to_hex().chars().take(7).collect()
                    });
                    this.change_color(name, &color.to_lowercase(), window, cx);
                });
                Field {
                    name,
                    input,
                    picker,
                    _events: [typed, chose],
                }
            })
            .collect();
        cx.notify();
    }

    /// Write the color of `name` for the slot that is shown; nothing gives that of the theme back.
    pub(in crate::workbench) fn change_color(
        &mut self,
        name: &str,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self.settings.colors.slot;
        let config = self.config_of_files();
        let (set, ..) = value(&config, slot, name);
        if typed == set {
            return;
        }
        if !typed.is_empty() && Rgb::parse(typed).is_none() {
            self.refresh_colors(&config, window, cx);
            return;
        }
        let key = format!("{}.{name}", keys(slot).1);
        let new = (!typed.is_empty()).then(|| typed.into());
        self.put_setting(&key, new, window, cx);
    }

    /// A theme takes the place of the colors that were changed, which would hide it.
    pub(in crate::workbench) fn choose_theme(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self.settings.colors.slot;
        let (theme, colors) = keys(slot);
        let changed = !self.config_of_files().terminal.chosen(slot).1.is_empty();
        self.settings.colors.themes = None;
        self.put_setting(theme, Some(name.into()), window, cx);
        if changed {
            self.put_setting(colors, None, window, cx);
        }
    }

    pub(super) fn refresh_colors(
        &self,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self.settings.colors.slot;
        for field in &self.settings.colors.fields {
            let (set, usual, seen) = value(config, slot, field.name);
            field.input.update(cx, |input, cx| {
                input.set_placeholder(usual, window, cx);
                input.set_value(set, window, cx);
            });
            field
                .picker
                .update(cx, |picker, cx| picker.set_value(seen, window, cx));
        }
    }

    pub(in crate::workbench) fn show_slot(
        &mut self,
        slot: Scheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.colors.slot = slot;
        self.settings.colors.themes = None;
        let config = self.config_of_files();
        self.refresh_colors(&config, window, cx);
        cx.notify();
    }

    fn open_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.colors.themes.take().is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search terminal themes")));
            let typed = cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            self.settings.colors.themes = Some((input, typed));
        }
        cx.notify();
    }

    /// The card of the themes and colors, unless what is sought is something else.
    pub(super) fn colors_card(
        &self,
        config: &Config,
        sought: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let found = SOUGHT
            .iter()
            .any(|word| tr(word).to_lowercase().contains(sought));
        if !found {
            return None;
        }
        let file = self.settings.files.as_ref()?.managed.clone();
        let slot = self.settings.colors.slot;
        let light = slot == Scheme::Light;
        let matching = light && config.terminal.match_dark_theme;
        // Light that matches dark is painted from the dark slot, whose colors are then changed.
        let painted = if matching { Scheme::Dark } else { slot };
        let mode = Self::mode_row(slot, cx);
        let match_row = light.then(|| {
            Self::match_row(
                config.terminal.match_dark_theme,
                managed(&file, "terminal.match_dark_theme"),
                cx,
            )
        });
        let picker =
            (!matching).then(|| self.theme_rows(config, slot, managed(&file, keys(slot).0), cx));
        let overrides = self.overrides_rows(painted, managed(&file, keys(painted).1), cx);
        let rows = [Some(mode), match_row, picker, Some(overrides)];
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Terminal themes")),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .children(rows.into_iter().flatten().enumerate().map(|(at, row)| {
                            row.when(at > 0, |line| {
                                line.border_t_1().border_color(cx.theme().border)
                            })
                        })),
                ),
        )
    }

    fn mode_row(slot: Scheme, cx: &Context<Self>) -> Div {
        let values = [(Scheme::Dark, "Dark"), (Scheme::Light, "Light")];
        let chosen = segments_of(&values, slot, cx, |this, slot, window, cx| {
            this.show_slot(slot, window, cx);
        });
        row("Theme mode", None, cx).child(chosen)
    }

    fn match_row(on: bool, fixed: bool, cx: &Context<Self>) -> Div {
        let control = div()
            .id("match-dark-theme")
            .child(switch(on, cx))
            .when(!fixed, |control| {
                control
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let new = Some((!on).into());
                        this.put_setting("terminal.match_dark_theme", new, window, cx);
                        this.show_slot(Scheme::Light, window, cx);
                    }))
            });
        row(
            "Match dark mode",
            Some("Share the dark terminal theme in light mode."),
            cx,
        )
        .child(control)
    }

    /// The themes to choose from, with the search of them.
    fn theme_list(
        input: &Entity<InputState>,
        terminal: &TerminalConfig,
        (slot, chosen): (Scheme, &str),
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let sought = input.read(cx).value().to_lowercase();
        // The built-in ones, then those that were imported.
        let built_in = Palette::themes().map(|name| (name.to_owned(), name.to_owned(), None));
        let imported = terminal.custom_themes.iter().map(|theme| {
            (
                theme.selection(),
                theme.name.clone(),
                Some(theme.id.clone()),
            )
        });
        let names: Vec<_> = built_in
            .chain(imported)
            .filter(|(_, label, _)| label.to_lowercase().contains(&sought))
            .collect();
        let none = names.is_empty();
        let themes = names
            .into_iter()
            .enumerate()
            .map(|(at, (name, label, own))| {
                let palette = terminal.theme(&name, slot).unwrap_or_default();
                let blue = palette.get("blue").unwrap_or_else(|| palette.foreground());
                div()
                    .id(("terminal-theme", at))
                    .debug_selector(move || format!("terminal-theme-{at}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().secondary))
                    .child(
                        div()
                            .size_4()
                            .flex()
                            .items_end()
                            .justify_end()
                            .rounded_sm()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(hsla(palette.background()))
                            .child(div().size_2().bg(hsla(blue))),
                    )
                    .child(div().flex_1().child(label.clone()))
                    .children(own.as_ref().map(|_| {
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr("Imported Themes"))
                    }))
                    .children((name == chosen).then(|| Icon::new(IconName::Check).size_4()))
                    .children(own.filter(|_| !fixed).map(|id| {
                        Button::new(("delete-theme", at))
                            .debug_selector(move || format!("delete-theme-{at}"))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Trash)
                            .tooltip(trf("Delete {}", &[&label]))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.delete_theme(&id, window, cx);
                            }))
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_theme(&name, window, cx);
                    }))
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .pb_3()
            .child(Input::new(input))
            .child(
                div()
                    .id("terminal-themes")
                    .max_h_64()
                    .overflow_y_scroll()
                    .children(themes)
                    .children(none.then(|| tr("No themes found."))),
            )
    }

    /// The row of the chosen theme, and under it the list while it is open.
    fn theme_rows(&self, config: &Config, slot: Scheme, fixed: bool, cx: &Context<Self>) -> Div {
        let (title, said) = match slot {
            Scheme::Dark => ("Dark theme", "Choose the terminal theme used in dark mode."),
            Scheme::Light => (
                "Light theme",
                "Choose the theme used when orcxide is in light mode.",
            ),
        };
        let chosen = config.terminal.chosen(slot).0.to_owned();
        let button = Button::new("terminal-theme")
            .outline()
            .small()
            .icon(IconName::ChevronsUpDown)
            .label(SharedString::from(
                config.terminal.theme_label(&chosen).to_owned(),
            ))
            .when(!fixed, |button| {
                button.on_click(cx.listener(|this, _, window, cx| this.open_themes(window, cx)))
            });
        let list = self.settings.colors.themes.as_ref().map(|(input, _)| {
            Self::theme_list(input, &config.terminal, (slot, &chosen), fixed, cx)
        });
        div()
            .child(row(title, Some(said), cx).child(button))
            .children(list)
    }

    fn overrides_rows(&self, slot: Scheme, fixed: bool, cx: &Context<Self>) -> Div {
        let open = !self.settings.colors.fields.is_empty();
        let header = row(
            "Color overrides",
            Some("Override individual terminal colors."),
            cx,
        )
        .child(Icon::new(if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        }));
        let header = div()
            .id("color-overrides")
            .cursor_pointer()
            .child(header)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_overrides(window, cx)));
        let (said, reset) = match slot {
            Scheme::Dark => (
                "Override individual colors of the dark terminal theme.",
                "Reset dark color overrides",
            ),
            Scheme::Light => (
                "Override individual colors of the light terminal theme.",
                "Reset light color overrides",
            ),
        };
        let muted = cx.theme().muted_foreground;
        let groups = GROUPS.iter().map(|(group, colors)| {
            let fields = colors.iter().filter_map(|&(name, label, said)| {
                let field = self
                    .settings
                    .colors
                    .fields
                    .iter()
                    .find(|field| field.name == name)?;
                Some(
                    row(label, Some(said), cx)
                        .px_0()
                        .py_1()
                        .child(ColorPicker::new(&field.picker).small())
                        .child(
                            div()
                                .w_32()
                                .child(Input::new(&field.input).small().disabled(fixed)),
                        ),
                )
            });
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(tr(group)),
                )
                .children(fields)
        });
        div().child(header).when(open, |rows| {
            rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px_4()
                    .pb_3()
                    .child(div().text_xs().text_color(muted).child(tr(said)))
                    .children(groups)
                    .child(
                        div().child(
                            Button::new("reset-colors")
                                .outline()
                                .small()
                                .label(tr(reset))
                                .when(!fixed, |button| {
                                    button.on_click(cx.listener(move |this, _, window, cx| {
                                        this.put_setting(keys(slot).1, None, window, cx);
                                    }))
                                }),
                        ),
                    ),
            )
        })
    }
}

/// A title with what it means, and room for the control at its right.
fn row(title: &'static str, said: Option<&'static str>, cx: &App) -> Div {
    div().flex().items_center().gap_4().px_4().py_3().child(
        div()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
            .children(said.map(|said| {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(said))
            })),
    )
}
