//! What is around the panes: the rail of icons, the row above the sidebar, the status bar and the tabs.
//!
//! The arrangement follows Orca (<https://github.com/stablyai/orca>), as seen running; no code of it is here.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::side::Side;
use super::{
    Overlay, ShowActivity, ShowAutomations, ShowBrowser, ShowSettings, ShowSkills, ShowTasks,
    ToggleSidebar, Workbench,
};
use crate::layout::{Direction, Id};

/// A square button with an icon.
fn button(id: impl Into<ElementId>, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size_7()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .child(Icon::new(icon).size_4())
}

/// An entry of the rail, filled while what it shows is shown.
fn entry(
    id: &'static str,
    icon: IconName,
    shown: bool,
    action: Box<dyn Action>,
    cx: &App,
) -> Stateful<Div> {
    let filled = cx.theme().sidebar_accent;
    button(id, icon)
        .text_color(cx.theme().muted_foreground)
        .hover(|this| this.bg(filled))
        .when(shown, |this| {
            this.bg(filled)
                .text_color(cx.theme().sidebar_accent_foreground)
        })
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

/// The title bar of the window, where the compositor draws none (GNOME): it moves the window, and has the buttons
/// that close, maximize and minimize it.
pub(super) fn title_bar(decorations: Decorations) -> Option<TitleBar> {
    matches!(decorations, Decorations::Client { .. }).then(|| TitleBar::new().child("orcxide"))
}

impl Workbench {
    /// The icons at the left edge, and the sidebar toggle above them.
    pub(super) fn rail(&self, cx: &Context<Self>) -> Div {
        let shown = |overlay| self.overlay == Some(overlay);
        div()
            .w_10()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_1()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .child(entry(
                "rail-sidebar",
                IconName::PanelLeft,
                false,
                Box::new(ToggleSidebar),
                cx,
            ))
            .child(entry(
                "rail-activity",
                IconName::Bell,
                shown(Overlay::Activity),
                Box::new(ShowActivity),
                cx,
            ))
            .child(entry(
                "rail-tasks",
                IconName::ListTodo,
                shown(Overlay::Tasks),
                Box::new(ShowTasks),
                cx,
            ))
            .child(entry(
                "rail-automations",
                IconName::CalendarClock,
                shown(Overlay::Automations),
                Box::new(ShowAutomations),
                cx,
            ))
            .child(entry(
                "rail-browser",
                IconName::Globe,
                shown(Overlay::Browser),
                Box::new(ShowBrowser),
                cx,
            ))
            .child(entry(
                "rail-skills",
                IconName::Blocks,
                shown(Overlay::Skills),
                Box::new(ShowSkills),
                cx,
            ))
            .child(div().flex_1())
            .child(entry(
                "rail-settings",
                IconName::Settings,
                shown(Overlay::Settings),
                Box::new(ShowSettings),
                cx,
            ))
    }

    /// The rail, the sidebar, and the panes floating as a card on the color of the sidebar.
    pub(super) fn body(&self, shown: Option<AnyElement>, cx: &Context<Self>) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(self.rail(cx))
            .map(|body| {
                let card = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .my_1p5()
                    .mr_1p5()
                    .overflow_hidden()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border);
                // These are pages of their own, without the projects and the tabs.
                if matches!(
                    self.overlay,
                    Some(Overlay::Tasks | Overlay::Automations | Overlay::Skills)
                ) {
                    let page = card.bg(cx.theme().background);
                    return body.child(page.child(self.middle(shown, cx)));
                }
                // The settings are a page of their own, with their sections at the left.
                if self.overlay == Some(Overlay::Settings) {
                    let page = card.bg(cx.theme().background).child(self.middle(shown, cx));
                    return body.child(self.settings_nav(cx)).child(page);
                }
                let panes = card
                    .bg(rgb(crate::terminal_view::scheme(cx).background().to_u32()))
                    .child(self.tab_bar(cx))
                    .child(div().flex_1().min_h_0().child(self.middle(shown, cx)));
                body.children(self.sidebar(cx))
                    .child(panes)
                    .children(self.side_panel(cx))
            })
    }

    /// The line at the foot of the window.
    pub(super) fn status_bar(&self, cx: &Context<Self>) -> Div {
        div()
            .h_6()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .border_t_1()
            .border_color(cx.theme().sidebar_border)
            .child(
                div()
                    .id("status-usage")
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .child(Icon::new(IconName::ChartColumn).size_3())
                    .child(crate::i18n::tr("Usage"))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowActivity), cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    // Only while the machine is kept awake for a working agent.
                    .children(
                        self.awake
                            .is_some()
                            .then(|| Icon::new(IconName::Coffee).size_3()),
                    )
                    .child(
                        div()
                            .id("status-activity")
                            .cursor_pointer()
                            .child(Icon::new(IconName::Activity).size_3())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowActivity), cx);
                            }),
                    )
                    .child(
                        div()
                            .id("status-ports")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .child(Icon::new(IconName::Plug).size_3())
                            .child(self.usage.ports().to_string())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowActivity), cx);
                            }),
                    ),
            )
    }

    /// The line over a pane: what runs in it, and buttons to split it and close it.
    pub(super) fn pane_header(&self, pane: Id, cx: &Context<Self>) -> Div {
        let title = self
            .panes
            .get(&pane)
            .map(|p| p.view.read(cx).title().to_owned())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("Terminal").to_owned());
        let small = |id: (&'static str, u64), icon: IconName| button(id, icon).size_5();
        div()
            .h_6()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::SquareTerminal).size_3())
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(
                small(("split-pane", pane), IconName::Rows2).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(tab) = this.tab_mut() {
                            tab.active = pane;
                        }
                        this.split(Direction::Down, window, cx);
                    },
                )),
            )
            .child(
                small(("close-pane", pane), IconName::X).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_pane(pane, window, cx);
                    },
                )),
            )
    }

    /// The tabs as pills, with the button for a new one.
    pub(super) fn tab_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let current = self.workspace().current;
        let pill = || {
            div()
                .h(px(26.))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .rounded_md()
                .whitespace_nowrap()
        };
        let tabs = self
            .workspace()
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let title = self.tab_title(tab, index, cx);
                let status = tab.status;
                let unread = tab.unread;
                let close = tab.layout.panes();
                pill()
                    .id(("tab", tab.id))
                    .max_w_64()
                    .overflow_hidden()
                    .when(index == current, |this| this.bg(cx.theme().muted))
                    .when(index != current, |this| {
                        this.text_color(cx.theme().muted_foreground)
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.show_tab(index, window, cx)),
                    )
                    .child(status.map_or_else(
                        || Icon::new(IconName::SquareTerminal).size_3p5().flex_none(),
                        |status| crate::look::status_icon(status, cx),
                    ))
                    .child(
                        div()
                            .overflow_hidden()
                            .when(unread, |title| title.font_weight(FontWeight::BOLD))
                            .child(title),
                    )
                    .child(
                        div()
                            .id(("close", tab.id))
                            .flex_none()
                            .cursor_pointer()
                            .child(Icon::new(IconName::X).size_3())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                for pane in &close {
                                    this.close_pane(*pane, window, cx);
                                }
                            })),
                    )
            });
        let asleep = self
            .workspace()
            .asleep
            .iter()
            .enumerate()
            .map(|(index, asleep)| {
                pill()
                    .id(("asleep", index))
                    .opacity(0.4)
                    .child(format!("zz {}", asleep.name))
                    .on_click(cx.listener(move |this, _, window, cx| this.wake(index, window, cx)))
            });
        div()
            .h_9()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(tabs)
            .children(asleep)
            .child(
                button("new-tab", IconName::Plus)
                    .on_click(cx.listener(|this, _, window, cx| this.open_shell_tab(window, cx))),
            )
            .child(div().flex_1())
            .child(
                button("toggle-side", IconName::PanelRight).on_click(cx.listener(
                    |this, _, window, cx| {
                        let side = this.side.unwrap_or(Side::Files);
                        this.toggle_side(side, window, cx);
                    },
                )),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_title_bar_is_drawn_only_where_the_compositor_draws_none() {
        let client = gpui_kit::Decorations::Client {
            tiling: gpui_kit::Tiling::default(),
        };
        assert!(super::title_bar(client).is_some());
        assert!(super::title_bar(gpui_kit::Decorations::Server).is_none());
    }
}
