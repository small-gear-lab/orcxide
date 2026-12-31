// When a chat's agent is stopped for sitting idle, what keeps it running, and when an idle chat of Claude is compacted
// follow Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/native-chat/settings/native-chat-idle-stop.ts
//   src/main/native-chat/agent-session-wire/termination/structured-agent-session-idle-sweep.ts
//   src/main/native-chat/agent-session-wire/recovery/structured-agent-session-idle-compaction.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agent of a chat that sits idle is stopped to free memory, and started again in the same conversation by the
//! next message. A long idle chat of Claude is compacted before its prompt cache expires. Neither is done while
//! anything could be lost by it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::{PromptCache, chat_transcript, chat_window, session_file_of};
use orcxide_terminal::SpawnOptions;

use crate::i18n::tr;
use crate::launch::{Launch, terminal_command};
use crate::status::{FILE_VARIABLE, Status, report, session_file};
use crate::workbench::new_workspace::{LOOK, LOOKS, SETTLED};
use crate::workbench::{Id, Workbench};

/// Shown in the terminal of a stopped agent: Return runs what is on its command line, which goes on with the
/// conversation.
const REST: &str = r#"[ -z "$1" ] || printf '%s\n\n' "$1"; shift; printf '%s\n' "$1"; shift; read -r line || exit 0; exec "$@""#;

/// Said in that terminal.
const RESTED: &str = "The agent was stopped to free memory. Press Enter, or send a message in the chat, to restart it.";

/// The messages that a transcript is read with, to find what still runs.
const READ: usize = 200;

/// A cache that is kept for an hour is worth compacting from this many tokens, at 90% of its life, and not once
/// less than two minutes of it are left.
const COMPACT_FROM_TOKENS: u64 = 200_000;
const CACHE_SECONDS: i64 = 3600;
const COMPACT_AFTER: i64 = CACHE_SECONDS / 10 * 9;
const COMPACT_UNTIL: i64 = CACHE_SECONDS - 120;

/// How long a compaction of a stopped agent is waited for before the agent is left running.
const COMPACTION_WAIT: Duration = Duration::from_secs(600);

/// What holds an agent back from being ended or compacted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Stake {
    /// No agent of its own.
    NoAgent,
    /// On a host.
    OnHost,
    /// No chat.
    NoChat,
    /// Typed into a shell.
    TypedIntoShell,
    /// Cannot go on with its conversation.
    CannotResume,
    /// No conversation yet.
    NoConversation,
    /// At work.
    AtWork,
    /// A question is open.
    Question,
    /// Messages wait to be sent.
    Queued,
    /// No turn was seen.
    NoTurnSeen,
    /// Something may be typed in its terminal.
    Drafted,
    /// The agent does not read.
    NotReading,
    /// Subagents run.
    Subagents,
    /// A chat of a bot.
    OfBot,
    /// A worker of another agent.
    Worker,
    /// Its workers run.
    Workers,
    /// Its conversation cannot be read.
    Unreadable,
    /// Work runs in the background.
    Background,
    /// It is to be woken by itself.
    Scheduled,
}

/// What is to be done once the agent that is being started again takes input.
#[derive(Clone)]
pub(in crate::workbench) enum Then {
    /// Send what was in the field when it was pressed to send; `reverse` as for [`Workbench::say`].
    Say {
        value: String,
        reverse: bool,
    },
    Compact,
}

/// What a transcript says of what a stop would end.
#[derive(Clone, Copy)]
struct Facts {
    read: SystemTime,
    background: bool,
    scheduled: bool,
    cache: Option<PromptCache>,
}

/// What is known for stopping and compacting idle chats, by pane.
#[derive(Default)]
pub(in crate::workbench) struct Idle {
    /// When a turn of the agent was last seen under way.
    began: HashMap<Id, SystemTime>,
    facts: HashMap<Id, Facts>,
    /// The agents that are being started again.
    pub(in crate::workbench) waking: HashSet<Id>,
    /// The request whose cache was compacted, or is being.
    compacted: HashMap<Id, i64>,
    /// The agents that were started only to compact, and since when: they are stopped again after it.
    rest_after: HashMap<Id, SystemTime>,
}

/// Whether a cache is to be compacted at `now`.
fn compaction_due(cache: PromptCache, now: i64) -> bool {
    let age = now - cache.at;
    cache.hour
        && cache.tokens >= COMPACT_FROM_TOKENS
        && (COMPACT_AFTER..=COMPACT_UNTIL).contains(&age)
}

