// The words of the banner over a restored terminal are ported from Orca (https://github.com/stablyai/orca), commit
// f1b336028: src/renderer/src/components/terminal-pane/session-restore/SessionRestoredBanner.tsx; what an interrupted
// agent is asked, from commit 2f15851a3: src/shared/agent-session/lifecycle/stopping/agent-session-restart-continuation.ts.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Bringing back the window the daemon remembers.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_protocol::Conversation;
use orcxide_terminal::SpawnOptions;

use super::{Tab, Workbench};
use crate::backend::Missing;
use crate::i18n::tr;
use crate::launch::Launch;
use crate::layout::Id;
use crate::saved::{OnHost, Saved, SavedTab};
use crate::status::{Status, keep_session};

/// What an agent is asked when its turn was cut off, as Orca asks it
/// (`src/shared/agent-session/lifecycle/stopping/agent-session-restart-continuation.ts`, commit 2f15851a3).
pub(super) const CARRY_ON: &str = "orcxide restarted, so your previous reply was cut off partway through. Before continuing, \
    check whether your most recent action completed — don't repeat it if it did. Then carry on.";

/// What came back of a remembered tab.
#[derive(Default)]
struct Panes {
    /// The pane of each remembered session.
    shown: HashMap<Id, Id>,
    /// The sessions that run a new program, as theirs was lost.
    anew: HashSet<Id>,
    /// What was started again in the pane of the program the tab was opened for.
    again: Option<Again>,
    /// Where on its host the agent of the tab is now, when that changed.
    moved: Option<OnHost>,
    /// The agent was cut off, and is offered to be asked to carry on.
    to_resume: bool,
}

struct Again {
    name: String,
    agent: Option<String>,
    host: Option<OnHost>,
    status_file: Option<PathBuf>,
}

/// What is said over a terminal that was brought back with its agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Banner {
    Restored,
    Unavailable,
}

impl Banner {
    const fn text(self) -> &'static str {
        match self {
            Self::Restored => "--- session restored ---",
            Self::Unavailable => "--- previous session unavailable, started fresh ---",
        }
    }
}

/// A lost session.
struct Was<'a> {
    session: Id,
    saved: &'a SavedTab,
    /// Given when the program of the session was the one the tab was opened for.
    tab: Option<&'a SavedTab>,
    workspace: Option<&'a Path>,
    conversation: Option<Conversation>,
    /// Where the program was.
    directory: Option<PathBuf>,
    /// The agent was in the middle of a turn when its program was lost.
    interrupted: bool,
}

