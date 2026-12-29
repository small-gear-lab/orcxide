// The Resource Manager, its questions and their wording follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/components/status-bar/resources/popover/resource-usage-popover-summary.tsx
//   src/renderer/src/components/status-bar/resources/popover/resource-usage-popover-body.tsx
//   src/renderer/src/components/status-bar/resources/popover/resource-usage-kill-dialog.tsx
//   src/renderer/src/components/status-bar/resources/popover/resource-usage-cleanup-panel.tsx
//   src/renderer/src/components/status-bar/resources/popover/resource-memory-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Resource Manager of the status bar: what each workspace and each terminal takes, and ending the terminals
//! that are left over.

mod ptys;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Load, machine_memory, parent_of, process_load, terminal_loads};
use orcxide_protocol::{SessionId, SessionInfo};
use orcxide_terminal::{Running, running};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::dialog::button;
use super::ports::action;
use crate::i18n::{tr, trf};
use crate::layout::Id;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Cpu,
    #[default]
    Memory,
}

#[derive(Default)]
pub(super) struct Resources {
    card: bool,
    /// Whether the PTYs tab is shown, and not the Resources one.
    listing: bool,
    /// The lines of that tab that are open, the rows whose details are, and those an "End all" left running.
    open_groups: HashSet<ptys::GroupKey>,
    details: HashSet<Picked>,
    kept: Vec<Picked>,
    /// When the terminals were last read, in seconds since 1970.
    observed: Option<i64>,
    sort: Sort,
    /// Every terminal of the daemon, once it was asked.
    pub(super) sessions: Option<Vec<SessionInfo>>,
    /// What each terminal takes, by its first process.
    loads: HashMap<u32, Load>,
    /// The share of a processor each of them takes, once it was read twice.
    cpu: HashMap<u32, f64>,
    /// What orcxide itself takes: its window, and the daemon that holds the terminals.
    app: [Part; 2],
    app_shut: bool,
    read: Option<Instant>,
    /// The rows chosen to be ended together, and the one a range starts at.
    picked: Vec<Picked>,
    anchor: Option<Picked>,
    /// The terminals of the daemon that no tab and nobody else shows.
    pub(super) orphans: Vec<SessionInfo>,
}

#[derive(Default)]
struct Part {
    load: Load,
    cpu: Option<f64>,
}

/// A terminal that a row of the list stands for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Picked {
    Pane(Id),
    Orphan(SessionId),
}

/// A share of a processor as Orca writes it.
fn percent(share: Option<f64>) -> String {
    match share {
        None => "—".to_owned(),
        Some(share) if share <= 0.0 => "0%".to_owned(),
        Some(share) if share < 0.5 => "<1%".to_owned(),
        Some(share) => format!("{share:.0}%"),
    }
}

impl Resources {
    fn memory_of(&self, process: Option<u32>) -> u64 {
        let load = process.and_then(|process| self.loads.get(&process));
        load.map_or(0, |load| load.memory)
    }

    /// Keep a reading, and tell from the one before how busy each was.
    fn take(&mut self, loads: HashMap<u32, Load>, app: [Load; 2]) {
        let elapsed = self.read.map(|at| at.elapsed().as_secs_f64());
        self.cpu = loads
            .iter()
            .filter_map(|(leader, load)| {
                Some((*leader, load.busy(self.loads.get(leader)?, elapsed?)))
            })
            .collect();
        for (part, load) in self.app.iter_mut().zip(app) {
            part.cpu = elapsed
                .filter(|_| !part.load.ticks.is_empty())
                .map(|elapsed| load.busy(&part.load, elapsed));
            part.load = load;
        }
        self.loads = loads;
        self.read = Some(Instant::now());
    }

    /// A press on a row with Ctrl or Shift: chosen or not, or everything from the row chosen last.
    fn pick(&mut self, row: Picked, range: bool, rows: &[Picked]) {
        let at = |row| rows.iter().position(|one| *one == row);
        let ends = self.anchor.and_then(at).zip(at(row)).filter(|_| range);
        if let Some((from, to)) = ends {
            for one in &rows[from.min(to)..=from.max(to)] {
                if !self.picked.contains(one) {
                    self.picked.push(*one);
                }
            }
            return;
        }
        if let Some(at) = self.picked.iter().position(|one| *one == row) {
            self.picked.remove(at);
        } else {
            self.picked.push(row);
        }
        self.anchor = Some(row);
    }
}

