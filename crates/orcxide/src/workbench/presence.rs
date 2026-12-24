//! What each pane says of the agent in it: one that was started from the list, or one that was typed into its shell.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use gpui_kit::App;
use orcxide_core::{AGENTS, agent_of};
use orcxide_terminal::SpawnOptions;

use super::{Pane, Tab, Workbench};
use crate::layout::Id;
use crate::saved::SavedTab;
use crate::status::{AGENT_VARIABLE, FILE_VARIABLE, Status, refused};

/// The name of an agent of the catalog.
pub(super) fn name_of(id: &str) -> &'static str {
    AGENTS
        .iter()
        .find(|agent| agent.id == id)
        .map_or("", |agent| agent.name)
}

/// The agent that is in front in a pane.
fn in_front(pane: &Pane, cx: &App) -> Option<&'static str> {
    let words = pane.view.read(cx).foreground()?;
    agent_of(&words.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Whether the pane is the one that was started for the agent of the tab.
fn launched(tab: &Tab, file: &Path) -> bool {
    tab.agent.is_some() && tab.status_file.as_deref() == Some(file)
}

/// See which agent was typed into the shell of a pane, or has left it.
pub(super) fn look(pane: &mut Pane, tab: &mut Tab, cx: &App) {
    let Some(file) = &pane.status_file else {
        return;
    };
    let ended = fs::read_to_string(file).is_ok_and(|told| told.starts_with("exited"));
    let started = launched(tab, file);
    // An agent that was started from the list says itself what it does, until it ends.
    if started && !ended && pane.recognised.is_none() {
        return;
    }
    let found = in_front(pane, cx);
    match (pane.recognised, found) {
        (before, Some(_)) => {
            if started {
                // The pane is a shell like the others now.
                tab.agent = None;
                tab.name = None;
            }
            if before != found && (ended || !file.exists()) {
                let _ = fs::write(file, "running");
            }
        }
        (Some(_), None) => {
            let _ = fs::remove_file(file);
        }
        (None, None) => {}
    }
    pane.recognised = found;
}

/// Read what the agent of a pane says, `seen` when the user looks at its tab.
pub(super) fn settle(pane: &mut Pane, launched: Option<&str>, seen: bool) {
    let Some(file) = &pane.status_file else {
        return;
    };
    let mut found = Status::read(file);
    // Codex does not say when it starts again: what was seen done is only running, so that the next end of a turn
    // is news.
    let agent = pane.recognised.or(launched);
    let codex = agent.and_then(|a| a.split(':').next()) == Some("codex");
    if codex
        && seen
        && found == Some(Status::Done)
        && fs::read_to_string(file).is_ok_and(|told| told.trim() == "done")
        && fs::write(file, "running").is_ok()
    {
        found = Some(Status::Running);
    }
    if found == Some(Status::Waiting) && refused(file) && fs::write(file, "done").is_ok() {
        found = Some(Status::Done);
    }
    pane.status = found;
}

impl Workbench {
    /// Give a new terminal a file to report in, so that an agent typed into it can. Gives the file.
    pub(super) fn report_from(&mut self, options: &mut SpawnOptions) -> Option<std::path::PathBuf> {
        let named = options
            .environment
            .iter()
            .find(|(name, _)| name == FILE_VARIABLE)
            .map(|(_, file)| file.into());
        let file = if let Some(file) = named {
            file
        } else {
            let file = self.status_path()?;
            let value = file.to_string_lossy().into_owned();
            options.environment.push((FILE_VARIABLE.to_owned(), value));
            file
        };
        let set = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        options.environment.extend([
            set("ORCXIDE_CLI", &self.hook_program),
            // What the terminal that orcxide was started from says of its own agent is not about this one.
            set(AGENT_VARIABLE, ""),
            set(crate::agent_hooks::GIVEN_VARIABLE, ""),
        ]);
        options
            .environment
            .extend_from_slice(crate::agent_hooks::environment());
        Some(file)
    }

    /// Give the panes of a tab that is brought back the files they report in.
    pub(super) fn restore_reports(&mut self, saved: &SavedTab, panes: &HashMap<Id, Id>, cx: &App) {
        let mut files = saved.pane_status.clone();
        // A window from before each pane had a file saved that of the agent only.
        if let Some(file) = &saved.status_file
            && !files.iter().any(|(_, known)| known == file)
        {
            files.push((saved.active, file.clone()));
        }
        for (session, file) in files {
            let Some(pane) = panes.get(&session).and_then(|id| self.panes.get_mut(id)) else {
                continue;
            };
            let started = saved.agent.is_some() && saved.status_file.as_ref() == Some(&file);
            if !started {
                pane.recognised = in_front(pane, cx);
                // What an agent said that left while the window was closed.
                if pane.recognised.is_none() {
                    let _ = fs::remove_file(&file);
                }
            }
            pane.status = Status::read(&file);
            pane.status_file = Some(file);
        }
    }

    /// The name of an agent that was typed into the tab.
    pub(super) fn recognised_name(&self, tab: &Tab) -> Option<&'static str> {
        std::iter::once(tab.active)
            .chain(tab.layout.panes())
            .find_map(|id| self.panes.get(&id)?.recognised)
            .map(name_of)
    }
}