struct Resumption {
    /// Absent when the agent is not installed.
    launch: Option<Launch>,
    /// The agent and its conversation, when that is taken up.
    goes_on: Option<(String, String)>,
    banner: Banner,
    /// Cut off, and not asked to carry on by itself.
    offered: bool,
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
            let mut back = Vec::new();
            let mut chats = Vec::new();
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let path = workspace.path.as_deref();
                let saved_chat = tab.chat;
                let layout = tab.layout.panes();
                let Some(tab) = self.restore_tab(tab, path, window, cx) else {
                    back.push(None);
                    continue;
                };
                if index <= workspace.current {
                    self.workspaces[at].current = self.workspaces[at].tabs.len();
                }
                back.push(Some(tab.id));
                // The panes keep their places in the layout, whatever their numbers now are.
                let place = saved_chat.and_then(|chat| layout.iter().position(|&s| s == chat));
                chats.extend(place.and_then(|at| Some((tab.id, *tab.layout.panes().get(at)?))));
                self.workspaces[at].tabs.push(tab);
            }
            for (tab, pane) in chats {
                self.restore_chat(tab, pane, window, cx);
            }
            let files: Vec<Id> = workspace
                .files
                .iter()
                .map(|file| {
                    let id = self.reopen_file(at, &file.path, file.preview, window, cx);
                    self.restore_pin(id, file.pinned);
                    self.restore_untitled(id, file);
                    id
                })
                .collect();
            if let Some(saved) = &workspace.groups {
                self.restore_groups(at, saved, &back, &files);
            }
            self.workspaces[at].unseen = true;
            if number == saved.active && (!self.workspaces[at].tabs.is_empty() || !files.is_empty())
            {
                self.active = at;
            }
        }
        if let Some(floating) = &saved.floating {
            self.restore_floating(floating, window, cx);
        }
        self.rebind_workers();
        // The one that was shown may be gone: show another that lives.
        self.browser.kept.clone_from(&saved.browser);
        if self.workspace().tabs.is_empty()
            && self.files_here().next().is_none()
            && let Some(index) = self.workspaces.iter().position(|w| !w.tabs.is_empty())
        {
            self.active = index;
        }
        if self.tab().is_some() || self.files_here().next().is_some() {
            self.workspace_mut().unseen = false;
            self.bring_focused_forward();
            self.settle_chat();
            self.focus_active(window, cx);
            self.read_chat(window, cx);
            for pane in self.shown_chats() {
                self.with_chat(pane, |this| this.read_question(window, cx));
            }
        }
    }

    /// Give the workers and runs of the terminals that were brought back to their new ones.
    fn rebind_workers(&mut self) {
        let moved = std::mem::take(&mut self.care.moved);
        let Some(store) = self.bots.automations.as_ref().filter(|_| !moved.is_empty()) else {
            return;
        };
        let daemon = orcxide_protocol::runtime_directory().map_or_else(
            || "0".to_owned(),
            |directory| crate::backend::daemon_since(&directory),
        );
        if let Err(error) = crate::cli::follow_restart(store, &daemon, &moved) {
            self.sidebar.report(error);
        }
    }

    /// Bring back what a daemon keeps into a window that ran its terminals itself until now. What it has stays,
    /// and stays in front.
    pub(super) fn take_up_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut saved) = self.backend.load_layout() else {
            return;
        };
        if self.is_secondary() {
            return;
        }
        for workspace in &mut saved.workspaces {
            let here = self.workspaces.iter().find(|w| w.path == workspace.path);
            if here.is_some_and(|here| !here.tabs.is_empty()) {
                // The groups of the tabs that are here stay as they are.
                workspace.groups = None;
            }
            let open = self.saved_files(workspace.path.as_deref());
            workspace
                .files
                .retain(|file| !open.iter().any(|open| open.path == file.path));
        }
        let front = self.workspace().path.clone();
        let current: Vec<(Option<PathBuf>, usize)> = self
            .workspaces
            .iter()
            .filter(|w| !w.tabs.is_empty())
            .map(|w| (w.path.clone(), w.current))
            .collect();
        self.restore(&saved, window, cx);
        for (path, current) in current {
            let at = self.workspace_of(path);
            self.workspaces[at].current = current;
        }
        self.show_workspace(front, window, cx);
        self.reopen_windows(&saved, cx);
    }

    /// Attach the tab `id` again, or start anew what was lost of it, as a window that is opened does.
    pub(super) fn bring_back_tab(
        &mut self,
        id: Id,
        workspace: Option<&Path>,
        saved: &SavedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let find = |this: &Self| {
            this.workspaces
                .iter()
                .enumerate()
                .find_map(|(at, w)| Some((at, w.tabs.iter().position(|tab| tab.id == id)?)))
        };
        if find(self).is_none() {
            return;
        }
        let Some(mut tab) = self.restore_tab(saved, workspace, window, cx) else {
            return;
        };
        // Restoring a tab touches no other.
        let Some((at, index)) = find(self) else {
            return;
        };
        let old = &self.workspaces[at].tabs[index];
        tab.id = id;
        tab.unread = old.unread;
        tab.idle_since = old.idle_since;
        let was = old.layout.panes();
        let now = tab.layout.panes();
        let chat = self.chat_pane_of(old);
        for (number, pane) in was.iter().enumerate() {
            self.close_chat_of(*pane, cx);
            if let Some(draft) = self.sidebar.unsent.remove(pane)
                && let Some(new) = now.get(number)
            {
                self.sidebar.unsent.insert(*new, draft);
            }
            if let Some(draft) = self.sidebar.drafts.remove(pane)
                && let Some(new) = now.get(number)
            {
                self.sidebar.drafts.insert(*new, draft);
            }
            self.panes.remove(pane);
        }
        self.workspaces[at].tabs[index] = tab;
        let chat = chat.and_then(|chat| now.get(was.iter().position(|&p| p == chat)?));
        if let Some(&pane) = chat {
            self.restore_chat(id, pane, window, cx);
        }
    }

    /// The same for a terminal of the floating panel, which keeps its pane.
    pub(super) fn bring_back_floating(
        &mut self,
        pane: Id,
        session: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (opened, number) = match self.backend.attach(session) {
            Ok(opened) => (Ok(opened), Some(session)),
            Err(Missing::Lost(lost)) => {
                let mut options = self.floating_shell();
                if let Some(directory) = lost.directory.filter(|d| d.is_dir()) {
                    options.working_directory = Some(directory);
                }
                self.refuse_pictures(&mut options);
                self.backend.restore(options, session)
            }
            Err(Missing::Gone) => return,
        };
        self.put_pane(pane, opened, number, window, cx);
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
                Err(Missing::Lost(lost)) => {
                    let tab = (first == Some(session)).then_some(saved);
                    // The file says what was last heard of, where a restart of the machine left it.
                    let interrupted = tab.is_some_and(|tab| {
                        let told = tab.status_file.as_deref().and_then(Status::read);
                        told.map_or(tab.working, |status| status == Status::Working)
                    });
                    let was = Was {
                        session,
                        saved,
                        tab,
                        workspace,
                        conversation: lost.conversation,
                        directory: lost.directory,
                        interrupted,
                    };
                    self.start_anew(&was, &mut panes, window, cx);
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
        self.restore_pane_titles(saved, &panes.shown);
        self.restore_queues(saved, &panes.shown, &panes.anew);
        self.restore_message_drafts(saved, &panes.shown);
        self.restore_hibernated(saved, &panes.shown, &panes.anew);
        let active = panes
            .shown
            .get(&saved.active)
            .copied()
            .unwrap_or_else(|| layout.panes()[0]);
        // The program the tab was opened for went with its pane: the tab is no longer named after it.
        let replaced = first.is_some_and(|first| panes.anew.contains(&first));
        let (name, status_file, agent, host) = match panes.again {
            Some(again) => (Some(again.name), again.status_file, again.agent, again.host),
            None if replaced => (None, None, None, None),
            None => (
                saved.title.clone(),
                saved.status_file.clone(),
                reported,
                panes.moved.or_else(|| saved.host.clone()),
            ),
        };
        let goes_on = !replaced || status_file.is_some();
        let resting = saved.resting.clone().filter(|_| goes_on);
        Some(Tab {
            to_resume: goes_on && (saved.to_resume || panes.to_resume),
            id: self.next_id(),
            name,
            custom_title: saved.custom_title.clone(),
            chat_name: saved.chat_name.clone(),
            host,
            status: status_file.as_deref().and_then(Status::read),
            status_file,
            unread: false,
            agent,
            idle_since: None,
            resting,
            layout,
            active,
            zoomed: saved.zoomed,
            pinned: saved.pinned,
            color: saved.color.clone(),
            cleared: saved.cleared,
        })
    }

    /// Start a program in the place of a lost one: the agent in the conversation it was in, or else what there was.
    fn start_anew(
        &mut self,
        was: &Was<'_>,
        panes: &mut Panes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rest_anew(was, panes, window, cx) || self.sleep_anew(was, panes, window, cx) {
            return;
        }
        // What the lost program said is about nothing now.
        for file in was.tab.iter().flat_map(|tab| &tab.status_file) {
            let _ = fs::remove_file(file);
        }
        // A terminal of an SSH host is opened on the host again, or not at all: it must not turn into one of here.
        let remote = was
            .tab
            .and_then(|tab| Some((tab.host.as_ref()?, tab.title.as_ref()?)));
        // The first agent of a tab is the one the tab is for.
        let free = was.tab.is_some() || panes.again.is_none();
        let resumed = (free && remote.is_none())
            .then(|| self.resumption(was))
            .flatten();
        panes.to_resume |= resumed.as_ref().is_some_and(|resumed| resumed.offered);
        let (launch, banner) = if let Some((host, name)) = remote {
            let Some(launch) = self.again_on_host(host, name) else {
                return;
            };
            (Some(launch), None)
        } else if let Some(resumed) = &resumed {
            (resumed.launch.clone(), Some(resumed.banner))
        } else {
            (None, None)
        };
        let directory = was.workspace.filter(|d| d.is_dir()).map(Path::to_path_buf);
        let (mut options, status_file) = if let Some(launch) = &launch {
            self.launch_options(launch, directory, cx)
        } else {
            let shell = SpawnOptions {
                command: self.local_shell(),
                working_directory: directory,
                environment: Vec::new(),
            };
            (shell, None)
        };
        let reports_in = self.report_from(&mut options);
        self.refuse_pictures(&mut options);
        // Which conversation it goes on with is known before the agent says so.
        if let Some(file) = &status_file
            && let Some((agent, id)) = resumed.as_ref().and_then(|r| r.goes_on.as_ref())
        {
            let _ = keep_session(file, agent, id);
        }
        let (opened, number) = self.backend.restore(options, was.session);
        // Only an agent that goes on in its conversation takes its work with it.
        let goes_on = resumed.as_ref().is_some_and(|r| r.goes_on.is_some());
        let old = was.tab.and_then(|tab| tab.status_file.clone());
        if goes_on && let (Some(to), Some(old), Some(new)) = (number, old, &status_file) {
            self.care.moved.push(crate::cli::Moved {
                from: was.session,
                to,
                status: (old, new.clone()),
            });
        }
        let pane = self.add_pane(opened, number, window, cx);
        if let Some(added) = self.panes.get_mut(&pane) {
            added.status_file = reports_in;
            added.banner = banner;
        }
        panes.shown.insert(was.session, pane);
        panes.anew.insert(was.session);
        if free && let Some(launch) = launch {
            let name = was.tab.and_then(|tab| tab.title.clone());
            panes.again = Some(Again {
                name: name.unwrap_or(launch.name),
                agent: launch.key,
                host: launch.host,
                status_file,
            });
        }
    }

    /// An agent that was stopped in its pane stays stopped until its tab is shown.
    fn sleep_anew(
        &mut self,
        was: &Was<'_>,
        panes: &mut Panes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let saved = was.saved;
        let asleep = saved.hibernated.iter().find(|(s, _)| *s == was.session);
        let Some((_, asleep)) = asleep.cloned() else {
            return false;
        };
        let reports = saved.pane_status.iter().find(|(s, _)| *s == was.session);
        let Some((_, file)) = reports.cloned() else {
            return false;
        };
        let host = saved
            .host
            .as_ref()
            .filter(|_| saved.status_file.as_ref() == Some(&file));
        let Some((options, place)) = self.going_on(host, &asleep, &file, cx) else {
            return false;
        };
        let options = Self::held_back(options, "");
        panes.moved = place.or_else(|| panes.moved.take());
        let (opened, number) = self.backend.restore(options.clone(), was.session);
        let pane = self.add_pane(opened, number, window, cx);
        if let Some(added) = self.panes.get_mut(&pane) {
            added.status_file = Some(file.clone());
            added.born = Some(options);
        }
        self.note_asleep(pane, asleep, &file);
        panes.shown.insert(was.session, pane);
        true
    }

    /// A stopped agent stays stopped: what waited to go on with its conversation is started again.
    fn rest_anew(
        &mut self,
        was: &Was<'_>,
        panes: &mut Panes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(saved) = was.tab else {
            return false;
        };
        let (Some(session), Some(agent), Some(status_file)) =
            (&saved.resting, &saved.agent, &saved.status_file)
        else {
            return false;
        };
        // Its directory may have gone with a restart of the machine.
        self.status_path();
        let directory = was.directory.clone();
        let Some((launch, options)) =
            self.resumed_options(agent, session, status_file, directory, cx)
        else {
            return false;
        };
        let base = agent.split(':').next().unwrap_or(agent);
        let _ = keep_session(status_file, base, session);
        let _ = crate::status::report(status_file, &["done".to_owned()]);
        let options = Self::held_back(options, "");
        let (opened, number) = self.backend.restore(options.clone(), was.session);
        let pane = self.add_pane(opened, number, window, cx);
        if let Some(added) = self.panes.get_mut(&pane) {
            added.status_file = Some(status_file.clone());
            added.born = Some(options);
        }
        panes.shown.insert(was.session, pane);
        panes.anew.insert(was.session);
        panes.again = Some(Again {
            name: saved.title.clone().unwrap_or(launch.name),
            agent: launch.key,
            host: None,
            status_file: Some(status_file.clone()),
        });
        true
    }

    /// How the conversation of a lost session is taken up again.
    fn resumption(&mut self, was: &Was<'_>) -> Option<Resumption> {
        let conversation = was.conversation.as_ref()?;
        let agent = conversation.agent.as_str();
        // The account the tab was started with, when it was for this agent.
        let key = was
            .tab
            .and_then(|tab| tab.agent.as_deref())
            .filter(|key| key.split(':').next() == Some(agent))
            .unwrap_or(agent);
        let launches = self.launches();
        let keyed = |key: &str| launches.iter().find(|l| l.key.as_deref() == Some(key));
        let found = keyed(key).or_else(|| {
            keyed("opencode").filter(|l| agent == "opencode2" && crate::opencode::is_2(&l.program))
        });
        let Some(mut launch) = found.cloned() else {
            return Some(Resumption {
                launch: None,
                goes_on: None,
                banner: Banner::Unavailable,
                offered: false,
            });
        };
        let there = conversation.transcript.as_ref().is_none_or(|t| t.exists());
        if there {
            let (agents, orcxide) = (&self.agents, &self.hook_program);
            crate::acp::resume_in(&mut launch, agents, orcxide, key, &conversation.id);
        }
        let directory = was.directory.clone().filter(|d| d.is_dir());
        let bots = self.bots.store.as_ref();
        let bot = directory.as_ref().and_then(|d| bots?.of_home(d));
        self.told_by_bot(&mut launch, bot.as_ref(), there);
        launch.directory = directory;
        // Both take a prompt after the conversation they go on with.
        let cut_off = there && was.interrupted && matches!(launch.id, Some("claude" | "codex"));
        if cut_off && self.prefs.chat.resume_interrupted {
            launch.prompt = Some(CARRY_ON.to_owned());
        }
        Some(Resumption {
            offered: cut_off && !self.prefs.chat.resume_interrupted,
            goes_on: there.then(|| (agent.to_owned(), conversation.id.clone())),
            launch: Some(launch),
            banner: if there {
                Banner::Restored
            } else {
                Banner::Unavailable
            },
        })
    }

    /// The frame of a pane, with the banner of one that was brought back: it goes at the first key or press.
    pub(super) fn pane_frame(&self, id: Id, cx: &Context<Self>) -> Div {
        let frame = div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.codex_server_banner(id, cx));
        let Some(banner) = self.panes.get(&id).and_then(|pane| pane.banner) else {
            return frame;
        };
        let used = cx.listener(move |this, _: &KeyDownEvent, _, cx| this.dismiss_banner(id, cx));
        let pressed =
            cx.listener(move |this, _: &MouseDownEvent, _, cx| this.dismiss_banner(id, cx));
        frame
            .capture_key_down(used)
            .capture_any_mouse_down(pressed)
            .child(
                div()
                    .flex_none()
                    .px_1p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .debug_selector(move || format!("banner-{banner:?}"))
                    .child(tr(banner.text())),
            )
    }

    fn dismiss_banner(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get_mut(&id)
            && pane.banner.take().is_some()
        {
            cx.notify();
        }
    }
}
