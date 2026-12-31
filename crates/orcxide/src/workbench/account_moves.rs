// What happens to the agents that run when the account of their kind changes, and how long an account that reached its
// limit is left alone, follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/lib/provider-accounts/claude-account-switch-sessions.ts
//   src/renderer/src/lib/provider-accounts/account-switch-smart-sessions.ts
//   src/shared/agent-accounts/account-cooldown-codec.ts
//   src/shared/agent-accounts/claude/claude-account-switch-settings.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Running agents follow the account that is chosen for them.

use std::fs;
use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::session_file_of;

use super::confirm::{Choice, Confirmation, Line};
use super::rates::now;
use super::{Id, Workbench};
use crate::i18n::{tr, trf};
use crate::status::{keep_session, report, session_file};

/// What the agent is sent to go on after a limit, in Orca's words.
const CONTINUE: &str = "Continue where you left off. Retry with the same models you were using, including for \
                        subagents.";
/// How long an account is left alone whose limit does not say when it resets.
const COOLDOWN: u64 = 5 * 60 * 60;

/// An agent of a tab that runs under the account that was left.
struct Running {
    pane: Id,
    /// The conversation, when it has one.
    session: Option<String>,
    status_file: PathBuf,
}

/// The agents of the account that was left, as they can be moved.
#[derive(Default)]
struct Found {
    /// Restarting them loses nothing.
    idle: Vec<Running>,
    busy: Vec<Running>,
    /// Its conversation cannot be read under the new account.
    stays: usize,
}

/// The key under which the agent `agent` is started with the account `name`.
fn key(agent: &str, name: Option<&str>) -> String {
    name.map_or_else(|| agent.to_owned(), |name| format!("{agent}:{name}"))
}

fn title(agent: &str) -> &'static str {
    if agent == "codex" { "Codex" } else { "Claude" }
}

fn not_moved(count: usize) -> String {
    if count == 1 {
        tr("1 other session wasn't moved.").to_owned()
    } else {
        trf("{} other sessions weren't moved.", &[&count.to_string()])
    }
}

impl Workbench {
    /// Leave the account `name` of `agent` alone until `until`, the reset of the limit it reached.
    pub(super) fn cool_down(&mut self, agent: &str, name: &str, until: Option<u64>) {
        let until = until
            .filter(|&at| at > now())
            .unwrap_or_else(|| now() + COOLDOWN);
        let kept = self.rates.cooldowns.entry(key(agent, Some(name)));
        let kept = kept.or_insert(until);
        *kept = (*kept).max(until);
    }

    pub(super) fn cooling(&self, agent: &str, name: &str) -> bool {
        let until = self.rates.cooldowns.get(&key(agent, Some(name)));
        until.is_some_and(|&until| until > now())
    }

    /// Somebody chose the account themselves: it is tried again.
    pub(super) fn warm_up(&mut self, agent: &str, name: &str) {
        self.rates.cooldowns.remove(&key(agent, Some(name)));
    }

