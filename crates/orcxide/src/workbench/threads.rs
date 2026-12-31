//! The Threads section of the sidebar: every conversation with an agent, those that run and those that were closed.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7, under
//! `src/renderer/src/components/sidebar/threads/`: `SidebarThreads.tsx`, `sidebar-threads.ts`, `start-thread.ts`,
//! `use-thread-opening.ts`, `reopen-thread.ts` and `use-delete-thread.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

#[cfg(test)]
mod tests;
mod view;

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::{SavedThread, SeenThread, Session, Threads, session_cache, sessions};

use super::bot_items::Picking;
use super::children::worker_waits;
use super::confirm::{Choice, Confirmation, Line};
use super::{Tab, Workbench};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::said::first_request;
use crate::status::{Status, session_file};

pub(super) use view::Display;

/// The longest title that is kept.
const TITLE: usize = 120;

/// What the section holds.
#[derive(Default)]
pub(super) struct ThreadList {
    book: Threads,
    /// Where the book is written; nowhere without this.
    file: Option<PathBuf>,
    /// The folder a thread is started in that belongs to no project.
    home: Option<PathBuf>,
    open: Vec<Row>,
    done: Vec<Row>,
    /// The rows under "Done" are shown.
    done_shown: bool,
    snoozed: Vec<Row>,
    snoozed_shown: bool,
    /// The thread whose time of waking is being picked.
    picking: Option<(String, Picking)>,
}

impl Row {
    pub(super) fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub(super) const fn pane(&self) -> Option<Id> {
        self.pane
    }

    pub(super) const fn status(&self) -> Option<Status> {
        self.status
    }

    pub(super) const fn at(&self) -> u64 {
        self.at
    }

    /// It asks something, failed or has something unread: it is never left behind "Show more".
    pub(super) const fn needs_the_eye(&self) -> bool {
        self.unread || matches!(self.status, Some(Status::Waiting | Status::Failed))
    }
}

impl ThreadList {
    /// The time that is being picked for the thread `key`.
    pub(super) fn picking_of(&mut self, key: &str) -> Option<&mut Picking> {
        self.picking
            .as_mut()
            .filter(|(picked, _)| picked == key)
            .map(|(_, picking)| picking)
    }

    /// The threads that are open and those under "Done", the latest first.
    pub(super) fn listed(&self) -> (&[Row], &[Row]) {
        (&self.open, &self.done)
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Row> {
        self.open.iter().chain(&self.done).chain(&self.snoozed)
    }

    /// The snoozed threads, and whether they are unfolded.
    pub(super) fn snoozed(&self) -> (&[Row], bool) {
        (&self.snoozed, self.snoozed_shown)
    }

    pub(super) const fn toggle_snoozed(&mut self) {
        self.snoozed_shown = !self.snoozed_shown;
    }

    pub(super) const fn done_shown(&self) -> bool {
        self.done_shown
    }

    pub(super) const fn toggle_done(&mut self) {
        self.done_shown = !self.done_shown;
    }

    pub(super) fn home_folder(&self) -> Option<PathBuf> {
        let home = self.home.clone();
        home.filter(|home| fs::create_dir_all(home).is_ok())
    }

    /// The list kept beside `file`, the arrangement of the window.
    pub(super) fn beside(file: &Path) -> (Self, Option<String>) {
        let kept = file.with_file_name("threads.json");
        let mut list = Self {
            home: Some(file.with_file_name("threads").join("home")),
            ..Self::default()
        };
        // A file that cannot be read is not written over.
        match Threads::load(&kept) {
            Ok(book) => {
                list.book = book;
                list.file = Some(kept);
                (list, None)
            }
            Err(error) => (list, Some(format!("{}: {error}", kept.display()))),
        }
    }
}

/// What a row says of a snooze.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Snooze {
    #[default]
    No,
    /// In milliseconds since 1970.
    Until(u64),
    /// It came back, and was not looked at since.
    Woke,
}

impl Snooze {
    const fn of(saved: &SavedThread) -> Self {
        match saved.snoozed_until {
            0 if saved.woke => Self::Woke,
            0 => Self::No,
            until => Self::Until(until),
        }
    }

    const fn until(self) -> Option<u64> {
        match self {
            Self::Until(until) => Some(until),
            _ => None,
        }
    }
}

/// A thread as it is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    key: String,
    workspace: PathBuf,
    agent: String,
    title: String,
    at: u64,
    /// The terminal that has it; none when it is closed.
    pane: Option<Id>,
    status: Option<Status>,
    unread: bool,
    done: bool,
    /// It is in the book, so that it can be moved to Done and deleted.
    kept: bool,
    /// How long ago, as last drawn; for a snoozed one, how long until it is back.
    ago: String,
    snooze: Snooze,
}

