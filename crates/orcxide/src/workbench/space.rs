// The disk use of each workspace, its chart, table, columns and their wording follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/status-bar/workspace-storage/ (the overview, the table, the toolbar and the manager)
//   src/main/workspaces/space-analysis/workspace-space-analysis.ts
//   src/main/workspaces/space-analysis/workspace-space-analysis-snapshot.ts
//   src/main/workspaces/space-analysis/workspace-space-worktree-row.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What each workspace takes on disk and what in it takes the most, to remove those that are done with.

mod layout;

use std::cmp::Ordering;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{DiskEntry, disk_breakdown};
use serde::{Deserialize, Serialize};

use super::Workbench;
use super::details::name_of;
use super::dialog::button;
use super::past::time_ago;
use super::usage::bytes;
use crate::i18n::{tr, trf};

/// How many things at the top of a workspace are named.
const NAMED: usize = 20;
/// The file of the last scan, beside the log of the removals.
const LAST_SCAN: &str = "workspace-space.json";
/// A longer filter matches nothing, as in Orca.
const QUERY_MAX: usize = 2 * 1024;
const CHART_HEIGHT: f32 = 192.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    #[default]
    Ok,
    Missing,
    NoAccess,
    Failed,
}

impl Status {
    const fn said(self) -> &'static str {
        match self {
            Self::Ok => "Scanned",
            Self::Missing => "Missing",
            Self::NoAccess => "No access",
            Self::Failed => "Failed",
        }
    }
}

/// One workspace as it was scanned.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Row {
    path: PathBuf,
    name: String,
    repository: String,
    branch: String,
    /// The primary checkout or a folder, which stays.
    main: bool,
    bytes: u64,
    status: Status,
    /// Not kept with a past scan, as in Orca.
    #[serde(skip)]
    entries: Vec<DiskEntry>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Snapshot {
    /// Seconds since 1970.
    scanned_at: u64,
    rows: Vec<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Key {
    #[default]
    Size,
    Name,
    Repository,
    Activity,
}

impl Key {
    const ALL: [Self; 4] = [Self::Size, Self::Name, Self::Repository, Self::Activity];

    const fn said(self) -> &'static str {
        match self {
            Self::Size => "Size",
            Self::Name => "Name",
            Self::Repository => "Repository",
            Self::Activity => "Activity",
        }
    }

    /// The order it is in when it is chosen.
    const fn starts_descending(self) -> bool {
        matches!(self, Self::Size | Self::Activity)
    }
}

/// What is known of the disk use, and how it is looked at. It stays while the window does.
#[derive(Default)]
pub(super) struct Space {
    /// The last scan was looked for.
    loaded: bool,
    last: Snapshot,
    scanning: Option<Task<()>>,
    /// How many are done, of how many, and which is next.
    progress: (usize, usize, String),
    filter: Option<(Entity<InputState>, Subscription)>,
    key: Key,
    ascending: bool,
    only_deletable: bool,
    /// The workspace whose contents are shown.
    inspected: Option<PathBuf>,
    /// The workspace whose folders are the chart.
    zoomed: Option<PathBuf>,
    /// The size of the chart when it was last drawn.
    chart: Size<Pixels>,
}

