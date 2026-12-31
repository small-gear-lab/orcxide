// The rows under an agent follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/sidebar/workspace-card/activity/worktree-subagent-child-rows.ts
//   src/renderer/src/components/dashboard/rows/agent-row-lineage.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The subagents of an agent and the workers it started, under its row in the list of workspaces.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::*;
use orcxide_protocol::SessionId;

use super::agent_menu::AgentRow;
use super::{Tab, Workbench};
use crate::backend::Backend;
use crate::cli::Started;
use crate::i18n::tr;
use crate::layout::{Id, Node};
use crate::status::Status;

/// A terminal that a worker runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Terminal {
    session: SessionId,
    agent: String,
    /// The workspace it works in.
    directory: PathBuf,
    /// Where its agent says how it is.
    status_file: Option<PathBuf>,
}

/// One row under an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Child {
    title: String,
    pub(super) status: Status,
    /// That of a worker; a subagent runs in the terminal of its agent.
    pub(super) terminal: Option<Terminal>,
}

impl Child {
    pub(super) fn title(&self) -> &str {
        &self.title
    }

    fn of(worker: &Started) -> Self {
        Self {
            title: format!("{}: {}", worker.agent, worker.title),
            status: worker.status,
            terminal: worker.terminal.map(|session| Terminal {
                session,
                agent: worker.agent.clone(),
                directory: PathBuf::from(&worker.directory),
                status_file: worker.status_file.clone(),
            }),
        }
    }
}

/// Whether a worker among `children` asks something or waits to be allowed. The thread of its coordinator then needs
/// the user, as in Orca (`src/renderer/src/components/sidebar/threads/unified/worker-attention.ts`, commit e00f8a7b6,
/// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`).
pub(super) fn worker_waits(children: &[Child]) -> bool {
    children
        .iter()
        .any(|child| child.terminal.is_some() && child.status == Status::Waiting)
}

/// The workers started by the terminals of `roots`, those of their own workers among them: the list goes one level
/// deep, as Orca's does.
pub(super) fn descendants<'a>(roots: &[SessionId], workers: &'a [Started]) -> Vec<&'a Started> {
    let mut seen: HashSet<SessionId> = roots.iter().copied().collect();
    let mut waiting: VecDeque<SessionId> = roots.iter().copied().collect();
    let mut found = Vec::new();
    while let Some(parent) = waiting.pop_front() {
        for worker in workers.iter().filter(|w| w.creator == parent) {
            // A terminal that was used again is listed once, with what it does now.
            if let Some(session) = worker.terminal
                && !seen.insert(session)
            {
                continue;
            }
            found.push(worker);
            waiting.extend(worker.terminal);
        }
    }
    found
}

impl Workbench {
    fn sessions_of(&self, tab: &Tab) -> Vec<SessionId> {
        let panes = tab.layout.panes();
        let of = panes
            .iter()
            .filter_map(|pane| self.panes.get(pane)?.session);
        of.collect()
    }

    /// The subagents that the hooks of the agents of this tab told of.
    fn subagents_of(&self, tab: &Tab) -> Vec<Child> {
        let panes = tab.layout.panes();
        let files: HashSet<&PathBuf> = panes
            .iter()
            .filter_map(|pane| self.panes.get(pane)?.status_file.as_ref())
            .chain(tab.status_file.as_ref())
            .collect();
        files
            .into_iter()
            .flat_map(|file| crate::subagents::running(file))
            .map(|one| Child {
                title: one.name(),
                status: Status::Working,
                terminal: None,
            })
            .collect()
    }

    pub(super) fn workers(&self) -> Vec<Started> {
        match (&self.backend, &self.bots.automations) {
            (Backend::Daemon(client), Some(store)) => crate::cli::started(store, &client.since),
            _ => Vec::new(),
        }
    }

    /// The terminals of the workers that still work: they are not left over, though no tab shows them.
    pub(super) fn working_sessions(&self) -> HashSet<SessionId> {
        let working = self.workers().into_iter();
        working
            .filter(|w| matches!(w.status, Status::Working | Status::Waiting))
            .filter_map(|w| w.terminal)
            .collect()
    }

    /// Read again which subagents and workers each agent has.
    pub(super) fn read_children(&mut self, cx: &mut Context<Self>) {
        let workers = self.workers();
        let mut children = BTreeMap::new();
        for tab in self.workspaces.iter().flat_map(|w| &w.tabs) {
            let mut of = self.subagents_of(tab);
            let under = descendants(&self.sessions_of(tab), &workers);
            of.extend(under.into_iter().map(Child::of));
            if !of.is_empty() {
                children.insert(tab.id, of);
            }
        }
        // The last one that a terminal was given is what it does now.
        let tasks: BTreeMap<u64, String> = workers
            .iter()
            .filter_map(|worker| Some((worker.terminal?, worker.title.clone())))
            .filter(|(_, title)| !title.is_empty())
            .collect();
        if self.sidebar.children != children || self.sidebar.tasks != tasks {
            self.sidebar.tasks = tasks;
            self.sidebar.children = children;
            cx.notify();
        }
    }

    /// The terminals of the workers that are listed under their agent.
    pub(super) fn worker_sessions(&self) -> HashSet<SessionId> {
        let all = self.sidebar.children.values().flatten();
        all.filter_map(|child| Some(child.terminal.as_ref()?.session))
            .collect()
    }

