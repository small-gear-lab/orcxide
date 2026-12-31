// When a chat that a usage limit ended is continued, and what it is told, follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/native-chat/transcript/continuation/native-chat-usage-limit-cut.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Agents whose turn a usage limit ended are told to go on when the limit resets.

use crate::workbench::agent_input::Kept;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui_kit::*;
use orcxide_core::{LimitCut, limit_cut, session_file_of};

use super::composer::{AFTER_PASTE, Written};
use super::rates::{Provider, now, view::duration};
use super::{Id, Workbench};
use crate::i18n::trf;
use crate::status::{Status, session_file};

/// Orca's `NATIVE_CHAT_USAGE_LIMIT_CONTINUE_MESSAGE`: without the models, an agent reads the old line of the limit
/// as the quota of one model and changes the model or stops.
const CONTINUE: &str = "Continue where you left off. Retry with the same models you were using, including for \
                        subagents.";
/// After the reset, before anything is sent: the clocks of the two ends are not the same.
const GRACE: u64 = 60;
/// A cut this long past its reset is left to the user.
const OVERDUE: u64 = 24 * 60 * 60;

/// What is known of the session of one agent.
pub(super) struct Watched {
    /// The id of the conversation and its file.
    session: (String, PathBuf),
    read: SystemTime,
    cut: Option<LimitCut>,
    /// When the limit of the cut resets.
    pub(super) at: Option<u64>,
    sent: bool,
    /// The user does not want it to go on by itself.
    refused: bool,
}

/// An agent of a pane.
struct Agent {
    pane: Id,
    /// `claude` or `codex`.
    kind: String,
    account: Option<String>,
    status_file: PathBuf,
}