/// A terminal of this window.
struct Held {
    pane: Id,
    title: String,
    memory: u64,
    cpu: Option<f64>,
}

/// A workspace with its terminals.
struct Group {
    name: String,
    memory: u64,
    busy: u64,
    terminals: Vec<Held>,
}

/// Memory as Orca writes it in its Resource Manager.
fn compact(bytes: u64) -> String {
    let mb = (bytes + 512 * 1024) / (1024 * 1024);
    if mb < 1024 {
        format!("{mb} MB")
    } else {
        let tenths = (bytes * 10 + (1 << 29)) / (1 << 30);
        if tenths.is_multiple_of(10) {
            format!("{} GB", tenths / 10)
        } else {
            format!("{}.{} GB", tenths / 10, tenths % 10)
        }
    }
}

/// The sessions that may be ended as left over: shown by nobody, and not those of this window. A daemon that does not
/// say who shows a session has none.
fn left_over(sessions: Vec<SessionInfo>, mine: &HashSet<SessionId>) -> Vec<SessionInfo> {
    sessions
        .into_iter()
        .filter(|s| s.shown == Some(false) && !mine.contains(&s.session))
        .collect()
}

/// What a session is called in a list.
fn called(session: &SessionInfo) -> String {
    let place = session
        .working_directory
        .as_ref()
        .map(|p| p.display().to_string());
    let name = session.title.clone().filter(|title| !title.is_empty());
    match (name, place) {
        (Some(name), Some(place)) => format!("{name} — {place}"),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => format!("term_{}", session.session),
    }
}

impl Workbench {
    /// The sessions that the tabs of this window show.
    pub(super) fn own_sessions_here(&self) -> HashSet<SessionId> {
        self.panes
            .values()
            .filter_map(|pane| pane.session)
            .collect()
    }

    /// The sessions that are spoken for, here or in another window: none of them is left over.
    fn own_sessions(&self, cx: &App) -> HashSet<SessionId> {
        let mut own = self.own_sessions_here();
        own.extend(self.sessions_elsewhere(cx));
        own
    }

    /// How many terminals run, and how many of them no tab shows.
    pub(super) fn terminal_counts(&self) -> (usize, usize) {
        let orphans = self.usage.resources.orphans.len();
        (self.panes.len() + orphans, orphans)
    }