    /// Whether a tab shows only a worker, which has its row under another.
    pub(super) fn is_worker(&self, tab: &Tab, workers: &HashSet<SessionId>) -> bool {
        let sessions = self.sessions_of(tab);
        !sessions.is_empty() && sessions.iter().all(|session| workers.contains(session))
    }

    /// The rows under the agent of `tab`, which is in the workspace `path`.
    pub(super) fn child_lines(
        &self,
        tab: &Tab,
        row: usize,
        path: &Path,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let children = self.sidebar.children.get(&tab.id);
        let parent = tab.id;
        children
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(at, child)| {
                let terminal = child.terminal.clone();
                let path = path.to_owned();
                let stands_for = terminal
                    .as_ref()
                    .map_or(AgentRow::Subagent(parent), |t| AgentRow::Worker(t.session));
                let (workbench, at_path) = (cx.weak_entity(), path.clone());
                div()
                    .id(("card-child", row * 100 + at))
                    .debug_selector(move || format!("card-child-{row}-{at}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .ml_2()
                    .pl_2()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .cursor_pointer()
                    .child(crate::look::status_mark(child.status, cx))
                    .child(div().min_w_0().truncate().child(child.title.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match &terminal {
                            Some(terminal) => this.go_to_worker(terminal, window, cx),
                            None => this.go_to_parent(&path, parent, window, cx),
                        }
                    }))
                    .context_menu(move |menu, window, cx| {
                        let row = stands_for;
                        Self::agent_menu(&workbench, &at_path, row, menu, window, cx)
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// A subagent has no terminal of its own: show that of its agent.
    pub(super) fn go_to_parent(
        &mut self,
        path: &Path,
        tab: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_workspace(Some(path.to_owned()), window, cx);
        let at = self.workspace().tabs.iter().position(|t| t.id == tab);
        if let Some(index) = at {
            self.show_tab(index, window, cx);
        }
    }

    /// Show the terminal of the worker that runs in `session`.
    pub(super) fn show_worker(
        &mut self,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workers = self.workers();
        let found = workers.iter().find(|w| w.terminal == Some(session));
        if let Some(terminal) = found.and_then(|w| Child::of(w).terminal) {
            self.go_to_worker(&terminal, window, cx);
        }
    }

    /// The workers that wait, of the agent whose tab holds `pane`: their names and terminals.
    pub(super) fn waiting_workers(&self, pane: Id) -> Vec<(String, Terminal)> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.into_iter().find(|t| t.layout.panes().contains(&pane));
        tab.and_then(|tab| self.sidebar.children.get(&tab.id))
            .into_iter()
            .flatten()
            .filter(|child| child.status == Status::Waiting)
            .filter_map(|child| Some((child.title.clone(), child.terminal.clone()?)))
            .collect()
    }

    /// Show the terminal of a worker, in a new tab when no tab has it.
    pub(super) fn go_to_worker(
        &mut self,
        wanted: &Terminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let held = self
            .panes
            .iter()
            .find(|(_, pane)| pane.session == Some(wanted.session))
            .map(|(&id, _)| id);
        if let Some(pane) = held {
            let found = self.workspaces.iter().find_map(|w| {
                let index = w
                    .tabs
                    .iter()
                    .position(|t| t.layout.panes().contains(&pane))?;
                Some((w.path.clone(), index))
            });
            if let Some((path, index)) = found {
                self.show_workspace(path, window, cx);
                self.show_tab(index, window, cx);
            }
            return;
        }
        let Ok(opened) = self.backend.attach(wanted.session) else {
            self.sidebar
                .report(tr("the terminal of this worker is closed").to_owned());
            cx.notify();
            return;
        };
        self.show_workspace(Some(wanted.directory.clone()), window, cx);
        let pane = self.add_pane(Ok(opened), Some(wanted.session), window, cx);
        if let Some(added) = self.panes.get_mut(&pane) {
            added.status_file.clone_from(&wanted.status_file);
        }
        let id = self.next_id();
        let workspace = self.workspace_mut();
        workspace.tabs.push(Tab {
            id,
            status_file: wanted.status_file.clone(),
            status: None,
            unread: false,
            agent: Some(wanted.agent.clone()),
            idle_since: None,
            resting: None,
            to_resume: false,
            name: None,
            custom_title: None,
            chat_name: None,
            host: None,
            layout: Node::Pane(pane),
            active: pane,
            zoomed: false,
            pinned: false,
            color: None,
            cleared: None,
        });
        let index = workspace.tabs.len() - 1;
        self.show_tab(index, window, cx);
        // Where agents open as chats, so does a worker.
        self.open_as_chat(window, cx);
    }
}

#[cfg(test)]
mod waiting {
    use std::path::PathBuf;

    use super::{Child, Terminal, worker_waits};
    use crate::status::Status;

    #[test]
    fn a_worker_that_waits_is_told_on_its_coordinator() {
        let child = |status, worker: bool| Child {
            title: String::new(),
            status,
            terminal: worker.then(|| Terminal {
                session: 1,
                agent: "claude".to_owned(),
                directory: PathBuf::new(),
                status_file: None,
            }),
        };
        assert!(worker_waits(&[
            child(Status::Working, true),
            child(Status::Waiting, true)
        ]));
        assert!(!worker_waits(&[child(Status::Working, true)]));
        // A subagent asks in the terminal of its agent, which says so itself.
        assert!(!worker_waits(&[child(Status::Waiting, false)]));
    }
}
