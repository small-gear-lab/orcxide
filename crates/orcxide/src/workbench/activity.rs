// The inbox, its filters and their wording follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/activity/inbox/ActivityInboxToolbar.tsx
//   src/renderer/src/components/activity/inbox/ActivityInboxMarkAllRead.tsx
//   src/renderer/src/components/activity/inbox/activity-inbox-filters.ts
//   src/renderer/src/components/activity/inbox/activity-inbox-entry-state.ts
//   src/renderer/src/components/activity/terminal-portal/activity-thread-detail-pane.tsx
// The menu of a row, marking several and clearing what is finished follow Orca, commit 544803b9c3fb:
//   src/renderer/src/components/activity/inbox/ActivityInboxBulkActions.tsx
//   src/renderer/src/components/activity/thread-list/activity-thread-context-menu.tsx
//   src/renderer/src/components/activity/thread-list/activity-clear-completed.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What every agent is doing, in one list, and what the chosen one said.

#[cfg(test)]
mod actions_tests;

use super::dialog::button;
use super::page::nothing;
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Limit, codex_limits};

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
    filter: Filter,
    /// Those picked to be acted on together, and the one the last pick was of.
    picked: HashSet<Id>,
    anchor: Option<Id>,
    /// The finished ones that were taken from the list, until their agent does something again.
    pub(super) cleared: HashSet<Id>,
    /// Those that "Clear completed" took last, with whether each was unread.
    undo: Vec<(Id, bool)>,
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
            .item(entry(workbench, "Select", move |this, _, cx| {
                this.pick_row(id, false, cx);
            }))
            .separator()
            .item(entry(workbench, toggle, move |this, _, cx| {
                this.inbox.kept.insert(id);
                this.mark(id, !unread, cx);
            }));
        if self.finished {
            menu = menu.item(entry(workbench, "Clear from List", move |this, _, cx| {
                let mut entries = this.entries(cx);
                entries.retain(|one| one.id == id);
                this.clear_entries(&entries, cx);
            }));
        }
        menu = menu
            .separator()
            .item(entry(workbench, "Copy Title", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(title.clone()));
            }));
        if let Some(place) = self.place.clone() {
            menu = menu.item(entry(workbench, "Copy Path", move |_, _, cx| {
                let path = place.to_string_lossy().into_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(path));
            }));
        }
        menu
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
    /// The agents, those that want the user first.
    fn entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries: Vec<Entry> = self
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
                        })
                    })
            })
            .collect();
        entries.sort_by_key(|entry| (std::cmp::Reverse(entry.status), !entry.unread));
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
        let path = self.workspaces[entry.workspace].path.clone();
        self.show_workspace(path, window, cx);
        self.show_tab(entry.tab, window, cx);
    }

    /// Codex writes its limits into its sessions, which are read when the list is opened.
    pub(super) fn read_codex_limits(&self, window: &Window, cx: &Context<Self>) {
        let places: Vec<(String, PathBuf)> = self
            .session_places()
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
                !self.inbox.cleared.contains(&entry.id)
                    && (!self.inbox.unreads_only || wanted)
                    && self.inbox.filter.takes(entry.status)
                    && entry.matches(&query)
            })
            .collect()
    }

    /// Mark a tab read or not.
    pub(super) fn mark(&mut self, id: Id, unread: bool, cx: &mut Context<Self>) {
        for tab in self.workspaces.iter_mut().flat_map(|w| &mut w.tabs) {
            if tab.id == id {
                tab.unread = unread;
            }
        }
        cx.notify();
    }

    fn mark_all_read(&mut self, cx: &mut Context<Self>) {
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

    /// Take the finished ones among `entries` from the list. Their tabs and agents stay as they are.
    fn clear_entries(&mut self, entries: &[Entry], cx: &mut Context<Self>) -> Vec<(Id, bool)> {
        let mut cleared = Vec::new();
        for entry in entries.iter().filter(|entry| entry.finished()) {
            cleared.push((entry.id, entry.unread));
            self.inbox.cleared.insert(entry.id);
            self.mark(entry.id, false, cx);
        }
        cx.notify();
        cleared
    }

    fn clear_completed(&mut self, cx: &mut Context<Self>) {
        let listed = self.listed_entries(cx);
        let cleared = self.clear_entries(&listed, cx);
        if !cleared.is_empty() {
            self.inbox.undo = cleared;
        }
        self.drop_picks(cx);
    }

    fn undo_clear(&mut self, cx: &mut Context<Self>) {
        for (id, unread) in std::mem::take(&mut self.inbox.undo) {
            if self.inbox.cleared.remove(&id) && unread {
                self.mark(id, true, cx);
            }
        }
        cx.notify();
    }

    /// Show the tab of an agent, or only its workspace.
    fn go_to_entry(&mut self, id: Id, tab: bool, window: &mut Window, cx: &mut Context<Self>) {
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

    /// The bar that acts on the picked ones, or says what was cleared.
    fn activity_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let act = |id: &'static str, label: &'static str| {
            button(id, tr(label), false, cx).debug_selector(move || id.to_owned())
        };
        let bar = div().flex().flex_none().items_center().gap_2();
        let picked = self.picked_entries(cx);
        if !picked.is_empty() {
            let dim = |chip: Stateful<Div>, on: bool| chip.when(!on, |chip| chip.opacity(0.4));
            let read = picked.iter().any(|e| !e.unread);
            let unread = picked.iter().any(|e| e.unread);
            let finished = picked.iter().any(Entry::finished);
            return Some(
                bar.child(trf("{} selected", &[&picked.len().to_string()]))
                    .child(
                        dim(act("picked-read", "Mark as read"), unread)
                            .on_click(cx.listener(|this, _, _, cx| this.mark_picked(false, cx))),
                    )
                    .child(
                        dim(act("picked-unread", "Mark as unread"), read)
                            .on_click(cx.listener(|this, _, _, cx| this.mark_picked(true, cx))),
                    )
                    .child(
                        dim(act("picked-clear", "Clear"), finished).on_click(cx.listener(
                            |this, _, _, cx| {
                                let picked = this.picked_entries(cx);
                                this.clear_entries(&picked, cx);
                                this.drop_picks(cx);
                            },
                        )),
                    )
                    .child(
                        act("picked-cancel", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.drop_picks(cx))),
                    ),
            );
        }
        let cleared = self.inbox.undo.len();
        (cleared > 0).then(|| {
            let said = if cleared == 1 {
                "Cleared {} completed agent"
            } else {
                "Cleared {} completed agents"
            };
            bar.child(trf(said, &[&cleared.to_string()])).child(
                act("undo-clear", "Undo")
                    .on_click(cx.listener(|this, _, _, cx| this.undo_clear(cx))),
            )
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
            .child(
                chip("unreads", "Unreads", self.inbox.unreads_only).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.inbox.unreads_only = !this.inbox.unreads_only;
                        this.inbox.kept.clear();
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
        let menued = (cx.weak_entity(), RowMenu::of(&entry));
        div()
            .id(("agent", number))
            .debug_selector(move || format!("activity-row-{number}"))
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
            .child(crate::look::status_icon(entry.status, cx))
            .child(tr(said(entry.status)))
            .child(div().truncate().child(entry.name))
            .child(div().opacity(0.7).child(place))
            .children(
                entry
                    .unread
                    .then(|| div().size_2().rounded_full().bg(cx.theme().primary)),
            )
            .on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
                let keys = click.modifiers();
                if keys.secondary(cx) || keys.shift {
                    this.pick_row(id, keys.shift, cx);
                } else {
                    this.choose_entry(id, cx);
                }
            }))
            .context_menu(move |menu, _, _| menued.1.fill(menu, &menued.0))
            .into_any_element()
    }

    /// What the chosen agent was asked and said, and what can be done with it.
    fn activity_detail(&self, cx: &Context<Self>) -> Div {
        let entries = self.entries(cx);
        let found = entries.iter().enumerate().find(|(_, entry)| {
            Some(entry.id) == self.inbox.chosen && !self.inbox.cleared.contains(&entry.id)
        });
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
                    .child(crate::look::status_icon(entry.status, cx))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(entry.name.clone()),
                    ),
            )
            .child(
                div().opacity(0.7).child(
                    [entry.place(), tr(said(entry.status)).to_owned()]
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
        let sleeping = self.workspaces.iter().flat_map(|w| &w.asleep);
        let idle = rows.is_empty().then(|| {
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
            .children(rows)
            .children(idle)
            .children(
                sleeping.map(|asleep| div().opacity(0.5).child(format!("zz {}", asleep.name))),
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

#[cfg(test)]
mod tests {
    use super::{BTreeMap, Limit, limit_lines};

    #[test]
    fn limits_are_said_with_the_time_left() {
        let limit = |resets| Limit {
            minutes: 300,
            used_percent: 40.4,
            resets,
        };
        let limits =
            BTreeMap::from([("claude".to_owned(), vec![limit(Some(7300)), limit(Some(5))])]);
        let lines: Vec<String> = limit_lines(&limits, 100).collect();
        assert_eq!(
            lines,
            [
                "claude 5h 0m: 40% used, resets in 2h 0m",
                "claude 5h 0m: started again"
            ]
        );
    }
}
