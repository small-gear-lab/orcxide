// The settings of the terminal, their wording, ranges and controls follow Orca (https://github.com/stablyai/orca),
// commit 5958ef38f8c1:
//   src/renderer/src/components/settings/terminal/appearance/TerminalFontSizeSetting.tsx
//   src/renderer/src/components/settings/terminal/appearance/TerminalCursorAppearanceSection.tsx
//   src/renderer/src/components/settings/terminal/TerminalAdvancedSection.tsx
//   src/renderer/src/components/settings/terminal/TerminalInteractionSection.tsx
//   src/renderer/src/components/settings/terminal/appearance/TerminalWindowSection.tsx
//   src/shared/terminal/replay/terminal-scrollback-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The settings of the terminal that are typed, numbers and texts.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::Rgb;

use super::Workbench;
use crate::config::AppIcon;
use crate::config::{Config, SCROLLBACK_ROWS};
use crate::i18n::{tr, trf};
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::ButtonVariants as _;

/// The sizes of the text that the window offers; the file may hold others.
const FONT_SIZES: (f64, f64) = (10.0, 24.0);
const ROW_PRESETS: [u32; 4] = [5_000, 10_000, 25_000, 50_000];
pub(super) const ROWS: &str = "terminal.scrollback_rows";

/// A number that is typed.
#[derive(Clone, Copy)]
pub(super) struct Number {
    pub(super) get: fn(&Config) -> f64,
    pub(super) range: (f64, f64),
    pub(super) suffix: &'static str,
}

/// 0 for automatic, a multiple of the font size, or pixels.
const AUTO_OR_HEIGHT: (f64, f64) = (0.0, 200.0);

impl Number {
    pub(super) const FONT_SIZE: Self = Self {
        get: |c| f64::from(c.font.size),
        range: FONT_SIZES,
        suffix: "px",
    };
    pub(super) const WORKER_DEPTH: Self = Self {
        get: |c| f64::from(c.orchestration.depth()),
        range: (1.0, 100.0),
        suffix: "levels",
    };
    pub(super) const HIBERNATE_AFTER: Self = Self {
        get: |c| f64::from(c.agents.idle_minutes()),
        range: (1.0, 1440.0),
        suffix: "minutes",
    };
    pub(super) const IDLE_DAYS: Self = Self {
        get: |c| f64::from(c.cleanup.idle_days),
        range: (1.0, 3650.0),
        suffix: "days",
    };
    pub(super) const UNCHANGED_DAYS: Self = Self {
        get: |c| f64::from(c.cleanup.unchanged_days),
        range: (1.0, 3650.0),
        suffix: "days",
    };
    pub(super) const UNVIEWED_HOURS: Self = Self {
        #[allow(clippy::cast_precision_loss)]
        get: |c| crate::browser::memory::hours_of(c.browser.memory_saver_hours) as f64,
        range: (1.0, 168.0),
        suffix: "hours",
    };
    pub(super) const CHAT_TEXT_SIZE: Self = Self {
        get: |c| f64::from(c.chat.text_size),
        range: (12.0, 28.0),
        suffix: "px",
    };
    pub(super) const BOLD_WEIGHT: Self = Self {
        get: |c| f64::from(c.terminal.bold_weight),
        range: (100.0, 900.0),
        suffix: "100-900",
    };
    pub(super) const CONTRAST: Self = Self {
        get: |c| f64::from(c.terminal.contrast_ratio),
        range: (1.0, 21.0),
        suffix: ":1",
    };
    pub(super) const BACKGROUND_OPACITY: Self = Self {
        get: |c| f64::from(c.terminal.background_opacity),
        range: (0.0, 1.0),
        suffix: "0-1",
    };
    pub(super) const MAX_TERMINALS: Self = Self {
        get: |c| f64::from(c.terminal.max_terminals),
        range: (0.0, 1000.0),
        suffix: "terminals",
    };
    pub(super) const OPACITY: Self = Self {
        get: |c| f64::from(c.terminal.cursor_opacity),
        range: (0.0, 1.0),
        suffix: "0-1",
    };
    pub(super) const ROWS: Self = Self {
        get: |c| f64::from(c.terminal.rows()),
        range: (SCROLLBACK_ROWS.0 as f64, SCROLLBACK_ROWS.1 as f64),
        suffix: "rows",
    };