impl Workbench {
    fn agents_with_sessions(&self) -> Vec<Agent> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter_map(|tab| {
            let (kind, account) = match tab.agent.as_deref()?.split_once(':') {
                Some((kind, account)) => (kind, Some(account.to_owned())),
                None => (tab.agent.as_deref()?, None),
            };
            matches!(kind, "claude" | "codex").then_some(())?;
            Some(Agent {
                pane: self.agent_pane(tab)?,
                kind: kind.to_owned(),
                account,
                status_file: tab.status_file.clone()?,
            })
        })
        .collect()
    }

    /// Look at the sessions that changed, and tell those agents to go on whose limit has reset.
    pub(super) fn follow_limits(&mut self, window: &Window, cx: &mut Context<Self>) {
        let agents = self.agents_with_sessions();
        self.care
            .limits
            .retain(|pane, _| agents.iter().any(|agent| agent.pane == *pane));
        for agent in agents {
            self.read_limit(&agent, window, cx);
            self.go_on(&agent, cx);
        }
    }

    fn read_limit(&mut self, agent: &Agent, window: &Window, cx: &mut Context<Self>) {
        let Ok(id) = std::fs::read_to_string(session_file(&agent.status_file)) else {
            return;
        };
        let id = id.trim().to_owned();
        let known = self
            .care
            .limits
            .get(&agent.pane)
            .filter(|w| w.session.0 == id);
        let file = if let Some(watched) = known {
            watched.session.1.clone()
        } else {
            let places = self.session_places();
            let roots = places.iter().find(|(name, _)| *name == agent.account);
            let Some(file) = roots.and_then(|(_, roots)| session_file_of(roots, &agent.kind, &id))
            else {
                return;
            };
            file
        };
        let Ok(read) = file.metadata().and_then(|m| m.modified()) else {
            return;
        };
        if known.is_none_or(|w| w.read != read) {
            let cut = limit_cut(&agent.kind, &file);
            // A cut that was told of keeps what is known of it.
            let old = known.filter(|w| w.cut == cut);
            // One that is read for the first time, after a restart of the window, may be old news.
            let news = known.is_some() && old.is_none();
            let reached = cut.as_ref().filter(|_| news).map(|cut| cut.resets);
            let (at, sent, refused) =
                old.map_or((None, false, false), |w| (w.at, w.sent, w.refused));
            let at = at.or_else(|| cut.as_ref()?.resets);
            let session = (id, file);
            self.care.limits.insert(
                agent.pane,
                Watched {
                    session,
                    read,
                    cut,
                    at,
                    sent,
                    refused,
                },
            );
            if let (Some(resets), Some(account)) = (reached, &agent.account) {
                self.cool_down(&agent.kind, account, resets);
            }
            cx.notify();
        }
        self.find_reset(agent, window, cx);
    }

    /// Claude Code does not record when its limit resets: the usage of the account says.
    fn find_reset(&mut self, agent: &Agent, window: &Window, cx: &mut Context<Self>) {
        let unknown = |watched: &Watched| watched.cut.is_some() && watched.at.is_none();
        if !self.care.limits.get(&agent.pane).is_some_and(unknown) {
            return;
        }
        let provider = if agent.kind == "codex" {
            Provider::Codex
        } else {
            Provider::Claude
        };
        let account = self.rates.account(provider, agent.account.as_deref());
        let resets = account
            .and_then(|account| account.reading.as_ref())
            .and_then(|reading| {
                let spent = reading.windows().filter(|l| l.used_percent >= 100.);
                spent
                    .filter_map(|l| l.resets)
                    .filter(|&at| at > now())
                    .max()
            });
        match (resets, self.care.limits.get_mut(&agent.pane)) {
            (Some(resets), Some(watched)) => {
                watched.at = Some(resets);
                cx.notify();
            }
            _ => self.refresh_usage(provider, false, window, cx),
        }
    }

    fn go_on(&mut self, agent: &Agent, cx: &mut Context<Self>) {
        if !self.prefs.chat.resume_after_limit {
            return;
        }
        let due = self.care.limits.get(&agent.pane).is_some_and(|w| {
            let at = w.at.filter(|_| w.cut.is_some() && !w.sent && !w.refused);
            at.is_some_and(|at| now() >= at + GRACE && now() - at <= OVERDUE)
        });
        // Never into the shell that is left when an agent ends, nor into a question of it.
        let takes = self.agent_reads(agent.pane, Some(&agent.kind), cx);
        let told = std::fs::read_to_string(&agent.status_file).unwrap_or_default();
        if !due
            || !takes
            || told.starts_with("exited")
            || Status::parse(&told) == Some(Status::Waiting)
        {
            return;
        }
        if let Some(watched) = self.care.limits.get_mut(&agent.pane) {
            watched.sent = true;
        }
        let writes = vec![
            // Claude Code may still offer what to do about the limit; this closes it.
            (Duration::ZERO, Written::Keys(b"\x1b".to_vec())),
            (AFTER_PASTE, Written::Paste(CONTINUE.to_owned())),
            (AFTER_PASTE * 2, Written::Keys(b"\r".to_vec())),
        ];
        self.write_to(agent.pane, &agent.kind, writes, Kept::Nothing, cx);
        cx.notify();
    }

    /// Whether a limit ended the turn of the agent of `pane` and it was not told to go on since.
    pub(super) fn limit_cut_off(&self, pane: Id) -> bool {
        let watched = self.care.limits.get(&pane);
        watched.is_some_and(|w| w.cut.is_some() && !w.sent)
    }

    pub(super) fn told_to_go_on(&mut self, pane: Id) {
        if let Some(watched) = self.care.limits.get_mut(&pane) {
            watched.sent = true;
        }
    }

    /// When the agent of `pane` goes on by itself, and whether that was refused.
    pub(super) fn limit_resumption(&self, pane: Id) -> Option<(u64, bool)> {
        let watched = self.care.limits.get(&pane)?;
        let at = watched
            .at
            .filter(|_| watched.cut.is_some() && !watched.sent)?;
        self.prefs
            .chat
            .resume_after_limit
            .then_some((at, watched.refused))
    }

    pub(super) fn refuse_resumption(&mut self, pane: Id, refused: bool) {
        if let Some(watched) = self.care.limits.get_mut(&pane) {
            watched.refused = refused;
        }
    }

    /// When the limit that stopped the agent of a pane resets, and whether orcxide then tells it to go on.
    pub(super) fn limit_stop(&self, pane: Id) -> Option<(i64, bool)> {
        let watched = self.care.limits.get(&pane)?;
        watched.cut.as_ref()?;
        let at = i64::try_from(watched.at?).ok()?;
        Some((at, self.prefs.chat.resume_after_limit))
    }

    /// What the chat says of a limit that ended the turn of its agent.
    pub(super) fn limit_notice(&self, pane: Id) -> Option<String> {
        let watched = self.care.limits.get(&pane)?;
        watched.cut.as_ref()?;
        let left = watched.at?.checked_sub(now())?;
        let said = if self.prefs.chat.resume_after_limit {
            "Hit limit · continues in {}"
        } else {
            "Hit limit · resets in {}"
        };
        Some(trf(said, &[&duration(left)]))
    }
}
