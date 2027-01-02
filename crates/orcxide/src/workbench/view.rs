// The limits and the usual widths of the sidebars follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/shared/ui-chrome/window-chrome-ui-state-parse.ts
//   src/shared/orca-profiles/constants.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How the user arranged the window, which is no setting: kept in `view.json` beside the registry.

use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::Workbench;
use super::card::Cards;
use super::file_view::Drafts;
use super::listing::Head;
use super::listing::{Arrangement, Away, Facts, Group, arrange};
use super::project_groups::clustered;
use super::sections::Section;
use crate::status::Status;

/// The narrowest a sidebar can be dragged to, in pixels.
const NARROWEST: f32 = 220.;
/// The widest the sidebar at the left can be.
const WIDEST_LEFT: f32 = 500.;
/// What the sidebar at the right leaves of the window to the rest.
const LEFT_OVER: f32 = 320.;
/// The width of the strip that is dragged: it is taken by its middle.
const HANDLE: f32 = 5.;

// Each is a switch of its own.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct View {
    /// The devices that were opened in the emulator tab, the last first.
    pub(super) emulator_recent: Vec<String>,
    pub(super) sidebar_width: u16,
    /// Of the sidebar at the right.
    pub(super) side_width: u16,
    /// How the list of workspaces is grouped, sorted and filtered.
    pub(super) list: Arrangement,
    pub(super) cards: Cards,
    /// The widths that were chosen for the columns of tables, by file and separator.
    pub(super) table_widths: BTreeMap<String, BTreeMap<usize, u16>>,
    /// The long lines of a file run on to the right.
    pub(super) no_wrap: bool,
    /// The logins that were marked as bots among the comments of pull requests, in small letters.
    pub(super) bot_authors: Vec<String>,
    /// The long lines of the changes are wrapped.
    pub(super) diff_wrap: bool,
    /// How the issues of Linear are listed.
    pub(super) linear_list: super::tasks::linear::list::Options,
    /// The sidebar at the right was closed. It is open on the first start, as in Orca.
    pub(super) side_closed: bool,
    /// The order of the tabs of the sidebar at the right, and of those in the home of a bot. Empty until one is moved.
    pub(super) side_order: Vec<String>,
    pub(super) side_bot_order: Vec<String>,
    /// What the Git Graph of a workspace shows: the full names of branches and tags, or `HEAD` alone for what is
    /// checked out. A workspace that is not here shows all of them.
    pub(super) graph_filters: std::collections::BTreeMap<std::path::PathBuf, Vec<String>>,
    /// Where those tabs are.
    pub(super) side_bar: super::side::BarPosition,
    /// Docked developer tools of the browser are at the right of the page, not under it.
    pub(super) devtools_right: bool,
    /// The percent of the pane that they take, under the page and at its right.
    pub(super) devtools_bottom: u8,
    pub(super) devtools_side: u8,
    /// Sections of the sidebar that were hidden.
    pub(super) hidden_sections: BTreeSet<Section>,
    /// The threads of the agents are listed in the sidebar; off until asked for, as in Orca.
    pub(super) show_threads: bool,
    /// The section of the threads is folded to its heading.
    pub(super) threads_folded: bool,
    /// How tall that section was dragged to; 0 for the usual.
    pub(super) threads_height: u16,
    /// What a row of a thread shows.
    pub(super) thread_display: super::threads::Display,
    /// How the list of the unified sidebar is arranged.
    pub(super) unified: super::unified_sidebar::Choices,
    /// The workspaces whose explorer leaves dotfiles out. Every other one lists them.
    pub(super) dotfiles_hidden: BTreeSet<PathBuf>,
    /// The pet was hidden from its menu, while its setting stays on.
    pub(super) pet_hidden: bool,
    /// The width and height of the pet; 0 for the usual size.
    pub(super) pet_size: u16,
    /// The image of the user that is the pet; empty for Mochi.
    pub(super) pet_image: String,
    /// Where the pet was dragged to, from the right and the bottom of the window.
    pub(super) pet_at: Option<(i32, i32)>,
    /// What the theme of the terminal replaced in the settings of Claude Code.
    pub(super) claude_theme: Option<crate::claude_theme::Taken>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            sidebar_width: 280,
            side_width: 350,
            list: Arrangement::default(),
            cards: Cards::default(),
            table_widths: BTreeMap::new(),
            no_wrap: false,
            bot_authors: Vec::new(),
            emulator_recent: Vec::new(),
            diff_wrap: false,
            linear_list: super::tasks::linear::list::Options::default(),
            side_closed: false,
            side_order: Vec::new(),
            side_bot_order: Vec::new(),
            graph_filters: std::collections::BTreeMap::new(),
            side_bar: super::side::BarPosition::default(),
            devtools_right: false,
            devtools_bottom: 40,
            devtools_side: 45,
            hidden_sections: BTreeSet::new(),
            show_threads: false,
            threads_folded: false,
            threads_height: 0,
            thread_display: super::threads::Display::default(),
            unified: super::unified_sidebar::Choices::default(),
            dotfiles_hidden: BTreeSet::new(),
            pet_hidden: false,
            pet_size: 0,
            pet_image: String::new(),
            pet_at: None,
            claude_theme: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Kept {
    pub(super) view: View,
    /// Where it is written; nowhere without this.
    file: Option<PathBuf>,
    /// The threads of the agents, which the sidebar lists.
    pub(super) threads: super::threads::ThreadList,
    /// What is typed in files and not saved.
    pub(super) drafts: Drafts,
}

