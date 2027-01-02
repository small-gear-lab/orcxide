// The inbox, its filters and their wording follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/activity/inbox/ActivityInboxToolbar.tsx
//   src/renderer/src/components/activity/inbox/ActivityInboxMarkAllRead.tsx
//   src/renderer/src/components/activity/inbox/activity-inbox-filters.ts
//   src/renderer/src/components/activity/inbox/activity-inbox-entry-state.ts
//   src/renderer/src/components/activity/terminal-portal/activity-thread-detail-pane.tsx
// The menu of a row, marking several and clearing what is finished follow Orca, commit 544803b9c3fb:
//   src/renderer/src/components/activity/inbox/ActivityInboxBulkActions.tsx
//   src/renderer/src/components/activity/inbox/ActivityInboxPickControl.tsx
//   src/renderer/src/components/activity/inbox/ActivityInboxRowControls.tsx
//   src/renderer/src/components/activity/inbox/use-activity-inbox-actions.ts
//   src/renderer/src/components/activity/thread-list/activity-thread-context-menu.tsx
//   src/renderer/src/components/activity/thread-list/activity-clear-completed.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What every agent is doing, in one list, and what the chosen one said.

#[cfg(test)]
mod tests;

use super::dialog::button;
use super::page::nothing;
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Limit, Marking, Waiting, codex_limits};

use super::{Overlay, Workbench};
use crate::layout::Id;
use crate::said::{Said, first_request};
use crate::status::Status;

/// Which statuses are listed.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    NeedsYou,
    Done,
    Failed,
}

impl Filter {
    const fn said(self) -> &'static str {
        match self {
            Self::All => "All statuses",
            Self::NeedsYou => "Needs you",
            Self::Done => "Done",
            Self::Failed => "Failed",
        }
    }

    fn takes(self, status: Status) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => status == Status::Waiting,
            Self::Done => status == Status::Done,
            Self::Failed => status == Status::Failed,
        }
    }
}

/// What is chosen in the inbox, and what the agents told of their limits.
#[derive(Default)]
pub(super) struct Inbox {
    /// The names made for tabs from the first prompts of their agents.
    pub(super) titles: HashMap<Id, String>,
    /// The panes with a Codex that was typed into them, and whether it shares a server.
    pub(super) codex: HashMap<Id, super::codex_server::Watched>,
    /// By agent and account.
    pub(super) limits: BTreeMap<String, Vec<Limit>>,
    /// The tab of the agent whose detail is shown.
    chosen: Option<Id>,
    unreads_only: bool,
    /// Those read while only the unread were listed, which stay until the filter is chosen anew.
    kept: HashSet<Id>,
    /// The same of the items of bots.
    kept_items: HashSet<u64>,
    filter: Filter,
    /// Those picked to be acted on together, and the one the last pick was of.
    picked: HashSet<Id>,
    anchor: Option<Id>,
    /// Those that "Clear completed" took last, with whether each was unread.
    undo: Vec<(Id, bool)>,
    /// Counts what was cleared, so that only the latest way back is taken away after a while.
    clearings: u64,
    pub(super) search: Option<(Entity<InputState>, Subscription)>,
}

/// An agent in a tab.
struct Entry {
    id: Id,
    status_file: Option<PathBuf>,
    workspace: usize,
    tab: usize,
    name: String,
    place: Option<PathBuf>,
    status: Status,
    unread: bool,
    /// It was cleared, and nothing happened since.
    cleared: bool,
}

impl Entry {
    /// What its row says of it.
    fn said(&self) -> &'static str {
        let file = self.status_file.as_deref();
        match crate::monitoring::while_working(self.status, file) {
            Some(_) => "Monitoring background tasks",
            None => said(self.status),
        }
    }
}

impl Entry {
    /// Its agent has finished: it can be taken from the list.
    const fn finished(&self) -> bool {
        matches!(self.status, Status::Done | Status::Failed)
    }

    fn place(&self) -> String {
        self.place
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_default(|name| name.to_string_lossy().into_owned())
    }

    /// What the agent was asked first and said last.
    fn words(&self) -> (Option<String>, Option<Said>) {
        let file = self.status_file.as_deref();
        (file.and_then(first_request), file.and_then(Said::read))
    }

    /// Whether the name, the place or what was said has `query`, which is in small letters.
    fn matches(&self, query: &str) -> bool {
        let has = |text: &str| text.to_lowercase().contains(query);
        if query.is_empty() || has(&self.name) || has(&self.place()) {
            return true;
        }
        let (request, said) = self.words();
        request.is_some_and(|text| has(&text))
            || said.is_some_and(|said| match said {
                Said::Reply(text) | Said::Question(text) => has(&text),
                Said::Tool { name, input } => has(&name) || has(&input),
            })
    }
}

