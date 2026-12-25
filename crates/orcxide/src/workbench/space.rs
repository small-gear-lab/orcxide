// The disk use of each workspace, its columns and their wording follow Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/renderer/src/components/status-bar/workspace-storage/WorkspaceSpaceManagerPanel.tsx
//   src/renderer/src/components/status-bar/workspace-storage/overview/workspace-space-breakdown-list.tsx
//   src/main/workspaces/space-analysis/workspace-space-analysis.ts
//   src/main/workspaces/space-analysis/workspace-space-worktree-row.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What each workspace takes on disk and what in it takes the most, to remove those that are done with.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{DiskEntry, disk_breakdown};

use super::Workbench;
use super::details::name_of;
use super::dialog::button;
use super::usage::bytes;
use crate::i18n::{tr, trf};

/// How many things at the top of a workspace are named.
const NAMED: usize = 20;

/// One workspace as it was scanned.
struct Row {
    path: PathBuf,
    title: String,
    /// The primary checkout or a folder, which stays.
    main: bool,
    bytes: u64,
    entries: Vec<DiskEntry>,
}

#[derive(Default)]
pub(super) struct Space {
    rows: Vec<Row>,
    scanning: bool,
    /// The workspace whose contents are shown.
    opened: Option<PathBuf>,
}

impl Space {
    pub(super) fn forget(&mut self, path: &PathBuf) {
        self.rows.retain(|row| row.path != *path);
    }
}

impl Workbench {
    /// Show what each workspace takes, scanning when it is first shown.
    pub(super) fn show_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleanup.is_none() {
            self.toggle_cleanup(window, cx);
        }
        let Some(cleanup) = &mut self.cleanup else {
            return;
        };
        if cleanup.space.is_none() {
            cleanup.space = Some(Space::default());
            self.scan_space(window, cx);
        }
        cx.notify();
    }

    fn scan_space(&mut self, window: &Window, cx: &Context<Self>) {
        let listed: Vec<(PathBuf, String, bool)> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| {
                project.worktrees.iter().enumerate().map(|(at, worktree)| {
                    let name = name_of(project, worktree);
                    let title = format!("{name} — {}", project.repository.name);
                    (worktree.path.clone(), title, at == 0)
                })
            })
            .collect();
        let Some(space) = self.cleanup.as_mut().and_then(|c| c.space.as_mut()) else {
            return;
        };
        space.scanning = true;
        let reading = cx.background_spawn(async move {
            let paths: Vec<PathBuf> = listed.iter().map(|(path, ..)| path.clone()).collect();
            let mut rows: Vec<Row> = listed
                .into_iter()
                .map(|(path, title, main)| {
                    // A workspace inside another is counted by itself.
                    let without: Vec<PathBuf> = paths
                        .iter()
                        .filter(|other| **other != path && other.starts_with(&path))
                        .cloned()
                        .collect();
                    let (bytes, entries) = disk_breakdown(&path, &without);
                    Row {
                        path,
                        title,
                        main,
                        bytes,
                        entries,
                    }
                })
                .collect();
            rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
            rows
        });
        cx.spawn_in(window, async move |this, cx| {
            let rows = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(space) = this.cleanup.as_mut().and_then(|c| c.space.as_mut()) {
                    space.rows = rows;
                    space.scanning = false;
                    cx.notify();
                }
            });
        })
        .detach();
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

    fn space_row(&self, number: usize, row: &Row, cx: &Context<Self>) -> AnyElement {
        let Some(cleanup) = &self.cleanup else {
            return Empty.into_any_element();
        };
        let path = row.path.clone();
        let chosen = cleanup.chosen.contains(&row.path);
        let can = !row.main && cleanup.changed(&row.path) == Some(false);
        let mark = if chosen {
            "[x]"
        } else if can {
            "[ ]"
        } else {
            " — "
        };
        let opened = cleanup
            .space
            .as_ref()
            .is_some_and(|s| s.opened.as_ref() == Some(&row.path));
        let choose = path.clone();
        div()
            .id(("space-row", number))
            .debug_selector(move || format!("space-row-{number}"))
            .flex()
            .gap_3()
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .when(opened, |line| line.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .id(("space-mark", number))
                    .debug_selector(move || format!("space-mark-{number}"))
                    .child(mark)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.choose_candidate(&choose, cx);
                    })),
            )
            .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
            .child(div().opacity(0.7).child(tr(self.decision(row, cx))))
            .child(div().w_16().text_right().child(bytes(row.bytes)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(space) = this.cleanup.as_mut().and_then(|c| c.space.as_mut()) {
                    space.opened = Some(path.clone());
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// What takes the space of the opened workspace.
    fn space_contents(row: &Row, cx: &Context<Self>) -> Div {
        let largest = row.entries.first().map_or(1, |entry| entry.bytes.max(1));
        let entry_line = |name: String, size: u64| {
            let share = u16::try_from(size.saturating_mul(100) / largest).unwrap_or(100);
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    div().w_24().child(
                        div()
                            .h_1()
                            .rounded_full()
                            .bg(cx.theme().primary)
                            .w(relative(f32::from(share.min(100)) / 100.)),
                    ),
                )
                .child(div().w_16().text_right().child(bytes(size)))
        };
        let named = row.entries.iter().take(NAMED).map(|entry| {
            let slash = if entry.folder { "/" } else { "" };
            entry_line(format!("{}{slash}", entry.name), entry.bytes)
        });
        let others = row.entries.get(NAMED..).filter(|rest| !rest.is_empty());
        let others = others.map(|rest| {
            let size = rest.iter().map(|entry| entry.bytes).sum();
            entry_line(
                trf("Other top-level items ({})", &[&rest.len().to_string()]),
                size,
            )
        });
        let path = row.path.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().font_weight(FontWeight::BOLD).child(row.title.clone()))
            .child(div().opacity(0.7).child(row.path.display().to_string()))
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

    pub(super) fn space_view(&self, space: &Space, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(cleanup) = &self.cleanup else {
            return Vec::new();
        };
        let total: u64 = space.rows.iter().map(|row| row.bytes).sum();
        let reclaimable: u64 = space
            .rows
            .iter()
            .filter(|row| !row.main && cleanup.changed(&row.path) == Some(false))
            .map(|row| row.bytes)
            .sum();
        let said = if space.scanning {
            tr("Scanning workspace sizes").to_owned()
        } else {
            trf(
                "Scanned {} · {} reclaimable",
                &[&bytes(total), &bytes(reclaimable)],
            )
        };
        let rows = space
            .rows
            .iter()
            .enumerate()
            .map(|(number, row)| self.space_row(number, row, cx));
        let opened = space
            .rows
            .iter()
            .find(|row| Some(&row.path) == space.opened.as_ref());
        let contents = opened.map(|row| Self::space_contents(row, cx));
        let rescan = button("space-rescan", tr("Rescan"), false, cx)
            .debug_selector(|| "space-rescan".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.scan_space(window, cx)));
        let delete = button(
            "space-delete",
            trf("Delete selected ({})", &[&cleanup.chosen.len().to_string()]),
            false,
            cx,
        )
        .debug_selector(|| "space-delete".to_owned())
        .when(cleanup.chosen.is_empty(), |delete| delete.opacity(0.4))
        .on_click(cx.listener(|this, _, window, cx| this.ask_chosen(window, cx)));
        vec![
            div().child(said).into_any_element(),
            div()
                .flex()
                .gap_2()
                .child(rescan)
                .child(delete)
                .into_any_element(),
            div().flex().flex_col().children(rows).into_any_element(),
            div().pt_2().children(contents).into_any_element(),
        ]
    }
}