/// A conversation that a terminal of some window shows.
pub(super) struct Live {
    seen: SeenThread,
    pane: Id,
    status: Option<Status>,
    unread: bool,
    /// The agent has said something of itself: it is worth keeping.
    heard: bool,
}

/// Why a closed thread cannot be continued.
const NO_RESUME: &str = "This terminal agent did not provide a resumable conversation.";
const UNAVAILABLE: &str = "That workspace is unavailable. Choose another workspace.";
const MISSING: &str = "This conversation is unavailable in Session History.";

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

fn read_word(file: &Path) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    Some(text.trim().to_owned()).filter(|word| !word.is_empty())
}

impl Workbench {
    /// Read the book of threads that is kept beside the arrangement of the window.
    pub(super) fn keep_threads_beside(&mut self, file: &Path) {
        let (list, problem) = ThreadList::beside(file);
        self.kept.threads = list;
        if let Some(problem) = problem {
            self.sidebar.report(problem);
        }
    }

    /// The conversations in the terminals of this window.
    pub(super) fn seen_threads(&self, cx: &App) -> Vec<Live> {
        let workers = self.worker_sessions();
        let mut live = Vec::new();
        for workspace in &self.workspaces {
            let Some(path) = &workspace.path else {
                continue;
            };
            for tab in workspace
                .tabs
                .iter()
                .filter(|tab| !self.is_worker(tab, &workers))
            {
                live.extend(
                    tab.layout
                        .panes()
                        .into_iter()
                        .filter_map(|pane| self.seen_thread(path, tab, pane, cx)),
                );
            }
        }
        live
    }

    fn seen_thread(&self, path: &Path, tab: &Tab, id: Id, cx: &App) -> Option<Live> {
        let pane = self.panes.get(&id)?;
        let file = pane.status_file.as_deref()?;
        let launched = tab.status_file.as_deref() == Some(file);
        let agent = launched
            .then(|| tab.agent.clone())
            .flatten()
            .or_else(|| pane.recognised.map(str::to_owned))
            .or_else(|| read_word(&file.with_extension("agent")))?;
        let session = read_word(&session_file(file));
        let status = pane.status;
        let heard = session.is_some() || status.is_some_and(|status| status != Status::Running);
        let made = self
            .agents
            .name_tabs
            .then(|| self.inbox.titles.get(&tab.id));
        let name = tab
            .custom_title
            .clone()
            .or_else(|| made.flatten().cloned())
            .or_else(|| first_request(file).map(|text| crate::said::cut(&text, TITLE)));
        let view = pane.view.read(cx);
        let seen = SeenThread {
            workspace: path.to_owned(),
            agent,
            untitled: name.is_none(),
            title: name.unwrap_or_else(|| tr("New thread").to_owned()),
            named: tab.custom_title.is_some(),
            session,
            pane: file.display().to_string(),
            directory: view.working_directory(),
            at: fs::metadata(file)
                .and_then(|file| file.modified())
                .ok()
                .map(millis),
            turn: (status == Some(Status::Working))
                .then(|| pane.since.map(|since| since * 1000))
                .flatten(),
            protected: tab.unread
                || matches!(
                    status,
                    None | Some(Status::Working | Status::Waiting | Status::Running)
                ),
        };
        let children = self.sidebar.children.get(&tab.id);
        let status = if children.is_some_and(|children| worker_waits(children)) {
            Some(Status::Waiting)
        } else {
            status
        };
        Some(Live {
            seen,
            pane: id,
            status,
            unread: tab.unread,
            heard,
        })
    }

    /// Whether what happens in `path` is kept from the list: the homes of bots and what is made under them.
    fn threadless(&self, path: &Path) -> bool {
        self.bots.list.iter().any(|bot| path.starts_with(&bot.home)) || self.under_a_bot(path)
    }

    /// Whether a thread of `path` can still be opened.
    fn holds_threads(&self, path: &Path, listed: &HashSet<PathBuf>) -> bool {
        !self.threadless(path)
            && (listed.contains(path) || self.kept.threads.home.as_deref() == Some(path))
    }

