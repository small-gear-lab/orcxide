// The board, its columns, its search and the looks of the statuses follow Orca (https://github.com/stablyai/orca),
// commit 544803b9c:
//   src/renderer/src/components/sidebar/workspace-board/surface/WorkspaceKanbanDrawerHeader.tsx
//   src/renderer/src/components/sidebar/workspace-board/surface/use-workspace-kanban-create-worktree.ts
//   src/renderer/src/components/sidebar/workspace-board/search/WorkspaceKanbanSearchField.tsx
//   src/renderer/src/components/sidebar/workspace-board/search/workspace-kanban-search.ts
//   src/renderer/src/components/sidebar/workspace-board/viewport/WorkspaceKanbanStatusLane.tsx
//   src/renderer/src/components/sidebar/workspace-board/viewport/use-workspace-kanban-column-resize.ts
//   src/renderer/src/components/sidebar/workspace-board/drag/WorkspaceKanbanPinDropTarget.tsx
//   src/renderer/src/components/sidebar/workspace-status/presentation/workspace-status.ts
//   src/renderer/src/components/sidebar/workspace-status/presentation/workspace-status-icon-options.ts
// The drag that opens the board follows commit 7873f6ff7:
//   src/renderer/src/components/sidebar/workspace-board/surface/useWorkspaceBoardPanel.ts
//   src/renderer/src/components/sidebar/worktree-list/drag/pointer-commit.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Every workspace as a card, in a column for its status.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::statuses::StatusDefinition;
use orcxide_core::{Details, LinkSource, Status};

use super::Workbench;
use super::details::name_of;
use super::listing::{Entry, Head};
use super::tours::TourTarget;
use super::view_menu::Row;
use crate::config::{BoardConfig, status_name};
use crate::github::tickets::{self, Choice, Edit};
use crate::github::trackers::Tracker;
use crate::i18n::{tr, trf};

/// A search that is longer than this leaves the board as it is.
const LONGEST_SEARCH: usize = 2 * 1024;

/// A board that a drag holds open.
#[derive(Clone, Copy)]
struct Preview {
    /// What was shown before.
    back: Option<super::Overlay>,
}

/// What the board holds while it is open.
#[derive(Default)]
pub(super) struct BoardView {
    /// While a drag holds it open: what was shown before.
    preview: Option<Preview>,
    /// Where the columns are scrolled to.
    scroll: ScrollHandle,
    pub(super) settings: Option<super::board_settings::BoardSettings>,
    search: Option<(Entity<InputState>, Subscription)>,
}

/// The color of a status, by its name in Orca.
pub(super) fn color_of(color: &str, cx: &App) -> Hsla {
    let hex = match color {
        "blue" => 0x003b_82f6,
        "sky" => 0x000e_a5e9,
        "violet" => 0x008b_5cf6,
        "amber" => 0x00f5_9e0b,
        "emerald" => 0x0010_b981,
        "rose" => 0x00f4_3f5e,
        "zinc" => 0x0071_717a,
        "conductor-done" => 0x00c7_a594,
        "conductor-review" => 0x0016_a34a,
        "conductor-progress" => 0x00d4_a300,
        _ => return cx.theme().muted_foreground,
    };
    rgb(hex).into()
}

/// The picture of an icon of a status.
pub(super) fn icon_of(icon: &str) -> Icon {
    let name = match icon {
        "circle" => IconName::Circle,
        "circle-progress" | "conductor-progress" => {
            return Icon::empty().path("orcxide/status-progress.svg");
        }
        "git-pull-request" | "conductor-review" => {
            return Icon::empty().path("orcxide/status-review.svg");
        }
        "circle-check" | "conductor-done" => {
            return Icon::empty().path("orcxide/status-done.svg");
        }
        "circle-dashed" => IconName::CircleDashed,
        "circle-ellipsis" => IconName::CircleEllipsis,
        "timer" => IconName::Timer,
        "flag" => IconName::Flag,
        "circle-alert" => IconName::CircleAlert,
        "circle-pause" => IconName::CirclePause,
        "circle-play" => IconName::CirclePlay,
        "ban" => IconName::Ban,
        _ => IconName::CircleDot,
    };
    Icon::new(name)
}

/// The icon of a status in its color.
pub(super) fn status_mark(status: &StatusDefinition, cx: &App) -> Icon {
    icon_of(&status.icon)
        .size_3p5()
        .text_color(color_of(&status.color, cx))
}