    /// The number as the field shows it.
    pub(super) fn said(self, config: &Config) -> String {
        let number = (self.get)(config);
        if self.automatic() && number <= 0.0 {
            return String::new();
        }
        format!("{}", (number * 100.0).round() / 100.0)
    }

    /// Whether nothing, or 0, leaves it to orcxide.
    fn automatic(self) -> bool {
        self.range == AUTO_OR_HEIGHT
    }

    /// What is written for `typed`, which is brought into the range; nothing for what is no number.
    fn taken(self, typed: &str) -> Option<toml_edit::Value> {
        let typed = typed.trim();
        if self.automatic() && typed.is_empty() {
            return Some(0.into());
        }
        let number = typed.parse::<f64>().ok().filter(|n| n.is_finite())?;
        let number = number.clamp(self.range.0, self.range.1);
        #[allow(clippy::cast_possible_truncation)]
        let whole = number as i64;
        #[allow(clippy::cast_precision_loss)]
        Some(if (whole as f64 - number).abs() < f64::EPSILON {
            whole.into()
        } else {
            number.into()
        })
    }
}

impl Number {
    const fn of(get: fn(&Config) -> f64, range: (f64, f64), suffix: &'static str) -> Self {
        Self { get, range, suffix }
    }

    pub(super) const EDITOR_SIZE: Self = Self::of(
        |c| {
            let own = c.editor.font_size;
            f64::from(if own > 0.0 { own } else { c.font.size })
        },
        FONT_SIZES,
        "px",
    );
    pub(super) const EDITOR_WEIGHT: Self = Self::of(
        |c| {
            let own = c.editor.font_weight;
            f64::from(if own > 0.0 { own } else { 400.0 })
        },
        (100.0, 900.0),
        "",
    );
    pub(super) const EDITOR_LINE_HEIGHT: Self =
        Self::of(|c| f64::from(c.editor.line_height), AUTO_OR_HEIGHT, "");
    pub(super) const AUTOSAVE_DELAY: Self = Self::of(
        |c| f64::from(c.editor.autosave_delay_ms),
        crate::config::AUTOSAVE_DELAYS,
        "ms",
    );
    pub(super) const DEFAULT_ZOOM: Self = Self::of(
        |c| f64::from(crate::browser::zoom::preset(c.browser.default_zoom)),
        (25.0, 500.0),
        "%",
    );
    pub(super) const SIDEBAR_TINT: Self = Self::of(
        |c| f64::from(c.appearance.sidebar_tint_strength),
        (0.0, crate::config::SIDEBAR_TINT_MAX as f64),
        "0-0.35",
    );
    pub(super) const CHAT_CODE_SIZE: Self =
        Self::of(|c| f64::from(c.chat.code_size), (10.0, 24.0), "px");
    pub(super) const CHAT_LINE_HEIGHT: Self =
        Self::of(|c| f64::from(c.chat.line_height), (1.2, 2.2), "x");
    pub(super) const CHAT_CONTRAST: Self =
        Self::of(|c| f64::from(c.chat.contrast), (50.0, 150.0), "%");
    pub(super) const LINE_HEIGHT: Self =
        Self::of(|c| f64::from(c.font.line_height), (1.0, 3.0), "x");
    pub(super) const FONT_WEIGHT: Self = Self::of(|c| f64::from(c.font.weight), (100.0, 900.0), "");
    pub(super) const PADDING_X: Self =
        Self::of(|c| f64::from(c.terminal.padding_x), (0.0, 512.0), "px");
    pub(super) const PADDING_Y: Self =
        Self::of(|c| f64::from(c.terminal.padding_y), (0.0, 512.0), "px");
    pub(super) const PANE_OPACITY: Self = Self::of(
        |c| f64::from(c.terminal.inactive_pane_opacity),
        (0.0, 1.0),
        "0-1",
    );
    pub(super) const DIVIDER: Self = Self::of(
        |c| f64::from(c.terminal.divider_thickness),
        (0.0, 100.0),
        "px",
    );
    pub(super) const SCROLL: Self =
        Self::of(|c| f64::from(c.terminal.scroll_speed), (0.01, 100.0), "x");
    pub(super) const FAST_SCROLL: Self = Self::of(
        |c| f64::from(c.terminal.fast_scroll_speed),
        (0.01, 100.0),
        "x",
    );
    pub(super) const TUI_SCROLL: Self = Self::of(
        |c| f64::from(c.terminal.tui_scroll_speed),
        (0.01, 100.0),
        "x",
    );
}

