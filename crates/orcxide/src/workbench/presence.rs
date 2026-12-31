//! What each pane says of the agent in it: one that was started from the list, or one that was typed into its shell.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Context, Window};
use orcxide_core::{AGENTS, agent_of};
use orcxide_terminal::SpawnOptions;

use super::{Pane, Tab, Workbench};
use crate::config::CustomAgent;
use crate::custom_agents;
use crate::layout::Id;
use crate::outcome::{self, Outcome};
use crate::saved::SavedTab;
use crate::status::{AGENT_VARIABLE, FILE_VARIABLE, Status, interrupted, refused};
use crate::title_status::{Titled, titled};

/// The most demanding pane of a tab speaks for it: its status, the agent typed there and where it reports.
pub(super) fn speaking(
    panes: &mut HashMap<Id, Pane>,
    tab: &mut Tab,
    seen: bool,
    edges: &mut Vec<(Id, bool)>,
    custom: &[CustomAgent],
    cx: &App,
) -> (Option<Status>, Option<&'static str>, Option<PathBuf>) {
    let mut found = (None, None, None);
    for id in tab.layout.panes() {
        let Some(pane) = panes.get_mut(&id) else {
            continue;
        };
        look(pane, tab, custom, cx);
        let before = pane.status;
        settle(pane, tab.agent.as_deref(), seen);
        if pane.status != before {
            pane.since = Some(super::now());
            let works = |status| status == Some(Status::Working);
            if works(before) != works(pane.status) {
                edges.push((id, works(pane.status)));
            }
        }
        if pane.status > found.0 {
            found = (pane.status, pane.recognised, pane.status_file.clone());
        }
    }
    found
}

/// The name of an agent of the catalog, or of one of the user.
pub(super) fn name_of(id: &str) -> String {
    let known = AGENTS.iter().find(|agent| agent.id == id);
    known
        .map(|agent| agent.name.to_owned())
        .or_else(|| custom_agents::name_of(id))
        .unwrap_or_default()
}

/// The agent that is in front in a pane.
fn in_front(pane: &Pane, custom: &[CustomAgent], cx: &App) -> Option<&'static str> {
    let words = pane.view.read(cx).foreground()?;
    agent_of(&words.iter().map(String::as_str).collect::<Vec<_>>())
        .or_else(|| custom_agents::recognised(custom, &words))
}

/// Whether the pane is the one that was started for the agent of the tab.
fn launched(tab: &Tab, file: &Path) -> bool {
    tab.agent.is_some() && tab.status_file.as_deref() == Some(file)
}

/// See which agent was typed into the shell of a pane, or has left it.
fn look(pane: &mut Pane, tab: &mut Tab, custom: &[CustomAgent], cx: &App) {
    let Some(file) = &pane.status_file else {
        return;
    };
    let ended = fs::read_to_string(file).is_ok_and(|told| told.starts_with("exited"));
    let started = launched(tab, file);
    // An agent that was started from the list says itself what it does, until it ends.
    if started && !ended && pane.recognised.is_none() {
        return;
    }
    let found = in_front(pane, custom, cx);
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
fn settle(pane: &mut Pane, launched: Option<&str>, seen: bool) {
    let Some(file) = &pane.status_file else {
        return;
    };
    // What waited for subagents that have been silent too long ends now.
    let agent = pane.recognised.or(launched);
    let base = agent.and_then(|a| a.split(':').next()).unwrap_or_default();
    if let Some(words) = crate::subagents::others::expired(file, base) {
        let _ = crate::status::report(file, &words);
    }
    let mut found = Status::read(file);
    // Codex does not say when it starts again: what was seen done is only running, so that the next end of a turn
    // is news.
    let codex = base == "codex";
    if codex
        && seen
        && found == Some(Status::Done)
        && fs::read_to_string(file).is_ok_and(|told| told.trim() == "done")
        && fs::write(file, "running").is_ok()
    {
        found = Some(Status::Running);
    }
    let stopped = found == Some(Status::Waiting) && refused(file)
        || found == Some(Status::Working) && interrupted(file);
    if stopped
        && outcome::keep(file, Outcome::Cancellation).is_ok()
        && fs::write(file, "done").is_ok()
    {
        found = Some(Status::Done);
    }
    pane.status = found;
}

impl Workbench {
    /// Take what the title of a pane says of an agent that has no hooks.
    pub(super) fn read_title(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let launched = || {
            let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
            let tab = tabs
                .filter(|tab| tab.status_file == pane.status_file)
                .find(|tab| tab.layout.panes().contains(&id))?;
            tab.agent.as_deref()?.split(':').next()
        };
        let Some(agent) = pane.recognised.or_else(launched) else {
            return;
        };
        if crate::agent_hooks::speaks(agent) {
            return;
        }
        let Some(file) = &pane.status_file else {
            return;
        };
        let title = pane.view.read(cx).title();
        let Some(state) = titled(title, &[agent, &name_of(agent)]) else {
            return;
        };
        let told = fs::read_to_string(file).unwrap_or_default();
        let new = match state {
            Titled::Working => "working",
            Titled::Waiting => "waiting",
            // Rest is news only after work.
            Titled::Idle if matches!(told.trim(), "working" | "waiting") => "done",
            Titled::Idle => return,
        };
        if told.trim() != new && !told.starts_with("exited") && fs::write(file, new).is_ok() {
            self.read_statuses(window, cx);
        }
    }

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

    /// Give the panes of a tab that is brought back the files they report in. Gives the agent of the tab, when
    /// the terminal it was started in still runs: what else is left of the tab does not have it.
    pub(super) fn restore_reports(
        &mut self,
        saved: &SavedTab,
        panes: &HashMap<Id, Id>,
        cx: &App,
    ) -> Option<String> {
        let mut agent = None;
        let mut files = saved.pane_status.clone();
        // A window from before each pane had a file saved that of the agent only.
        if let Some(file) = &saved.status_file
            && files.is_empty()
        {
            files.push((saved.active, file.clone()));
        }
        for (session, file) in files {
            let Some(pane) = panes.get(&session).and_then(|id| self.panes.get_mut(id)) else {
                continue;
            };
            let started = saved.agent.is_some() && saved.status_file.as_ref() == Some(&file);
            if started {
                agent.clone_from(&saved.agent);
            } else {
                pane.recognised = in_front(pane, &self.agents.custom, cx);
                // What an agent said that left while the window was closed.
                if pane.recognised.is_none() {
                    let _ = fs::remove_file(&file);
                }
            }
            pane.status = Status::read(&file);
            pane.status_file = Some(file);
        }
        agent
    }

    /// The name of an agent that was typed into the tab.
    pub(super) fn recognised_name(&self, tab: &Tab) -> Option<String> {
        std::iter::once(tab.active)
            .chain(tab.layout.panes())
            .find_map(|id| self.panes.get(&id)?.recognised)
            .map(name_of)
    }
}