impl Space {
    fn chart_box(
        &self,
        (at, rect): (usize, layout::Rect),
        (things, paths, selected): (&[(String, u64)], &[&PathBuf], Option<usize>),
        zoomed: bool,
        cx: &Context<Workbench>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let fills = [
            theme.chart_2.opacity(0.58),
            theme.chart_4.opacity(0.56),
            theme.chart_1.opacity(0.50),
            theme.chart_3.opacity(0.52),
            theme.chart_5.opacity(0.54),
        ];
        let name = rect.item.of.map_or_else(
            || trf("{} more", &[&rect.item.holds.to_string()]),
            |of| things[of].0.clone(),
        );
        let size = bytes(rect.item.bytes);
        let room = layout::label(
            rect.width / 100. * f32::from(self.chart.width),
            rect.height / 100. * CHART_HEIGHT,
        );
        let chosen = rect.item.of.is_some() && rect.item.of == selected;
        let fill = match rect.item.of {
            None => theme.muted,
            Some(_) if chosen => theme.chart_2.opacity(0.65),
            Some(_) => fills[at % fills.len()],
        };
        let inspect = rect.item.of.filter(|_| !zoomed).map(|of| paths[of].clone());
        div()
            .id(("space-box", at))
            .debug_selector(move || format!("space-box-{at}"))
            .absolute()
            .left(relative(rect.x / 100.))
            .top(relative(rect.y / 100.))
            .w(relative(rect.width / 100.))
            .h(relative(rect.height / 100.))
            .overflow_hidden()
            .border_1()
            .border_color(if chosen { theme.ring } else { theme.background })
            .bg(fill)
            .text_xs()
            .when(room != layout::Label::None, |line| {
                let size = (room == layout::Label::NameAndSize).then(|| {
                    div()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(size)
                });
                line.child(
                    div()
                        .p_2()
                        .child(div().truncate().child(name))
                        .children(size),
                )
            })
            .when_some(inspect, |line, path| {
                line.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rounds.space.inspected = Some(path.clone());
                        this.rounds.space.zoomed = Some(path.clone());
                        cx.notify();
                    }))
            })
    }

    pub(super) fn forget(&mut self, path: &PathBuf, log: Option<&Path>) {
        self.last.rows.retain(|row| row.path != *path);
        self.save(log);
    }

    fn file(log: Option<&Path>) -> Option<PathBuf> {
        Some(log?.with_file_name(LAST_SCAN))
    }

    fn load(&mut self, log: Option<&Path>) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let kept = Self::file(log).and_then(|file| fs::read(file).ok());
        if let Some(last) = kept.and_then(|kept| serde_json::from_slice(&kept).ok()) {
            self.last = last;
        }
    }

    fn save(&self, log: Option<&Path>) {
        let Some(file) = Self::file(log) else {
            return;
        };
        if self.last.scanned_at == 0 {
            return;
        }
        // Nothing is lost when it cannot be written but the sizes, which a scan finds again.
        if let Ok(kept) = serde_json::to_vec(&self.last) {
            let _ = fs::write(file, kept);
        }
    }
}

/// The name and size of each thing of the chart.
fn things_of(rows: &[Row], zoomed: Option<&Row>) -> Vec<(String, u64)> {
    zoomed.map_or_else(
        || {
            rows.iter()
                .filter(|row| row.status == Status::Ok)
                .map(|row| (row.name.clone(), row.bytes))
                .collect()
        },
        |row| {
            row.entries
                .iter()
                .map(|entry| (entry.name.clone(), entry.bytes))
                .collect()
        },
    )
}