/// The families to choose from: sorted, each once, without the names that stand for a font of the system.
fn installed(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| !name.starts_with('.'));
    names.sort_by_cached_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// What was typed is no value of the setting.
#[derive(Debug, PartialEq, Eq)]
struct Refused(Option<&'static str>);

/// What a field of the settings holds.
#[derive(Clone, Copy)]
pub(super) enum Typed {
    Number(Number),
    Text(fn(&Config) -> String),
    /// A color as `#rrggbb`.
    Color(fn(&Config) -> String),
    Proxy(fn(&Config) -> String),
    Hosts(fn(&Config) -> String),
}

impl Typed {
    /// The value as the field shows it.
    fn said(self, config: &Config) -> String {
        match self {
            Self::Number(number) => number.said(config),
            Self::Text(get) | Self::Color(get) | Self::Proxy(get) | Self::Hosts(get) => get(config),
        }
    }

    /// What is written for `typed`; no value gives the usual one back.
    fn taken(self, typed: &str) -> Result<Option<toml_edit::Value>, Refused> {
        match self {
            Self::Number(number) => number.taken(typed).map(Some).ok_or(Refused(None)),
            _ if typed.is_empty() => Ok(None),
            // As typed: a space may be one of the characters.
            Self::Text(_) => Ok(Some(typed.into())),
            Self::Color(_) => Rgb::parse(typed.trim())
                .map(|_| Some(typed.trim().into()))
                .ok_or(Refused(None)),
            Self::Proxy(_) => crate::config::proxy_url(typed)
                .map(|url| Some(url).filter(|url| !url.is_empty()).map(Into::into))
                .map_err(|why| Refused(Some(why))),
            Self::Hosts(_) => {
                let hosts = crate::config::proxy_bypass(typed);
                let list: toml_edit::Array = hosts.iter().map(String::as_str).collect();
                Ok(Some(list.into()))
            }
        }
    }
}

/// A field of one of the typed settings, while the settings are shown.
pub(super) struct Field {
    pub(super) key: &'static str,
    typed: Typed,
    pub(super) input: Entity<InputState>,
    _events: Subscription,
}

impl Workbench {
    pub(super) fn number_fields(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Field> {
        let Some(files) = &self.settings.files else {
            return Vec::new();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        super::SETTINGS
            .iter()
            .filter_map(|setting| match setting.control {
                super::Control::Number(number) => Some((setting.key, Typed::Number(number))),
                super::Control::Rows => Some((setting.key, Typed::Number(Number::ROWS))),
                super::Control::Text(get) | super::Control::Font(get) => {
                    Some((setting.key, Typed::Text(get)))
                }
                super::Control::Color(get) => Some((setting.key, Typed::Color(get))),
                super::Control::Proxy(get) => Some((setting.key, Typed::Proxy(get))),
                super::Control::Hosts(get) => Some((setting.key, Typed::Hosts(get))),
                _ => None,
            })
            .map(|(key, typed)| {
                let input = cx.new(|cx| {
                    let mut input = InputState::new(window, cx);
                    if matches!(typed, Typed::Number(number) if number.automatic()) {
                        input = input.placeholder(tr("Auto"));
                    }
                    input.set_value(typed.said(&config), window, cx);
                    input
                });
                let entered = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.enter_typed(key, window, cx);
                    }
                });
                Field {
                    key,
                    typed,
                    input,
                    _events: entered,
                }
            })
            .collect()
    }

    /// Write what is in the field of `key`, when it is another value than what is in use.
    pub(super) fn enter_typed(
        &mut self,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(files), Some(field)) = (
            self.settings.files.clone(),
            self.settings.numbers.iter().find(|f| f.key == key),
        ) else {
            return;
        };
        let typed = field.input.read(cx).value().to_string();
        let kind = field.typed;
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let said = kind.said(&config);
        if typed == said {
            return;
        }
        match kind.taken(&typed) {
            Ok(value) => self.put_setting(key, value, window, cx),
            Err(Refused(why)) => {
                let input = field.input.clone();
                input.update(cx, |input, cx| input.set_value(said, window, cx));
                if let Some(why) = why {
                    self.settings.said = Some(tr(why).into());
                    cx.notify();
                }
            }
        }
    }

    pub(in crate::workbench) fn input_of(&self, key: &str) -> Option<&Entity<InputState>> {
        let field = self.settings.numbers.iter().find(|f| f.key == key)?;
        Some(&field.input)
    }

    /// The field of a number with what it counts, and for the text size the buttons that step it.
    pub(super) fn number_control(
        &self,
        key: &'static str,
        number: Number,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let now = (number.get)(config);
        let step = |id: &'static str, icon: IconName, label: &'static str, by: f64| {
            let new = (now + by).clamp(number.range.0, number.range.1);
            Button::new(id)
                .outline()
                .small()
                .icon(icon)
                .tooltip(tr(label))
                .disabled(fixed || (new - now).abs() < f64::EPSILON)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(value) = number.taken(&new.to_string()) {
                        this.put_setting(key, Some(value), window, cx);
                    }
                }))
        };
        let stepped = key == "font.size";
        div()
            .flex()
            .items_center()
            .gap_2()
            .when(stepped, |row| {
                row.child(step("smaller", IconName::Minus, "Decrease font size", -1.0))
            })
            .children(
                self.input_of(key)
                    .map(|input| div().w_20().child(Input::new(input).disabled(fixed))),
            )
            .when(stepped, |row| {
                row.child(step("larger", IconName::Plus, "Increase font size", 1.0))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(number.suffix)),
            )
    }

    /// The button that gives the settings of `keys` their defaults back.
    pub(super) fn reset_control(
        keys: &'static [&'static str],
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        div().child(
            Button::new("settings-reset")
                .debug_selector(|| "settings-reset".to_owned())
                .outline()
                .small()
                .label(tr("Reset"))
                .disabled(fixed)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let settings = keys
                        .iter()
                        .map(|key| (key.split('.').map(str::to_owned).collect(), None))
                        .collect();
                    this.write_settings_at(settings, window, cx);
                })),
        )
    }

    /// The field of a setting that is a text.
    pub(super) fn text_control(&self, key: &str, fixed: bool) -> Div {
        div().children(
            self.input_of(key)
                .map(|input| div().w(px(180.)).child(Input::new(input).disabled(fixed))),
        )
    }

    /// The built in icons, the image of the user, and the buttons to take or drop one.
    pub(super) fn app_icon_control(config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let appearance = &config.appearance;
        let has_custom = !appearance.app_icon_file.is_empty();
        let choices = [
            (AppIcon::Classic, "classic", "Classic"),
            (AppIcon::Light, "light", "Light"),
            (AppIcon::Blue, "blue", "Blue"),
            (AppIcon::Custom, "custom", "Custom"),
        ];
        let choices = choices
            .into_iter()
            .filter(|(icon, ..)| *icon != AppIcon::Custom || has_custom)
            .map(|(icon, value, said)| {
                Button::new(SharedString::from(format!("app-icon-{value}")))
                    .debug_selector(move || format!("app-icon-{value}"))
                    .small()
                    .label(tr(said))
                    .selected(appearance.app_icon == icon)
                    .disabled(fixed)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let key = "appearance.app_icon";
                        this.put_setting(key, Some(value.into()), window, cx);
                    }))
            });
        let take = Button::new("app-icon-take")
            .debug_selector(|| "app-icon-take".to_owned())
            .outline()
            .small()
            .label(tr(if has_custom {
                "Replace custom icon…"
            } else {
                "Custom…"
            }))
            .disabled(fixed)
            .on_click(cx.listener(|_, _, window, cx| Self::pick_app_icon(window, cx)));
        // Only the setting forgets the image: the file stays where it is.
        let remove = has_custom.then(|| {
            Button::new("app-icon-remove")
                .debug_selector(|| "app-icon-remove".to_owned())
                .ghost()
                .small()
                .label(tr("Remove custom icon"))
                .disabled(fixed)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.put_setting("appearance.app_icon", None, window, cx);
                    this.put_setting("appearance.app_icon_file", None, window, cx);
                }))
        });
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_1()
            .children(choices)
            .child(take)
            .children(remove)
    }

    /// The field of a font, with the installed ones to choose from beside it.
    pub(super) fn font_control(&self, key: &'static str, fixed: bool, cx: &Context<Self>) -> Div {
        let workbench = cx.weak_entity();
        let choose = Button::new(SharedString::from(format!("fonts-{key}")))
            .debug_selector(move || format!("fonts-{key}"))
            .outline()
            .small()
            .icon(IconName::ChevronDown)
            .tooltip(tr("Installed fonts"))
            .disabled(fixed)
            .dropdown_menu(move |mut menu, _, cx| {
                let usual = PopupMenuItem::new(tr("Default"));
                let names = installed(cx.text_system().all_font_names());
                for (item, name) in std::iter::once((usual, None)).chain(
                    names
                        .into_iter()
                        .map(|name| (PopupMenuItem::new(name.clone()), Some(name))),
                ) {
                    let workbench = workbench.clone();
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let value = name.clone().map(Into::into);
                        // The window may be gone by then.
                        let _ = workbench.update(cx, |this, cx| {
                            this.put_setting(key, value, window, cx);
                        });
                    }));
                }
                menu.scrollable(true).max_h(px(360.))
            });
        self.text_control(key, fixed)
            .flex()
            .items_center()
            .gap_1()
            .child(choose)
    }

    /// The usual lengths of the history, and a field for another one.
    pub(super) fn rows_control(&self, config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let rows = config.terminal.rows();
        let custom = self.settings.custom_rows || !ROW_PRESETS.contains(&rows);
        let segment = |id: SharedString, said: SharedString, chosen: bool| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .when(chosen, |segment| {
                    segment
                        .bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!fixed, Styled::cursor_pointer)
                .child(said)
        };
        let presets = ROW_PRESETS.map(|preset| {
            let said = format!("{}k", preset / 1_000);
            let chosen = !custom && preset == rows;
            segment(format!("rows-{preset}").into(), said.into(), chosen)
                .tooltip(move |window, cx| {
                    let said = trf("{} rows", &[&preset.to_string()]);
                    gpui_kit::component::tooltip::Tooltip::new(said).build(window, cx)
                })
                .when(!fixed, |segment| {
                    segment.on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.settings.custom_rows = false;
                        this.put_setting(ROWS, Some(i64::from(preset).into()), window, cx);
                    }))
                })
        });
        let other =
            segment("rows-custom".into(), tr("Custom").into(), custom).when(!fixed, |segment| {
                segment.on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.settings.custom_rows = true;
                    cx.notify();
                }))
            });
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_0p5()
                    .p_0p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(presets)
                    .child(other),
            )
            .when(custom, |rows| {
                rows.child(self.number_control(ROWS, Number::ROWS, config, fixed, cx))
            })
    }

    /// Make the fields of the numbers say what is in use.
    pub(super) fn refresh_numbers(
        &self,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for field in &self.settings.numbers {
            let said = field.typed.said(config);
            field
                .input
                .update(cx, |input, cx| input.set_value(said, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Number, Refused, Typed};

    #[test]
    fn the_installed_fonts_are_offered_sorted_and_once() {
        let names = ["mono b", ".SystemUIFont", "Mono A", "mono b"].map(str::to_owned);
        assert_eq!(super::installed(names.into()), ["Mono A", "mono b"]);
    }

    #[test]
    fn a_typed_number_is_brought_into_its_range() {
        let taken = |number: Number, typed| number.taken(typed).map(|value| value.to_string());
        assert_eq!(taken(Number::ROWS, "200").as_deref(), Some("1000"));
        assert_eq!(taken(Number::ROWS, " 70000 ").as_deref(), Some("50000"));
        assert_eq!(taken(Number::FONT_SIZE, "16").as_deref(), Some("16"));
        assert_eq!(taken(Number::OPACITY, "0.5").as_deref(), Some("0.5"));
        assert_eq!(taken(Number::OPACITY, "much"), None);
    }

    #[test]
    fn a_typed_text_is_kept_as_it_is_and_a_color_is_checked() {
        let taken =
            |kind: Typed, typed| kind.taken(typed).map(|value| value.map(|v| v.to_string()));
        let text = Typed::Text(|_| String::new());
        assert_eq!(taken(text, " ,"), Ok(Some("\" ,\"".to_owned())));
        assert_eq!(taken(text, ""), Ok(None));
        let color = Typed::Color(|_| String::new());
        assert_eq!(taken(color, "#012345"), Ok(Some("\"#012345\"".to_owned())));
        assert_eq!(taken(color, "red"), Err(Refused(None)));
    }
}
