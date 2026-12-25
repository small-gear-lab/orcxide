//! The panes of the teammates of an agent, which `orcxide claude-teams` asks the window to show.

use gpui_kit::*;

use super::Workbench;
use crate::layout::Direction;

impl Workbench {
    /// The workspace, the tab and the pane of a session.
    fn pane_of_session(&self, session: u64) -> Option<(usize, usize, u64)> {
        let shown = |pane: &u64| {
            let of = self.panes.get(pane).and_then(|pane| pane.session);
            of == Some(session)
        };
        self.workspaces
            .iter()
            .enumerate()
            .find_map(|(at, workspace)| {
                workspace.tabs.iter().enumerate().find_map(|(index, tab)| {
                    let pane = tab.layout.panes().into_iter().find(shown)?;
                    Some((at, index, pane))
                })
            })
    }

    /// Show a terminal of the daemon beside the pane of `beside`, wherever that is; what has the keys keeps them.
    pub(super) fn show_beside(
        &mut self,
        beside: u64,
        below: bool,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((at, index, pane)) = self.pane_of_session(beside) else {
            return;
        };
        if self.pane_of_session(session).is_some() {
            return;
        }
        let Ok(opened) = self.backend.attach(session) else {
            return;
        };
        let added = self.add_pane(Ok(opened), Some(session), window, cx);
        let split = self.next_id();
        let direction = if below {
            Direction::Down
        } else {
            Direction::Right
        };
        let tab = &mut self.workspaces[at].tabs[index];
        tab.layout.split(pane, direction, added, split);
        tab.zoomed = false;
        cx.notify();
    }

    /// Make the pane of a session the one of its tab that has the keys.
    pub(super) fn go_to_session(
        &mut self,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((at, index, pane)) = self.pane_of_session(session) else {
            return;
        };
        self.workspaces[at].tabs[index].active = pane;
        if at == self.active && index == self.workspaces[at].current {
            self.focus_active(window, cx);
        }
        cx.notify();
    }
}