    /// Keep what the terminals show in the book, and list it anew. Only the main window lists threads, and only
    /// while the section is shown.
    pub(super) fn note_threads(&mut self, cx: &mut Context<Self>) {
        if self.is_secondary() || !(self.sections().threads || self.unified()) {
            self.kept.threads.open.clear();
            self.kept.threads.done.clear();
            self.kept.threads.snoozed.clear();
            return;
        }
        let now = millis(SystemTime::now());
        let mut live = self.seen_threads(cx);
        for other in self.other_windows(cx) {
            live.extend(other.workbench.read(cx).seen_threads(cx));
        }
        live.retain(|live| !self.threadless(&live.seen.workspace));
        let mut shown = BTreeSet::new();
        let mut rows = Vec::new();
        for live in live {
            let key = live.seen.key();
            let kept = live.heard || self.kept.threads.book.get(&key).is_some();
            let saved = if kept {
                let Some(saved) = self.kept.threads.book.observe(&live.seen, now) else {
                    continue;
                };
                Some(saved)
            } else {
                None
            };
            if !shown.insert(key.clone()) {
                continue;
            }
            let seen = live.seen;
            let done = saved.as_ref().is_some_and(SavedThread::done);
            let snooze = saved.as_ref().map_or_default(Snooze::of);
            let (title, at) = saved.map_or_else(
                || (seen.title.clone(), seen.at.unwrap_or(now)),
                |s| (s.title, s.at),
            );
            rows.push(Row {
                key,
                workspace: seen.workspace,
                agent: seen.agent,
                title,
                at,
                pane: Some(live.pane),
                status: live.status,
                unread: live.unread,
                done,
                kept,
                ago: String::new(),
                snooze,
            });
        }
        let listed: HashSet<PathBuf> = self.sidebar.worktree_paths().into_iter().collect();
        for saved in self.kept.threads.book.closed(&shown, now) {
            if !self.holds_threads(&saved.workspace, &listed) {
                continue;
            }
            rows.push(Row {
                snooze: Snooze::of(&saved),
                done: saved.done(),
                key: saved.key,
                workspace: saved.workspace,
                agent: saved.agent,
                title: saved.title,
                at: saved.at,
                pane: None,
                status: None,
                unread: false,
                kept: true,
                ago: String::new(),
            });
        }
        rows.sort_by_key(|row| std::cmp::Reverse(row.at));
        for row in &mut rows {
            row.ago = match row.snooze {
                Snooze::Woke => tr("Woke").to_owned(),
                Snooze::Until(until) if until > now => view::wakes_in(until, now),
                _ => view::ago(row.at, now),
            };
        }
        let (mut snoozed, rows): (Vec<Row>, Vec<Row>) = rows
            .into_iter()
            .partition(|row| row.snooze.until().is_some_and(|until| until > now));
        // The soonest to be back first.
        snoozed.sort_by_key(|row| row.snooze.until());
        let (done, open): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|row| row.done);
        if open != self.kept.threads.open
            || done != self.kept.threads.done
            || snoozed != self.kept.threads.snoozed
        {
            self.kept.threads.open = open;
            self.kept.threads.done = done;
            self.kept.threads.snoozed = snoozed;
            cx.notify();
        }
        self.write_threads();
    }

    fn write_threads(&mut self) {
        if let Some(file) = &self.kept.threads.file
            && let Err(error) = self.kept.threads.book.save(file)
        {
            self.sidebar.report(format!("{}: {error}", file.display()));
        }
    }

    fn thread(&self, key: &str) -> Option<&Row> {
        self.kept
            .threads
            .open
            .iter()
            .chain(&self.kept.threads.done)
            .chain(&self.kept.threads.snoozed)
            .find(|row| row.key == key)
    }

    /// Move a thread to Done, or back.
    pub(super) fn set_thread_done(&mut self, key: &str, done: bool, cx: &mut Context<Self>) {
        self.kept
            .threads
            .book
            .set_done(key, done, millis(SystemTime::now()));
        self.write_threads();
        self.note_threads(cx);
        cx.notify();
    }

    /// Keep the notifications of a thread quiet until `until`, or end that without one.
    pub(super) fn snooze_thread(&mut self, key: &str, until: Option<u64>, cx: &mut Context<Self>) {
        self.kept
            .threads
            .book
            .snooze(key, until, millis(SystemTime::now()));
        self.kept.threads.picking = None;
        self.write_threads();
        self.note_threads(cx);
        cx.notify();
    }

    /// Whether the thread of the tab `id` is snoozed, so that what it says is kept quiet. What it asks, and a
    /// failure, end the snooze instead, as in Orca.
    pub(super) fn thread_keeps_quiet(&mut self, id: Id, urgent: bool) -> bool {
        let now = millis(SystemTime::now());
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let file = tabs
            .find(|tab| tab.id == id)
            .and_then(|tab| tab.status_file.as_deref());
        let book = &mut self.kept.threads.book;
        let Some(key) = file.and_then(|file| {
            book.snoozed_in(&file.display().to_string(), now)
                .map(str::to_owned)
        }) else {
            return false;
        };
        if urgent {
            book.snooze(&key, None, now);
            self.write_threads();
        }
        !urgent
    }

    /// Tell of the threads whose snooze is over.
    pub(super) fn follow_snoozes(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.is_secondary() {
            return;
        }
        let due = self.kept.threads.book.wake_due(millis(SystemTime::now()));
        if due.is_empty() {
            return;
        }
        self.write_threads();
        self.note_threads(cx);
        if self.notifications.enabled {
            for thread in due {
                let title = tr("Woke from snooze").to_owned();
                self.show_notification(None, title, thread.title, window, cx);
            }
        }
    }

    /// Show the terminal of a thread, or continue one that was closed.
    pub(super) fn open_agent_thread(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.thread(key).cloned() else {
            return;
        };
        self.kept.threads.book.looked_at(key);
        self.write_threads();
        if let Some(pane) = row.pane {
            self.show_thread_pane(row.workspace, pane, window, cx);
        } else {
            self.reopen_thread(key, window, cx);
        }
    }

    pub(super) fn show_thread_pane(
        &mut self,
        workspace: PathBuf,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The window that has it shows it.
        if self.show_elsewhere(workspace.clone(), cx) {
            return;
        }
        self.enter_workspace(Some(workspace));
        let tabs = &mut self.workspace_mut().tabs;
        let found = tabs.iter().position(|t| t.layout.panes().contains(&pane));
        if let Some(index) = found {
            tabs[index].active = pane;
            self.show_tab(index, window, cx);
        }
    }

    fn reopen_thread(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.kept.threads.book.get(key).cloned() else {
            return;
        };
        if !saved.workspace.is_dir() {
            self.sidebar.report(tr(UNAVAILABLE).to_owned());
            cx.notify();
            return;
        }
        // One that was put to sleep is woken.
        let asleep = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(&saved.workspace))
            .flat_map(|w| w.asleep.iter().enumerate())
            .find(|(_, asleep)| Some(&asleep.session) == saved.session.as_ref())
            .map(|(at, _)| at);
        if let Some(at) = asleep {
            self.enter_workspace(Some(saved.workspace));
            self.wake(at, window, cx);
            return;
        }
        let Some(session) = saved.session.clone() else {
            self.sidebar.report(tr(NO_RESUME).to_owned());
            cx.notify();
            return;
        };
        self.find_thread(saved, session, false, window, cx);
    }

    /// Look for the conversation of a closed thread in the session history: first among the recent ones, then, once
    /// agreed, in all of them.
    fn find_thread(
        &self,
        saved: SavedThread,
        session: String,
        all: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let base = saved.agent.split(':').next().unwrap_or_default().to_owned();
        let places = self.session_places();
        let account = saved.agent.split_once(':').map(|(_, name)| name.to_owned());
        let wanted = session.clone();
        let looking = cx.background_spawn(async move {
            let most = if all {
                usize::MAX
            } else {
                super::palette::SESSIONS
            };
            places
                .into_iter()
                .filter(|(name, _)| *name == account)
                .flat_map(|(_, roots)| sessions(&roots, most, session_cache().as_deref()))
                .any(|found: Session| found.agent == base && found.id == wanted)
        });
        // What the user went on to is not left for it.
        let here = (self.active, self.tab().map(|tab| tab.id));
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if here != (this.active, this.tab().map(|tab| tab.id)) {
                    return;
                }
                if found {
                    this.enter_workspace(Some(saved.workspace.clone()));
                    this.resume(&saved.agent, &session, saved.directory, window, cx);
                } else if all {
                    this.sidebar.report(tr(MISSING).to_owned());
                    cx.notify();
                } else {
                    this.ask_all_sessions(saved, session, window, cx);
                }
            });
        })
        .detach();
    }

    fn ask_all_sessions(
        &mut self,
        saved: SavedThread,
        session: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = vec![Line::Text(
            tr("This thread was not in recent results. Searching all sessions on its host may take a while.")
                .to_owned(),
        )];
        let all = Choice::new(
            "search-all",
            "Search all sessions",
            false,
            move |this, window, cx| {
                this.find_thread(saved.clone(), session.clone(), true, window, cx);
            },
        );
        let ticket = self.next_id();
        let title = tr("Search all session history?").to_owned();
        let asked = Confirmation::new(title, lines, vec![all], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Start a thread in `workspace`, or in the home of threads without one.
    pub(super) fn new_thread(
        &mut self,
        workspace: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.arrange_window(|view| view.threads_folded = false, cx);
        let path = if let Some(path) = workspace {
            path
        } else {
            let Some(home) = self
                .kept
                .threads
                .home
                .clone()
                .filter(|home| fs::create_dir_all(home).is_ok())
            else {
                self.sidebar.report(tr("Could not open Home.").to_owned());
                cx.notify();
                return;
            };
            home
        };
        if !path.is_dir() {
            self.sidebar.report(tr(UNAVAILABLE).to_owned());
            cx.notify();
            return;
        }
        if let Some(other) = self.elsewhere(&path, cx) {
            cx.defer(move |cx| {
                let _ = other.window.update(cx, |_, window, cx| {
                    window.activate_window();
                    other.workbench.update(cx, |this, cx| {
                        this.new_thread(Some(path), window, cx);
                    });
                });
            });
            return;
        }
        let Some(name) = self.default_agent_name() else {
            let why = "Choose an available default agent in Settings to start a thread.";
            self.sidebar.report(tr(why).to_owned());
            cx.notify();
            return;
        };
        self.enter_workspace(Some(path));
        let launch = self.launches().into_iter().find(|l| l.name == name);
        if let Some(launch) = launch {
            self.start_agent(launch, window, cx);
        }
        self.note_threads(cx);
    }

    /// Ask, and then close what runs a thread and take it from the list. Its session and the files stay.
    pub(super) fn ask_thread_deletion(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.thread(key).filter(|row| row.kept).cloned() else {
            return;
        };
        let turn = self
            .kept
            .threads
            .book
            .get(key)
            .map_or(0, |saved| saved.turn);
        let said = if row.pane.is_none() {
            "This removes the thread from the sidebar. Saved sessions and workspace files are kept."
        } else {
            "This closes the pane, stops any running agent, and removes the thread from the sidebar. Saved sessions and workspace files are kept."
        };
        let key = row.key.clone();
        let delete = Choice::new(
            "delete-thread",
            "Delete thread",
            true,
            move |this, window, cx| {
                this.delete_thread(&key, turn, window, cx);
            },
        );
        // Turned off by the user, never by default.
        if !self.prefs.confirmations.threads {
            delete.run_unasked(self, window, cx);
            return;
        }
        let ticket = self.next_id();
        let title = trf("Delete thread “{}”?", &[&row.title]);
        let lines = vec![Line::Text(tr(said).to_owned())];
        let asked = Confirmation::new(title, lines, vec![delete], ticket, cx)
            .skippable("confirmations.threads");
        self.ask_confirmation(asked, window, cx);
    }

    fn delete_thread(&mut self, key: &str, turn: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.note_threads(cx);
        let same = self
            .kept
            .threads
            .book
            .get(key)
            .is_some_and(|s| s.turn == turn);
        let Some(row) = self.thread(key).filter(|_| same).cloned() else {
            self.sidebar
                .report(tr("The thread changed. Try again.").to_owned());
            cx.notify();
            return;
        };
        self.kept.threads.book.delete(key, row.pane.is_some());
        self.write_threads();
        if let Some(pane) = row.pane {
            if let Some(other) = self.elsewhere(&row.workspace, cx) {
                cx.defer(move |cx| {
                    let _ = other.window.update(cx, |_, window, cx| {
                        other.workbench.update(cx, |this, cx| {
                            this.close_panes(&[pane], window, cx);
                        });
                    });
                });
            } else {
                self.close_thread_pane(row.workspace, pane, window, cx);
            }
        }
        self.note_threads(cx);
        cx.notify();
    }

    /// Close the terminal of a thread. The main window then has its landing page; another is not ended with its last
    /// terminal.
    fn close_thread_pane(
        &mut self,
        workspace: PathBuf,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let others = tabs
            .flat_map(|tab| tab.layout.panes())
            .any(|other| other != pane);
        if !others && self.is_secondary() {
            self.enter_workspace(Some(workspace));
            self.open_shell_tab(window, cx);
        }
        self.close_panes(&[pane], window, cx);
    }

    /// Whether the section of the threads is folded to its heading.
    pub(super) fn fold_threads(&mut self, cx: &mut Context<Self>) {
        self.arrange_window(|view| view.threads_folded = !view.threads_folded, cx);
    }
}