/// Whether every word of `query` is in one of `printed`, what a card says.
fn found(printed: &[&str], query: &str) -> bool {
    let printed: Vec<String> = printed.iter().map(|text| text.to_lowercase()).collect();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| printed.iter().any(|text| text.contains(word)))
}

/// The state of an issue that is called as the column is; none when the issue is in it already.
fn matching_state(state: &str, states: &[Choice], label: &str) -> Result<Option<String>, String> {
    let plain = |name: &str| name.trim().to_lowercase();
    let wanted = plain(label);
    let mut found = states.iter().filter(|s| plain(&s.name) == wanted);
    match (found.next(), found.next()) {
        (None, _) => Err(trf("No matching Linear workflow state for {}.", &[label])),
        (Some(_), Some(_)) => Err(trf("Multiple Linear workflow states match {}.", &[label])),
        (Some(one), None) => Ok((plain(state) != wanted).then(|| one.name.clone())),
    }
}

/// Move the issues of `keys`; what is to be said when one could not be moved.
fn synced(keys: &[String], label: &str, env: &impl Fn(&str) -> Option<String>) -> Option<String> {
    let (mut updated, mut skipped, mut failed) = (0, 0, Vec::new());
    let mut passed_over = None;
    for key in keys {
        let Ok(issue) = tickets::read(Tracker::Linear, key, env) else {
            failed.push(trf("Linear issue {} could not be read.", &[key]));
            continue;
        };
        match matching_state(&issue.state, &issue.states, label) {
            Err(why) => {
                skipped += 1;
                passed_over.get_or_insert(why);
            }
            Ok(None) => skipped += 1,
            Ok(Some(state)) => {
                let edit = Edit::State(state);
                match tickets::edit(Tracker::Linear, key, &issue.id, &edit, env) {
                    Ok(()) => updated += 1,
                    Err(_) => failed.push(trf("Could not update Linear issue {}.", &[key])),
                }
            }
        }
    }
    let title = if !failed.is_empty() {
        tr("Task status sync failed")
    } else if passed_over.is_some() {
        tr("Task status sync skipped")
    } else {
        return None;
    };
    let counts = [updated, skipped, failed.len()].map(|count: usize| count.to_string());
    let counts = trf(
        "{} updated, {} skipped, {} failed.",
        &counts.each_ref().map(String::as_str),
    );
    let first = failed
        .into_iter()
        .next()
        .or(passed_over)
        .unwrap_or_default();
    Some(format!("{title}: {counts} {first}"))
}

/// Cards while they are dragged; the title of the one that was taken hold of is drawn under the pointer.
#[derive(Clone)]
struct DraggedCard {
    paths: Vec<PathBuf>,
    title: SharedString,
}

impl Render for DraggedCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let others = self.paths.len().saturating_sub(1);
        div()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_sm()
            .child(self.title.clone())
            .children((others > 0).then(|| format!("+{others}")))
    }
}

/// The edge of a column while it is dragged.
#[derive(Clone, Copy)]
struct ColumnEdge {
    /// The column, from the left, and where the pointer took hold.
    column: usize,
}

impl Render for ColumnEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// A column as it is to be drawn.
struct Lane {
    status: StatusDefinition,
    entries: Vec<Entry>,
    /// How many it has without the search.
    total: usize,
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn status_of(&self, path: &PathBuf) -> Option<Status> {
        let mut projects = self.sidebar.projects.iter();
        projects.find_map(|project| project.details.get(path).map(|d| d.status))
    }