/// Whether Claude Code was told not to compact by itself: then it is not compacted unasked here either.
fn auto_compact_off(claude: &Path) -> bool {
    let read = |file: PathBuf| {
        let text = fs::read_to_string(file).ok()?;
        serde_json::from_str::<serde_json::Value>(&text).ok()
    };
    let beside = claude.parent().map(|home| home.join(".claude.json"));
    [
        Some(claude.join(".claude.json")),
        Some(claude.join("settings.json")),
        beside,
    ]
    .into_iter()
    .flatten()
    .filter_map(read)
    .any(|config| {
        let off = |name: &str| {
            let value = config.pointer(&format!("/env/{name}"));
            value
                .and_then(serde_json::Value::as_str)
                .is_some_and(|value| !matches!(value, "" | "0" | "false"))
        };
        config
            .get("autoCompactEnabled")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
            || off("DISABLE_AUTO_COMPACT")
            || off("DISABLE_COMPACT")
    })
}

/// Where the protocol's client says that its agent can load a conversation again.
fn loads(status_file: &Path) -> bool {
    status_file.with_extension("loads").exists()
}

fn modified(file: &Path) -> Option<SystemTime> {
    file.metadata().and_then(|m| m.modified()).ok()
}

pub(super) fn seconds_now() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
}

impl Workbench {
    /// Whether the agent of `pane` was stopped, and the next message starts it again.
    pub(in crate::workbench) fn rests(&self, pane: Id) -> bool {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter(|tab| tab.resting.is_some())
            .any(|tab| self.agent_pane(tab) == Some(pane))
    }

    /// The options of a terminal that waits to go on with the conversation `session` of the agent `key`, and the
    /// launch for it. None when that agent cannot go on with it.
    pub(in crate::workbench) fn resumed_options(
        &mut self,
        key: &str,
        session: &str,
        status_file: &Path,
        directory: Option<PathBuf>,
        cx: &App,
    ) -> Option<(Launch, SpawnOptions)> {
        self.started_options(key, Some(session), status_file, directory, None, cx)
    }

    /// [`Self::resumed_options`], or those of a new conversation without `session`. `say` is what the agent is told
    /// as it starts.
    pub(in crate::workbench) fn started_options(
        &mut self,
        key: &str,
        session: Option<&str>,
        status_file: &Path,
        directory: Option<PathBuf>,
        say: Option<&str>,
        cx: &App,
    ) -> Option<(Launch, SpawnOptions)> {
        let launches = self.launches();
        let mut launch = launches
            .iter()
            .find(|l| l.key.as_deref() == Some(key))?
            .clone();
        if let Some(session) = session {
            crate::acp::resume_in(&mut launch, &self.agents, &self.hook_program, key, session);
        }
        // A chat over the protocol has no other interface to go on in.
        if crate::acp::marker(status_file).exists() && !crate::acp::is_chat(&launch) {
            return None;
        }
        launch.directory = directory.filter(|d| d.is_dir());
        self.trust_hooks(&launch);
        let mut launch = self.with_visuals(launch, cx);
        // A chat over the protocol takes no prompt on its command line.
        if !crate::acp::is_chat(&launch) {
            launch.arguments.extend(say.map(str::to_owned));
        }
        let mut options = terminal_command(
            &launch,
            &self.hook_program,
            Some(status_file),
            launch.directory.clone(),
            self.session_roots.as_ref(),
        );
        let file = status_file.to_string_lossy().into_owned();
        options.environment.push((FILE_VARIABLE.to_owned(), file));
        self.report_from(&mut options);
        self.refuse_pictures(&mut options);
        self.keep_history(&mut options);
        Some((launch, options))
    }

    /// The command of `options`, held back until Return is pressed, under `screen`: what the program that was stopped
    /// last showed, where that is known.
    pub(in crate::workbench) fn held_back(mut options: SpawnOptions, screen: &str) -> SpawnOptions {
        if let Some((program, arguments)) = options.command.take() {
            let screen = screen.trim_end();
            let mut held: Vec<String> = ["-c", REST, "orcxide", screen, tr(RESTED), &program]
                .map(str::to_owned)
                .into();
            held.extend(arguments);
            options.command = Some(("sh".to_owned(), held));
        }
        options
    }

