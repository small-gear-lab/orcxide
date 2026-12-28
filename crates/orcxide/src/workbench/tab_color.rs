// The colors of a tab, their names and the row that picks one follow Orca (https://github.com/stablyai/orca),
// commit ac959917b:
//   src/renderer/src/components/tab-bar/terminal-tabs/TabColorPickerRow.tsx
//   src/renderer/src/components/tab-bar/terminal-tabs/SortableTab.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The color a tab is given to be told apart: a dot beside its title.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::i18n::tr;
use crate::layout::Id;

/// What Orca offers, in its order; the first takes the color away.
const COLORS: [(&str, Option<&str>); 10] = [
    ("None", None),
    ("Blue", Some("#3b82f6")),
    ("Purple", Some("#a855f7")),
    ("Pink", Some("#ec4899")),
    ("Red", Some("#ef4444")),
    ("Orange", Some("#f97316")),
    ("Yellow", Some("#eab308")),
    ("Green", Some("#22c55e")),
    ("Teal", Some("#14b8a6")),
    ("Gray", Some("#9ca3af")),
];

/// A color as `#rgb` or `#rrggbb`, which is how `orca.yaml` writes one too.
fn hue(color: &str) -> Option<Hsla> {
    let digits = color.strip_prefix('#')?;
    let number = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(rgb(number).into()),
        3 => {
            let twice = |shift: u32| ((number >> shift) & 0xf) * 0x11;
            Some(rgb(twice(8) << 16 | twice(4) << 8 | twice(0)).into())
        }
        _ => None,
    }
}

/// The dot of a tab that has a color.
pub(super) fn dot(color: &str) -> Option<impl IntoElement + use<>> {
    Some(div().size_2().flex_none().rounded_full().bg(hue(color)?))
}

impl Workbench {
    /// The entry of the menu of a tab with a swatch for each color.
    pub(super) fn color_row(
        workbench: &WeakEntity<Self>,
        id: Id,
        current: Option<String>,
    ) -> PopupMenuItem {
        let workbench = workbench.clone();
        PopupMenuItem::element(move |_, cx| {
            let named = COLORS
                .iter()
                .find(|(_, color)| color.is_some() && *color == current.as_deref())
                .map(|(name, _)| tr(name));
            let muted = cx.theme().muted_foreground;
            let swatches = COLORS.iter().enumerate().map(|(index, &(name, color))| {
                let workbench = workbench.clone();
                let chosen = current.as_deref() == color;
                div()
                    .id(("tab-color", index))
                    .debug_selector(move || format!("tab-color-{index}"))
                    .size_4()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .map(|swatch| match color.and_then(hue) {
                        Some(hue) => swatch.bg(hue),
                        None => swatch.border_1().border_color(muted).child("∕"),
                    })
                    .when(chosen, |swatch| {
                        swatch.border_2().border_color(cx.theme().foreground)
                    })
                    .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
                    // The menu closes itself for the click, after this.
                    .on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, |this, cx| this.color_tab(id, color, cx));
                    })
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .py_1()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("Tab Color"))
                        .children(named),
                )
                .child(div().flex().gap_2().children(swatches))
        })
    }

    pub(super) fn color_tab(&mut self, id: Id, color: Option<&str>, cx: &mut Context<Self>) {
        let tabs = self.workspaces.iter_mut().flat_map(|w| w.tabs.iter_mut());
        if let Some(tab) = tabs.into_iter().find(|tab| tab.id == id) {
            tab.color = color.map(str::to_owned);
            self.remember();
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(super) fn tab_colors(&self) -> Vec<Option<String>> {
        let tabs = self.workspace().tabs.iter();
        tabs.map(|tab| tab.color.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::hue;
    use gpui_kit::rgb;

    #[test]
    fn a_short_color_is_the_long_one() {
        assert_eq!(hue("#abc"), hue("#aabbcc"));
        assert_eq!(hue("#3b82f6"), Some(rgb(0x003b_82f6).into()));
        assert_eq!(hue("blue"), None);
        assert_eq!(hue("#abcd"), None);
    }
}