    /// Read what terminals there are, aside; their memory only while it is shown.
    pub(super) fn read_terminals(&self, window: &Window, cx: &Context<Self>) {
        let daemon = self.daemon_client();
        let shown = self.usage.resources.card;
        let mut leaders: Vec<u32> = if shown {
            self.panes
                .values()
                .filter_map(|pane| pane.view.read(cx).process())
                .collect()
        } else {
            Vec::new()
        };
        let reading = cx.background_spawn(async move {
            let sessions = daemon.and_then(|daemon| daemon.terminals().ok());
            let usage = shown.then(|| {
                let theirs = || sessions.iter().flatten().filter_map(|s| s.process);
                leaders.extend(theirs());
                // The daemon started the programs of its terminals.
                let daemon = theirs().find_map(parent_of);
                let app = [
                    process_load(std::process::id()),
                    daemon.map_or_default(process_load),
                ];
                (terminal_loads(&leaders), app)
            });
            (sessions, usage)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (sessions, usage) = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.usage.resources.sessions.clone_from(&sessions);
                this.usage.resources.observed = Some(jiff::Timestamp::now().as_second());
                let sessions = sessions.unwrap_or_default();
                let mut mine = this.own_sessions(cx);
                mine.extend(this.working_sessions());
                this.usage.resources.orphans = left_over(sessions, &mine);
                if let Some((loads, app)) = usage {
                    this.usage.resources.take(loads, app);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_resources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.resources.card = !self.usage.resources.card;
        if self.usage.resources.card {
            self.usage_focus.focus(window, cx);
            self.read_terminals(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    fn close_resources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.resources.card = false;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The workspaces that have a terminal or a running program, in the order that is chosen.
    fn resource_groups(&self, cx: &App) -> Vec<Group> {
        let mut groups: BTreeMap<Option<PathBuf>, Group> = BTreeMap::new();
        let empty = |path: Option<&PathBuf>| Group {
            name: path.map_or_else(|| tr("Other").to_owned(), |p| self.workspace_name(p)),
            memory: path.map_or(0, |p| self.usage.memory_of(p)),
            busy: path.map_or(0, |p| self.usage.busy_of(p)),
            terminals: Vec::new(),
        };
        for path in self.usage.running_paths() {
            groups.insert(Some(path.clone()), empty(Some(path)));
        }
        for workspace in &self.workspaces {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let title = self.tab_title(tab, index, cx);
                for pane in tab.layout.panes() {
                    let process = self
                        .panes
                        .get(&pane)
                        .and_then(|p| p.view.read(cx).process());
                    let resources = &self.usage.resources;
                    let memory = resources.memory_of(process);
                    let cpu = process.and_then(|process| resources.cpu.get(&process).copied());
                    groups
                        .entry(workspace.path.clone())
                        .or_insert_with(|| empty(workspace.path.as_ref()))
                        .terminals
                        .push(Held {
                            pane,
                            title: title.clone(),
                            memory,
                            cpu,
                        });
                }
            }
        }
        let mut groups: Vec<Group> = groups.into_values().collect();
        for group in &mut groups {
            // Outside a workspace there is nothing else to count than the terminals.
            let terminals: u64 = group.terminals.iter().map(|t| t.memory).sum();
            group.memory = group.memory.max(terminals);
        }
        match self.usage.resources.sort {
            Sort::Name => groups.sort_by(|a, b| a.name.cmp(&b.name)),
            Sort::Cpu => groups.sort_by_key(|g| std::cmp::Reverse(g.busy)),
            Sort::Memory => groups.sort_by_key(|g| std::cmp::Reverse(g.memory)),
        }
        groups
    }

    /// Show the terminal of `pane`.
    pub(super) fn go_to_terminal(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.workspaces.iter().find_map(|w| {
            let index = w
                .tabs
                .iter()
                .position(|t| t.layout.panes().contains(&pane))?;
            Some((w.path.clone(), index))
        });
        let Some((path, index)) = found else {
            return;
        };
        self.usage.resources.card = false;
        self.show_workspace(path, window, cx);
        self.show_tab(index, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.active = pane;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// End these panes and these sessions of no tab, as was agreed to. A window beside the main one stays with a new
    /// shell when they were all it had.
    pub(super) fn end_terminals(
        &mut self,
        panes: &[Id],
        orphans: Vec<SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let all = !panes.is_empty() && self.panes.keys().all(|pane| panes.contains(pane));
        if all && self.is_secondary() {
            self.open_shell_tab(window, cx);
        }
        if !panes.is_empty() {
            self.close_panes(panes, window, cx);
        }
        let Some(daemon) = self.daemon_client().filter(|_| !orphans.is_empty()) else {
            return;
        };
        let mut mine = self.own_sessions(cx);
        mine.extend(self.working_sessions());
        // Asked again: someone may have opened one since the question was put.
        let ending = cx.background_spawn(async move {
            let still = left_over(daemon.terminals().unwrap_or_default(), &mine);
            for session in still {
                if orphans.contains(&session.session) {
                    daemon.close(session.session);
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            ending.await;
            let _ = this.update_in(cx, |this, window, cx| this.read_terminals(window, cx));
        })
        .detach();
    }

    /// Ask before terminals are ended, naming those of no tab and what runs in the others.
    fn ask_end(
        &mut self,
        (title, label): (String, &'static str),
        panes: Vec<Id>,
        orphans: &[SessionInfo],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = listed(
            "Running programs that will be stopped: {}",
            &self.running_in(&panes, cx),
        );
        lines.extend(listed(
            "Terminals with no tab that will be ended: {}",
            &Self::named_orphans(orphans),
        ));
        lines.push(Line::Warning(
            tr("Force-quits the terminals named. Any unsaved work in them is lost. This can't be undone.")
                .to_owned(),
        ));
        let orphans: Vec<SessionId> = orphans.iter().map(|s| s.session).collect();
        self.usage.resources.card = false;
        let end = Choice::new("end-terminals", label, true, move |this, window, cx| {
            this.end_terminals(&panes, orphans.clone(), window, cx);
        });
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![end], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn ask_end_pane(&mut self, pane: Id, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = trf("Kill {}?", &[name]);
        self.ask_end((title, "Kill session"), vec![pane], &[], window, cx);
    }

    fn ask_end_orphans(
        &mut self,
        only: Option<SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let orphans: Vec<SessionInfo> = self
            .usage
            .resources
            .orphans
            .iter()
            .filter(|s| only.is_none_or(|one| one == s.session))
            .cloned()
            .collect();
        // As in Orca, one in which nothing runs is ended at once; what cannot be told is asked about.
        let idle = |session: &SessionInfo| session.process.map(running) == Some(Running::Nothing);
        if orphans.iter().all(idle) {
            let ended = orphans.iter().map(|s| s.session).collect();
            self.end_terminals(&[], ended, window, cx);
            return;
        }
        let title = tr("End the terminals with no tab?").to_owned();
        self.ask_end((title, "End all"), Vec::new(), &orphans, window, cx);
    }

    /// Ask before every session is ended, also those of the other windows and of no tab.
    pub(super) fn ask_end_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<Id> = self
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .flat_map(|tab| tab.layout.panes())
            .collect();
        let orphans = self.usage.resources.orphans.clone();
        let elsewhere: Vec<SessionId> = self.sessions_elsewhere(cx).into_iter().collect();
        let title = tr("Kill all terminal sessions?").to_owned();
        let mut lines = vec![Line::Text(
            tr("Ends every terminal session and its agents, including ones with no open tab. Unsaved work is lost.")
                .to_owned(),
        )];
        lines.extend(listed(
            "Running programs that will be stopped: {}",
            &self.running_in(&panes, cx),
        ));
        lines.extend(listed(
            "Terminals with no tab that will be ended: {}",
            &Self::named_orphans(&orphans),
        ));
        if !elsewhere.is_empty() {
            let count = elsewhere.len().to_string();
            lines.push(Line::Warning(trf(
                "Terminals of other windows that will be ended: {}",
                &[&count],
            )));
        }
        let orphans: Vec<SessionId> = orphans.iter().map(|s| s.session).collect();
        self.usage.resources.card = false;
        let end = Choice::new(
            "end-terminals",
            "Kill all sessions",
            true,
            move |this, window, cx| {
                // Those of another window end there when the daemon says so.
                if let Some(daemon) = this.daemon_client() {
                    for &session in &elsewhere {
                        daemon.close(session);
                    }
                }
                this.end_terminals(&panes, orphans.clone(), window, cx);
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![end], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The terminals of no tab, each with what runs in it.
    fn named_orphans(orphans: &[SessionInfo]) -> Vec<String> {
        orphans
            .iter()
            .map(|session| match session.process.map(running) {
                Some(Running::Program(name)) => format!("{} ({name})", called(session)),
                _ => called(session),
            })
            .collect()
    }

    /// A row for each workspace, and under it its terminals.
    fn workspace_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let figures = |busy: String, memory: u64, last: AnyElement| {
            div()
                .flex()
                .gap_2()
                .text_color(muted)
                .child(div().w_10().text_right().child(busy))
                .child(div().w_16().text_right().child(compact(memory)))
                .child(div().w_5().child(last))
        };
        let mut rows = Vec::new();
        let mut at = 0;
        for group in self.resource_groups(cx) {
            rows.push(
                div()
                    .flex()
                    .justify_between()
                    .px_2()
                    .pt_2()
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().flex_1().truncate().child(group.name))
                    .child(figures(
                        format!("{}%", group.busy),
                        group.memory,
                        Empty.into_any_element(),
                    ))
                    .into_any_element(),
            );
            for terminal in group.terminals {
                let (pane, name) = (terminal.pane, terminal.title.clone());
                let end = action(
                    ("terminal-end", at),
                    IconName::Close,
                    trf("End {}", &[&terminal.title]),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_end_pane(pane, &name, window, cx);
                }));
                let picked = self.usage.resources.picked.contains(&Picked::Pane(pane));
                rows.push(
                    div()
                        .id(("terminal-row", at))
                        .debug_selector(move || format!("terminal-row-{at}"))
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl_4()
                        .pr_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|row| row.bg(cx.theme().sidebar_accent))
                        .when(picked, |row| row.bg(cx.theme().sidebar_accent))
                        .child(div().flex_1().truncate().child(terminal.title))
                        .child(figures(
                            percent(terminal.cpu),
                            terminal.memory,
                            end.into_any_element(),
                        ))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if !this.pick_terminal(Picked::Pane(pane), event.modifiers(), cx) {
                                this.go_to_terminal(pane, window, cx);
                            }
                        }))
                        .into_any_element(),
                );
                at += 1;
            }
        }
        rows
    }

    /// The terminals of no tab, each of which can be ended, and all of them together.
    fn orphan_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let orphans = &self.usage.resources.orphans;
        if orphans.is_empty() {
            return Vec::new();
        }
        let all = button("orphans-end", tr("End all"), false, cx)
            .debug_selector(|| "orphans-end".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.ask_end_orphans(None, window, cx)));
        let mut rows = vec![
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .pt_2()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(trf("{} orphan terminals", &[&orphans.len().to_string()]))
                        .child(
                            div()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(cx.theme().muted_foreground)
                                .child(tr("Running with no open tab")),
                        ),
                )
                .child(all)
                .into_any_element(),
        ];
        for (at, session) in orphans.iter().enumerate() {
            let memory = self.usage.resources.memory_of(session.process);
            let cpu = session
                .process
                .and_then(|p| self.usage.resources.cpu.get(&p).copied());
            let picked = self
                .usage
                .resources
                .picked
                .contains(&Picked::Orphan(session.session));
            let id = session.session;
            let end = action(
                ("orphan-end", at),
                IconName::Close,
                trf("End {}", &[&called(session)]),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_end_orphans(Some(id), window, cx);
            }));
            rows.push(
                div()
                    .id(("orphan-row", at))
                    .debug_selector(move || format!("orphan-row-{at}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_4()
                    .pr_2()
                    .rounded_md()
                    .when(picked, |row| row.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.pick_terminal(Picked::Orphan(id), event.modifiers(), cx);
                    }))
                    .child(div().flex_1().truncate().child(called(session)))
                    .child(div().w_10().text_right().child(percent(cpu)))
                    .child(div().w_16().text_right().child(compact(memory)))
                    .child(end)
                    .into_any_element(),
            );
        }
        rows
    }