    /// Put a program in the place of the one of `pane`.
    pub(in crate::workbench) fn replace_program(
        &mut self,
        pane: Id,
        options: SpawnOptions,
        status_file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(old) = self.panes.get(&pane) else {
            return;
        };
        let title = old.title.clone();
        let focused = old.view.read(cx).is_focused(window);
        // A new terminal takes the keys as it is made; they stay where they were.
        let keys = window.focused(cx);
        old.view.clone().update(cx, |view, _| view.close());
        let (opened, session) = self.backend.spawn(options.clone(), None);
        self.put_pane(pane, opened, session, window, cx);
        if let Some(held) = self.panes.get_mut(&pane) {
            held.title = title;
            held.status_file = Some(status_file);
            held.born = Some(options);
        }
        if focused {
            if let Some(held) = self.panes.get(&pane) {
                held.view
                    .clone()
                    .update(cx, |view, cx| view.focus(window, cx));
            }
        } else if let Some(keys) = keys {
            keys.focus(window, cx);
        }
    }

    /// The tab whose agent is in `pane`.
    fn tab_of_agent(&self, pane: Id) -> Option<&crate::workbench::Tab> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let mut tabs = tabs.filter(|tab| tab.layout.panes().contains(&pane));
        tabs.next().filter(|tab| self.agent_pane(tab) == Some(pane))
    }

    fn set_resting(&mut self, pane: Id, resting: Option<String>) {
        let Some(tab) = self.tab_of_agent(pane).map(|tab| tab.id) else {
            return;
        };
        let mut tabs = self.workspaces.iter_mut().flat_map(|w| &mut w.tabs);
        if let Some(tab) = tabs.find(|t| t.id == tab) {
            tab.resting = resting;
        }
        self.remember();
    }

    /// What the transcript of the chat of `pane` says, read again when it changed.
    fn idle_facts(&mut self, pane: Id) -> Option<Facts> {
        let chat = self.chat_in(pane)?;
        let kind = chat.kind().to_owned();
        let status_file = chat.status_file.clone();
        let file = if let Ok(record) = fs::read_to_string(crate::acp::marker(&status_file)) {
            PathBuf::from(record.trim())
        } else if let Some(file) = chat.transcript() {
            file.to_path_buf()
        } else {
            let id = fs::read_to_string(session_file(&status_file)).ok()?;
            let roots = self.chat_roots(&self.chat_in(pane)?.agent)?;
            session_file_of(&roots, &kind, id.trim())?
        };
        let read = modified(&file)?;
        if let Some(facts) = self.care.rest.facts.get(&pane).filter(|f| f.read == read) {
            return Some(*facts);
        }
        let kind = if crate::acp::marker(&status_file).exists() {
            "acp"
        } else {
            &kind
        };
        let shown = chat_window(kind, &file, READ);
        let facts = Facts {
            read,
            background: !shown.background.is_empty(),
            scheduled: shown.scheduled,
            cache: shown.cache,
        };
        self.care.rest.facts.insert(pane, facts);
        Some(facts)
    }

    /// What ending or compacting the agent of `pane` now would lose or cut short; none when nothing would.
    pub(in crate::workbench) fn at_stake(&mut self, pane: Id, cx: &App) -> Option<Stake> {
        let Some(tab) = self.tab_of_agent(pane) else {
            return Some(Stake::NoAgent);
        };
        if tab.host.is_some() {
            return Some(Stake::OnHost);
        }
        let Some(chat) = self.chat_in(pane) else {
            return Some(Stake::NoChat);
        };
        let status_file = chat.status_file.clone();
        let over_protocol = crate::acp::marker(&status_file).exists();
        let kind = chat.kind().to_owned();
        if chat.typed() {
            return Some(Stake::TypedIntoShell);
        }
        if over_protocol && !loads(&status_file)
            || !over_protocol && !matches!(chat_transcript(&kind), Some("claude" | "codex"))
        {
            return Some(Stake::CannotResume);
        }
        if fs::read_to_string(session_file(&status_file)).map_or(true, |id| id.trim().is_empty()) {
            return Some(Stake::NoConversation);
        }
        if Status::read(&status_file) != Some(Status::Done) {
            return Some(Stake::AtWork);
        }
        if chat.waits_for_answer() {
            return Some(Stake::Question);
        }
        if self
            .sidebar
            .queued
            .get(&pane)
            .is_some_and(|q| !q.messages.is_empty())
        {
            return Some(Stake::Queued);
        }
        // What was typed or pasted into its terminal after its last turn may still be in its field.
        let Some(&began) = self.care.rest.began.get(&pane) else {
            return Some(Stake::NoTurnSeen);
        };
        let held = self.panes.get(&pane);
        let drafted = held.and_then(|held| held.view.read(cx).drafted());
        if drafted.is_some_and(|drafted| drafted > began) {
            return Some(Stake::Drafted);
        }
        if !self.agent_reads(pane, Some(&kind), cx) {
            return Some(Stake::NotReading);
        }
        if !crate::subagents::running(&status_file).is_empty() {
            return Some(Stake::Subagents);
        }
        let home = |directory: &Path| self.bots.list.iter().any(|bot| bot.home == directory);
        let in_home = self.workspaces.iter().any(|w| {
            w.path.as_deref().is_some_and(home)
                && w.tabs.iter().any(|t| t.layout.panes().contains(&pane))
        });
        // Answers, mail and automations are typed into the chats of a bot by themselves.
        if in_home {
            return Some(Stake::OfBot);
        }
        let session = self.panes.get(&pane).and_then(|held| held.session);
        if session.is_some_and(|session| self.workers().iter().any(|w| w.terminal == Some(session)))
        {
            return Some(Stake::Worker);
        }
        let at_work = |w: &crate::cli::Started| !matches!(w.status, Status::Done | Status::Failed);
        if self.chat_workers(pane).iter().any(at_work) {
            return Some(Stake::Workers);
        }
        match self.idle_facts(pane) {
            None => Some(Stake::Unreadable),
            Some(facts) if facts.background => Some(Stake::Background),
            Some(facts) if facts.scheduled => Some(Stake::Scheduled),
            Some(_) => None,
        }
    }

    /// Stop the agent of the chat of `pane`, and leave its terminal ready to go on with the conversation.
    pub(in crate::workbench) fn rest_chat(
        &mut self,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.end_and_resume(pane, true, window, cx)
    }

    /// The chats whose agent can be ended and started again now with nothing lost.
    pub(in crate::workbench) fn restartable(&mut self, cx: &App) -> Vec<Id> {
        let panes = self.workspaces.iter().flat_map(|workspace| &workspace.tabs);
        let mut panes: Vec<Id> = panes.flat_map(|tab| tab.layout.panes()).collect();
        panes.retain(|&pane| !self.rests(pane) && self.at_stake(pane, cx).is_none());
        panes
    }

    /// Start the agents of `panes` again in their conversations, so that they get what is set now. One that has
    /// something at stake by now is left running.
    pub(in crate::workbench) fn restart_chats(
        &mut self,
        panes: &[Id],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for &pane in panes {
            if self.at_stake(pane, cx).is_none() {
                self.end_and_resume(pane, false, window, cx);
            }
        }
    }

    /// End the agent of the chat of `pane` and go on with its conversation: at once, or with `held` once Return is
    /// pressed or a message is sent.
    fn end_and_resume(
        &mut self,
        pane: Id,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.tab_of_agent(pane) else {
            return false;
        };
        let (Some(key), Some(status_file)) = (tab.agent.clone(), tab.status_file.clone()) else {
            return false;
        };
        let Ok(session) = fs::read_to_string(session_file(&status_file)) else {
            return false;
        };
        let session = session.trim().to_owned();
        let shown = self.panes.get(&pane);
        let directory = shown.and_then(|shown| shown.view.read(cx).working_directory());
        let Some((_, mut options)) =
            self.resumed_options(&key, &session, &status_file, directory, cx)
        else {
            return false;
        };
        if held {
            let screen = self
                .panes
                .get(&pane)
                .map(|shown| shown.view.read(cx).screen_text());
            options = Self::held_back(options, &screen.unwrap_or_default());
        }
        self.replace_program(pane, options, status_file.clone(), window, cx);
        // Whatever the ending program said on its way out.
        let _ = report(&status_file, &["done".to_owned()]);
        self.set_resting(pane, held.then_some(session));
        cx.notify();
        true
    }

    /// Start the stopped agent of `pane` again, and do `then` once it takes input.
    pub(in crate::workbench) fn wake_chat(
        &mut self,
        pane: Id,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.care.rest.waking.contains(&pane) {
            return;
        }
        let tab = self.tab_of_agent(pane).and_then(|tab| {
            Some((
                tab.agent.clone()?,
                tab.status_file.clone()?,
                tab.resting.clone()?,
            ))
        });
        let held = self.panes.get(&pane);
        let directory = held.and_then(|held| held.view.read(cx).working_directory());
        let options = tab.and_then(|(key, status_file, session)| {
            let (launch, options) =
                self.resumed_options(&key, &session, &status_file, directory, cx)?;
            drop(launch);
            Some((options, status_file))
        });
        let Some((options, status_file)) = options else {
            self.say_not_sent(pane, crate::workbench::agent_input::MESSAGE_NOT_SENT, cx);
            return;
        };
        // Not idle again before it has had a turn.
        let _ = report(&status_file, &["running".to_owned()]);
        self.care.rest.began.remove(&pane);
        self.care.rest.waking.insert(pane);
        self.replace_program(pane, options, status_file, window, cx);
        self.set_resting(pane, None);
        self.when_it_reads(pane, then, window, cx);
        cx.notify();
    }

    fn when_it_reads(&self, pane: Id, then: Then, window: &Window, cx: &Context<Self>) {
        let Some(view) = self.panes.get(&pane).map(|held| held.view.downgrade()) else {
            return;
        };
        let reader = self.reader(self.chat_in(pane).map(super::Chat::kind));
        cx.spawn_in(window, async move |this, cx| {
            let (mut screen, mut still) = (None, 0);
            for _ in 0..LOOKS {
                cx.background_executor().timer(LOOK).await;
                let Ok(now) = view.read_with(cx, |view, _| view.prompting(&reader)) else {
                    break;
                };
                still = if now.is_some() && now == screen {
                    still + 1
                } else {
                    0
                };
                screen = now;
                if still >= SETTLED {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.care.rest.waking.remove(&pane);
                this.woken(pane, then, still >= SETTLED, window, cx);
            });
        })
        .detach();
    }

    fn woken(
        &mut self,
        pane: Id,
        then: Then,
        reads: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match then {
            Then::Say { value, reverse } => {
                // What was changed since it was pressed to send is not sent unasked.
                let same = self
                    .chat_in(pane)
                    .is_some_and(|chat| chat.composer.input.read(cx).value() == value);
                if reads && same {
                    self.with_chat(pane, |this| this.say(reverse, window, cx));
                } else {
                    self.say_not_sent(pane, crate::workbench::agent_input::MESSAGE_NOT_SENT, cx);
                }
            }
            Then::Compact if reads => {
                self.care.rest.rest_after.insert(pane, SystemTime::now());
                self.send_compaction(pane, cx);
            }
            Then::Compact => {}
        }
        cx.notify();
    }

    fn send_compaction(&mut self, pane: Id, cx: &Context<Self>) {
        // A structured chat takes commands during a turn, where this one is not to go.
        if self.chat_in(pane).is_some_and(Self::works) {
            return;
        }
        if let Some(chat) = self.chat_mut(pane) {
            chat.compacted_at.push(seconds_now());
        }
        self.with_chat(pane, |this| this.send_command("/compact".to_owned(), cx));
    }

    /// Note the turns of the agents, and stop and compact the chats that are due.
    pub(in crate::workbench) fn follow_idle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let agents: Vec<(Id, PathBuf, bool)> = tabs
            .filter_map(|tab| {
                let file = tab.status_file.clone()?;
                Some((self.agent_pane(tab)?, file, tab.resting.is_some()))
            })
            .collect();
        for (pane, file, resting) in &agents {
            if Status::read(file) == Some(Status::Working)
                && let Some(at) = modified(file)
            {
                self.care.rest.began.insert(*pane, at);
            }
            // Return was pressed in the terminal of a stopped agent.
            if *resting && self.agent_reads(*pane, None, cx) {
                self.set_resting(*pane, None);
                let _ = report(file, &["running".to_owned()]);
                self.care.rest.began.remove(pane);
            }
        }
        let panes: HashSet<Id> = agents.iter().map(|(pane, ..)| *pane).collect();
        self.care.rest.facts.retain(|pane, _| panes.contains(pane));
        self.care.rest.began.retain(|pane, _| panes.contains(pane));
        for (pane, file, resting) in agents {
            if self.chat_in(pane).is_none() || self.care.rest.waking.contains(&pane) {
                continue;
            }
            if self.stop_again(pane, &file, window, cx) {
                continue;
            }
            self.compact_when_due(pane, &file, resting, window, cx);
            let after = self.prefs.chat.idle_stop.after();
            let idle = || {
                let since = modified(&file).and_then(|at| at.elapsed().ok());
                since
                    .zip(after)
                    .is_some_and(|(since, after)| since >= after)
            };
            if !resting
                && !self.care.rest.waking.contains(&pane)
                && !self.care.rest.rest_after.contains_key(&pane)
                && idle()
                && self.at_stake(pane, cx).is_none()
            {
                self.rest_chat(pane, window, cx);
            }
        }
    }

    /// Stop again the agent that was started to compact, once it has; whether that is still waited for.
    fn stop_again(
        &mut self,
        pane: Id,
        status_file: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(&since) = self.care.rest.rest_after.get(&pane) else {
            return false;
        };
        let waited = since.elapsed().unwrap_or_default();
        // The cache is told of no more once the conversation was compacted.
        let compacted = self
            .idle_facts(pane)
            .is_some_and(|facts| facts.cache.is_none());
        if !compacted || Status::read(status_file) == Some(Status::Working) {
            if waited >= COMPACTION_WAIT {
                self.care.rest.rest_after.remove(&pane);
            }
            return true;
        }
        self.care.rest.rest_after.remove(&pane);
        let held = self.panes.get(&pane);
        // Someone went on in it meanwhile.
        let used = held.is_some_and(|held| held.view.read(cx).typed());
        let queued = self
            .sidebar
            .queued
            .get(&pane)
            .is_some_and(|q| !q.messages.is_empty());
        let done = Status::read(status_file) == Some(Status::Done);
        if done && !used && !queued && self.prefs.chat.idle_stop.after().is_some() {
            self.rest_chat(pane, window, cx);
        }
        true
    }

    fn compact_when_due(
        &mut self,
        pane: Id,
        status_file: &Path,
        resting: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let claude = self
            .chat_in(pane)
            .is_some_and(|chat| chat.kind() == "claude" && chat.spent.is_none());
        if !self.prefs.chat.idle_compaction || !claude || crate::acp::marker(status_file).exists() {
            return;
        }
        // Cheap before the transcript is read: a cache is as old as the turn that filled it.
        let quiet = modified(status_file).and_then(|at| at.elapsed().ok());
        if quiet.is_none_or(|quiet| quiet.as_secs() < 1800) {
            return;
        }
        let Some(cache) = self.idle_facts(pane).and_then(|facts| facts.cache) else {
            return;
        };
        if !compaction_due(cache, seconds_now())
            || self.care.rest.compacted.get(&pane) == Some(&cache.at)
        {
            return;
        }
        let agent = self.chat_in(pane).map(|chat| chat.agent.clone());
        let off = agent
            .and_then(|agent| self.chat_roots(&agent))
            .is_some_and(|roots| auto_compact_off(&roots.claude));
        if off {
            return;
        }
        // A stopped agent is safe to start; only what waits to be sent holds that back.
        let held_back = if resting {
            let queued = self.sidebar.queued.get(&pane);
            queued.is_some_and(|q| !q.messages.is_empty())
        } else {
            self.at_stake(pane, cx).is_some()
        };
        if held_back {
            return;
        }
        self.care.rest.compacted.insert(pane, cache.at);
        if resting {
            self.wake_chat(pane, Then::Compact, window, cx);
        } else {
            self.send_compaction(pane, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PromptCache, compaction_due};

    #[test]
    fn a_long_cache_of_an_hour_is_compacted_near_its_end() {
        let cache = PromptCache {
            at: 1000,
            hour: true,
            tokens: 200_000,
        };
        assert!(!compaction_due(cache, 1000 + 3239));
        assert!(compaction_due(cache, 1000 + 3240));
        assert!(compaction_due(cache, 1000 + 3480));
        assert!(!compaction_due(cache, 1000 + 3481));
        let short = PromptCache {
            hour: false,
            ..cache
        };
        let small = PromptCache {
            tokens: 199_999,
            ..cache
        };
        assert!(!compaction_due(short, 1000 + 3240));
        assert!(!compaction_due(small, 1000 + 3240));
    }
}