/// What the menu of a row needs to know of it.
#[derive(Clone)]
struct RowMenu {
    id: Id,
    name: String,
    place: Option<PathBuf>,
    unread: bool,
    finished: bool,
}

impl RowMenu {
    fn of(entry: &Entry) -> Self {
        Self {
            id: entry.id,
            name: entry.name.clone(),
            place: entry.place.clone(),
            unread: entry.unread,
            finished: entry.finished(),
        }
    }

    fn fill(&self, menu: PopupMenu, workbench: &WeakEntity<Workbench>) -> PopupMenu {
        let (id, unread) = (self.id, self.unread);
        let title = self.name.clone();
        let toggle = if unread { "Mark Read" } else { "Mark Unread" };
        let mut menu = menu
            .label(tr("Agent"))
            .item(entry(workbench, "Open", move |this, window, cx| {
                this.go_to_entry(id, true, window, cx);
            }))
            .item(entry(
                workbench,
                "Go to Workspace",
                move |this, window, cx| {
                    this.go_to_entry(id, false, window, cx);
                },
            ))
            .separator();
        if let Some(place) = self.place.clone() {
            menu = menu.item(entry(workbench, "Copy Path", move |_, _, cx| {
                let path = place.to_string_lossy().into_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }));
        }
        menu = menu
            .item(entry(workbench, "Copy Title", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(title.clone()));
            }))
            .separator()
            .item(entry(workbench, toggle, move |this, _, cx| {
                this.inbox.kept.insert(id);
                this.mark(id, !unread, cx);
            }));
        if self.finished {
            menu =
                menu.separator()
                    .item(entry(workbench, "Clear from List", move |this, _, cx| {
                        this.clear_one(id, cx);
                    }));
        }
        menu
    }
}

/// What the menu of a picked row does with all that are picked.
#[derive(Clone, Copy)]
struct Bulk {
    unread: usize,
    read: usize,
    finished: usize,
}

impl Bulk {
    fn of(entries: &[Entry]) -> Self {
        let unread = entries.iter().filter(|entry| entry.unread).count();
        Self {
            unread,
            read: entries.len() - unread,
            finished: entries.iter().filter(|entry| entry.finished()).count(),
        }
    }

    fn fill(self, menu: PopupMenu, workbench: &WeakEntity<Workbench>) -> PopupMenu {
        let counted = |one, several, count: usize| {
            trf(
                if count == 1 { one } else { several },
                &[&count.to_string()],
            )
        };
        // With some unread among them it marks them read, as for one.
        let (unread, label) = if self.unread > 0 {
            let label = counted("Mark {} Agent Read", "Mark {} Agents Read", self.unread);
            (false, label)
        } else {
            let label = counted("Mark {} Agent Unread", "Mark {} Agents Unread", self.read);
            (true, label)
        };
        let marking = workbench.clone();
        let item = PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let _ = marking.update(cx, |this, cx| this.mark_picked(unread, cx));
        });
        let menu = menu.label(tr("Agent")).item(item).separator();
        if self.finished == 0 {
            return menu.item(PopupMenuItem::new(tr("Clear from List")).disabled(true));
        }
        let label = counted(
            "Clear {} Agent from List",
            "Clear {} Agents from List",
            self.finished,
        );
        let clearing = workbench.clone();
        menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let _ = clearing.update(cx, |this, cx| {
                let picked = this.picked_entries(cx);
                this.clear_many(&picked, cx);
                this.drop_picks(cx);
            });
        }))
    }
}

const fn said(status: Status) -> &'static str {
    match status {
        Status::Waiting => "asks for input",
        Status::Failed => "failed",
        Status::Working => "working",
        Status::Done => "done",
        Status::Running => "running",
    }
}

/// How long the way back after clearing is offered, as long as Orca's notice stays.
const UNDO: Duration = Duration::from_secs(4);

/// The milliseconds since 1970 of `time`.
/// Where the number of the window starts in the id of an entry of another window.
const WINDOW: u32 = 48;

/// The id that the tab `id` of the window `number` has in the list of another.
const fn foreign(number: u32, id: Id) -> Id {
    ((number as Id + 1) << WINDOW) | id
}