/// Measure one workspace. `without` are the workspaces inside it, which are counted by themselves.
fn measure(mut row: Row, without: &[PathBuf]) -> Row {
    row.status = match fs::read_dir(&row.path) {
        Ok(_) => Status::Ok,
        Err(error) => match error.kind() {
            ErrorKind::NotFound => Status::Missing,
            ErrorKind::PermissionDenied => Status::NoAccess,
            _ => Status::Failed,
        },
    };
    if row.status == Status::Ok {
        (row.bytes, row.entries) = disk_breakdown(&row.path, without);
    }
    row
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The order of two rows: by `key`, then the larger first, then by name.
fn compare(
    (left, left_active): (&Row, u64),
    (right, right_active): (&Row, u64),
    key: Key,
    ascending: bool,
) -> Ordering {
    let name = || left.name.to_lowercase().cmp(&right.name.to_lowercase());
    let first = match key {
        Key::Size => left.bytes.cmp(&right.bytes),
        Key::Name => name(),
        Key::Repository => left
            .repository
            .to_lowercase()
            .cmp(&right.repository.to_lowercase())
            .then_with(name),
        Key::Activity => left_active.cmp(&right_active),
    };
    let first = if ascending { first } else { first.reverse() };
    first
        .then_with(|| right.bytes.cmp(&left.bytes))
        .then_with(name)
}

fn matches(row: &Row, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.len() > QUERY_MAX {
        return false;
    }
    let path = row.path.to_string_lossy();
    let status = row.status.said();
    [&*row.name, &*row.repository, &*path, &*row.branch, status]
        .join(" ")
        .to_lowercase()
        .contains(&query)
}

impl Workbench {
    /// Show what each workspace takes, as the last scan found it.
    pub(super) fn show_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleanup.is_none() {
            self.toggle_cleanup(window, cx);
        }
        let Some(cleanup) = &mut self.cleanup else {
            return;
        };
        cleanup.space = true;
        self.rounds.space.load(self.cleanup_log.as_deref());
        if self.rounds.space.filter.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter workspaces")));
            let typed = cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.rounds.space.filter = Some((input, typed));
        }
        cx.notify();
    }

    fn scan_space(&mut self, cx: &mut Context<Self>) {
        let listed: Vec<Row> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| {
                project.worktrees.iter().enumerate().map(|(at, worktree)| {
                    let branch = worktree.branch.clone().unwrap_or_default();
                    Row {
                        path: worktree.path.clone(),
                        name: name_of(project, worktree),
                        repository: project.repository.name.clone(),
                        branch: if project.repository.folder {
                            tr("folder").to_owned()
                        } else if branch.is_empty() {
                            tr("detached").to_owned()
                        } else {
                            branch.trim_start_matches("refs/heads/").to_owned()
                        },
                        main: at == 0,
                        ..Row::default()
                    }
                })
            })
            .collect();
        let paths: Vec<PathBuf> = listed.iter().map(|row| row.path.clone()).collect();
        self.rounds.space.progress = (0, listed.len(), String::new());
        self.rounds.space.scanning = Some(cx.spawn(async move |this, cx| {
            let mut rows = Vec::new();
            for (at, row) in listed.into_iter().enumerate() {
                let next = row.name.clone();
                let told = this.update(cx, |this, cx| {
                    this.rounds.space.progress.0 = at;
                    this.rounds.space.progress.2 = next;
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
                let without: Vec<PathBuf> = paths
                    .iter()
                    .filter(|other| **other != row.path && other.starts_with(&row.path))
                    .cloned()
                    .collect();
                let measured = cx.background_spawn(async move { measure(row, &without) });
                rows.push(measured.await);
            }
            let _ = this.update(cx, |this, cx| {
                this.rounds.space.last = Snapshot {
                    scanned_at: now(),
                    rows,
                };
                this.rounds.space.save(this.cleanup_log.as_deref());
                this.rounds.space.scanning = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Whether it can be removed, and why not.
    fn decision(&self, row: &Row, cx: &App) -> &'static str {
        if row.main {
            return "Keep: main";
        }
        match self.cleanup.as_ref().and_then(|c| c.changed(&row.path)) {
            None => "Keep: git not checked",
            Some(true) => "Keep: changed files",
            Some(false) if self.in_use(&row.path, cx) => "Can delete (in use)",
            Some(false) => "Can delete",
        }
    }

    fn deletable(&self, row: &Row) -> bool {
        let changed = self.cleanup.as_ref().and_then(|c| c.changed(&row.path));
        !row.main && row.status == Status::Ok && changed == Some(false)
    }

    /// When something was last done in it; 0 when that is not known.
    fn active_at(&self, row: &Row) -> u64 {
        let idle = self.cleanup.as_ref().and_then(|c| c.idle(&row.path));
        idle.map_or(0, |idle| now().saturating_sub(idle))
    }

    /// The rows of the table: those that match, in the chosen order.
    fn space_rows(&self, cx: &App) -> Vec<&Row> {
        let space = &self.rounds.space;
        let query = space
            .filter
            .as_ref()
            .map_or_else(String::new, |(input, _)| input.read(cx).value().to_string());
        let mut rows: Vec<(&Row, u64)> = space
            .last
            .rows
            .iter()
            .filter(|row| !space.only_deletable || self.deletable(row))
            .filter(|row| matches(row, &query))
            .map(|row| (row, self.active_at(row)))
            .collect();
        rows.sort_by(|&a, &b| compare(a, b, space.key, space.ascending));
        rows.into_iter().map(|(row, _)| row).collect()
    }

    /// Order by `key`; chosen again, the other way round.
    fn sort_space(&mut self, key: Key, again: bool, cx: &mut Context<Self>) {
        if again && self.rounds.space.key == key {
            self.rounds.space.ascending = !self.rounds.space.ascending;
        } else {
            self.rounds.space.key = key;
            self.rounds.space.ascending = !key.starts_descending();
        }
        cx.notify();
    }

    fn space_row(&self, number: usize, row: &Row, cx: &Context<Self>) -> AnyElement {
        let Some(cleanup) = &self.cleanup else {
            return Empty.into_any_element();
        };
        let chosen = cleanup.chosen.contains(&row.path);
        let can = self.deletable(row);
        let mark = if chosen {
            "[x]"
        } else if can {
            "[ ]"
        } else {
            " — "
        };
        let inspected = self.rounds.space.inspected.as_ref() == Some(&row.path);
        let (choose, inspect) = (row.path.clone(), row.path.clone());
        let active = self.active_at(row);
        let muted = cx.theme().muted_foreground;
        let size = if row.status == Status::Ok {
            bytes(row.bytes)
        } else {
            "—".to_owned()
        };
        let state = if row.status == Status::Ok {
            tr(self.decision(row, cx))
        } else {
            tr(row.status.said())
        };
        div()
            .id(("space-row", number))
            .debug_selector(move || format!("space-row-{number}"))
            .flex()
            .gap_3()
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .when(inspected, |line| line.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .id(("space-mark", number))
                    .debug_selector(move || format!("space-mark-{number}"))
                    .w_6()
                    .child(mark)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.choose_candidate(&choose, cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_2()
                    .child(div().min_w_0().truncate().child(row.name.clone()))
                    .child(div().text_color(muted).truncate().child(row.branch.clone())),
            )
            .child(div().w_24().truncate().child(row.repository.clone()))
            .child(
                div()
                    .w_16()
                    .text_right()
                    .text_color(muted)
                    .child(if active == 0 {
                        "—".to_owned()
                    } else {
                        time_ago(active, now())
                    }),
            )
            .child(div().w_16().text_right().child(size))
            .child(div().w_32().text_right().opacity(0.7).child(state))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.rounds.space.inspected = Some(inspect.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    /// What takes the space of the inspected workspace.
    fn space_contents(row: &Row, cx: &Context<Self>) -> Div {
        let largest = row.entries.first().map_or(1, |entry| entry.bytes.max(1));
        let muted = cx.theme().muted_foreground;
        let line = |at: usize, name: String, size: u64, path: Option<PathBuf>| {
            let share = u16::try_from(size.saturating_mul(100) / largest).unwrap_or(100);
            let bar = div()
                .h_1()
                .rounded_full()
                .bg(cx.theme().primary)
                .w(relative(f32::from(share.clamp(2, 100)) / 100.));
            let line = div()
                .id(("space-item", at))
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().w_24().child(bar))
                .child(div().w_20().text_right().child(bytes(size)));
            match path {
                Some(path) => line
                    .context_menu(move |menu, _, _| {
                        let path = path.clone();
                        menu.item(
                            PopupMenuItem::new(tr("Open in File Manager"))
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        )
                    })
                    .into_any_element(),
                None => line.into_any_element(),
            }
        };
        let named = row
            .entries
            .iter()
            .take(NAMED)
            .enumerate()
            .map(|(at, entry)| {
                let slash = if entry.folder { "/" } else { "" };
                let name = format!("{}{slash}", entry.name);
                line(at, name, entry.bytes, Some(row.path.join(&entry.name)))
            });
        let others = row.entries.get(NAMED..).filter(|rest| !rest.is_empty());
        let others = others.map(|rest| {
            let size = rest.iter().map(|entry| entry.bytes).sum();
            let name = trf("Other top-level items ({})", &[&rest.len().to_string()]);
            line(NAMED, name, size, None)
        });
        let count = row.entries.len();
        let counted = match count {
            1 => trf("{} top-level item", &[&count.to_string()]),
            _ => trf("{} top-level items", &[&count.to_string()]),
        };
        let empty = row.entries.is_empty().then(|| {
            div().text_color(muted).child(if row.status != Status::Ok {
                tr(row.status.said())
            } else if row.bytes > 0 {
                tr("Folder details are not saved with past scans. Refresh to inspect this workspace.")
            } else {
                tr("No files found.")
            })
        });
        let path = row.path.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().font_weight(FontWeight::BOLD).child(row.name.clone()))
                    .child(div().text_color(muted).child(row.repository.clone()))
                    .child(div().flex_1())
                    .child(bytes(row.bytes))
                    .children((count > 0).then(|| div().text_color(muted).child(counted))),
            )
            .child(div().opacity(0.7).child(row.path.display().to_string()))
            .children(empty)
            .children(named)
            .children(others)
            .child(
                div().flex().child(
                    button("space-go", tr("Go to workspace"), false, cx)
                        .debug_selector(|| "space-go".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.cleanup = None;
                            this.show_workspace(Some(path.clone()), window, cx);
                        })),
                ),
            )
    }

    /// The chart: the workspaces, or the folders of the one that is zoomed into.
    fn space_chart(&self, inspected: Option<&Row>, cx: &Context<Self>) -> Div {
        let space = &self.rounds.space;
        let rows = &space.last.rows;
        let zoomed = rows
            .iter()
            .find(|row| Some(&row.path) == space.zoomed.as_ref() && row.status == Status::Ok);
        let things = things_of(rows, zoomed);
        let paths: Vec<&PathBuf> = rows
            .iter()
            .filter(|row| row.status == Status::Ok)
            .map(|row| &row.path)
            .collect();
        let selected = inspected
            .filter(|_| zoomed.is_none())
            .and_then(|row| paths.iter().position(|path| **path == row.path));
        let (width, height) = (f32::from(space.chart.width), CHART_HEIGHT);
        let aspect = if width > 0. { width / height } else { 1. };
        let sizes: Vec<u64> = things.iter().map(|(_, bytes)| *bytes).collect();
        let theme = cx.theme();
        let rects = layout::layout(&sizes, selected, aspect);
        let empty = rects.is_empty().then(|| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child(if space.scanning.is_some() {
                    tr("Scanning workspace sizes. You can leave this page.")
                } else if zoomed.is_some() {
                    tr("No top-level items to show.")
                } else {
                    tr("No scanned workspace sizes yet.")
                })
        });
        let boxes = rects
            .into_iter()
            .enumerate()
            .map(|drawn| space.chart_box(drawn, (&things, &paths, selected), zoomed.is_some(), cx));
        let title = if zoomed.is_some() {
            tr("Folder sizes")
        } else {
            tr("Click a workspace to zoom")
        };
        let zoom = Self::space_zoom(zoomed, inspected, cx);
        let (workbench, known) = (cx.entity(), space.chart);
        // The boxes are cut by how wide the chart is, which is known once it is drawn.
        let measure = canvas(
            move |bounds, _, cx| {
                if bounds.size != known {
                    workbench.update(cx, |this, cx| {
                        this.rounds.space.chart = bounds.size;
                        cx.notify();
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.border)
            .rounded_md()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .px_2()
                    .py_1()
                    .child(title)
                    .children(zoom),
            )
            .child(
                div()
                    .relative()
                    .h(px(CHART_HEIGHT))
                    .overflow_hidden()
                    .child(measure)
                    .children(empty)
                    .children(boxes),
            )
    }

    /// The button that zooms into the inspected workspace, or that goes back to all of them.
    fn space_zoom(
        zoomed: Option<&Row>,
        inspected: Option<&Row>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let zoom = |label: &'static str, to: Option<PathBuf>| {
            button("space-zoom", tr(label), false, cx)
                .debug_selector(|| "space-zoom".to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.rounds.space.zoomed.clone_from(&to);
                    cx.notify();
                }))
        };
        if let Some(row) = zoomed {
            let muted = cx.theme().muted_foreground;
            let name = div().text_color(muted).child(row.name.clone());
            return Some(div().flex().gap_2().child(name).child(zoom("All", None)));
        }
        let row = inspected.filter(|row| !row.entries.is_empty())?;
        Some(div().child(zoom("Zoom", Some(row.path.clone()))))
    }

    /// The totals of the last scan, and the button that makes or stops one.
    fn space_metrics(&self, cx: &Context<Self>) -> Div {
        let space = &self.rounds.space;
        let scanned = space.last.scanned_at > 0;
        let rows = &space.last.rows;
        let measured: Vec<&Row> = rows.iter().filter(|r| r.status == Status::Ok).collect();
        let total: u64 = measured.iter().map(|row| row.bytes).sum();
        let linked: u64 = measured.iter().filter(|r| !r.main).map(|r| r.bytes).sum();
        let count = if measured.len() < rows.len() {
            format!("{}/{}", measured.len(), rows.len())
        } else {
            measured.len().to_string()
        };
        let known = |value: String| if scanned { value } else { "—".to_owned() };
        let updated = if space.scanning.is_some() {
            tr("Scanning").to_owned()
        } else {
            known(time_ago(space.last.scanned_at, now()))
        };
        let muted = cx.theme().muted_foreground;
        let metric = |label: &'static str, value: String| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(div().text_xs().text_color(muted).child(tr(label)))
                .child(value)
        };
        let stops = space.scanning.is_some();
        let label = if stops {
            tr("Cancel")
        } else if scanned {
            tr("Refresh")
        } else {
            tr("Scan")
        };
        div()
            .flex()
            .gap_3()
            .items_center()
            .child(metric("Scanned", known(bytes(total))))
            .child(metric("Linked worktrees", known(bytes(linked))))
            .child(metric("Workspaces", known(count)))
            .child(metric("Updated", updated))
            .child(
                button("space-rescan", label, false, cx)
                    .debug_selector(|| "space-rescan".to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if stops {
                            this.rounds.space.scanning = None;
                            cx.notify();
                        } else {
                            this.scan_space(cx);
                        }
                    })),
            )
    }

    /// The filter, the order, and which are shown and chosen.
    fn space_toolbar(&self, visible: &[PathBuf], cx: &Context<Self>) -> Div {
        let Some(cleanup) = &self.cleanup else {
            return div();
        };
        let space = &self.rounds.space;
        let all = !visible.is_empty() && visible.iter().all(|p| cleanup.chosen.contains(p));
        let workbench = cx.weak_entity();
        let order = Button::new("space-sort")
            .outline()
            .small()
            .label(tr(space.key.said()))
            .icon(IconName::ChevronDown)
            .dropdown_menu(move |mut menu, _, _| {
                for key in Key::ALL {
                    let workbench = workbench.clone();
                    menu = menu.item(PopupMenuItem::new(tr(key.said())).on_click(
                        move |_, _, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.sort_space(key, false, cx);
                            });
                        },
                    ));
                }
                menu
            });
        let only = if space.only_deletable {
            tr("Deletable")
        } else {
            tr("All")
        };
        let select = if all { tr("Clear") } else { tr("Select") };
        let visible = visible.to_vec();
        div()
            .flex()
            .gap_2()
            .items_center()
            .children(
                space
                    .filter
                    .as_ref()
                    .map(|(input, _)| div().flex_1().child(Input::new(input).small())),
            )
            .child(order)
            .child(
                button("space-only", only, space.only_deletable, cx)
                    .debug_selector(|| "space-only".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.rounds.space.only_deletable = !this.rounds.space.only_deletable;
                        cx.notify();
                    })),
            )
            .child(
                button("space-select", select, false, cx)
                    .debug_selector(|| "space-select".to_owned())
                    .when(visible.is_empty(), |select| select.opacity(0.4))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(cleanup) = &this.cleanup else {
                            return;
                        };
                        let toggled: Vec<PathBuf> = visible
                            .iter()
                            .filter(|path| cleanup.chosen.contains(*path) == all)
                            .cloned()
                            .collect();
                        for path in toggled {
                            this.choose_candidate(&path, cx);
                        }
                    })),
            )
    }

    /// The headers of the table, each of which orders by it.
    fn space_headers(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let header = |id: &'static str, label: &'static str, key: Key| {
            let arrow = match (self.rounds.space.key == key, self.rounds.space.ascending) {
                (false, _) => "",
                (true, true) => " ↑",
                (true, false) => " ↓",
            };
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .cursor_pointer()
                .child(format!("{}{arrow}", tr(label)))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_space(key, true, cx)))
        };
        div()
            .flex()
            .gap_3()
            .px_2()
            .text_xs()
            .text_color(muted)
            .child(div().w_6())
            .child(header("space-by-name", "Workspace", Key::Name).flex_1())
            .child(header("space-by-repository", "Repository", Key::Repository).w_24())
            .child(
                header("space-by-activity", "Last active", Key::Activity)
                    .w_16()
                    .text_right(),
            )
            .child(
                header("space-by-size", "Size", Key::Size)
                    .w_16()
                    .text_right(),
            )
            .child(div().w_32().text_right().child(tr("State")))
    }

    /// What is said before anything was scanned.
    fn space_empty(cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_8()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(tr("See where workspace storage goes")),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Scan your workspaces to compare sizes, inspect their largest folders, and review space you can reclaim.",
            )))
            .child(
                button("space-rescan", tr("Scan workspaces"), true, cx)
                    .debug_selector(|| "space-rescan".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.scan_space(cx))),
            )
            .into_any_element()
    }

    fn space_progress(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.rounds.space.scanning.as_ref()?;
        let (done, of, current) = &self.rounds.space.progress;
        let label = trf(
            "Scanning {} of {} · {}",
            &[&done.to_string(), &of.to_string(), current],
        );
        let words = if self.rounds.space.last.scanned_at > 0 {
            "{}. You can leave this page; the last result stays visible."
        } else {
            "{}. You can leave this page."
        };
        let muted = cx.theme().muted_foreground;
        let line = div()
            .text_xs()
            .text_color(muted)
            .child(trf(words, &[&label]));
        Some(line.into_any_element())
    }

    /// How much is chosen, and what is done with it.
    fn space_selected(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let cleanup = self.cleanup.as_ref()?;
        let chosen: Vec<u64> = self
            .rounds
            .space
            .last
            .rows
            .iter()
            .filter(|row| cleanup.chosen.contains(&row.path))
            .map(|row| row.bytes)
            .collect();
        if chosen.is_empty() {
            return None;
        }
        let size = bytes(chosen.iter().sum());
        let muted = cx.theme().muted_foreground;
        let bar = div()
            .flex()
            .gap_2()
            .items_center()
            .child(trf("{} selected", &[&cleanup.chosen.len().to_string()]))
            .child(
                div()
                    .text_color(muted)
                    .child(trf("{} reclaimable", &[&size])),
            )
            .child(div().flex_1())
            .child(
                button("space-clear", tr("Clear"), false, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(cleanup) = &mut this.cleanup {
                            cleanup.chosen.clear();
                            cx.notify();
                        }
                    },
                )),
            )
            .child(
                button("space-delete", tr("Delete selected"), false, cx)
                    .debug_selector(|| "space-delete".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_chosen(window, cx))),
            );
        Some(bar.into_any_element())
    }

    pub(super) fn space_view(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        if self.cleanup.is_none() {
            return Vec::new();
        }
        let space = &self.rounds.space;
        let muted = cx.theme().muted_foreground;
        let scanning = space.scanning.is_some();
        if space.last.scanned_at == 0 && !scanning {
            return vec![Self::space_empty(cx)];
        }
        let mut shown = vec![self.space_metrics(cx).into_any_element()];
        shown.extend(self.space_progress(cx));
        let rows = self.space_rows(cx);
        let ready = || space.last.rows.iter().filter(|r| r.status == Status::Ok);
        let inspected = space
            .last
            .rows
            .iter()
            .find(|row| Some(&row.path) == space.inspected.as_ref())
            .or_else(|| ready().max_by_key(|row| row.bytes));
        shown.push(self.space_chart(inspected, cx).into_any_element());
        shown.push(inspected.map_or_else(
            || {
                let words = tr("Select a workspace to inspect.");
                div().text_color(muted).child(words).into_any_element()
            },
            |row| Self::space_contents(row, cx).into_any_element(),
        ));
        shown.extend(self.space_selected(cx));
        let visible: Vec<PathBuf> = rows
            .iter()
            .filter(|row| self.deletable(row))
            .map(|row| row.path.clone())
            .collect();
        shown.push(self.space_toolbar(&visible, cx).into_any_element());
        shown.push(self.space_headers(cx).into_any_element());
        if rows.is_empty() {
            let words = if space.last.scanned_at == 0 {
                tr("Scanning workspaces. You can leave this page.")
            } else {
                tr("No matching workspaces.")
            };
            shown.push(
                div()
                    .py_4()
                    .text_color(muted)
                    .child(words)
                    .into_any_element(),
            );
        }
        let lines = rows
            .into_iter()
            .enumerate()
            .map(|(number, row)| self.space_row(number, row, cx));
        shown.push(div().flex().flex_col().children(lines).into_any_element());
        shown
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::fs;
    use std::path::Path;

    use super::{Key, QUERY_MAX, Row, Snapshot, Space, Status, compare, matches, measure};

    fn row(name: &str, repository: &str, bytes: u64) -> Row {
        Row {
            path: Path::new("/work").join(name),
            name: name.to_owned(),
            repository: repository.to_owned(),
            bytes,
            ..Row::default()
        }
    }

    #[test]
    fn rows_are_filtered_and_ordered_by_a_column() {
        let (a, b) = (row("alpha", "zoo", 5), row("Beta", "app", 9));
        let order = |key, ascending| compare((&a, 2), (&b, 1), key, ascending);
        assert_eq!(order(Key::Size, false), Ordering::Greater);
        assert_eq!(order(Key::Name, true), Ordering::Less);
        assert_eq!(order(Key::Repository, true), Ordering::Greater);
        assert_eq!(order(Key::Activity, false), Ordering::Less);
        assert!(matches(&a, " ZOO ") && matches(&a, "/work/al") && !matches(&a, "beta"));
        assert!(!matches(&a, &"a".repeat(QUERY_MAX + 1)));
    }

    #[test]
    fn the_last_scan_is_kept_without_the_folders() {
        let root = std::env::temp_dir().join(format!("orcxide-space-kept-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        fs::write(root.join("file"), vec![1; 10_000]).expect("write");
        let measured = measure(
            Row {
                path: root.clone(),
                ..Row::default()
            },
            &[],
        );
        assert_eq!((measured.status, measured.entries.len()), (Status::Ok, 1));
        let missing = measure(row("gone-for-good", "app", 0), &[]);
        assert_eq!(missing.status, Status::Missing);
        let log = root.join("cleanup.log");
        let space = Space {
            last: Snapshot {
                scanned_at: 7,
                rows: vec![measured],
            },
            ..Space::default()
        };
        space.save(Some(&log));
        let mut again = Space::default();
        again.load(Some(&log));
        assert_eq!(again.last.scanned_at, 7);
        assert!(again.last.rows[0].bytes > 0 && again.last.rows[0].entries.is_empty());
        fs::remove_dir_all(&root).expect("remove");
    }
}