    /// Every row of the list that can be chosen, as they follow each other.
    fn pickable(&self, cx: &App) -> Vec<Picked> {
        if self.usage.resources.listing {
            return self.shown_ptys(cx);
        }
        let shown = self.resource_groups(cx).into_iter();
        let mine =
            shown.flat_map(|group| group.terminals.into_iter().map(|t| Picked::Pane(t.pane)));
        let orphans = self.usage.resources.orphans.iter();
        mine.chain(orphans.map(|s| Picked::Orphan(s.session)))
            .collect()
    }

    /// A press with Ctrl or Shift chooses the row; false for a plain one.
    fn pick_terminal(&mut self, row: Picked, held: Modifiers, cx: &mut Context<Self>) -> bool {
        if !held.control && !held.shift && !held.platform {
            self.usage.resources.picked.clear();
            return false;
        }
        let rows = self.pickable(cx);
        self.usage.resources.pick(row, held.shift, &rows);
        cx.notify();
        true
    }

    fn ask_end_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = std::mem::take(&mut self.usage.resources.picked);
        let panes: Vec<Id> = picked
            .iter()
            .filter_map(|row| match row {
                Picked::Pane(pane) if self.panes.contains_key(pane) => Some(*pane),
                _ => None,
            })
            .collect();
        let orphans: Vec<SessionInfo> = self
            .usage
            .resources
            .orphans
            .iter()
            .filter(|s| picked.contains(&Picked::Orphan(s.session)))
            .cloned()
            .collect();
        let count = (panes.len() + orphans.len()).to_string();
        let title = trf("End {} terminals?", &[&count]);
        self.ask_end((title, "End all"), panes, &orphans, window, cx);
    }

    /// The bar under the list while rows are chosen.
    fn picked_rows_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let rows = self.pickable(cx);
        let count = self
            .usage
            .resources
            .picked
            .iter()
            .filter(|row| rows.contains(row))
            .count();
        if count == 0 {
            return None;
        }
        let count = count.to_string();
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .pt_2()
                .child(div().flex_1().child(trf("{} selected", &[&count])))
                .child(
                    button("resources-unpick", tr("Clear"), false, cx)
                        .debug_selector(|| "resources-unpick".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.usage.resources.picked.clear();
                            cx.notify();
                        })),
                )
                .child(
                    button("resources-end-picked", trf("End {}", &[&count]), false, cx)
                        .debug_selector(|| "resources-end-picked".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_end_picked(window, cx);
                        })),
                ),
        )
    }

    /// What orcxide itself takes, by its parts.
    fn app_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let app = &self.usage.resources.app;
        let shut = self.usage.resources.app_shut;
        let line = |name: &str, cpu: Option<f64>, memory: u64| {
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().truncate().child(name.to_owned()))
                .child(div().w_10().text_right().child(percent(cpu)))
                .child(div().w_16().text_right().child(compact(memory)))
                .child(div().w_5())
        };
        let cpu = app.iter().filter_map(|part| part.cpu).reduce(|a, b| a + b);
        let memory = app.iter().map(|part| part.load.memory).sum();
        let arrow = if shut {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let mut rows = vec![
            line("Orcxide", cpu, memory)
                .id("resources-app")
                .debug_selector(|| "resources-app".to_owned())
                .items_center()
                .px_2()
                .pt_2()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .child(Icon::new(arrow).size_3())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.usage.resources.app_shut ^= true;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        if !shut {
            let muted = cx.theme().muted_foreground;
            for (name, part) in [tr("Window"), tr("Daemon")].into_iter().zip(app) {
                if part.load.memory > 0 {
                    let row = line(name, part.cpu, part.load.memory);
                    rows.push(row.pl_4().pr_2().text_color(muted).into_any_element());
                }
            }
        }
        rows
    }

    /// The two tabs of the card.
    fn resource_tabs(&self, cx: &Context<Self>) -> Div {
        let shown = self.usage.resources.listing;
        let count = self.panes.len() + self.usage.resources.orphans.len();
        let tab = |id: &'static str, name: String, listing: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .py_1()
                .cursor_pointer()
                .border_b_2()
                .when(shown == listing, |tab| {
                    tab.border_color(cx.theme().foreground)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(shown != listing, |tab| {
                    tab.border_color(transparent_black())
                        .text_color(cx.theme().muted_foreground)
                })
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let resources = &mut this.usage.resources;
                    if resources.listing != listing {
                        resources.listing = listing;
                        resources.picked.clear();
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .gap_4()
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(tab("resources-tab", tr("Resources").to_owned(), false))
            .child(tab(
                "resources-ptys-tab",
                format!("{} {count}", tr("PTYs")),
                true,
            ))
    }

    fn resource_header(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let tracked: u64 = self
            .resource_groups(cx)
            .iter()
            .map(|g| g.memory)
            .sum::<u64>()
            + self
                .usage
                .resources
                .app
                .iter()
                .map(|part| part.load.memory)
                .sum::<u64>();
        let column = |id: &'static str, name: &'static str, sort: Sort| {
            let chosen = self.usage.resources.sort == sort;
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .justify_end()
                .items_center()
                .cursor_pointer()
                .child(tr(name))
                .when(chosen, |column| {
                    column.child(Icon::new(IconName::ArrowDown).size_3())
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.usage.resources.sort = sort;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .px_2()
            .child(
                div()
                    .py_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Resource Manager")),
            )
            .child(div().text_color(muted).child(trf(
                "{} tracked out of {} physical RAM",
                &[&compact(tracked), &compact(machine_memory())],
            )))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_2()
                    .text_color(muted)
                    .child(
                        column("sort-name", "Name", Sort::Name)
                            .justify_start()
                            .flex_1(),
                    )
                    .child(column("sort-cpu", "CPU", Sort::Cpu).w_10())
                    .child(column("sort-memory", "Memory", Sort::Memory).w_16())
                    .child(div().w_5()),
            )
    }

    /// Said over the list while the daemon does not answer.
    fn unreachable_banner(cx: &Context<Self>) -> Div {
        div()
            .flex()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Daemon is not responding")),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(tr(
                        "Resource snapshots and terminal sessions are unavailable.",
                    ))),
            )
            .child(
                button("resources-unreachable-restart", tr("Restart"), false, cx).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.usage.resources.card = false;
                        this.ask_restart_daemon(window, cx);
                    }),
                ),
            )
    }

    /// What can be done about all of it, at the foot of the card.
    fn resource_footer(cx: &Context<Self>) -> Div {
        div()
            .flex()
            .justify_between()
            .p_2()
            .child(
                button("resources-clean-up", tr("Clean up"), false, cx)
                    .debug_selector(|| "resources-clean-up".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.usage.resources.card = false;
                        this.toggle_cleanup(window, cx);
                    })),
            )
            .child(
                button("resources-space", tr("Space"), false, cx)
                    .debug_selector(|| "resources-space".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.usage.resources.card = false;
                        this.show_space(window, cx);
                    })),
            )
            .child(
                button("resources-restart", tr("Restart local daemon…"), false, cx)
                    .debug_selector(|| "resources-restart".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.usage.resources.card = false;
                        this.ask_restart_daemon(window, cx);
                    })),
            )
            .child(
                button("resources-end-all", tr("Kill all sessions…"), false, cx)
                    .debug_selector(|| "resources-end-all".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_end_all(window, cx);
                    })),
            )
    }

    /// The Resource Manager, while it is shown.
    pub(super) fn resources_card(&self, cx: &Context<Self>) -> Option<Deferred> {
        if !self.usage.resources.card {
            return None;
        }
        let listing = self.usage.resources.listing;
        let rows = if listing {
            Vec::new()
        } else {
            self.workspace_rows(cx)
        };
        let idle = (!listing && rows.is_empty()).then(|| {
            div()
                .px_2()
                .py_3()
                .child(tr("No workspaces or agents running"))
        });
        let card = div()
            .id("resources-card")
            .debug_selector(|| "resources-card".to_owned())
            .track_focus(&self.usage_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    // Escape lets go of what is chosen first.
                    if this.usage.resources.picked.is_empty() {
                        this.close_resources(window, cx);
                    } else {
                        this.usage.resources.picked.clear();
                        cx.notify();
                    }
                }
            }))
            .occlude()
            .absolute()
            .right_2()
            .bottom_7()
            .w(px(420.))
            .max_h(relative(0.8))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_xs()
            .shadow_lg()
            .child(self.resource_tabs(cx))
            .children((!listing).then(|| self.resource_header(cx)))
            .children(self.daemon_stalled().then(|| Self::unreachable_banner(cx)))
            .children(if listing {
                self.pty_rows(cx)
            } else {
                self.app_rows(cx)
            })
            .children(rows)
            .children(idle)
            .children(if listing {
                Vec::new()
            } else {
                self.orphan_rows(cx)
            })
            .children(self.picked_rows_bar(cx))
            .child(Self::resource_footer(cx));
        // A press beside the card closes it.
        let around = div()
            .id("resources-around")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_resources(window, cx)),
            );
        Some(deferred(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(around)
                .child(card),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{HashSet, Load, Picked, Resources, SessionInfo, compact, left_over, percent};

    #[test]
    fn memory_is_said_as_orca_says_it() {
        assert_eq!(compact(0), "0 MB");
        assert_eq!(compact(300 << 20), "300 MB");
        assert_eq!(compact(2 << 30), "2 GB");
        assert_eq!(compact(1536 << 20), "1.5 GB");
    }

    #[test]
    fn a_processor_share_is_said_as_orca_says_it() {
        assert_eq!(percent(None), "—");
        assert_eq!(percent(Some(0.0)), "0%");
        assert_eq!(percent(Some(0.2)), "<1%");
        assert_eq!(percent(Some(41.6)), "42%");
        let load = |ticks| Load {
            memory: 0,
            ticks: [(1, ticks)].into(),
        };
        assert!((load(150).busy(&load(100), 2.0) - 25.0).abs() < 1e-9);
    }

    #[test]
    fn shift_chooses_up_to_the_row_chosen_last() {
        let rows = [1, 2, 3, 4].map(Picked::Orphan);
        let mut resources = Resources::default();
        resources.pick(rows[0], false, &rows);
        resources.pick(rows[2], true, &rows);
        assert!(resources.picked == rows[..3]);
        resources.pick(rows[1], false, &rows);
        assert!(resources.picked == [rows[0], rows[2]]);
    }

    #[test]
    fn only_what_nobody_shows_is_left_over() {
        let session = |session, shown| SessionInfo {
            session,
            size: orcxide_protocol::TerminalSize {
                columns: 80,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            },
            working_directory: None,
            title: None,
            process: None,
            shown,
            status: None,
        };
        let all = vec![
            session(1, Some(false)),
            session(2, Some(true)),
            session(3, None),
            session(4, Some(false)),
        ];
        let found = left_over(all, &HashSet::from([4]));
        assert_eq!(found.iter().map(|s| s.session).collect::<Vec<_>>(), [1]);
    }
}
