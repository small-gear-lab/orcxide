// The PTYs tab of the Resource Manager and its "End all" follow Orca (https://github.com/stablyai/orca), commit
// 9e2ada721b08:
//   src/renderer/src/components/status-bar/resources/pty/ResourcePtyPanel.tsx
//   src/renderer/src/components/status-bar/resources/pty/ResourcePtyGroupRow.tsx
//   src/renderer/src/components/status-bar/resources/pty/ResourcePtyRow.tsx
//   src/renderer/src/components/status-bar/resources/pty/ResourcePtyDetails.tsx
//   src/renderer/src/components/status-bar/resources/pty/resource-pty-view-model.ts
//   src/renderer/src/components/status-bar/resources/pty/resource-pty-running-work.ts
//   src/renderer/src/components/status-bar/resources/popover/ResourceUsageDialogs.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The PTYs tab of the Resource Manager: every terminal, by workspace, with what is known of each.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_protocol::SessionId;
use orcxide_terminal::{Running, running};

use super::{Picked, Workbench, called};
use crate::dates;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::dialog::button;
use crate::workbench::ports::action;

/// A line of the tab: the terminals of no tab, or those of one workspace; that outside any workspace has no path.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum GroupKey {
    NoTab,
    Workspace(Option<PathBuf>),
}

#[derive(Clone)]
struct Pty {
    row: Picked,
    title: String,
    workspace: Option<String>,
    project: Option<String>,
    session: Option<SessionId>,
    process: Option<u32>,
    /// The program in front, when it can be told.
    foreground: Option<String>,
    directory: Option<PathBuf>,
    /// Whether an agent runs in it; unknown without a file that it reports in.
    owned: Option<bool>,
    running: Running,
}

struct PtyGroup {
    key: GroupKey,
    name: String,
    used: u64,
    rows: Vec<Pty>,
}

/// Whether the file that a terminal reports in says that an agent still runs there.
fn reporting(file: &Path) -> Option<bool> {
    let told = fs::read_to_string(file).ok()?;
    Some(!told.starts_with("exited"))
}

fn date_and_time(at: i64) -> String {
    Timestamp::from_second(at)
        .map_or_default(|at| dates::day_time(TimeZone::system().to_datetime(at)))
}

fn base_name(program: &str) -> String {
    let leaf = program.rsplit('/').next().unwrap_or(program);
    leaf.to_owned()
}

impl Workbench {
    fn project_name_of(&self, path: &Path) -> Option<String> {
        let mut projects = self.sidebar.projects.iter();
        let found = projects.find(|p| p.worktrees.iter().any(|w| w.path == path))?;
        Some(found.repository.name.clone())
    }

    fn pty_of_pane(&self, pane: Id, title: String, cx: &App) -> Option<Pty> {
        let held = self.panes.get(&pane)?;
        let view = held.view.read(cx);
        let words = view.foreground();
        let file = held.status_file.as_deref();
        let owned = held.recognised.is_some() || file.and_then(reporting) == Some(true);
        Some(Pty {
            row: Picked::Pane(pane),
            title: held.title.clone().unwrap_or(title),
            workspace: None,
            project: None,
            session: held.session,
            process: view.process(),
            foreground: words.and_then(|words| Some(base_name(words.first()?))),
            directory: view.working_directory(),
            owned: Some(owned),
            running: view.running(),
        })
    }

