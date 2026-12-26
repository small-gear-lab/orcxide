// The entries of the menu of an agent row, their order and their words follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/AgentRowMenuItems.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuPopup.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu of a right click on the row of an agent in the sidebar: what can be done with the agent, and the menu of
//! its workspace one step further.

use std::path::{Path, PathBuf};

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;

use super::sidebar_menu::entry;
use super::{Id, Workbench};
use crate::i18n::tr;
use crate::status::Status;

/// What a row stands for.
#[derive(Clone, Copy)]
pub(super) enum AgentRow {
    /// The agent of a tab.
    Tab(Id),
    /// A subagent, which works in the terminal of the tab.
    Subagent(Id),
    /// A worker with a terminal of its own, which runs in `session`.
    Worker(orcxide_protocol::SessionId),
}

impl Workbench {
    pub(super) fn agent_menu(
        workbench: &WeakEntity<Self>,
        path: &Path,
        row: AgentRow,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let at = path.to_owned();
        let mut menu = menu.item(entry(workbench, "Open", move |this, window, cx| {
            this.open_agent(&at, row, window, cx);
        }));
        match row {
            AgentRow::Tab(tab) => {
                let (unread, markable, pane) = this.read(cx).agent_of_tab(tab);
                if markable {
                    let said = if unread { "Mark Read" } else { "Mark Unread" };
                    menu = menu.item(entry(workbench, said, move |this, _, cx| {
                        this.mark(tab, !unread, cx);
                    }));
                }
                if let Some(pane) = pane {
                    menu = menu.item(entry(workbench, "Copy ID", move |this, _, cx| {
                        this.copy_terminal_id(pane, cx);
                    }));
                }
                menu = menu.item(entry(workbench, "Dismiss agent", move |this, _, cx| {
                    this.sidebar.dismissed.insert(tab);
                    cx.notify();
                }));
            }
            AgentRow::Worker(session) => {
                menu = menu.item(entry(workbench, "Copy ID", move |this, _, cx| {
                    this.copy_session_id(Some(session), cx);
                }));
            }
            AgentRow::Subagent(_) => {}
        }
        let (workbench, path) = (workbench.clone(), PathBuf::from(path));
        menu.separator()
            .submenu(tr("Workspace"), window, cx, move |menu, window, cx| {
                // What removes the workspace is not offered from the row of an agent.
                Self::workspace_menu(&workbench, &path, false, menu, window, cx)
            })
    }

    /// Whether the agent of the tab is unread, whether it can be marked, and the pane its terminal is in.
    fn agent_of_tab(&self, id: Id) -> (bool, bool, Option<Id>) {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.into_iter().find(|tab| tab.id == id);
        tab.map_or((false, false, None), |tab| {
            // Only a turn that is over, or that asks something, has something to read.
            let markable = tab
                .status
                .is_some_and(|s| !matches!(s, Status::Working | Status::Running));
            (tab.unread, markable, Some(tab.active))
        })
    }

    fn open_agent(
        &mut self,
        path: &Path,
        row: AgentRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match row {
            AgentRow::Tab(tab) | AgentRow::Subagent(tab) => {
                self.go_to_parent(path, tab, window, cx);
            }
            AgentRow::Worker(session) => self.show_worker(session, window, cx),
        }
    }
}