    /// The agents of the tabs that run with the account `from`, sorted by what moving them to `to` would do. Those
    /// that are stopped take the new account here and now.
    fn running_on(&mut self, agent: &str, from: Option<&str>, to: Option<&str>, cx: &App) -> Found {
        let (old, new) = (key(agent, from), key(agent, to));
        let mut found = Found::default();
        let places = self.session_places();
        let roots = places.iter().find(|(name, _)| name.as_deref() == to);
        let readable =
            |id: &str| roots.is_some_and(|(_, roots)| session_file_of(roots, agent, id).is_some());
        let mut panes = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                // Accounts are of this computer.
                if tab.agent.as_deref() != Some(&old) || tab.host.is_some() {
                    continue;
                }
                if let Some(pane) = self.agent_pane(tab) {
                    panes.push((at, index, pane));
                }
            }
        }
        for (at, index, pane) in panes {
            let tab = &self.workspaces[at].tabs[index];
            let Some(shown) = self.panes.get(&pane) else {
                continue;
            };
            let stopped = shown.hibernated.is_some() || tab.resting.is_some();
            let Some(status_file) = shown
                .status_file
                .clone()
                .or_else(|| tab.status_file.clone())
            else {
                continue;
            };
            let session = fs::read_to_string(session_file(&status_file))
                .ok()
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty());
            let lost = session.as_deref().is_some_and(|id| !readable(id));
            // An agent that ended has left a shell.
            let runs = self.agent_reads(pane, Some(agent), cx);
            let quiet = self.quiet_agent(pane, &status_file, cx);
            if lost {
                found.stays += usize::from(runs || stopped);
            } else if stopped {
                // It goes on under the new account when it is shown.
                if let Some(held) = self.panes.get_mut(&pane)
                    && let Some(asleep) = &mut held.hibernated
                {
                    asleep.agent.clone_from(&new);
                }
                self.workspaces[at].tabs[index].agent = Some(new.clone());
            } else if runs {
                let running = Running {
                    pane,
                    session,
                    status_file,
                };
                if quiet && running.session.is_some() {
                    found.idle.push(running);
                } else {
                    found.busy.push(running);
                }
            }
        }
        found
    }

    /// Start the agent of a pane again under the account `to`, with its conversation.
    fn restart_on(
        &mut self,
        agent: &str,
        to: Option<&str>,
        running: &Running,
        go_on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let new = key(agent, to);
        let Some(shown) = self.panes.get(&running.pane) else {
            return false;
        };
        let directory = shown.view.read(cx).working_directory();
        // One that a limit cut off is told to go on where it did.
        let cut = go_on && self.limit_cut_off(running.pane);
        let session = running.session.as_deref();
        let say = cut.then_some(CONTINUE);
        let file = &running.status_file;
        let Some((_, options)) = self.started_options(&new, session, file, directory, say, cx)
        else {
            return false;
        };
        let _ = report(file, &["running".to_owned()]);
        self.replace_program(running.pane, options, file.clone(), window, cx);
        if let Some(session) = session {
            let _ = keep_session(file, agent, session);
        }
        if cut {
            self.told_to_go_on(running.pane);
        }
        let tabs = self.workspaces.iter_mut().flat_map(|w| &mut w.tabs);
        for tab in tabs.filter(|tab| tab.layout.panes().contains(&running.pane)) {
            tab.agent = Some(new.clone());
        }
        true
    }

    /// The chat of `pane` was asked to go on under the account `name`: it does, and the account is selected.
    pub(super) fn switch_chat_account(
        &mut self,
        pane: Id,
        agent: &'static str,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.find(|tab| self.agent_pane(tab) == Some(pane));
        let current = tab.and_then(|tab| tab.agent.clone());
        let status_file = self
            .panes
            .get(&pane)
            .and_then(|shown| shown.status_file.clone())
            .or_else(|| tab?.status_file.clone());
        if current.is_some_and(|current| current != key(agent, name))
            && let Some(status_file) = status_file
        {
            let session = fs::read_to_string(session_file(&status_file))
                .ok()
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty());
            let places = self.session_places();
            let readable = session.as_deref().is_none_or(|id| {
                let roots = places.iter().find(|(of, _)| of.as_deref() == name);
                roots.is_some_and(|(_, roots)| session_file_of(roots, agent, id).is_some())
            });
            let running = Running {
                pane,
                session,
                status_file,
            };
            if !readable || !self.restart_on(agent, name, &running, false, window, cx) {
                self.sidebar.report(not_moved(1));
            }
        }
        self.choose_account(agent, name, window, cx);
        self.remember();
        cx.notify();
    }

    /// The account of `agent` was changed from `from` to `to`: its running agents follow as the settings say.
    /// `limit` says that a usage limit was the reason.
    pub(super) fn follow_account(
        &mut self,
        agent: &'static str,
        (from, to): (Option<String>, Option<String>),
        limit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == to || !matches!(agent, "claude" | "codex") {
            return;
        }
        if let Some(to) = &to
            && !limit
        {
            self.warm_up(agent, to);
        }
        // Orca has the choice for Claude Code. It asks for each restart of Codex.
        let policy = if agent == "claude" {
            self.agents.claude_running_sessions.as_str()
        } else {
            "offer"
        };
        if policy == "keep" {
            return;
        }
        let restarts_all = policy == "restart";
        let smart = policy != "offer";
        let mut found = self.running_on(agent, from.as_deref(), to.as_deref(), cx);
        let (mut now_, mut held) = (Vec::new(), Vec::new());
        if smart {
            now_.append(&mut found.idle);
        } else {
            held.append(&mut found.idle);
        }
        for running in found.busy {
            // A draft is lost by no setting.
            if restarts_all && !self.holds_draft(running.pane, cx) {
                now_.push(running);
            } else {
                held.push(running);
            }
        }
        let mut restarted = 0;
        for running in &now_ {
            restarted +=
                usize::from(self.restart_on(agent, to.as_deref(), running, limit, window, cx));
        }
        let title = title(agent);
        let usual = || tr("System default").to_owned();
        let next = to.clone().unwrap_or_else(usual);
        if restarted == 1 {
            self.sidebar
                .report(trf("Restarting 1 {} session on {}", &[title, &next]));
        } else if restarted > 1 {
            let count = restarted.to_string();
            self.sidebar.report(trf(
                "Restarting {} {} sessions on {}",
                &[&count, title, &next],
            ));
        }
        if held.is_empty() || self.confirmation.is_some() {
            if found.stays + held.len() > 0 {
                self.sidebar.report(not_moved(found.stays + held.len()));
            }
        } else {
            let previous = from.clone().unwrap_or_else(usual);
            self.offer_restarts(agent, (&previous, to), held, found.stays, window, cx);
        }
        self.remember();
        cx.notify();
    }

    /// Ask before the agents are restarted that would lose something by it.
    fn offer_restarts(
        &mut self,
        agent: &'static str,
        (previous, to): (&str, Option<String>),
        held: Vec<Running>,
        stays: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = held.len().to_string();
        let title = title(agent);
        let next = to
            .clone()
            .unwrap_or_else(|| tr("System default").to_owned());
        let body = if held.len() == 1 {
            trf(
                "1 {} session is still running on {}. Restarting continues the conversation on {}.",
                &[title, previous, &next],
            )
        } else {
            trf(
                "{} {} sessions are still running on {}. Restarting continues each conversation on {}.",
                &[&count, title, previous, &next],
            )
        };
        let mut lines = vec![
            Line::Text(body),
            Line::Warning(
                tr("Busy sessions stop their current work and restart now. What is typed and not sent is lost.")
                    .to_owned(),
            ),
        ];
        let fresh = held.iter().filter(|running| running.session.is_none());
        match fresh.count() {
            0 => {}
            1 => lines.push(Line::Text(
                tr("1 of them starts a new conversation, because orcxide doesn't know which one it was in.")
                    .to_owned(),
            )),
            fresh => lines.push(Line::Text(trf(
                "{} of them start new conversations, because orcxide doesn't know which ones they were in.",
                &[&fresh.to_string()],
            ))),
        }
        if stays > 0 {
            lines.push(Line::Text(not_moved(stays)));
        }
        let restart = if held.len() == 1 {
            tr("Restart session").to_owned()
        } else {
            trf("Restart {} sessions", &[&count])
        };
        let restart = Choice::new("restart-sessions", "Restart session", false, {
            move |this: &mut Self, window, cx| {
                for running in &held {
                    let old = |tab: &super::Tab| {
                        tab.layout.panes().contains(&running.pane)
                            && tab.agent.as_deref() != Some(&key(agent, to.as_deref()))
                    };
                    let mut tabs = this.workspaces.iter().flat_map(|w| &w.tabs);
                    // It may have been closed or moved on while this was asked.
                    if tabs.any(old) {
                        this.restart_on(agent, to.as_deref(), running, false, window, cx);
                    }
                }
                this.remember();
            }
        })
        .saying(Some(restart));
        let heading = trf("Switched to {}", &[&next]);
        let asked =
            Confirmation::new(heading, lines, vec![restart], 0, cx).cancel_named("Keep as is");
        self.ask_confirmation(asked, window, cx);
    }
}
