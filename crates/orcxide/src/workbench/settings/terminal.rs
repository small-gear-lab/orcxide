// The settings of the terminal, their wording, ranges and controls follow Orca (https://github.com/stablyai/orca),
// commit 5958ef38f8c1:
//   src/renderer/src/components/settings/terminal/appearance/TerminalFontSizeSetting.tsx
//   src/renderer/src/components/settings/terminal/appearance/TerminalCursorAppearanceSection.tsx
//   src/renderer/src/components/settings/terminal/TerminalAdvancedSection.tsx
//   src/shared/terminal/replay/terminal-scrollback-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The settings of the terminal that are numbers: the text size, the opacity of the cursor and the history.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::config::{Config, SCROLLBACK_ROWS};
use crate::i18n::{tr, trf};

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
        format!("{}", ((self.get)(config) * 100.0).round() / 100.0)
    }

    /// What is written for `typed`, which is brought into the range; nothing for what is no number.
    fn taken(self, typed: &str) -> Option<toml_edit::Value> {
        let number = typed.trim().parse::<f64>().ok().filter(|n| n.is_finite())?;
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

/// A field of one of the numbers, while the settings are shown.
pub(super) struct Field {
    pub(super) key: &'static str,
    pub(super) number: Number,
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
                super::Control::Number(number) => Some((setting.key, number)),
                super::Control::Rows => Some((setting.key, Number::ROWS)),
                _ => None,
            })
            .map(|(key, number)| {
                let input = cx.new(|cx| {
                    let mut input = InputState::new(window, cx);
                    input.set_value(number.said(&config), window, cx);
                    input
                });
                let entered = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.enter_number(key, window, cx);
                    }
                });
                Field {
                    key,
                    number,
                    input,
                    _events: entered,
                }
            })
            .collect()
    }

    /// Write what is in the field of `key`, when it is another number than what is in use.
    pub(super) fn enter_number(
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
        let number = field.number;
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let said = number.said(&config);
        if typed.trim() == said {
            return;
        }
        if let Some(value) = number.taken(&typed) {
            self.put_setting(key, Some(value), window, cx);
        } else {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(said, window, cx));
        }
    }

    fn input_of(&self, key: &str) -> Option<&Entity<InputState>> {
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
            let said = field.number.said(config);
            field
                .input
                .update(cx, |input, cx| input.set_value(said, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Number;

    #[test]
    fn a_typed_number_is_brought_into_its_range() {
        let taken = |number: Number, typed| number.taken(typed).map(|value| value.to_string());
        assert_eq!(taken(Number::ROWS, "200").as_deref(), Some("1000"));
        assert_eq!(taken(Number::ROWS, " 70000 ").as_deref(), Some("50000"));
        assert_eq!(taken(Number::FONT_SIZE, "16").as_deref(), Some("16"));
        assert_eq!(taken(Number::OPACITY, "0.5").as_deref(), Some("0.5"));
        assert_eq!(taken(Number::OPACITY, "much"), None);
    }
}
