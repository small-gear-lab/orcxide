// Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
// src/renderer/src/lib/agent-session/hibernation/agent-hibernation-planner.ts,
// src/renderer/src/lib/agent-session/hibernation/agent-hibernation-pane-eligibility.ts,
// src/renderer/src/lib/agent-session/hibernation/agent-hibernation-input-guard.ts,
// src/renderer/src/components/terminal-pane/pty-connection/lifecycle/hibernated-pane-wake.ts and
// src/shared/agent-session/lifecycle/agent-session-resume.ts.
// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
//! Stopping the agents that finished and were left alone. Each stays in its pane, and goes on with its conversation
//! when its tab is shown again.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use orcxide_core::agent_of;
use orcxide_protocol::SessionId;
use orcxide_terminal::SpawnOptions;

use super::{Id, Tab, Workbench};
use crate::{
    custom_agents,
    gpui::{AppContext as _, Context, Window},
    outcome::{self, Outcome},
    relay,
    saved::{Asleep, OnHost, SavedTab},
    status::{Status, keep_session, report, session_file},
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

/// What says that nothing happened to an agent: itself, its conversation, since when it is done and unseen, and when
/// text was last put into it.
type Signature = (String, String, Instant, Option<SystemTime>);

pub(super) struct Hibernation {
    /// How long a finished agent is left alone before it is stopped; never without this.
    pub(super) after: Option<Duration>,
    pub(super) confirm: Duration,
    /// When the turn of each pane last began, and whether it is still on.
    turns: HashMap<Id, (SystemTime, bool)>,
    /// Since when the agent of each pane is done and nobody looked at its tab.
    quiet: HashMap<Id, Instant>,
    /// What was found to be idle, and since when it has been.
    found: HashMap<Id, (Signature, Instant)>,
    /// The panes whose host is being asked what is in front.
    asked: HashSet<Id>,
}

impl Default for Hibernation {
    fn default() -> Self {
        Self {
            after: None,
            confirm: CONFIRM,
            turns: HashMap::new(),
            quiet: HashMap::new(),
            found: HashMap::new(),
            asked: HashSet::new(),
        }
    }
}

/// An agent of a pane that could be stopped.
struct Held {
    /// Where it reports.
    file: PathBuf,
    agent: String,
    /// It is all that the session of its terminal is for, so that the session on a host ends with it.
    own: bool,
    /// Where on its host an agent that was typed into a shell there said it works.
    typed_there: Option<There>,
}

/// An agent that was typed into a shell of a host.
struct There {
    directory: Option<PathBuf>,
}

impl Workbench {
    /// The agent of `pane`, which is of `tab`.
    fn held(&self, tab: &Tab, pane: Id) -> Option<Held> {
        let shown = self.panes.get(&pane)?;
        if shown.hibernated.is_some() {
            return None;
        }
        let started = tab
            .agent
            .clone()
            .or_else(|| tab.host.as_ref()?.agent.clone())
            .filter(|_| self.agent_pane(tab) == Some(pane));
        if let Some(agent) = started {
            // One that is stopped for sitting idle in chat view is stopped already.
            let file = shown
                .status_file
                .clone()
                .filter(|_| tab.resting.is_none())?;
            let own = true;
            let typed_there = None;
            return Some(Held {
                file,
                agent,
                own,
                typed_there,
            });
        }
        // What a terminal of a host runs is not seen from here: its hooks name it, and the relay there is asked
        // before it is stopped. Without a relay the session could not be ended.
        if let Some(place) = &tab.host {
            let (agent, directory) = shown.typed_there.clone()?;
            if self.agent_pane(tab) != Some(pane) || place.session.is_none() {
                return None;
            }
            return Some(Held {
                file: shown.status_file.clone()?,
                agent: agent.to_owned(),
                own: true,
                typed_there: Some(There { directory }),
            });
        }
        Some(Held {
            file: shown.status_file.clone()?,
            agent: shown.recognised?.to_owned(),
            own: false,
            typed_there: None,
        })
    }

    /// Note when the turns begin, as what was typed since may wait in the field of the agent, which stopping it
    /// loses; and since when each agent is done and not looked at.
    fn follow_turns(&mut self) {
        let mut seen = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let shown = self.on_screen(at, index);
                for pane in tab.layout.panes() {
                    if let Some(held) = self.held(tab, pane) {
                        seen.push((pane, held.file, shown));
                    }
                }
            }
        }
        let mut quiet = HashMap::new();
        for (pane, file, shown) in seen {
            let done = fs::read_to_string(&file).is_ok_and(|told| told.trim() == "done");
            if done && !shown {
                let since = self.hibernation.quiet.get(&pane).copied();
                quiet.insert(pane, since.unwrap_or_else(Instant::now));
            }
            let turns = &mut self.hibernation.turns;
            if Status::read(&file) != Some(Status::Working) {
                if let Some(turn) = turns.get_mut(&pane) {
                    turn.1 = false;
                }
            } else if !turns.get(&pane).is_some_and(|turn| turn.1) {
                let began = fs::metadata(&file)
                    .and_then(|m| m.modified())
                    .unwrap_or_else(|_| SystemTime::now());
                turns.insert(pane, (began, true));
            }
        }
        self.hibernation.quiet = quiet;
    }

    /// Whether something was typed for the agent of `pane` that may not have been sent.
    pub(super) fn holds_draft(&self, pane: Id, cx: &gpui_kit::App) -> bool {
        let Some(shown) = self.panes.get(&pane) else {
            return false;
        };
        let drafted = shown.view.read(cx).drafted();
        let began = self.hibernation.turns.get(&pane).map(|turn| turn.0);
        // Typed during the last turn or after it: it may not have been sent.
        drafted.is_some_and(|drafted| began.is_none_or(|began| drafted >= began))
            || self.sidebar.unsent.contains_key(&pane)
            || self.sidebar.drafts.contains_key(&pane)
            || self
                .chat_in(pane)
                .is_some_and(|chat| !chat.composer.input.read(cx).value().trim().is_empty())
    }

    /// Whether the agent of `pane`, which reports in `file`, is done and nothing of it would be lost by stopping it.
    pub(super) fn quiet_agent(&self, pane: Id, file: &Path, cx: &gpui_kit::App) -> bool {
        let done = fs::read_to_string(file).is_ok_and(|told| told.trim() == "done");
        let queued = self.sidebar.queued.get(&pane);
        let session = self.panes.get(&pane).and_then(|pane| pane.session);
        done && !self.holds_draft(pane, cx)
            && queued.is_none_or(|queue| queue.messages.is_empty())
            // A turn that was interrupted did not come to its end.
            && crate::subagents::running(file).is_empty()
            && outcome::read(file) != Some(Outcome::Cancellation)
            && !self.works_with_others(pane, session)
    }

    /// What would continue the agent of a pane, when stopping it now loses nothing.
    fn sleeper(
        &self,
        tab: &Tab,
        id: Id,
        after: Duration,
        cx: &Context<Self>,
    ) -> Option<(Signature, Held, Asleep)> {
        let idle = *self.hibernation.quiet.get(&id)?;
        if idle.elapsed() < after {
            return None;
        }
        let held = self.held(tab, id)?;
        let kind = held.agent.split(':').next().unwrap_or(&held.agent);
        if !RESUMABLE.contains(&kind) {
            return None;
        }
        let session = fs::read_to_string(session_file(&held.file)).ok()?;
        if session.trim().is_empty() || !self.quiet_agent(id, &held.file, cx) {
            return None;
        }
        let pane = self.panes.get(&id)?;
        let drafted = pane.view.read(cx).drafted();
        let asleep = Asleep {
            name: tab.name.clone().unwrap_or_else(|| held.agent.clone()),
            agent: held.agent.clone(),
            session: session.trim().to_owned(),
            directory: held.typed_there.as_ref().map_or_else(
                || pane.view.read(cx).working_directory(),
                |there| there.directory.clone(),
            ),
        };
        let signature = (held.agent.clone(), session, idle, drafted);
        Some((signature, held, asleep))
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

    /// What goes on with `asleep` in a terminal that reports in `file`: on `host`, with where on it, or here.
    pub(super) fn going_on(
        &mut self,
        host: Option<&OnHost>,
        asleep: &Asleep,
        file: &Path,
        cx: &Context<Self>,
    ) -> Option<(SpawnOptions, Option<OnHost>)> {
        if let Some(place) = host {
            let (place, options) = self.resumed_on_host(place, &asleep.session, file)?;
            return Some((options, Some(place)));
        }
        // Its directory may have gone with a restart of the machine.
        self.status_path();
        let directory = asleep.directory.clone();
        let (_, options) =
            self.resumed_options(&asleep.agent, &asleep.session, file, directory, cx)?;
        Some((options, None))
    }

    /// The host that the agent of `pane` runs on: only the one a tab was started for does.
    fn agent_host(&self, pane: Id) -> Option<OnHost> {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.find(|tab| tab.layout.panes().contains(&pane))?;
        tab.host
            .clone()
            .filter(|_| self.agent_pane(tab) == Some(pane))
    }

    /// Keep which conversation the stopped agent of `pane` goes on with.
    pub(super) fn note_asleep(&mut self, pane: Id, asleep: Asleep, file: &Path) {
        let base = asleep.agent.split(':').next().unwrap_or(&asleep.agent);
        let _ = keep_session(file, base, &asleep.session);
        // Whatever the ending program said on its way out.
        let _ = report(file, &["done".to_owned()]);
        if let Some(pane) = self.panes.get_mut(&pane) {
            pane.hibernated = Some(asleep);
        }
    }

    fn set_host(&mut self, pane: Id, place: &OnHost) {
        let tabs = self.workspaces.iter_mut().flat_map(|w| &mut w.tabs);
        for tab in tabs.filter(|tab| tab.layout.panes().contains(&pane)) {
            tab.host = Some(place.clone());
        }
    }

    /// Stop the agent of `pane`, and leave its terminal ready to go on with the conversation.
    fn stop_in_place(
        &mut self,
        pane: Id,
        held: &Held,
        asleep: Asleep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its session on the host would run on without the terminal here.
        let there = if held.own {
            self.session_of_pane(pane)
        } else {
            None
        };
        let host = if held.typed_there.is_some() {
            // It goes on as one that was started there, in the directory it said.
            let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
            tabs.find(|tab| tab.layout.panes().contains(&pane))
                .and_then(|tab| tab.host.clone())
                .map(|place| OnHost {
                    directory: asleep.directory.clone().or(place.directory),
                    agent: Some(held.agent.clone()),
                    ..place
                })
        } else {
            self.agent_host(pane)
        };
        let Some((options, place)) = self.going_on(host.as_ref(), &asleep, &held.file, cx) else {
            return;
        };
        // It goes on by itself once its tab is shown, or at Return.
        let screen = self
            .panes
            .get(&pane)
            .map(|shown| shown.view.read(cx).screen_text());
        let options = Self::held_back(options, &screen.unwrap_or_default());
        self.replace_program(pane, options, held.file.clone(), window, cx);
        if let Some(session) = there {
            self.end_sessions(vec![session]);
        }
        if let Some(place) = place {
            self.set_host(pane, &place);
            self.mark_host_panes(cx);
        }
        if let Some(shown) = self.panes.get_mut(&pane) {
            shown.typed_there = None;
        }
        self.note_asleep(pane, asleep, &held.file);
    }

    /// Ask the host of `pane` what is in front there, and stop the typed agent only if that is still it.
    fn ask_before_stopping(&mut self, pane: Id, window: &Window, cx: &Context<Self>) {
        let (Some(ssh), Some((reach, key))) = (self.ssh(), self.session_of_pane(pane)) else {
            return;
        };
        if !self.hibernation.asked.insert(pane) {
            return;
        }
        let asked = cx.background_spawn(async move { relay::front(&reach, &ssh, &key) });
        cx.spawn_in(window, async move |this, cx| {
            let front = asked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.hibernation.asked.remove(&pane);
                // One that could not be told is asked about again, once it has stayed idle as long once more.
                if let Ok(front) = front {
                    this.stop_if_in_front(pane, &front, window, cx);
                }
            });
        })
        .detach();
    }

    fn stop_if_in_front(
        &mut self,
        pane: Id,
        front: &[Vec<String>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(after) = self.hibernation.after else {
            return;
        };
        // What was asked may have changed meanwhile.
        let mut found = None;
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                if !self.on_screen(at, index) && tab.layout.panes().contains(&pane) {
                    found = self.sleeper(tab, pane, after, cx);
                }
            }
        }
        let Some((_, held, asleep)) = found else {
            return;
        };
        let there = front.iter().any(|words| {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let owned: Vec<String> = words.iter().map(|&word| word.to_owned()).collect();
            agent_of(&words).or_else(|| custom_agents::recognised(&self.agents.custom, &owned))
                == Some(held.agent.as_str())
        });
        if there {
            self.stop_in_place(pane, &held, asleep, window, cx);
            self.remember();
        } else if let Some(shown) = self.panes.get_mut(&pane) {
            // It was left without saying so.
            shown.typed_there = None;
        }
    }

    /// Start the stopped agents of the tabs that are shown again.
    pub(super) fn wake_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut shown = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                if !self.on_screen(at, index) {
                    continue;
                }
                let panes = tab.layout.panes().into_iter();
                shown.extend(panes.filter_map(|pane| {
                    let held = self.panes.get(&pane)?;
                    Some((pane, held.hibernated.clone()?, held.status_file.clone()?))
                }));
            }
        }
        for (pane, asleep, file) in shown {
            let host = self.agent_host(pane);
            let Some((options, place)) = self.going_on(host.as_ref(), &asleep, &file, cx) else {
                // Its placeholder stays, which says how to go on.
                continue;
            };
            let _ = report(&file, &["running".to_owned()]);
            self.replace_program(pane, options, file, window, cx);
            if let Some(place) = place {
                self.set_host(pane, &place);
                self.mark_host_panes(cx);
            }
            self.remember();
        }
    }

    /// Stop the agents that are done and were left alone long enough, and keep what continues them.
    pub(super) fn hibernate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wake_shown(window, cx);
        self.follow_turns();
        let Some(after) = self.hibernation.after else {
            self.hibernation.found.clear();
            return;
        };
        let mut found = HashMap::new();
        let mut stopped = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                if self.on_screen(at, index) {
                    continue;
                }
                for pane in tab.layout.panes() {
                    let Some((signature, held, asleep)) = self.sleeper(tab, pane, after, cx) else {
                        continue;
                    };
                    let since = self
                        .hibernation
                        .found
                        .get(&pane)
                        .filter(|(seen, _)| *seen == signature)
                        .map_or_else(Instant::now, |(_, since)| *since);
                    if since.elapsed() >= self.hibernation.confirm {
                        stopped.push((pane, held, asleep));
                    } else {
                        found.insert(pane, (signature, since));
                    }
                }
            }
        }
        self.hibernation.found = found;
        if stopped.is_empty() {
            return;
        }
        for (pane, held, asleep) in stopped {
            if held.typed_there.is_some() {
                self.ask_before_stopping(pane, window, cx);
            } else {
                self.stop_in_place(pane, &held, asleep, window, cx);
            }
        }
        self.remember();
    }

    /// The stopped agents of the panes of `tab` as the layout keeps them: by the sessions of their panes.
    pub(super) fn hibernated_to_save(&self, tab: &Tab) -> Vec<(SessionId, Asleep)> {
        let panes = tab.layout.panes().into_iter();
        panes
            .filter_map(|pane| {
                let pane = self.panes.get(&pane)?;
                Some((pane.session?, pane.hibernated.clone()?))
            })
            .collect()
    }

    /// Say again which panes hold a stopped agent, after their sessions were taken up.
    pub(super) fn restore_hibernated(
        &mut self,
        saved: &SavedTab,
        panes: &HashMap<Id, Id>,
        anew: &HashSet<Id>,
    ) {
        for (session, asleep) in &saved.hibernated {
            if let Some(&pane) = panes.get(session).filter(|_| !anew.contains(session))
                && let Some(held) = self.panes.get_mut(&pane)
            {
                held.hibernated = Some(asleep.clone());
            }
        }
    }
}