/// One of the two edges that are dragged.
#[derive(Debug, Clone, Copy)]
pub(super) struct LeftEdge;
#[derive(Debug, Clone, Copy)]
pub(super) struct RightEdge;

/// What is drawn under the pointer while an edge is dragged: nothing.
pub(super) struct Dragging;

impl Render for Dragging {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// A width in whole pixels between the two.
fn pixels(width: f32, widest: f32) -> u16 {
    let width = width.clamp(NARROWEST, widest.max(NARROWEST)).round();
    format!("{width}").parse().unwrap_or(u16::MAX)
}

/// The strip along an edge of a sidebar that is dragged.
fn handle<T: Copy + 'static>(id: &'static str, edge: T, cx: &App) -> Stateful<Div> {
    let lit = cx.theme().drag_border;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(HANDLE))
        .cursor_col_resize()
        .occlude()
        .hover(move |edge| edge.bg(lit))
        .on_drag(edge, |_, _, _, cx| cx.new(|_| Dragging))
}

impl Workbench {
    /// Open the sidebar at the right unless it was left closed; for when the view file was just read.
    pub fn open_side_as_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.wants_side() {
            self.refresh_side(window, cx);
        }
    }

    /// Whether the sidebar at the right is to be open: only a window that keeps its arrangement says so.
    pub(super) const fn wants_side(&self) -> bool {
        self.kept.file.is_some() && !self.kept.view.side_closed
    }

    /// Keep that the user opened or closed the sidebar at the right.
    pub(super) fn keep_side_closed(&mut self, closed: bool, cx: &mut Context<Self>) {
        self.arrange_window(|view| view.side_closed = closed, cx);
    }

    /// Keep how the window is arranged in this file, and arrange it as it says.
    pub fn set_view_file(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        // A file that cannot be read, or is not what was written, gives the usual arrangement.
        let view = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        self.kept.view = view;
        self.keep_threads_beside(&file);
        self.kept.file = Some(file);
        self.note_threads(cx);
        cx.notify();
    }

    /// Change how the window is arranged, and keep that.
    pub(super) fn arrange_window(&mut self, edit: impl FnOnce(&mut View), cx: &mut Context<Self>) {
        let before = self.kept.view.clone();
        edit(&mut self.kept.view);
        if self.kept.view == before {
            return;
        }
        if let Some(file) = &self.kept.file
            && let Err(error) = write(file, &self.kept.view)
        {
            self.sidebar.report(format!("{}: {error}", file.display()));
        }
        cx.notify();
    }

    /// What only the window knows of the workspace of `path`.
    pub(super) fn facts(&self, path: &Path, cx: &App) -> Facts {
        let workspace = self
            .workspaces
            .iter()
            .find(|w| w.path.as_deref() == Some(path));
        let attention = match self.agent_status(&path.to_owned()) {
            Some(Status::Waiting | Status::Failed) => 0,
            Some(Status::Done) if self.is_unread(&path.to_owned()) => 1,
            Some(Status::Working) => 2,
            _ => 3,
        };
        Facts {
            sleeping: workspace.is_none_or(|w| w.tabs.is_empty()),
            shown: self.workspace().path.as_deref() == Some(path),
            activity: workspace.and_then(|w| w.stirred).unwrap_or(0),
            attention,
            pr: self.pr_group(path),
            away: Away {
                popped_out: !self.is_secondary() && self.elsewhere(path, cx).is_some(),
                under_bot: self.sections().bots && self.under_a_bot(path),
            },
        }
    }

    /// The groups of the list of workspaces, as the sidebar shows them.
    pub(super) fn groups(&self, cx: &App) -> Vec<Group> {
        let board = &self.prefs.board.statuses;
        let arrangement = Arrangement {
            keep_pinned_in_lists: self.prefs.keep_pinned_in_lists,
            ..self.kept.view.list.clone()
        };
        let groups = arrange(&self.sidebar.projects, &arrangement, board, &|path| {
            self.facts(path, cx)
        });
        // The projects of a group of projects stand together.
        clustered(groups, |group| match group.head {
            Head::Project(number) => self.group_of_project(number).map(|g| g.id.clone()),
            _ => None,
        })
    }

    /// The workspaces of the list in the order they are listed, those of folded groups among them.
    pub(super) fn listed_workspaces(&self, cx: &App) -> Vec<PathBuf> {
        let projects = &self.sidebar.projects;
        let mut seen = HashSet::new();
        self.groups(cx)
            .iter()
            .flat_map(|group| &group.entries)
            .map(|entry| projects[entry.project].worktrees[entry.place].path.clone())
            // A pinned one may be listed twice; its first place counts.
            .filter(|path| seen.insert(path.clone()))
            .collect()
    }

    pub(super) fn drag_sidebar_width(
        &mut self,
        event: &DragMoveEvent<LeftEdge>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let width = f32::from(event.event.position.x - event.bounds.origin.x) + HANDLE / 2.;
        let width = pixels(width, WIDEST_LEFT);
        self.arrange_window(|view| view.sidebar_width = width, cx);
    }

    pub(super) fn drag_side_width(
        &mut self,
        event: &DragMoveEvent<RightEdge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let beside = if self.kept.view.side_bar == super::side::BarPosition::Side {
            super::side::BESIDE
        } else {
            0.
        };
        let width = f32::from(event.bounds.right() - event.event.position.x) + HANDLE / 2. - beside;
        let left = if self.sidebar.hidden {
            0.
        } else {
            f32::from(self.kept.view.sidebar_width)
        };
        let widest = f32::from(window.viewport_size().width) - left - LEFT_OVER - beside;
        let width = pixels(width, widest);
        self.arrange_window(|view| view.side_width = width, cx);
    }
}

/// The edge of the sidebar at the left.
pub(super) fn left_handle(cx: &App) -> Stateful<Div> {
    handle("sidebar-resize", LeftEdge, cx).right_0()
}

/// The edge of the sidebar at the right.
pub(super) fn right_handle(cx: &App) -> Stateful<Div> {
    handle("side-resize", RightEdge, cx).left_0()
}

/// Written beside and renamed, so that a crash leaves the old file or the new one.
fn write(file: &Path, view: &View) -> std::io::Result<()> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let beside = file.with_extension("new");
    std::fs::write(&beside, serde_json::to_vec_pretty(view)?)?;
    std::fs::rename(beside, file)
}
