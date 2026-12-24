//! The sidebar at the right: the files and the changes of the workspace, beside its terminals.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Overlay, Workbench, palette};
use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Files,
    Changes,
}

impl Workbench {
    /// Show this in the right sidebar, or put the sidebar away when it shows it already.
    pub(super) fn toggle_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.cleanup = None;
        if self.side == Some(side) && self.overlay.is_none_or(|o| o == Overlay::Diff) {
            self.side = None;
        } else {
            self.side = Some(side);
            self.refresh_side(window, cx);
        }
        // What was in the middle makes room for the terminals.
        self.overlay = None;
        self.focus_active(window, cx);
    }

    /// Read what the sidebar shows for the workspace that is shown now.
    pub(super) fn refresh_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let found = match self.side {
            Some(Side::Files) => self.open_files(window, cx),
            Some(Side::Changes) => self.open_changes(window, cx),
            None => true,
        };
        if !found {
            self.side = None;
        }
    }

    pub(super) fn side_panel(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let side = self.side?;
        let tab = |id: &'static str, icon: IconName, wanted: Side| {
            div()
                .id(id)
                .size_7()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(side == wanted, |tab| tab.bg(cx.theme().sidebar_accent))
                .when(side != wanted, |tab| {
                    tab.text_color(cx.theme().muted_foreground)
                })
                .child(Icon::new(icon).size_4())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.side != Some(wanted) {
                        this.toggle_side(wanted, window, cx);
                    }
                }))
        };
        let content = match side {
            Side::Files => self.explorer_view(cx).into_any_element(),
            Side::Changes => self.changes_panel(cx).into_any_element(),
        };
        Some(
            div()
                .w(px(340.))
                .flex_none()
                .min_h_0()
                .flex()
                .flex_col()
                .text_sm()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h_9()
                        .mt_1p5()
                        .px_2()
                        .border_b_1()
                        .border_color(cx.theme().sidebar_border)
                        .child(tab("side-files", IconName::Files, Side::Files))
                        .child(tab("side-changes", IconName::GitBranch, Side::Changes))
                        .child(
                            div()
                                .id("side-sessions")
                                .debug_selector(|| "side-sessions".to_owned())
                                .size_7()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .cursor_pointer()
                                .text_color(cx.theme().muted_foreground)
                                .child(Icon::new(IconName::RotateCcwClock).size_4())
                                .tooltip(|window, cx| {
                                    Tooltip::new(tr("Resume a session")).build(window, cx)
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_palette(palette::Kind::Sessions, window, cx);
                                })),
                        ),
                )
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element(),
        )
    }
}
