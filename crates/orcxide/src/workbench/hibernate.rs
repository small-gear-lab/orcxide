// Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
// src/renderer/src/lib/agent-session/hibernation/agent-hibernation-planner.ts,
// src/renderer/src/lib/agent-session/hibernation/agent-hibernation-pane-eligibility.ts,
// src/renderer/src/lib/agent-session/hibernation/agent-hibernation-input-guard.ts and
// src/shared/agent-session/lifecycle/agent-session-resume.ts.
// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
//! Stopping the agents that finished and were left alone, to take their conversations up again when asked.

use std::{
    collections::HashMap,
    fs,
    time::{Duration, Instant, SystemTime},
};

use orcxide_protocol::SessionId;

use super::{Id, Workbench};
use crate::{
    gpui::{Context, Window},
    saved::Asleep,
    status::{Status, session_file},
};

/// The agents whose conversations can be taken up again, those of Orca.
const RESUMABLE: [&str; 26] = [
    "claude",
    "codebuddy",
    "codex",
    "qoder",
    "qoder-cn",
    "qwen-code",
    "gemini",
    "antigravity",
    "opencode",
    "opencode2",
    "pi",
    "mimo-code",
    "droid",
    "grok",
    "devin",
    "omp",
    "prime-agent",
    "copilot",
    "cursor",
    "kimi",
    "muse",
    "zcode",
    "dsh",
    "jcode",
    "kiro",
    "hermes",
];

/// How long an agent has to stay as it is, once it could be stopped, before it is.
const CONFIRM: Duration = Duration::from_secs(60);

/// What says that nothing happened to an agent: itself, its conversation, when it became idle and when text was last
/// put into it.
type Signature = (String, String, Instant, Option<SystemTime>);

pub(super) struct Hibernation {
    /// How long a finished agent is left alone before it is stopped; never without this.
    pub(super) after: Option<Duration>,
    pub(super) confirm: Duration,
    /// When the turn of each pane last began, and whether it is still on.
    turns: HashMap<Id, (SystemTime, bool)>,
    /// What was found to be idle, and since when it has been.
    found: HashMap<Id, (Signature, Instant)>,
}

impl Default for Hibernation {
    fn default() -> Self {
        Self {
            after: None,
            confirm: CONFIRM,
            turns: HashMap::new(),
            found: HashMap::new(),
        }
    }
}

impl Workbench {
    /// Note when the turns begin: what was typed since may wait in the field of the agent, which stopping it loses.
    fn follow_turns(&mut self) {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        for (pane, file) in tabs.filter_map(|tab| Some((tab.active, tab.status_file.as_ref()?))) {
            let turns = &mut self.hibernation.turns;
            if Status::read(file) != Some(Status::Working) {
                if let Some(turn) = turns.get_mut(&pane) {
                    turn.1 = false;
                }
            } else if !turns.get(&pane).is_some_and(|turn| turn.1) {
                let began = fs::metadata(file)
                    .and_then(|m| m.modified())
                    .unwrap_or_else(|_| SystemTime::now());
                turns.insert(pane, (began, true));
            }
        }
    }

    /// What would continue the agent of a tab, when stopping it now loses nothing.
    fn sleeper(
        &self,
        at: usize,
        index: usize,
        after: Duration,
        cx: &Context<Self>,
    ) -> Option<(Signature, Asleep)> {
        let tab = &self.workspaces[at].tabs[index];
        let idle = tab.idle_since.filter(|since| since.elapsed() >= after)?;
        // Only a tab that is the agent and nothing else, on this machine, that is not looked at.
        if self.on_screen(at, index) || tab.layout.panes().len() != 1 || tab.host.is_some() {
            return None;
        }
        let (agent, file) = (tab.agent.as_ref()?, tab.status_file.as_ref()?);
        if !RESUMABLE.contains(&agent.split(':').next().unwrap_or(agent)) {
            return None;
        }
        let session = fs::read_to_string(session_file(file)).ok()?;
        if session.trim().is_empty() || !crate::subagents::running(file).is_empty() {
            return None;
        }
        let pane = self.panes.get(&tab.active)?;
        let drafted = pane.view.read(cx).drafted();
        let began = self.hibernation.turns.get(&tab.active).map(|turn| turn.0);
        // Typed during the last turn or after it: it may not have been sent.
        if drafted.is_some_and(|drafted| began.is_none_or(|began| drafted >= began)) {
            return None;
        }
        let unsent = self.sidebar.unsent.contains_key(&tab.active)
            || self
                .chat_in(tab.active)
                .is_some_and(|chat| !chat.composer.input.read(cx).value().trim().is_empty());
        let queued = self
            .sidebar
            .queued
            .get(&tab.active)
            .is_some_and(|queue| !queue.messages.is_empty());
        if unsent || queued || self.works_with_others(tab.active, pane.session) {
            return None;
        }
        let asleep = Asleep {
            name: tab
                .custom_title
                .clone()
                .or_else(|| tab.name.clone())
                .unwrap_or_else(|| agent.clone()),
            agent: agent.clone(),
            session: session.clone(),
            directory: pane.view.read(cx).working_directory(),
        };
        Some(((agent.clone(), session, idle, drafted), asleep))
    }

    /// Whether others count on the agent of `pane`: it works on a task, waits for workers, or lives in the home of a
    /// bot, into whose chats answers, mail and automations are typed.
    fn works_with_others(&self, pane: Id, session: Option<SessionId>) -> bool {
        let at_work = |w: &crate::cli::Started| !matches!(w.status, Status::Done | Status::Failed);
        let worker = session.is_some_and(|session| {
            self.workers()
                .iter()
                .any(|w| w.terminal == Some(session) && at_work(w))
        });
        let home = self.workspaces.iter().any(|w| {
            w.path
                .as_deref()
                .is_some_and(|path| self.bots.list.iter().any(|bot| bot.home == path))
                && w.tabs.iter().any(|t| t.layout.panes().contains(&pane))
        });
        worker || home || self.chat_workers(pane).iter().any(at_work)
    }

    /// Stop the agents that are done and were left alone long enough, and keep what continues them.
    pub(super) fn hibernate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_turns();
        let Some(after) = self.hibernation.after else {
            self.hibernation.found.clear();
            return;
        };
        let mut found = HashMap::new();
        let mut stopped = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let Some((signature, asleep)) = self.sleeper(at, index, after, cx) else {
                    continue;
                };
                let since = self
                    .hibernation
                    .found
                    .get(&tab.active)
                    .filter(|(seen, _)| *seen == signature)
                    .map_or_else(Instant::now, |(_, since)| *since);
                if since.elapsed() >= self.hibernation.confirm {
                    stopped.push((at, tab.active, asleep));
                } else {
                    found.insert(tab.active, (signature, since));
                }
            }
        }
        self.hibernation.found = found;
        for (at, pane, asleep) in stopped {
            self.workspaces[at].asleep.push(asleep);
            self.close_pane(pane, window, cx);
        }
    }
}
