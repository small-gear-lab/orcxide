// The wording of the question follows Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/terminal-pane/layout/close/CloseTerminalDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before a terminal is closed with something running in it.

use std::fs;

use gpui_kit::*;
use orcxide_terminal::Running;

use super::confirm::{Choice, Confirmation, Line, listed};
use super::{Tab, Workbench};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::status::FILE_VARIABLE;

/// What closing one pane would stop.
enum Busy {
    Agent(String),
    Program(String),
    Unknown,
}

impl Workbench {
    /// Close the panes, as the user asked for: at once when only idle shells are in them.
    pub(super) fn request_close(
        &mut self,
        panes: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The question about a pinned tab is in place of the one about what runs in it.
        if self.closes_a_pinned_tab(&panes) {
            self.confirm_pinned(window, cx, move |this, window, cx| {
                this.close_panes(&panes, window, cx);
            });
            return;
        }
        self.request_stop(&panes.clone(), window, cx, move |this, window, cx| {
            this.close_panes(&panes, window, cx);
        });
    }

    /// Do `then`, which stops what runs in the panes: at once when only idle shells are in them, else once the user
    /// agreed.
    pub(super) fn request_stop(
        &mut self,
        panes: &[Id],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let busy: Vec<Busy> = panes
            .iter()
            .filter_map(|&pane| self.busy(pane, cx))
            .collect();
        if busy.is_empty() || !self.prefs.confirmations.running {
            then(self, window, cx);
            return;
        }
        let agent = busy.iter().any(|b| matches!(b, Busy::Agent(_)));
        let mut label = "Stop and close";
        let mut lines = Vec::new();
        let title = if let [Busy::Agent(name)] = busy.as_slice() {
            label = "Stop";
            trf("Stop {}?", &[name])
        } else {
            let names: Vec<String> = busy
                .iter()
                .filter_map(|busy| match busy {
                    Busy::Agent(name) => Some(trf("{} (agent)", &[name])),
                    Busy::Program(name) => Some(name.clone()),
                    Busy::Unknown => None,
                })
                .collect();
            lines = listed("Running programs that will be stopped: {}", &names);
            if names.len() < busy.len() {
                lines.push(Line::Warning(
                    tr("What runs in a terminal cannot be told.").to_owned(),
                ));
            }
            if agent {
                tr("Stop the running agents?").to_owned()
            } else {
                tr("Stop the running command?").to_owned()
            }
        };
        let stop = Choice::new("stop", label, true, then);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![stop], ticket, cx)
            .skippable("confirmations.running");
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The agents and programs that closing the panes would stop, by name.
    pub(super) fn running_in(&self, panes: &[Id], cx: &App) -> Vec<String> {
        panes
            .iter()
            .filter_map(|&pane| self.busy(pane, cx))
            .map(|busy| match busy {
                Busy::Agent(name) => trf("{} (agent)", &[&name]),
                Busy::Program(name) => name,
                Busy::Unknown => tr("What runs in a terminal cannot be told.").to_owned(),
            })
            .collect()
    }

    pub(super) fn close_panes(
        &mut self,
        panes: &[Id],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // With the last terminals the window would go, and what is not saved with it.
        let last = self
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .flat_map(|tab| tab.layout.panes())
            .all(|pane| panes.contains(&pane));
        if last && !self.unsaved_files(cx).is_empty() {
            self.ask_unsaved(panes.to_vec(), window, cx);
            return;
        }
        self.note_closed(panes, cx);
        self.end_sessions(self.sessions_in(panes));
        for &pane in panes {
            self.hand_over_closed(pane);
            self.close_pane(pane, window, cx);
        }
    }

    fn busy(&self, pane: Id, cx: &App) -> Option<Busy> {
        // What waits for Return in the place of a stopped agent is nothing to lose.
        if self.rests(pane) {
            return None;
        }
        let view = self.panes.get(&pane)?.view.read(cx);
        let program = match view.running() {
            Running::Nothing => return None,
            Running::Unknown => None,
            Running::Program(name) => Some(name),
        };
        let agent = self
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .find(|tab| tab.layout.panes().contains(&pane))
            .and_then(|tab| agent_in(tab, view.process()?));
        Some(match (agent, program) {
            (Some(agent), _) => Busy::Agent(agent),
            (None, Some(program)) => Busy::Program(program),
            (None, None) => Busy::Unknown,
        })
    }
}

/// The name of the agent of a tab, when the terminal of `process` is the one it was started in and it has not ended.
fn agent_in(tab: &Tab, process: u32) -> Option<String> {
    let file = tab.status_file.as_deref()?;
    if fs::read_to_string(file).is_ok_and(|told| told.starts_with("exited")) {
        return None;
    }
    // Only the pane that was started for the agent has the variable that names its file.
    let environment = fs::read(format!("/proc/{process}/environ")).ok()?;
    let variable = format!("{FILE_VARIABLE}={}", file.display());
    environment
        .split(|&b| b == 0)
        .any(|entry| entry == variable.as_bytes())
        .then(|| tab.name.clone())
        .flatten()
}