    /// Open the board, or close it when it is open. A profile without one has nothing to open.
    pub(super) fn toggle_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prefs.board.available {
            return;
        }
        self.toggle_overlay(super::Overlay::Board);
        self.sidebar.board = BoardView::default();
        if self.overlay == Some(super::Overlay::Board) {
            self.follow_board_search(window, cx);
        }
        cx.notify();
    }

    /// A workspace of the list is being dragged: the board opens, so that it can be dropped on a column. As in Orca,
    /// it closes again unless the workspace is let go on it.
    pub(super) fn preview_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prefs.board.available || self.overlay == Some(super::Overlay::Board) {
            return;
        }
        let back = self.overlay;
        self.toggle_board(window, cx);
        self.sidebar.board.preview = Some(Preview { back });
    }

    /// The drag that opened the board ended somewhere else.
    fn end_board_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Preview { back }) = self.sidebar.board.preview.take() {
            self.overlay = back;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// A drag that opened the board and was let go elsewhere closes it again.
    pub(super) fn follow_board_preview(&self, window: &Window, cx: &mut Context<Self>) {
        if self.sidebar.board.preview.is_some() && !cx.has_active_drag() {
            cx.defer_in(window, Self::end_board_preview);
        }
    }

    /// What is let go on the board beside its columns.
    fn board_drops(board: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        board
            // The edge of a column follows the pointer, and the width is kept where it is let go.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ColumnEdge>, window, cx| {
                    let column = event.drag(cx).column;
                    let before = event.bounds.origin.x + px(8.);
                    let scrolled = this.sidebar.board.scroll.offset().x;
                    let columns = f32::from(u16::try_from(column + 1).unwrap_or(u16::MAX));
                    let gaps = px(8.) * f32::from(u16::try_from(column).unwrap_or(u16::MAX));
                    let width = f32::from(event.event.position.x - before - scrolled - gaps);
                    this.resize_columns(width / columns, false, window, cx);
                }),
            )
            // Let go anywhere else on it, the board that a drag opened stays.
            .on_drop(cx.listener(|this, _: &Row, _, cx| {
                this.sidebar.board.preview = None;
                cx.notify();
            }))
            .on_drop(cx.listener(|this, _: &ColumnEdge, window, cx| {
                let width = f32::from(this.prefs.board.width());
                this.resize_columns(width, true, window, cx);
            }))
    }

    /// The workspaces that the dragged row of the list takes with it, onto `act`.
    fn drop_row_on_board(&mut self, row: &Row, cx: &App) -> Option<Vec<PathBuf>> {
        let path = row.workspace()?;
        self.sidebar.board.preview = None;
        Some(if self.is_picked(path) {
            self.picked_workspaces(cx)
        } else {
            vec![path.to_owned()]
        })
    }

    fn follow_board_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search workspaces")));
        let typed = cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.sidebar.board.search = Some((input, typed));
    }

    fn board_query(&self, cx: &App) -> String {
        let search = self.sidebar.board.search.as_ref();
        search.map_or_default(|(input, _)| input.read(cx).value().to_string())
    }

    /// Whether the card of `entry` says what is searched for.
    fn board_finds(&self, entry: Entry, query: &str) -> bool {
        let project = &self.sidebar.projects[entry.project];
        let worktree = &project.worktrees[entry.place];
        let details = project.details.get(&worktree.path);
        let name = name_of(project, worktree);
        let mut printed = vec![name.as_str(), project.repository.name.as_str()];
        printed.extend(worktree.branch.as_deref());
        if let Some(details) = details {
            printed.extend(details.comment.as_deref());
            printed.extend(details.links.iter().map(|link| link.key.as_str()));
        }
        found(&printed, query)
    }

    fn lanes(&self, query: &str, cx: &App) -> Vec<Lane> {
        let board = &self.prefs.board;
        let filtering = !query.trim().is_empty() && query.len() <= LONGEST_SEARCH;
        let groups = self.groups(cx);
        board
            .statuses
            .iter()
            .map(|status| {
                let mut entries: Vec<Entry> = groups
                    .iter()
                    .flat_map(|group| &group.entries)
                    .filter(|entry| {
                        let project = &self.sidebar.projects[entry.project];
                        let path = &project.worktrees[entry.place].path;
                        let own = project.details.get(path).map_or_default(|d| d.status);
                        board.column(own) == status.id
                    })
                    .map(|&entry| Entry {
                        depth: 0,
                        children: 0,
                        ..entry
                    })
                    .collect();
                let total = entries.len();
                if filtering {
                    entries.retain(|entry| self.board_finds(*entry, query));
                }
                Lane {
                    status: status.clone(),
                    entries,
                    total,
                }
            })
            .collect()
    }

    /// Move the workspaces that were let go over the column of `status`.
    fn drop_in_column(
        &mut self,
        mut paths: Vec<PathBuf>,
        status: Status,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        paths.retain(|path| self.prefs.board.column(self.details_of(path).status) != status);
        self.set_statuses(paths, status, window, cx);
    }

    /// Move the Linear issues of the workspaces that get a new column to the state of its name.
    pub(super) fn sync_linear(
        &self,
        paths: &[PathBuf],
        status: Status,
        window: &Window,
        cx: &Context<Self>,
    ) {
        // Orca moves the issue along only for what is moved on the board.
        if self.overlay != Some(super::Overlay::Board) {
            return;
        }
        let board = &self.prefs.board;
        let column = board.statuses.iter().find(|s| s.id == status);
        let Some(label) = column.map(|s| s.label.clone()) else {
            return;
        };
        if !board.sync_linear_status {
            return;
        }
        let keys: Vec<String> = paths
            .iter()
            .map(|path| self.details_of(path))
            .filter(|details| board.column(details.status) != status)
            .filter_map(|details| {
                let mut links = details.links.into_iter();
                links.find(|link| link.source == LinkSource::Linear)
            })
            .map(|link| link.key)
            .collect();
        if keys.is_empty() {
            return;
        }
        let env = self.tracker_variables();
        let syncing = cx.background_spawn(async move { synced(&keys, &label, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let Some(said) = syncing.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.sidebar.report(said);
                cx.notify();
            });
        })
        .detach();
    }

    /// Cards that were let go over the target that pins; their status stays.
    fn drop_on_pin(&mut self, paths: &[PathBuf], window: &Window, cx: &mut Context<Self>) {
        for path in paths {
            let details = self.details_of(path);
            if !details.pinned {
                let pinned = true;
                self.keep_details(path.clone(), Details { pinned, ..details }, window, cx);
            }
        }
    }

    pub(super) fn details_of(&self, path: &PathBuf) -> Details {
        self.sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(path))
            .cloned()
            .unwrap_or_default()
    }

    fn keep_details(
        &mut self,
        path: PathBuf,
        details: Details,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let change = crate::backend::Change::Details { path, details };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// Ask for a workspace that starts in the column of `status`.
    fn new_in_column(&mut self, status: Status, window: &mut Window, cx: &mut Context<Self>) {
        self.new_worktree(window, cx);
        self.sidebar.status_for_new = Some(status);
    }

    /// Make every column this wide, within what Orca allows; it is kept when `keep` says so.
    fn resize_columns(
        &mut self,
        width: f32,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (narrowest, widest, _) = BoardConfig::WIDTHS;
        let width = width.round().clamp(f32::from(narrowest), f32::from(widest));
        let width = format!("{width}").parse().unwrap_or(narrowest);
        self.prefs.board.column_width = width;
        if keep {
            self.keep_board_setting("column_width", i64::from(width).into(), window, cx);
        }
        cx.notify();
    }

    /// Write one of the settings of the board.
    pub(super) fn keep_board_setting(
        &mut self,
        key: &str,
        value: toml_edit::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = vec!["board".to_owned(), key.to_owned()];
        self.write_settings_at(vec![(key, Some(value))], window, cx);
    }

    fn board_header(&self, query: &str, lanes: &[Lane], cx: &Context<Self>) -> Div {
        let picked = self.picked_workspaces(cx).len();
        let shown: usize = lanes.iter().map(|lane| lane.entries.len()).sum();
        let total: usize = lanes.iter().map(|lane| lane.total).sum();
        let search =
            self.sidebar.board.search.as_ref().map(|(input, _)| {
                let badge = if query.len() > LONGEST_SEARCH {
                    Some((tr("Too long").to_owned(), cx.theme().danger))
                } else {
                    (!query.trim().is_empty())
                        .then(|| (format!("{shown} / {total}"), cx.theme().muted_foreground))
                };
                let clear = input.clone();
                let cleared = input.clone();
                div()
                    .debug_selector(|| "board-search".to_owned())
                    .flex()
                    .flex_1()
                    .max_w_80()
                    .items_center()
                    .gap_1()
                    // Escape clears what is typed, and with nothing typed closes the board.
                    .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key != "escape" {
                            return;
                        }
                        cx.stop_propagation();
                        if cleared.read(cx).value().is_empty() {
                            this.toggle_board(window, cx);
                        } else {
                            cleared.update(cx, |input, cx| input.set_value("", window, cx));
                            cx.notify();
                        }
                    }))
                    .child(Icon::new(IconName::Search).size_3p5())
                    .child(Input::new(input).small())
                    .children(badge.map(|(said, color)| {
                        div().flex_none().text_xs().text_color(color).child(said)
                    }))
                    .children((!query.is_empty()).then(|| {
                        Button::new("board-search-clear")
                            .debug_selector(|| "board-search-clear".to_owned())
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip(tr("Clear search"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                clear.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                    input.focus(window, cx);
                                });
                                cx.notify();
                            }))
                    }))
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Workspace board")),
            )
            .children((picked > 1).then(|| {
                div()
                    .px_2()
                    .rounded_full()
                    .bg(cx.theme().sidebar_accent)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(trf("{} selected", &[&picked.to_string()]))
            }))
            .children(search)
            .child(div().flex_1())
            .child(self.options_button(cx))
            .child(
                Button::new("board-gear")
                    .debug_selector(|| "board-gear".to_owned())
                    .ghost()
                    .xsmall()
                    .icon(IconName::Settings)
                    .tooltip(tr("Board settings"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_board_settings(window, cx);
                    })),
            )
            .child(
                Button::new("board-close")
                    .debug_selector(|| "board-close".to_owned())
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip(tr("Close"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_board(window, cx))),
            )
    }

    pub(super) fn board(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let query = self.board_query(cx);
        let lanes = self.lanes(&query, cx);
        let header = self.board_header(&query, &lanes, cx);
        let searching = !query.trim().is_empty();
        let columns: Vec<AnyElement> = lanes
            .into_iter()
            .enumerate()
            .map(|(at, lane)| {
                let done = lane.status.id == Status::DONE;
                let column = self.column(at, lane, searching, cx);
                if done {
                    return div()
                        .relative()
                        .flex()
                        .flex_none()
                        .h_full()
                        .child(column)
                        .child(self.tour_anchor(TourTarget::BoardDone))
                        .into_any_element();
                }
                column
            })
            .collect();
        let pin = div()
            .id("board-pin")
            .debug_selector(|| "board-pin".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_dashed()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .drag_over::<DraggedCard>(Self::drop_mark)
            .drag_over::<Row>(Self::drop_mark)
            .on_drop(cx.listener(|this, card: &DraggedCard, window, cx| {
                this.drop_on_pin(&card.paths, window, cx);
            }))
            .on_drop(cx.listener(|this, row: &Row, window, cx| {
                if let Some(paths) = this.drop_row_on_board(row, cx) {
                    this.drop_on_pin(&paths, window, cx);
                }
            }))
            .child(Icon::new(IconName::Pin).size_3p5())
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Pinned")))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(tr("Drop here to pin without changing status.")),
            );
        div()
            .id("board")
            .track_focus(&self.overlay_focus)
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .relative()
            .gap_2()
            .text_sm()
            .map(|board| Self::board_drops(board, cx))
            .child(header)
            .child(pin)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("board-columns")
                            .track_scroll(&self.sidebar.board.scroll)
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap_2()
                            .overflow_x_scroll()
                            .children(columns),
                    )
                    .child(self.tour_anchor(TourTarget::BoardColumns)),
            )
            .children(self.board_settings(cx))
    }

    /// How the place under dragged cards is marked.
    fn drop_mark<T>(
        style: StyleRefinement,
        _: &T,
        _: &mut Window,
        cx: &mut App,
    ) -> StyleRefinement {
        style
            .bg(cx.theme().drop_target)
            .border_color(cx.theme().ring)
    }

    /// The head of a column, with its edge that is dragged to widen all of them.
    fn column_header(at: usize, lane: &Lane, filtered: bool, cx: &Context<Self>) -> Div {
        let status = lane.status.id;
        let id = status.id();
        let name = status_name(&lane.status);
        let count = if filtered {
            format!("{} / {}", lane.entries.len(), lane.total)
        } else {
            lane.entries.len().to_string()
        };
        let resize = div()
            .id(("board-resize", at))
            .debug_selector(move || format!("board-resize-{id}"))
            .tab_index(0)
            .absolute()
            .top_0()
            .right_0()
            .h_9()
            .w_2()
            .cursor_col_resize()
            .hover(|edge| edge.bg(cx.theme().ring.opacity(0.55)))
            .focus(|edge| edge.bg(cx.theme().ring))
            .on_drag(ColumnEdge { column: at }, |edge, _, _, cx| {
                cx.new(|_| *edge)
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let step = f32::from(BoardConfig::WIDTHS.2);
                let step = match event.keystroke.key.as_str() {
                    "left" => -step,
                    "right" => step,
                    _ => return,
                };
                cx.stop_propagation();
                let width = f32::from(this.prefs.board.width());
                this.resize_columns(width + step, true, window, cx);
            }));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .h_9()
            .pl_3()
            .pr_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(status_mark(&lane.status, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .child(
                div()
                    .debug_selector(move || format!("board-count-{id}"))
                    .flex_none()
                    .px_1p5()
                    .rounded_full()
                    .bg(cx.theme().muted)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(count),
            )
            .child(div().flex_1())
            .child(Self::new_button(
                status,
                &name,
                format!("board-new-{id}"),
                Button::new(("board-new", at)),
                cx,
            ));
        div().relative().flex_none().child(header).child(resize)
    }

    /// The button that asks for a workspace in a column.
    fn new_button(
        status: Status,
        name: &str,
        selector: String,
        button: Button,
        cx: &Context<Self>,
    ) -> Button {
        button
            .debug_selector(move || selector)
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .tooltip(trf("New workspace in {}", &[name]))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.new_in_column(status, window, cx);
            }))
    }

    fn column(&self, at: usize, lane: Lane, searching: bool, cx: &Context<Self>) -> AnyElement {
        let status = lane.status.id;
        let id = status.id();
        let color = color_of(&lane.status.color, cx);
        let width = self.prefs.board.width();
        let filtered = searching && lane.total > 0;
        let header = Self::column_header(at, &lane, filtered, cx);
        let empty = lane.entries.is_empty().then(|| {
            div()
                .flex()
                .flex_none()
                .mx_1p5()
                .h_20()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_dashed()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(if filtered { "No matches" } else { "Empty" }))
        });
        let name = status_name(&lane.status);
        let foot = Self::new_button(
            status,
            &name,
            format!("board-add-{id}"),
            Button::new(("board-add", at)),
            cx,
        );
        let cards: Vec<AnyElement> = lane
            .entries
            .into_iter()
            .map(|entry| self.board_card(entry, Head::Status(status), cx))
            .collect();
        let group = SharedString::from(format!("lane-{id}"));
        div()
            .id(SharedString::from(id.to_owned()))
            .debug_selector(move || format!("column-{id}"))
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(f32::from(width)))
            .h_full()
            .min_h_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border)
            .bg(color.opacity(0.04))
            .drag_over::<DraggedCard>(Self::drop_mark)
            .drag_over::<Row>(Self::drop_mark)
            .on_drop(cx.listener(move |this, card: &DraggedCard, window, cx| {
                this.drop_in_column(card.paths.clone(), status, window, cx);
            }))
            .on_drop(cx.listener(move |this, row: &Row, window, cx| {
                if let Some(paths) = this.drop_row_on_board(row, cx) {
                    this.drop_in_column(paths, status, window, cx);
                }
            }))
            // Only the top of a column has its color.
            .child(div().flex_none().h_0p5().bg(color.opacity(0.7)))
            .child(header)
            .child(
                div()
                    .id(("board-lane", at))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .py_2()
                    .overflow_y_scroll()
                    .children(cards)
                    .children(empty)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .justify_center()
                            .opacity(0.)
                            .group_hover(group, |foot| foot.opacity(1.))
                            .child(foot),
                    ),
            )
            .into_any_element()
    }

    /// The card of a workspace: that of the sidebar, which can be dragged to another column.
    fn board_card(&self, entry: Entry, head: Head, cx: &Context<Self>) -> AnyElement {
        let project = &self.sidebar.projects[entry.project];
        let worktree = &project.worktrees[entry.place];
        let path: &Path = &worktree.path;
        // A picked card takes the other picked ones with it.
        let paths = if self.is_picked(path) {
            self.picked_workspaces(cx)
        } else {
            vec![path.to_owned()]
        };
        let dragged = DraggedCard {
            paths,
            title: name_of(project, worktree).into(),
        };
        let shown = self.workspace().path.as_deref() == Some(path);
        self.workspace_card(entry, head, shown, "board-card", cx)
            .border_1()
            .border_color(cx.theme().border)
            .mx_1p5()
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .context_menu(Self::row_menu(path.to_owned(), cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, found, matching_state};

    #[test]
    fn a_column_names_one_state_of_an_issue() {
        let states: Vec<Choice> = ["Todo", "In Review", "Done", "done"]
            .into_iter()
            .map(|name| Choice {
                id: name.to_owned(),
                name: name.to_owned(),
            })
            .collect();
        let of = |label| matching_state("Todo", &states, label);
        assert_eq!(of("in review"), Ok(Some("In Review".to_owned())));
        assert_eq!(of("Todo"), Ok(None));
        assert!(of("Blocked").is_err());
        assert!(of("Done").is_err());
    }

    #[test]
    fn a_card_is_found_by_every_word_of_what_it_says() {
        let printed = ["fix-login", "Web", "ENG-12"];
        assert!(found(&printed, "web LOGIN"));
        assert!(found(&printed, " eng-12 "));
        assert!(!found(&printed, "web parser"));
    }
}