    /// The lines of the tab: the terminals with no tab first, then each workspace, the one used last above.
    fn pty_groups(&self, cx: &App) -> Vec<PtyGroup> {
        let mut groups = Vec::new();
        for workspace in &self.workspaces {
            let path = workspace.path.as_deref();
            let name = path.map_or_else(|| tr("Unassigned").to_owned(), |p| self.workspace_name(p));
            let project = path.and_then(|p| self.project_name_of(p));
            let mut rows = Vec::new();
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let title = self.tab_title(tab, index, cx);
                for pane in tab.layout.panes() {
                    if let Some(mut pty) = self.pty_of_pane(pane, title.clone(), cx) {
                        pty.workspace = path.map(|_| name.clone());
                        pty.project.clone_from(&project);
                        rows.push(pty);
                    }
                }
            }
            if !rows.is_empty() {
                groups.push(PtyGroup {
                    key: GroupKey::Workspace(workspace.path.clone()),
                    name,
                    used: workspace.used.unwrap_or_default(),
                    rows,
                });
            }
        }
        // Those of the floating terminal are of no workspace.
        let floating: Vec<Pty> = self
            .floating_panes()
            .iter()
            .filter_map(|&pane| self.pty_of_pane(pane, tr("Terminal").to_owned(), cx))
            .collect();
        if !floating.is_empty() {
            let key = GroupKey::Workspace(None);
            if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
                group.rows.extend(floating);
            } else {
                groups.push(PtyGroup {
                    key,
                    name: tr("Unassigned").to_owned(),
                    used: 0,
                    rows: floating,
                });
            }
        }
        for group in &mut groups {
            group.rows.sort_by_key(|pty| pty.title.to_lowercase());
        }
        groups.sort_by(|a, b| {
            let name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
            b.used.cmp(&a.used).then_with(name)
        });
        let orphans = &self.usage.resources.orphans;
        if !orphans.is_empty() {
            let rows = orphans.iter().map(|session| {
                let found = session.process.map_or(Running::Unknown, running);
                Pty {
                    row: Picked::Orphan(session.session),
                    title: called(session),
                    workspace: None,
                    project: None,
                    session: Some(session.session),
                    process: session.process,
                    foreground: match &found {
                        Running::Program(name) => Some(base_name(name)),
                        _ => None,
                    },
                    directory: session.working_directory.clone(),
                    owned: session.status.as_deref().and_then(reporting),
                    running: found,
                }
            });
            let group = PtyGroup {
                key: GroupKey::NoTab,
                name: tr("Not in a tab").to_owned(),
                used: 0,
                rows: rows.collect(),
            };
            groups.insert(0, group);
        }
        groups
    }

    /// The rows of the open lines, which can be chosen.
    pub(super) fn shown_ptys(&self, cx: &App) -> Vec<Picked> {
        let open = &self.usage.resources.open_groups;
        let groups = self.pty_groups(cx).into_iter();
        groups
            .filter(|group| open.contains(&group.key))
            .flat_map(|group| group.rows.into_iter().map(|pty| pty.row))
            .collect()
    }

    /// End one terminal: at once when nothing runs in it, and asked otherwise.
    fn end_pty(&mut self, row: Picked, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Picked::Orphan(session) => self.ask_end_orphans(Some(session), window, cx),
            Picked::Pane(pane) => {
                let view = self.panes.get(&pane).map(|held| held.view.read(cx));
                if view.is_some_and(|view| view.running() == Running::Nothing) {
                    self.end_terminals(&[pane], Vec::new(), window, cx);
                } else {
                    self.ask_end_pane(pane, name, window, cx);
                }
            }
        }
    }

    /// End every terminal of a line, after asking when something runs in one or that cannot be told. One of no tab
    /// that an agent owns stays.
    fn end_all_of(&mut self, key: &GroupKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.pty_groups(cx).into_iter().find(|g| &g.key == key) else {
            return;
        };
        self.usage.resources.open_groups.insert(key.clone());
        let protect = *key == GroupKey::NoTab;
        let (kept, rows): (Vec<Pty>, Vec<Pty>) = group
            .rows
            .into_iter()
            .partition(|pty| protect && pty.owned == Some(true));
        self.usage.resources.kept = kept.iter().map(|pty| pty.row).collect();
        cx.notify();
        let panes: Vec<Id> = rows
            .iter()
            .filter_map(|pty| match pty.row {
                Picked::Pane(pane) => Some(pane),
                Picked::Orphan(_) => None,
            })
            .collect();
        let orphans: Vec<SessionId> = rows
            .iter()
            .filter_map(|pty| match pty.row {
                Picked::Orphan(session) => Some(session),
                Picked::Pane(_) => None,
            })
            .collect();
        let busy: Vec<String> = rows
            .iter()
            .filter_map(|pty| match &pty.running {
                Running::Program(name) => Some(format!("{} ({name})", pty.title)),
                _ => None,
            })
            .collect();
        let unknown: Vec<String> = rows
            .iter()
            .filter(|pty| pty.running == Running::Unknown)
            .map(|pty| pty.title.clone())
            .collect();
        if busy.is_empty() && unknown.is_empty() {
            if !rows.is_empty() {
                self.end_terminals(&panes, orphans, window, cx);
            }
            return;
        }
        let mut lines = Vec::new();
        if !busy.is_empty() {
            let count = busy.len().to_string();
            lines.push(Line::Text(trf(
                "{} sessions are running agents or other programs.",
                &[&count],
            )));
            lines.extend(listed("Running programs that will be stopped: {}", &busy));
        }
        if !unknown.is_empty() {
            let count = unknown.len().to_string();
            lines.push(Line::Text(trf(
                "Couldn't check for running work in {} terminals.",
                &[&count],
            )));
        }
        lines.push(Line::Warning(
            tr("Ending these terminals stops their processes and can lose unsaved work.")
                .to_owned(),
        ));
        self.usage.resources.card = false;
        let end = Choice::new("end-terminals", "End all", true, move |this, window, cx| {
            this.end_terminals(&panes, orphans.clone(), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("End all terminals?").to_owned();
        let asked = Confirmation::new(title, lines, vec![end], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// What is known of a terminal, under its row.
    fn pty_details(&self, pty: &Pty, at: usize, cx: &Context<Self>) -> Div {
        let unavailable = || tr("Unavailable").to_owned();
        let binding = match pty.row {
            Picked::Pane(_) => tr("Has tab"),
            Picked::Orphan(_) => tr("No tab"),
        };
        let owned = match pty.owned {
            Some(true) => tr("Present"),
            Some(false) => tr("Absent"),
            None => tr("Unknown"),
        };
        let shown = |path: &PathBuf| path.display().to_string();
        let id = pty.session.map(|session| format!("term_{session}"));
        let observed = self.usage.resources.observed;
        let fields = [
            (tr("Workspace"), pty.workspace.clone()),
            (tr("Project"), pty.project.clone()),
            (tr("Last seen process"), pty.foreground.clone()),
            (tr("Tab"), Some(binding.to_owned())),
            (tr("Last-reported cwd"), pty.directory.as_ref().map(shown)),
            (tr("PID"), pty.process.map(|pid| pid.to_string())),
            (tr("Agent ownership evidence"), Some(owned.to_owned())),
        ];
        let field = |label: &str, value: Div| {
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .w_32()
                        .text_color(cx.theme().muted_foreground)
                        .child(label.to_owned()),
                )
                .child(value.flex_1().overflow_hidden())
        };
        let text = |value: Option<String>| div().child(value.unwrap_or_else(unavailable));
        let session = id.clone().map(|id| {
            action(
                ("pty-copy", at),
                IconName::Copy,
                tr("Copy orcxide session ID").to_owned(),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
            }))
        });
        div()
            .debug_selector(move || format!("pty-details-{at}"))
            .flex()
            .flex_col()
            .pl_8()
            .pr_2()
            .pb_1()
            .children(
                fields
                    .into_iter()
                    .map(|(label, value)| field(label, text(value))),
            )
            .child(field(
                tr("orcxide session ID"),
                text(id).flex().gap_2().children(session),
            ))
            .child(field(
                tr("Observation time"),
                text(observed.map(date_and_time)),
            ))
    }

    fn pty_row(&self, pty: &Pty, at: usize, cx: &Context<Self>) -> Div {
        let resources = &self.usage.resources;
        let row = pty.row;
        let picked = resources.picked.contains(&row);
        let open = resources.details.contains(&row);
        let kept = resources.kept.contains(&row);
        let orphan = matches!(row, Picked::Orphan(_));
        let name = pty.title.clone();
        let go = match row {
            Picked::Pane(pane) => Some(
                action(
                    ("pty-go", at),
                    IconName::ArrowRight,
                    tr("Go to terminal").to_owned(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.go_to_terminal(pane, window, cx);
                })),
            ),
            Picked::Orphan(_) => None,
        };
        let end = button(("pty-end", at), tr("End"), false, cx)
            .debug_selector(move || format!("pty-end-{at}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.end_pty(row, &name, window, cx);
            }));
        let line = div()
            .id(("pty-row", at))
            .debug_selector(move || format!("pty-row-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .pl_4()
            .pr_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .when(picked, |row| row.bg(cx.theme().sidebar_accent))
            .child(Icon::new(IconName::SquareTerminal).size_3())
            .child(div().flex_1().truncate().child(pty.title.clone()))
            .children(
                pty.workspace
                    .clone()
                    .filter(|_| orphan)
                    .map(|workspace| div().truncate().child(workspace)),
            )
            .children(kept.then(|| {
                div()
                    .text_color(cx.theme().danger)
                    .child(tr("Agent running"))
            }))
            .children(go)
            .child(end)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if !this.pick_terminal(row, event.modifiers(), cx) {
                    let details = &mut this.usage.resources.details;
                    if !details.remove(&row) {
                        details.insert(row);
                    }
                    cx.notify();
                }
            }));
        div()
            .flex()
            .flex_col()
            .child(line)
            .children(open.then(|| self.pty_details(pty, at, cx)))
    }

    /// What the PTYs tab shows.
    pub(super) fn pty_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let groups = self.pty_groups(cx);
        if groups.is_empty() {
            let none = div().px_2().py_3().child(tr("No local orcxide PTYs"));
            return vec![none.into_any_element()];
        }
        let mut rows = Vec::new();
        let mut at = 0;
        for (index, group) in groups.into_iter().enumerate() {
            let open = self.usage.resources.open_groups.contains(&group.key);
            let arrow = if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            let (toggled, ended) = (group.key.clone(), group.key);
            let count = group.rows.len().to_string();
            let end_all = button(("pty-end-all", index), tr("End all"), false, cx)
                .debug_selector(move || format!("pty-end-all-{index}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end_all_of(&ended, window, cx);
                }));
            rows.push(
                div()
                    .id(("pty-group", index))
                    .debug_selector(move || format!("pty-group-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pt_2()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .child(Icon::new(arrow).size_3())
                    .child(div().flex_1().truncate().child(group.name))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(trf("{} PTYs", &[&count])),
                    )
                    .child(end_all)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let groups = &mut this.usage.resources.open_groups;
                        if !groups.remove(&toggled) {
                            groups.insert(toggled.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                for pty in &group.rows {
                    rows.push(self.pty_row(pty, at, cx).into_any_element());
                    at += 1;
                }
            }
        }
        rows
    }
}
