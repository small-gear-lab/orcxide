//! The panes of the teammates of an agent, which `orcxide claude-teams` asks the window to show.

use std::path::PathBuf;

use gpui_kit::*;

use super::Workbench;
use crate::backend::Backend;
use crate::layout::Direction;

impl Workbench {
    /// The workspace, the tab and the pane of a session.
    pub(super) fn pane_of_session(&self, session: u64) -> Option<(usize, usize, u64)> {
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

    /// What the terminal of `session` is called: its tab, or its handle when no tab has it.
    pub(super) fn name_of_session(&self, session: u64, cx: &App) -> String {
        let tab = self.pane_of_session(session).map(|(at, index, _)| {
            let tab = &self.workspaces[at].tabs[index];
            self.tab_title(tab, index, cx)
        });
        tab.unwrap_or_else(|| format!("term_{session}"))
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
        self.move_split(added, direction, false, 1.0, cx);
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

    /// Bring the tab and pane of a session to the front, in whichever workspace they are.
    pub(super) fn show_session(
        &mut self,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((at, index, pane)) = self.pane_of_session(session) else {
            return;
        };
        let path = self.workspaces[at].path.clone();
        self.show_workspace(path, window, cx);
        self.show_tab(index, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.active = pane;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Show the terminal that `handle`, `term_…`, names. Nothing happens when no tab has it, as in Orca.
    pub(super) fn open_terminal_of(
        &mut self,
        handle: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let number = handle.strip_prefix("term_").and_then(|n| n.parse().ok());
        if let Some(session) = number {
            self.show_session(session, window, cx);
        }
    }

    /// Show the terminal that the orchestration task `id` was dispatched to last. A task keeps its ID when it is
    /// dispatched again.
    pub(super) fn open_task_terminal(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Terminals are numbered anew by every daemon.
        let Backend::Daemon(client) = &self.backend else {
            return;
        };
        let store = self.bots.automations.as_ref();
        let handle = store.and_then(|store| crate::cli::assignee_of(store, &client.since, id));
        if let Some(handle) = handle {
            self.open_terminal_of(&handle, window, cx);
        }
    }

    /// Give the pane of a session a title; an empty one takes it away.
    pub(super) fn name_pane_of(&mut self, session: u64, title: &str) {
        if let Some((_, _, pane)) = self.pane_of_session(session)
            && let Some(pane) = self.panes.get_mut(&pane)
        {
            let title = title.trim();
            pane.title = (!title.is_empty()).then(|| title.to_owned());
        }
    }

    /// Give the tab of a session a title; an empty one gives back the title it has of itself.
    /// Give a terminal of the daemon that no window has a tab, as `orcxide terminal create` asks. Without `focus`
    /// what is looked at stays.
    pub(super) fn tab_asked(
        &mut self,
        session: u64,
        workspace: Option<PathBuf>,
        title: Option<String>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_of_session(session).is_none() {
            let Ok(opened) = self.backend.attach(session) else {
                return;
            };
            let pane = self.add_pane(Ok(opened), Some(session), window, cx);
            let at = match workspace {
                Some(path) => self.workspace_of(Some(path)),
                None => self.active,
            };
            let tab = self.tab_of_pane(pane);
            self.workspaces[at].stirred = Some(super::now());
            self.workspaces[at].tabs.push(tab);
        }
        if let Some(title) = title {
            self.name_session(session, &title);
        }
        if focus {
            self.show_session(session, window, cx);
            window.activate_window();
        }
        self.remember();
    }

    pub(super) fn name_session(&mut self, session: u64, title: &str) {
        if let Some((at, index, _)) = self.pane_of_session(session) {
            let title = title.trim();
            self.workspaces[at].tabs[index].custom_title =
                (!title.is_empty()).then(|| title.to_owned());
        }
    }
}
