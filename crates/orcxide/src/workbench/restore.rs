//! Bringing back the window the daemon remembers.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use gpui_kit::{Context, Window};
use orcxide_terminal::SpawnOptions;

use super::{Tab, Workbench};
use crate::backend::Missing;
use crate::layout::Id;
use crate::saved::{Saved, SavedTab};
use crate::status::Status;

/// What came back of a remembered tab.
#[derive(Default)]
struct Panes {
    /// The pane of each remembered session.
    shown: HashMap<Id, Id>,
    /// The sessions that run a new program, as theirs was lost.
    anew: HashSet<Id>,
    /// What was started again in the pane of the program the tab was opened for.
    again: Option<Again>,
}

struct Again {
    agent: Option<String>,
    status_file: Option<std::path::PathBuf>,
}

/// The session in which the program the tab was opened for ran.
fn opened_for(saved: &SavedTab) -> Option<Id> {
    let file = saved.status_file.as_ref()?;
    if saved.pane_status.is_empty() {
        return Some(saved.active);
    }
    let mut files = saved.pane_status.iter();
    files.find_map(|(session, other)| (other == file).then_some(*session))
}

impl Workbench {
    /// Attach to the sessions of a remembered window that still live, and start anew what was lost with the daemon.
    pub(super) fn restore(&mut self, saved: &Saved, window: &mut Window, cx: &mut Context<Self>) {
        for (number, workspace) in saved.workspaces.iter().enumerate() {
            let at = self.workspace_of(workspace.path.clone());
            self.workspaces[at].asleep.clone_from(&workspace.asleep);
            self.workspaces[at].used = workspace.used;
            self.workspaces[at].stirred = workspace.stirred;
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let path = workspace.path.as_deref();
                let Some(tab) = self.restore_tab(tab, path, window, cx) else {
                    continue;
                };
                if index <= workspace.current {
                    self.workspaces[at].current = self.workspaces[at].tabs.len();
                }
                self.workspaces[at].tabs.push(tab);
            }
            if number == saved.active && !self.workspaces[at].tabs.is_empty() {
                self.active = at;
            }
        }
        // The one that was shown may be gone: show another that lives.
        if self.workspace().tabs.is_empty()
            && let Some(index) = self.workspaces.iter().position(|w| !w.tabs.is_empty())
        {
            self.active = index;
        }
        if self.tab().is_some() {
            self.focus_active(window, cx);
        }
    }

    fn restore_tab(
        &mut self,
        saved: &SavedTab,
        workspace: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Tab> {
        let mut panes = Panes::default();
        let first = opened_for(saved);
        for session in saved.layout.panes() {
            match self.backend.attach(session) {
                Ok(opened) => {
                    let pane = self.add_pane(Ok(opened), Some(session), window, cx);
                    panes.shown.insert(session, pane);
                }
                Err(Missing::Lost) => {
                    let tab = (first == Some(session)).then_some(saved);
                    self.start_anew(session, tab, workspace, &mut panes, window, cx);
                }
                Err(Missing::Gone) => {}
            }
        }
        let layout = saved.layout.renumbered(
            &mut |session| panes.shown.get(&session).copied(),
            &mut || self.next_id(),
        )?;
        let mut attached = panes.shown.clone();
        attached.retain(|session, _| !panes.anew.contains(session));
        let reported = self.restore_reports(saved, &attached, cx);
        let active = panes
            .shown
            .get(&saved.active)
            .copied()
            .unwrap_or_else(|| layout.panes()[0]);
        // The program the tab was opened for went with its pane: the tab is no longer named after it.
        let replaced = first.is_some_and(|first| panes.anew.contains(&first));
        let (name, status_file, agent, host) = match panes.again {
            Some(again) => (
                saved.title.clone(),
                again.status_file,
                again.agent,
                saved.host.clone(),
            ),
            None if replaced => (None, None, None, None),
            None => (
                saved.title.clone(),
                saved.status_file.clone(),
                reported,
                saved.host.clone(),
            ),
        };
        Some(Tab {
            id: self.next_id(),
            name,
            custom_title: saved.custom_title.clone(),
            host,
            status: status_file.as_deref().and_then(Status::read),
            status_file,
            unread: false,
            called: None,
            agent,
            idle_since: None,
            layout,
            active,
            zoomed: saved.zoomed,
        })
    }

    /// Start a program in the place of the lost `session`. `tab` is given for the pane of the program it was opened
    /// for.
    fn start_anew(
        &mut self,
        session: Id,
        tab: Option<&SavedTab>,
        workspace: Option<&Path>,
        panes: &mut Panes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What the lost program said is about nothing now.
        let said = tab.iter().flat_map(|tab| &tab.status_file);
        for file in said {
            let _ = fs::remove_file(file);
        }
        // A terminal of an SSH host is opened on the host again, or not at all: it must not turn into one of here.
        let remote = tab.and_then(|tab| Some((tab.host.as_ref()?, tab.title.as_ref()?)));
        let launch = match remote {
            Some((host, name)) => {
                let mut offered = self.chores().into_iter();
                let Some(launch) =
                    offered.find(|l| l.host.as_ref() == Some(host) && &l.name == name)
                else {
                    return;
                };
                Some(launch)
            }
            None => None,
        };
        let directory = workspace.filter(|d| d.is_dir()).map(Path::to_path_buf);
        let (mut options, status_file) = if let Some(launch) = &launch {
            self.launch_options(launch, directory)
        } else {
            let shell = SpawnOptions {
                command: self.shell.clone(),
                working_directory: directory,
                environment: Vec::new(),
            };
            (shell, None)
        };
        let reports_in = self.report_from(&mut options);
        let (opened, number) = self.backend.restore(options, session);
        let pane = self.add_pane(opened, number, window, cx);
        if let Some(added) = self.panes.get_mut(&pane) {
            added.status_file = reports_in;
        }
        panes.shown.insert(session, pane);
        panes.anew.insert(session);
        if let Some(launch) = launch {
            panes.again = Some(Again {
                agent: launch.key,
                status_file,
            });
        }
    }
}