/// The window and the tab that an id of another window's entry names.
const fn owner(id: Id) -> Option<(u32, Id)> {
    match id >> WINDOW {
        0 => None,
        #[expect(clippy::cast_possible_truncation, reason = "it was made of one")]
        above => Some(((above - 1) as u32, id & ((1 << WINDOW) - 1))),
    }
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// When what an agent reports into was written last.
fn changed(file: &Path) -> Option<u64> {
    fs::metadata(file)
        .and_then(|file| file.modified())
        .ok()
        .map(millis)
}

/// Which rows a choice of "Select rows" picks.
#[derive(Clone, Copy)]
enum Preset {
    All,
    None,
    Read,
    Unread,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Days, hours or minutes, in the two largest that are not nothing.
fn duration(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

/// A line for each window of each account. A window that has started again since it was told of is unused.
fn limit_lines(limits: &BTreeMap<String, Vec<Limit>>, now: u64) -> impl Iterator<Item = String> {
    limits.iter().flat_map(move |(key, limits)| {
        limits.iter().map(move |limit| {
            let window = duration(limit.minutes * 60);
            match limit.resets {
                Some(at) if at <= now => trf("{} {}: started again", &[key, &window]),
                Some(at) => trf(
                    "{} {}: {}% used, resets in {}",
                    &[
                        key,
                        &window,
                        &format!("{:.0}", limit.used_percent),
                        &duration(at - now),
                    ],
                ),
                None => trf(
                    "{} {}: {}% used",
                    &[key, &window, &format!("{:.0}", limit.used_percent)],
                ),
            }
        })
    })
}

impl Workbench {
    /// The agents of every window, those that want the user first. One of another window has the number of that
    /// window in the upper bits of its id.
    fn entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries = self.own_entries(cx);
        for other in self.other_windows(cx) {
            let theirs = other.workbench.read(cx).own_entries(cx);
            entries.extend(theirs.into_iter().map(|entry| Entry {
                id: foreign(other.number, entry.id),
                ..entry
            }));
        }
        entries.sort_by_key(|entry| (std::cmp::Reverse(entry.status), !entry.unread));
        entries
    }

    /// Do `what` to the tab of another window that `id` names; false when it is one of this window.
    fn in_its_window(
        &self,
        id: Id,
        cx: &mut Context<Self>,
        what: impl FnOnce(&mut Self, Id, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        let Some((number, id)) = owner(id) else {
            return false;
        };
        if let Some(other) = self.window_of(number, cx) {
            let this = cx.entity();
            cx.defer(move |cx| {
                let _ = other.window.update(cx, |_, window, cx| {
                    other
                        .workbench
                        .update(cx, |theirs, cx| what(theirs, id, window, cx));
                });
                this.update(cx, |_, cx| cx.notify());
            });
        }
        true
    }

    fn own_entries(&self, cx: &App) -> Vec<Entry> {
        let entries: Vec<Entry> = self
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(at, workspace)| {
                workspace
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, tab)| {
                        Some(Entry {
                            id: tab.id,
                            status_file: tab.status_file.clone(),
                            workspace: at,
                            tab: index,
                            name: self.tab_title(tab, index, cx),
                            place: workspace.path.clone(),
                            status: tab.status?,
                            unread: tab.unread,
                            cleared: tab.cleared.is_some_and(|at| {
                                tab.status_file.as_deref().and_then(changed).unwrap_or(0) <= at
                            }),
                        })
                    })
            })
            .collect();
        entries
    }

    /// Go to the tab of the agent at this place of the list.
    pub(super) fn open_activity(
        &mut self,
        number: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries(cx).into_iter().nth(number) else {
            return;
        };
        if owner(entry.id).is_some() {
            return self.go_to_entry(entry.id, true, window, cx);
        }
        let path = self.workspaces[entry.workspace].path.clone();
        self.show_workspace(path, window, cx);
        self.show_tab(entry.tab, window, cx);
    }

    /// Codex writes its limits into its sessions, which are read when the list is opened.
    pub(super) fn read_codex_limits(&self, window: &Window, cx: &Context<Self>) {
        // Shared sessions say the limits of whichever account wrote them.
        let places: Vec<(String, PathBuf)> = self
            .distinct_history()
            .into_iter()
            .map(|(account, roots)| {
                let key =
                    account.map_or_else(|| "codex".to_owned(), |name| format!("codex:{name}"));
                (key, roots.codex)
            })
            .collect();
        let reading = cx.background_spawn(async move {
            places
                .into_iter()
                .map(|(key, codex)| (key, codex_limits(&codex)))
                .filter(|(_, limits)| !limits.is_empty())
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.inbox.limits.extend(found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Open or close the inbox; its search field is made when it is first opened.
    pub(super) fn toggle_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Activity);
        self.inbox.kept.clear();
        self.inbox.kept_items.clear();
        if self.inbox.search.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter activity…")));
            let changes = cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.inbox.search = Some((input, changes));
        }
        self.read_codex_limits(window, cx);
        self.cleanup = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The entries that the filters leave.
    fn listed_entries(&self, cx: &App) -> Vec<Entry> {
        let query = self
            .inbox
            .search
            .as_ref()
            .map_or_default(|(input, _)| input.read(cx).value().trim().to_lowercase());
        self.entries(cx)
            .into_iter()
            .filter(|entry| {
                let wanted = entry.unread || self.inbox.kept.contains(&entry.id);
                !entry.cleared
                    && (!self.inbox.unreads_only || wanted)
                    && self.inbox.filter.takes(entry.status)
                    && entry.matches(&query)
            })
            .collect()
    }

    /// Mark a tab read or not.
    pub(super) fn mark(&mut self, id: Id, unread: bool, cx: &mut Context<Self>) {
        if self.in_its_window(id, cx, move |theirs, id, _, cx| theirs.mark(id, unread, cx)) {
            return;
        }
        for tab in self.workspaces.iter_mut().flat_map(|w| &mut w.tabs) {
            if tab.id == id {
                tab.unread = unread;
            }
        }
        cx.notify();
    }

    /// The items of the bots that wait for the owner, as the filters have them: each with the name and the home of
    /// its bot.
    fn waiting_items(&self, cx: &App) -> Vec<(Waiting, String, PathBuf)> {
        if !matches!(self.inbox.filter, Filter::All | Filter::NeedsYou) {
            return Vec::new();
        }
        let Some(store) = self.bots.shown() else {
            return Vec::new();
        };
        let waiting = match store.items().waiting(jiff::Timestamp::now().as_second()) {
            Ok(waiting) => waiting,
            Err(error) => {
                eprintln!("orcxide: the items of the bots: {error}");
                return Vec::new();
            }
        };
        let query = self.inbox.search.as_ref();
        let query = query.map_or_default(|(input, _)| input.read(cx).value().trim().to_lowercase());
        waiting
            .into_iter()
            .filter_map(|waiting| {
                let item = &waiting.item;
                let bot = self.bots.list.iter().find(|b| b.folder == item.bot)?;
                let shown = (!self.inbox.unreads_only
                    || waiting.unread
                    || self.inbox.kept_items.contains(&item.number))
                    && (query.is_empty()
                        || item.title.to_lowercase().contains(&query)
                        || bot.name.to_lowercase().contains(&query));
                shown.then(|| (waiting, bot.name.clone(), bot.home.clone()))
            })
            .collect()
    }

    fn mark_item(&mut self, number: u64, marking: Marking, cx: &mut Context<Self>) {
        if let Some(store) = self.bots.shown()
            && let Err(error) = store.items().mark(number, marking)
        {
            eprintln!("orcxide: items: {error}");
        }
        self.inbox.kept_items.insert(number);
        cx.notify();
    }

    /// One item of a bot that waits for the owner; a click reads it and opens it on the Home of the bot.
    fn waiting_item_row(
        waiting: &Waiting,
        bot: String,
        home: PathBuf,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (number, unread) = (waiting.item.number, waiting.unread);
        let question = waiting.item.asked().next();
        let line = question.map_or_default(|(_, q)| super::bot_cards::question_line(&q.prompt));
        let title = format!("#{number} {}", waiting.item.title);
        let group = SharedString::from(format!("activity-item-{number}"));
        div()
            .id(("activity-item", number))
            .debug_selector(move || format!("activity-item-{number}"))
            .group(group.clone())
            .flex()
            .gap_3()
            .items_center()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(unread, |row| row.font_weight(FontWeight::BOLD))
            .child(tr("Needs you"))
            .child(bot)
            .child(div().truncate().child(title))
            .child(div().truncate().opacity(0.7).child(line))
            .children(unread.then(|| div().size_2().rounded_full().bg(cx.theme().primary)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .invisible()
                    .group_hover(group, Styled::visible)
                    .child(
                        Button::new(("item-toggle", number))
                            .icon(if unread {
                                IconName::Check
                            } else {
                                IconName::Bell
                            })
                            .ghost()
                            .xsmall()
                            .tooltip(tr(if unread {
                                "Mark as read"
                            } else {
                                "Mark as unread"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let marking = if unread {
                                    Marking::Read
                                } else {
                                    Marking::Unread
                                };
                                this.mark_item(number, marking, cx);
                            })),
                    )
                    .child(
                        Button::new(("item-clear", number))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .tooltip(tr("Clear"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.mark_item(number, Marking::Clear, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.mark_item(number, Marking::Read, cx);
                this.overlay = None;
                this.show_workspace(Some(home.clone()), window, cx);
                this.open_asked_item(number, window, cx);
            }))
            .into_any_element()
    }

    pub(super) fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        for (waiting, ..) in self.waiting_items(cx) {
            if waiting.unread {
                self.mark_item(waiting.item.number, Marking::Read, cx);
            }
        }
        let elsewhere = self.entries(cx);
        for entry in elsewhere
            .iter()
            .filter(|e| e.unread && owner(e.id).is_some())
        {
            self.inbox.kept.insert(entry.id);
            self.mark(entry.id, false, cx);
        }
        for tab in self.workspaces.iter_mut().flat_map(|w| &mut w.tabs) {
            if tab.unread {
                tab.unread = false;
                self.inbox.kept.insert(tab.id);
            }
        }
        cx.notify();
    }

    /// Show the detail of an agent, which reads it.
    fn choose_entry(&mut self, id: Id, cx: &mut Context<Self>) {
        self.inbox.chosen = Some(id);
        self.inbox.kept.insert(id);
        self.mark(id, false, cx);
    }

    /// Pick or drop one, or with `range` all from the last picked one to it.
    fn pick_row(&mut self, id: Id, range: bool, cx: &mut Context<Self>) {
        let listed: Vec<Id> = self.listed_entries(cx).iter().map(|e| e.id).collect();
        let at = |wanted: Id| listed.iter().position(|&one| one == wanted);
        let from = self.inbox.anchor.and_then(at);
        if let (true, Some(from), Some(to)) = (range, from, at(id)) {
            let between = &listed[from.min(to)..=from.max(to)];
            self.inbox.picked.extend(between.iter().copied());
        } else {
            if !self.inbox.picked.remove(&id) {
                self.inbox.picked.insert(id);
            }
            self.inbox.anchor = Some(id);
        }
        cx.notify();
    }

    /// The picked ones that are still listed.
    fn picked_entries(&self, cx: &App) -> Vec<Entry> {
        let mut listed = self.listed_entries(cx);
        listed.retain(|entry| self.inbox.picked.contains(&entry.id));
        listed
    }

    fn drop_picks(&mut self, cx: &mut Context<Self>) {
        self.inbox.picked.clear();
        self.inbox.anchor = None;
        cx.notify();
    }

    fn mark_picked(&mut self, unread: bool, cx: &mut Context<Self>) {
        for entry in self.picked_entries(cx) {
            self.inbox.kept.insert(entry.id);
            self.mark(entry.id, unread, cx);
        }
        self.drop_picks(cx);
    }

    /// Note on the tab `id` when it was cleared, or that it was not.
    fn set_cleared(&mut self, id: Id, at: Option<u64>, cx: &mut Context<Self>) {
        if self.in_its_window(id, cx, move |theirs, id, _, cx| {
            theirs.set_cleared(id, at, cx);
        }) {
            return;
        }
        for tab in self.workspaces.iter_mut().flat_map(|w| &mut w.tabs) {
            if tab.id == id {
                tab.cleared = at;
            }
        }
    }

    /// Take the finished ones among `entries` from the list. Their tabs and agents stay as they are.
    fn clear_entries(&mut self, entries: &[Entry], cx: &mut Context<Self>) -> Vec<(Id, bool)> {
        let mut cleared = Vec::new();
        let at = millis(SystemTime::now());
        for entry in entries.iter().filter(|entry| entry.finished()) {
            cleared.push((entry.id, entry.unread));
            self.set_cleared(entry.id, Some(at), cx);
            self.mark(entry.id, false, cx);
        }
        cx.notify();
        cleared
    }

    /// Clear one, which needs no way back.
    fn clear_one(&mut self, id: Id, cx: &mut Context<Self>) {
        let mut entries = self.entries(cx);
        entries.retain(|one| one.id == id);
        self.clear_entries(&entries, cx);
    }

    /// Clear several, and offer the way back for a while.
    fn clear_many(&mut self, entries: &[Entry], cx: &mut Context<Self>) {
        let cleared = self.clear_entries(entries, cx);
        if cleared.is_empty() {
            return;
        }
        self.inbox.undo = cleared;
        self.inbox.clearings += 1;
        let this_one = self.inbox.clearings;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO).await;
            let _ = this.update(cx, |this, cx| {
                if this.inbox.clearings == this_one {
                    this.inbox.undo.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn clear_completed(&mut self, cx: &mut Context<Self>) {
        let listed = self.listed_entries(cx);
        self.clear_many(&listed, cx);
        self.drop_picks(cx);
    }

    fn undo_clear(&mut self, cx: &mut Context<Self>) {
        for (id, unread) in std::mem::take(&mut self.inbox.undo) {
            self.set_cleared(id, None, cx);
            if unread {
                self.mark(id, true, cx);
            }
        }
        cx.notify();
    }

    /// Pick those of one kind of all that are listed.
    fn pick_preset(&mut self, preset: Preset, cx: &mut Context<Self>) {
        let wanted = self
            .listed_entries(cx)
            .into_iter()
            .filter(|e| match preset {
                Preset::All => true,
                Preset::None => false,
                Preset::Read => !e.unread,
                Preset::Unread => e.unread,
            });
        self.inbox.picked = wanted.map(|entry| entry.id).collect();
        self.inbox.anchor = None;
        cx.notify();
    }

    /// Show the tab of an agent, or only its workspace.
    fn go_to_entry(&mut self, id: Id, tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_its_window(id, cx, move |theirs, id, window, cx| {
            window.activate_window();
            theirs.go_to_entry(id, tab, window, cx);
        }) {
            return;
        }
        let entries = self.entries(cx);
        let Some(entry) = entries.into_iter().find(|entry| entry.id == id) else {
            return;
        };
        let path = self.workspaces[entry.workspace].path.clone();
        self.show_workspace(path, window, cx);
        if tab {
            self.show_tab(entry.tab, window, cx);
        }
    }

    /// The bar that acts on the picked ones, with Orca's icons.
    fn activity_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let picked = self.picked_entries(cx);
        if picked.is_empty() {
            return None;
        }
        let act = |id: &'static str, label: &'static str, icon: IconName, on: bool| {
            Button::new(id)
                .icon(icon)
                .outline()
                .xsmall()
                .disabled(!on)
                .tooltip(tr(label))
        };
        let shown = |id: &'static str, button: Button| {
            div().debug_selector(move || id.to_owned()).child(button)
        };
        let read = picked.iter().any(|e| !e.unread);
        let unread = picked.iter().any(|e| e.unread);
        let finished = picked.iter().any(Entry::finished);
        let mark_read = act("picked-read", "Mark as read", IconName::Check, unread)
            .on_click(cx.listener(|this, _, _, cx| this.mark_picked(false, cx)));
        let mark_unread = act("picked-unread", "Mark as unread", IconName::Bell, read)
            .on_click(cx.listener(|this, _, _, cx| this.mark_picked(true, cx)));
        let clear = act("picked-clear", "Clear", IconName::ListX, finished).on_click(cx.listener(
            |this, _, _, cx| {
                let picked = this.picked_entries(cx);
                this.clear_many(&picked, cx);
                this.drop_picks(cx);
            },
        ));
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(trf("{} selected", &[&picked.len().to_string()]))
                .child(shown("picked-read", mark_read))
                .child(shown("picked-unread", mark_unread))
                .child(shown("picked-clear", clear)),
        )
    }

    /// The toast that says what was cleared and offers the way back, wherever one is.
    pub(super) fn cleared_toast(&self, cx: &Context<Self>) -> Option<Div> {
        let cleared = self.inbox.undo.len();
        if cleared == 0 {
            return None;
        }
        let said = if cleared == 1 {
            "Cleared {} completed agent"
        } else {
            "Cleared {} completed agents"
        };
        let undo = button("undo-clear", tr("Undo"), false, cx)
            .debug_selector(|| "undo-clear".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.undo_clear(cx)));
        let toast = div()
            .occlude()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .shadow_md()
            .child(trf(said, &[&cleared.to_string()]))
            .child(undo);
        Some(
            div()
                .absolute()
                .bottom_4()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(toast),
        )
    }

    /// The menu that picks rows by their kind.
    fn pick_control(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new("select-rows")
            .debug_selector(|| "select-rows".to_owned())
            .icon(IconName::Check)
            .ghost()
            .xsmall()
            .tooltip(tr("Select rows"))
            .dropdown_menu(move |mut menu, _, _| {
                for (label, preset) in [
                    ("All", Preset::All),
                    ("None", Preset::None),
                    ("Read", Preset::Read),
                    ("Unread", Preset::Unread),
                ] {
                    menu = menu.item(entry(&workbench, label, move |this, _, cx| {
                        this.pick_preset(preset, cx);
                    }));
                }
                menu
            })
    }

    fn activity_toolbar(&self, cx: &Context<Self>) -> Div {
        let unread = self
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .any(|tab| tab.unread);
        let chip = |id: &'static str, label: &'static str, on: bool| {
            button(id, tr(label), on, cx).debug_selector(move || id.to_owned())
        };
        let filters = [
            ("filter-all", Filter::All),
            ("filter-needs-you", Filter::NeedsYou),
            ("filter-done", Filter::Done),
            ("filter-failed", Filter::Failed),
        ]
        .map(|(id, filter)| {
            chip(id, filter.said(), self.inbox.filter == filter).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.inbox.filter = filter;
                    cx.notify();
                },
            ))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().font_weight(FontWeight::BOLD).child(tr("Agents")))
            .child(Self::pick_control(cx))
            .child(
                chip("unreads", "Unreads", self.inbox.unreads_only).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.inbox.unreads_only = !this.inbox.unreads_only;
                        this.inbox.kept.clear();
                        this.inbox.kept_items.clear();
                        cx.notify();
                    },
                )),
            )
            .children(filters)
            .children(
                self.inbox
                    .search
                    .as_ref()
                    .map(|(input, _)| div().w_48().child(Input::new(input))),
            )
            .child(
                chip("mark-all-read", "Mark all read", false)
                    .when(!unread, |chip| chip.opacity(0.4))
                    .on_click(cx.listener(|this, _, _, cx| this.mark_all_read(cx))),
            )
            .child(
                chip("clear-completed", "Clear completed", false)
                    .when(
                        !self.listed_entries(cx).iter().any(Entry::finished),
                        |chip| chip.opacity(0.4),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.clear_completed(cx))),
            )
    }

    fn activity_row(&self, number: usize, entry: Entry, cx: &Context<Self>) -> AnyElement {
        let place = entry.place();
        let id = entry.id;
        let picked = self.inbox.picked.contains(&id);
        // A picked row speaks for all that are picked.
        let many = self.picked_entries(cx);
        let menued = (
            cx.weak_entity(),
            RowMenu::of(&entry),
            (picked && many.len() > 1).then(|| Bulk::of(&many)),
        );
        let pick = Self::pick_box(number, id, picked, cx);
        let group = SharedString::from(format!("activity-row-{number}"));
        let actions = Self::row_buttons(number, &entry, group.clone(), cx);
        div()
            .id(("agent", number))
            .debug_selector(move || format!("activity-row-{number}"))
            .group(group)
            .flex()
            .gap_3()
            .items_center()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .when(self.inbox.chosen == Some(id), |row| {
                row.bg(cx.theme().sidebar_accent)
            })
            .when(self.inbox.picked.contains(&id), |row| {
                row.bg(cx.theme().secondary)
            })
            .when(entry.unread, |row| row.font_weight(FontWeight::BOLD))
            .child(pick)
            .child(crate::look::work_mark(
                entry.status,
                entry.status_file.as_deref(),
                cx,
            ))
            .child(tr(entry.said()))
            .child(div().truncate().child(entry.name))
            .child(div().opacity(0.7).child(place))
            .children(
                entry
                    .unread
                    .then(|| div().size_2().rounded_full().bg(cx.theme().primary)),
            )
            .child(actions)
            .on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
                let keys = click.modifiers();
                if keys.secondary(cx) || keys.shift {
                    this.pick_row(id, keys.shift, cx);
                } else {
                    this.choose_entry(id, cx);
                }
            }))
            .context_menu(move |menu, _, _| match &menued.2 {
                Some(bulk) => bulk.fill(menu, &menued.0),
                None => menued.1.fill(menu, &menued.0),
            })
            .into_any_element()
    }

    /// The box that picks a row.
    fn pick_box(number: usize, id: Id, picked: bool, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(("pick", number))
            .debug_selector(move || format!("activity-pick-{number}"))
            .flex_none()
            .px_1()
            .opacity(if picked { 1.0 } else { 0.4 })
            .child(if picked { "\u{2611}" } else { "\u{2610}" })
            .tooltip(|window, cx| Tooltip::new(tr("Select")).build(window, cx))
            .on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.pick_row(id, click.modifiers().shift, cx);
            }))
    }

    /// What can be done with a row, shown while the pointer is over it.
    fn row_buttons(number: usize, entry: &Entry, group: SharedString, cx: &Context<Self>) -> Div {
        let (id, unread, finished) = (entry.id, entry.unread, entry.finished());
        // Shown while the pointer is over the row.
        div()
            .flex()
            .flex_none()
            .gap_1()
            .invisible()
            .group_hover(group, Styled::visible)
            .child(
                Button::new(("row-toggle", number))
                    .icon(if unread {
                        IconName::Check
                    } else {
                        IconName::Bell
                    })
                    .ghost()
                    .xsmall()
                    .tooltip(tr(if unread {
                        "Mark as read"
                    } else {
                        "Mark as unread"
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.inbox.kept.insert(id);
                        this.mark(id, !unread, cx);
                    })),
            )
            .children(finished.then(|| {
                Button::new(("row-clear", number))
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .tooltip(tr("Clear"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.clear_one(id, cx);
                    }))
            }))
    }

    /// What the chosen agent was asked and said, and what can be done with it.
    fn activity_detail(&self, cx: &Context<Self>) -> Div {
        let entries = self.entries(cx);
        let found = entries
            .iter()
            .enumerate()
            .find(|(_, entry)| Some(entry.id) == self.inbox.chosen && !entry.cleared);
        let Some((number, entry)) = found else {
            let none = if entries.is_empty() {
                "No activity yet."
            } else {
                "Select an agent to view its activity"
            };
            return nothing(tr(none), cx);
        };
        let (request, last) = entry.words();
        let part = |heading: String, text: String| {
            div()
                .flex()
                .flex_col()
                .child(div().text_color(cx.theme().muted_foreground).child(heading))
                .child(text)
        };
        let last = last.map(|said| match said {
            Said::Reply(text) => part(tr("Last reply").to_owned(), text),
            Said::Question(text) => part(tr("Question").to_owned(), text),
            Said::Tool { name, input } => part(trf("Asks to use {}", &[&name]), input),
        });
        let (id, unread) = (entry.id, entry.unread);
        let toggle = if unread {
            "Mark as read"
        } else {
            "Mark as unread"
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(crate::look::work_mark(
                        entry.status,
                        entry.status_file.as_deref(),
                        cx,
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(entry.name.clone()),
                    ),
            )
            .child(
                div().opacity(0.7).child(
                    [entry.place(), tr(entry.said()).to_owned()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" \u{b7} "),
                ),
            )
            .children(request.map(|text| part(tr("First request").to_owned(), text)))
            .children(last)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("activity-open", tr("Open"), true, cx)
                            .debug_selector(|| "activity-open".to_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_activity(number, window, cx);
                            })),
                    )
                    .child(
                        button("activity-mark", tr(toggle), false, cx)
                            .debug_selector(|| "activity-mark".to_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mark(id, !unread, cx);
                            })),
                    ),
            )
    }

    pub(super) fn activity(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        debug_assert_eq!(self.overlay, Some(Overlay::Activity));
        let rows: Vec<AnyElement> = self
            .listed_entries(cx)
            .into_iter()
            .enumerate()
            .map(|(number, entry)| self.activity_row(number, entry, cx))
            .collect();
        let others = self.other_windows(cx);
        let sleeping: Vec<String> = std::iter::once(self)
            .chain(others.iter().map(|other| other.workbench.read(cx)))
            .flat_map(|window| window.workspaces.iter().flat_map(|w| &w.asleep))
            .map(|asleep| format!("zz {}", asleep.name))
            .collect();
        let items: Vec<AnyElement> = self
            .waiting_items(cx)
            .into_iter()
            .map(|(waiting, bot, home)| Self::waiting_item_row(&waiting, bot, home, cx))
            .collect();
        let idle = (rows.is_empty() && items.is_empty()).then(|| {
            let none = if self.entries(cx).is_empty() {
                "Running and finished agents appear here"
            } else {
                "No activity matches these filters"
            };
            nothing(tr(none), cx)
        });
        let list = div()
            .id("activity-list")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .overflow_y_scroll()
            .children(items)
            .children(rows)
            .children(idle)
            .children(
                sleeping
                    .into_iter()
                    .map(|name| div().opacity(0.5).child(name)),
            )
            .children((!self.inbox.limits.is_empty()).then(|| {
                div()
                    .mt_3()
                    .font_weight(FontWeight::BOLD)
                    .child(tr("Limits"))
            }))
            .children(limit_lines(&self.inbox.limits, now()).map(|line| div().child(line)));
        let detail = div()
            .id("activity-detail")
            .flex_1()
            .min_w_0()
            .p_2()
            .border_l_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .child(self.activity_detail(cx));
        div()
            .id("activity")
            .map(|page| Self::searched_page(page, cx))
            .track_focus(&self.overlay_focus)
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(self.activity_toolbar(cx))
            .children(self.activity_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .child(list)
                    .child(detail),
            )
    }
}
