//! The sidebar at the right: the files and the changes of the workspace, beside its terminals.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Overlay, Workbench};

mod tabs;
pub(super) use tabs::{BESIDE, BarPosition};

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
    /// What the bot whose home is shown is connected to.
    BotConnectors,
    /// The workers of the shown chat.
    Activity,
    /// The worktrees that are nested under the workspace of a plain folder, and their pull requests.
    Attached,
    PrChecks,
}

impl Workbench {
    /// What the right sidebar shows here: the page of a bot is only in its home, the files are elsewhere.
    pub(super) fn shown_side(&self) -> Option<Side> {
        match self.side? {
            Side::BotHome | Side::BotChats | Side::BotConnectors if self.bot_here().is_none() => {
                Some(Side::Files)
            }
            Side::Activity if self.activity_workers().is_empty() => Some(Side::Files),
            Side::Attached | Side::PrChecks if self.folder_here().is_none() => Some(Side::Files),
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
        self.look_at_items();
        let found = match self.shown_side() {
            Some(Side::Files) => self.open_files(window, cx),
            Some(Side::Changes) => {
                self.check_missing_secrets(cx);
                self.open_changes(window, cx)
            }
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
            Some(Side::BotConnectors) => {
                let found = self.open_bot_page(window, cx);
                self.read_bot_google();
                self.read_bot_telegram(cx);
                self.read_bot_lark(cx);
                self.read_bot_composio(cx);
                found
            }
            Some(Side::PrChecks) => {
                self.read_attached_pulls(window, cx);
                true
            }
            // The rows of the Activity page are those of the chat, which is read on its own.
            None | Some(Side::Activity | Side::Attached) => true,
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
        let content = match side {
            Side::Files => self.explorer_view(cx).into_any_element(),
            Side::Changes => self.changes_panel(cx).into_any_element(),
            Side::Checks => self.checks_panel(cx).into_any_element(),
            Side::Sessions => self.past_panel(cx).into_any_element(),
            Side::Ports => self.ports_panel(cx),
            Side::BotHome => self.bot_home_panel(cx).into_any_element(),
            Side::BotChats => self.bot_chats_panel(cx).into_any_element(),
            Side::BotConnectors => self.bot_connectors_panel(cx),
            Side::Activity => self.activity_panel(cx),
            Side::Attached => self.attached_panel(cx),
            Side::PrChecks => self.attached_checks_panel(cx),
        };
        let beside = self.kept.view.side_bar == BarPosition::Side;
        let content = div().flex_1().min_h_0().min_w_0().child(content);
        let width = f32::from(self.kept.view.side_width);
        Some(
            div()
                .w(px(width + if beside { BESIDE } else { 0. }))
                .relative()
                .on_drag_move(cx.listener(Self::drag_side_width))
                .flex_none()
                .min_h_0()
                .flex()
                .text_sm()
                .map(|panel| {
                    if beside {
                        panel.child(content.h_full()).child(self.side_bar(side, cx))
                    } else {
                        panel
                            .flex_col()
                            .child(self.side_bar(side, cx))
                            .child(content)
                    }
                })
                .child(super::view::right_handle(cx))
                .into_any_element(),
        )
    }
}
