//! The sidebar at the right: the files and the changes of the workspace, beside its terminals.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Overlay, Workbench};
use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Files,
    Changes,
    /// The pull request of the branch.
    Checks,
    Sessions,
    Ports,
    /// The page of the bot whose home is shown, and its chats.
    BotHome,
    BotChats,
}

impl Workbench {
    /// What the right sidebar shows here: the page of a bot is only in its home, the files are elsewhere.
    pub(super) fn shown_side(&self) -> Option<Side> {
        match self.side? {
            Side::BotHome | Side::BotChats if self.bot_here().is_none() => Some(Side::Files),
            side => Some(side),
        }
    }

    /// Show this in the right sidebar, or put the sidebar away when it shows it already.
    pub(super) fn toggle_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.cleanup = None;
        let beside = |o| matches!(o, Overlay::Diff | Overlay::Graph | Overlay::Chat);
        if self.shown_side() == Some(side) && self.overlay.is_none_or(beside) {
            self.side = None;
            self.keep_side_closed(true, cx);
        } else {
            self.side = Some(side);
            self.keep_side_closed(false, cx);
            self.refresh_side(window, cx);
        }
        // What was in the middle makes room for the terminals; the chat stays, to have files dropped onto it.
        // Beside other groups, what is in front is in nobody's way.
        let beside = self.workspace().groups.is_split() && !self.covers();
        if self.overlay != Some(Overlay::Chat) && !beside {
            self.overlay = None;
        }
        self.focus_active(window, cx);
    }

    /// Read what the sidebar shows for the workspace that is shown now.
    pub(super) fn refresh_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It comes back where there was nothing for it to show.
        if self.side.is_none() && self.wants_side() {
            self.side = Some(self.sidebar.side_was.unwrap_or(Side::Files));
        }
        let found = match self.shown_side() {
            Some(Side::Files) => self.open_files(window, cx),
            Some(Side::Changes) => self.open_changes(window, cx),
            Some(Side::Checks) => self.open_checks(window, cx),
            Some(Side::Sessions) => {
                self.open_past(window, cx);
                true
            }
            Some(Side::Ports) => {
                Self::scan_ports_now(window, cx);
                self.detect_ports(false, window, cx);
                true
            }
            Some(Side::BotHome | Side::BotChats) => self.open_bot_page(window, cx),
            None => true,
        };
        if !found {
            self.side = None;
        }
    }

    /// The ports of the SSH host that is worked on, or of this machine.
    fn ports_panel(&self, cx: &Context<Self>) -> AnyElement {
        let rows = self
            .ssh_host_here()
            .map_or_else(|| self.port_lists(cx), |host| self.ssh_ports(&host, cx));
        div()
            .id("ports-panel")
            .debug_selector(|| "ports-panel".to_owned())
            .size_full()
            .p_1()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    pub(super) fn side_panel(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let side = self.shown_side()?;
        let bot = self.bot_here().is_some();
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
                    if this.shown_side() != Some(wanted) {
                        this.toggle_side(wanted, window, cx);
                    }
                }))
        };
        let content = match side {
            Side::Files => self.explorer_view(cx).into_any_element(),
            Side::Changes => self.changes_panel(cx).into_any_element(),
            Side::Checks => self.checks_panel(cx).into_any_element(),
            Side::Sessions => self.past_panel(cx).into_any_element(),
            Side::Ports => self.ports_panel(cx),
            Side::BotHome => self.bot_home_panel(cx).into_any_element(),
            Side::BotChats => self.bot_chats_panel(cx).into_any_element(),
        };
        let named = |id: &'static str, icon, wanted, name: &'static str| {
            tab(id, icon, wanted)
                .debug_selector(move || id.to_owned())
                .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
        };
        let pages = bot.then(|| {
            [
                named("side-home", IconName::House, Side::BotHome, "Home"),
                named(
                    "side-chats",
                    IconName::MessagesSquare,
                    Side::BotChats,
                    "Chats",
                ),
            ]
        });
        Some(
            div()
                .w(px(f32::from(self.kept.view.side_width)))
                .relative()
                .on_drag_move(cx.listener(Self::drag_side_width))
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
                        .children(pages.into_iter().flatten())
                        .child(tab("side-changes", IconName::GitBranch, Side::Changes))
                        .child(named(
                            "side-checks",
                            IconName::ListChecks,
                            Side::Checks,
                            "Checks",
                        ))
                        .child(named("side-ports", IconName::Plug, Side::Ports, "Ports"))
                        .child(
                            tab("side-sessions", IconName::RotateCcwClock, Side::Sessions)
                                .debug_selector(|| "side-sessions".to_owned())
                                .tooltip(|window, cx| {
                                    Tooltip::new(tr("Session history")).build(window, cx)
                                }),
                        ),
                )
                .child(div().flex_1().min_h_0().child(content))
                .child(super::view::right_handle(cx))
                .into_any_element(),
        )
    }
}
