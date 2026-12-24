// What the settings say about the panes of a tab follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/lib/pane-manager/ (pane divider, inactive pane opacity, focus follows mouse)
//   src/shared/terminal/appearance/terminal-pane-opacity.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How the panes of a split look and get the keys: the line between them, the dimming of those without the keys and
//! the pane that follows the mouse.

use std::rc::Rc;

use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_terminal::{Rgb, Scheme};

use super::Workbench;
use crate::config::TerminalConfig;
use crate::layout::{Direction, Id, Node};
use crate::terminal_view::scheme;

/// The thickest line between panes, as in Orca.
const THICKEST: u16 = 100;

/// The color of the line in a mode of the window; that of the usual settings for a text that names none.
fn color(settings: &TerminalConfig, mode: Scheme) -> Rgb {
    let usual = TerminalConfig::default();
    let (chosen, usual) = match settings.slot(mode) {
        Scheme::Light => (&settings.divider_color_light, usual.divider_color_light),
        Scheme::Dark => (&settings.divider_color_dark, usual.divider_color_dark),
    };
    Rgb::parse(chosen)
        .or_else(|| Rgb::parse(&usual))
        .unwrap_or(Rgb { r: 0, g: 0, b: 0 })
}

/// The room that the line takes between two panes.
pub(super) fn thickness(settings: &TerminalConfig) -> Pixels {
    px(f32::from(settings.divider_thickness.min(THICKEST)))
}

impl Workbench {
    /// What paints the line between the panes of a split.
    pub(super) fn divider(&self, direction: Direction, cx: &App) -> ResizeHandleRenderer {
        let color: Hsla = rgb(color(&self.terminal, scheme(cx)).to_u32()).into();
        let thick = thickness(&self.terminal);
        let held = cx.theme().ring;
        Rc::new(move |handle, _, _| {
            let color = match handle.state() {
                ResizeHandleState::Idle => color,
                _ => held,
            };
            let line = div().flex_none().bg(color);
            Some(match direction {
                Direction::Right => line.w(thick).h_full().into_any_element(),
                Direction::Down => line.h(thick).w_full().into_any_element(),
            })
        })
    }

    /// Whether a pane is shown dimmed: it is beside others and does not have the keys.
    pub(super) fn dimmed(&self, pane: Id) -> bool {
        self.tab().is_some_and(|tab| {
            !tab.zoomed && matches!(tab.layout, Node::Split { .. }) && tab.active != pane
        })
    }

    /// The mouse came over a pane: it gets the keys when the setting says so and another terminal has them. What is
    /// typed into something else stays there.
    pub(super) fn pane_hovered(&self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminal.focus_follows_mouse || !window.is_window_active() || cx.has_active_drag()
        {
            return;
        }
        let Some(view) = self.panes.get(&pane).map(|pane| pane.view.clone()) else {
            return;
        };
        let elsewhere = self
            .active_view()
            .is_some_and(|active| *active != view && active.read(cx).is_focused(window));
        let beside = self
            .tab()
            .is_some_and(|tab| tab.layout.panes().contains(&pane));
        if elsewhere && beside {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use orcxide_terminal::{Rgb, Scheme};

    use super::{color, thickness};
    use crate::config::TerminalConfig;

    #[test]
    fn the_line_between_panes_has_the_chosen_color_and_thickness() {
        let mut settings = TerminalConfig {
            divider_color_dark: "#010203".to_owned(),
            divider_color_light: "none".to_owned(),
            divider_thickness: 500,
            ..TerminalConfig::default()
        };
        assert_eq!(color(&settings, Scheme::Dark), Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(Some(color(&settings, Scheme::Light)), Rgb::parse("#d4d4d8"));
        assert_eq!(thickness(&settings), gpui_kit::px(100.0));
        // The light mode that has the dark theme has its line too.
        settings.match_dark_theme = true;
        assert_eq!(color(&settings, Scheme::Light), Rgb { r: 1, g: 2, b: 3 });
    }
}
