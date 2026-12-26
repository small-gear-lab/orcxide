// The Git Graph tab, its columns, the drawing of its lanes and the actions on a commit follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3:
//   src/renderer/src/components/editor/git-graph/git-graph-tab.tsx
//   src/renderer/src/components/editor/git-graph/git-graph-row.tsx
//   src/renderer/src/components/editor/git-graph/git-graph-details.tsx
//   src/renderer/src/components/editor/git-graph/git-graph-commit-action-controls.tsx
//   src/renderer/src/components/editor/git-graph/git-graph-commit-action-copy.ts
//   src/renderer/src/components/right-sidebar/source-control/sync/git-history-graph-svg.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The graph of the commits, in a tab of its own.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    CURRENT_COLOR, ChangedFile, Commit, CommitAction, CommitId, GRAPH_PAGE, Graph, GraphRow, Node,
    Operation, Outcome, RefKind, Refusal, Scope, UPSTREAM_COLOR, changed_files, commit_action,
    graph, lanes,
};

use super::confirm::{Choice, Confirmation, Line};
use super::past::time_ago;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};

/// The height of a row, the width of a lane, the radius of a bend and of the circle of a commit.
const ROW: f32 = 24.0;
const LANE: f32 = 11.0;
const BEND: f32 = 5.0;
const CIRCLE: f32 = 3.5;
/// The widest and the narrowest that the column of the lanes gets.
const WIDEST: f32 = 132.0;
const NARROWEST: f32 = 44.0;
/// The widths of the other columns; that of the message is the least it gets.
const NAMES: f32 = 160.0;
const MESSAGE: f32 = 200.0;
const AUTHOR: f32 = 120.0;
const DATE: f32 = 100.0;

#[derive(Default)]
pub(in crate::workbench) struct GraphView {
    directory: PathBuf,
    /// Every branch and tag is shown, not only what is checked out.
    pub(in crate::workbench) all: bool,
    limit: usize,
    read: Option<Result<Rc<Graph>, SharedString>>,
    rows: Rc<Vec<GraphRow>>,
    selected: Option<CommitId>,
    /// What the selected commit changed.
    files: Vec<ChangedFile>,
    said: Option<SharedString>,
    /// The name of a branch to create at the selected commit, while it is asked for.
    name: Option<(Entity<InputState>, Subscription)>,
    /// An action is running.
    busy: bool,
    reading: Option<Task<()>>,
    listing: Option<Task<()>>,
    scroll: UniformListScrollHandle,
}

fn color_of(number: usize, dark: bool) -> Hsla {
    let code = match number {
        CURRENT_COLOR if dark => 0x0037_94ff,
        CURRENT_COLOR => 0x0000_7acc,
        UPSTREAM_COLOR => 0x00b6_6dff,
        2 => 0x00ff_b000,
        3 => 0x00dc_267f,
        4 if dark => 0x00ce_9178,
        4 => 0x0099_4f00,
        5 => 0x0040_b0a6,
        _ => 0x00b6_6dff,
    };
    rgb(code).into()
}

/// The middle of the lane at `index`, from the left of the column.
fn across(index: usize) -> f32 {
    LANE * f32::from(u16::try_from(index + 1).unwrap_or(u16::MAX))
}

/// Draw the lanes and the circle of one row.
fn draw(row: &GraphRow, node: &Node, at: Bounds<Pixels>, dark: bool, window: &mut Window) {
    let origin = at.origin;
    let on = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    let middle = ROW / 2.0;
    let mut stroke = |color: usize, draw: &dyn Fn(&mut PathBuilder)| {
        let mut path = PathBuilder::stroke(px(1.0));
        draw(&mut path);
        if let Ok(path) = path.build() {
            window.paint_path(path, color_of(color, dark));
        }
    };
    let radius = |r: f32| point(px(r), px(r));
    let mut next = 0;
    for (index, lane) in row.above.iter().enumerate() {
        if lane.to == node.id {
            if index != row.lane {
                stroke(lane.color, &|path| {
                    path.move_to(on(across(index), 0.0));
                    let turned = on(across(index) - LANE, middle);
                    path.arc_to(radius(LANE), px(0.0), false, true, turned);
                    path.line_to(on(across(row.lane), middle));
                });
            } else if !node.parents.is_empty() {
                next += 1;
            }
            continue;
        }
        if row.below.get(next).is_none_or(|below| below.to != lane.to) {
            continue;
        }
        let (from, to) = (across(index), across(next));
        stroke(lane.color, &|path| {
            path.move_to(on(from, 0.0));
            if index == next {
                path.line_to(on(from, ROW));
            } else {
                // A lane that moves to the left bends twice.
                path.line_to(on(from, middle - BEND - 1.0));
                let first = on(from - BEND, middle);
                path.arc_to(radius(BEND), px(0.0), false, true, first);
                path.line_to(on(to + BEND, middle));
                let second = on(to, middle + BEND);
                path.arc_to(radius(BEND), px(0.0), false, false, second);
                path.line_to(on(to, ROW));
            }
        });
        next += 1;
    }
    // The other parents of a merge leave to the side.
    for parent in node.parents.iter().skip(1) {
        let Some(out) = row.below.iter().rposition(|lane| lane.to == *parent) else {
            continue;
        };
        stroke(row.below[out].color, &|path| {
            let start = on(across(out) - LANE, middle);
            path.move_to(start);
            path.arc_to(radius(LANE), px(0.0), false, true, on(across(out), ROW));
            path.move_to(start);
            path.line_to(on(across(row.lane), middle));
        });
    }
    let centre = across(row.lane);
    if let Some(coming) = row.above.iter().find(|lane| lane.to == node.id) {
        stroke(coming.color, &|path| {
            path.move_to(on(centre, 0.0));
            path.line_to(on(centre, middle));
        });
    }
    if !node.parents.is_empty() {
        stroke(row.color, &|path| {
            path.move_to(on(centre, middle));
            path.line_to(on(centre, ROW));
        });
    }
    let mut circle = |r: f32, color: Hsla| {
        let square = Bounds::new(on(centre - r, middle - r), size(px(2.0 * r), px(2.0 * r)));
        window.paint_quad(fill(square, color).corner_radii(px(r)));
    };
    let color = color_of(row.color, dark);
    let hole: Hsla = if dark { black() } else { white() };
    if row.head {
        circle(CIRCLE + 3.0, color);
        circle(1.5, hole);
    } else if node.parents.len() > 1 {
        circle(CIRCLE + 1.0, color);
        circle(CIRCLE - 1.5, hole);
    } else {
        circle(CIRCLE, color);
    }
}

const fn action_label(action: &CommitAction) -> &'static str {
    match action {
        CommitAction::CheckoutBranch { .. } => "Check out branch",
        CommitAction::CreateBranch(_) => "Create branch here",
        CommitAction::Checkout => "Check out commit",
        CommitAction::CherryPick => "Cherry-pick",
        CommitAction::Revert => "Revert",
    }
}

/// A text whose translations may name its parts in another order.
fn named(template: &'static str, parts: &[(&str, &str)]) -> String {
    parts
        .iter()
        .fold(tr(template).to_owned(), |said, (name, part)| {
            said.replace(&format!("${name}"), part)
        })
}

fn short(id: CommitId) -> String {
    id.as_str().chars().take(7).collect()
}

/// What is said of an action once it was tried.
fn outcome_text(action: &CommitAction, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Landed { commit, branch } => {
            let branch = if branch.is_empty() {
                tr("detached HEAD").to_owned()
            } else {
                branch.clone()
            };
            named(
                "Now at $commit on $branch",
                &[("commit", &short(*commit)), ("branch", &branch)],
            )
        }
        Outcome::Created { commit, branch } => named(
            "Created $branch at $commit",
            &[("branch", branch), ("commit", &short(*commit))],
        ),
        Outcome::Conflicted => {
            tr("Resolve the conflicts in Source Control, then continue or abort the operation.")
                .to_owned()
        }
        Outcome::Empty if *action == CommitAction::Revert => {
            tr("Nothing to revert; the changes are already undone.").to_owned()
        }
        Outcome::Empty => tr("Already applied, nothing to cherry-pick").to_owned(),
        Outcome::Refused(why) => match why {
            Refusal::InProgress(operation) => {
                let operation = tr(match operation {
                    Operation::Merge => "Merge",
                    Operation::Rebase => "Rebase",
                    Operation::CherryPick => "Cherry-pick",
                    Operation::Revert => "Revert",
                });
                trf(
                    "Finish or abort the {} in progress before trying again.",
                    &[operation],
                )
            }
            Refusal::MergeCommit => {
                tr("Can't cherry-pick/revert a merge commit from here").to_owned()
            }
            Refusal::Dirty => tr("Commit or stash your changes, then try again.").to_owned(),
            Refusal::InvalidName => {
                tr("This branch name is invalid. Choose a different name.").to_owned()
            }
            Refusal::Exists(name) => trf(
                "A local branch named {} already exists. Switch to that branch instead.",
                &[name],
            ),
            Refusal::Said(said) => format!("{} {said}", tr("The action did not complete.")),
        },
    }
}

impl Workbench {
    pub(super) fn graph_title() -> SharedString {
        tr("Git Graph").into()
    }

    /// Show the graph of the workspace in its tab.
    pub(super) fn open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let directory = self
            .workspace()
            .path
            .clone()
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(directory) = directory else {
            return false;
        };
        if self.diff.graph.directory != directory {
            self.diff.graph = GraphView {
                directory,
                all: self.diff.graph.all,
                limit: GRAPH_PAGE,
                ..GraphView::default()
            };
        }
        self.overlay = Some(Overlay::Graph);
        self.cleanup = None;
        self.read_graph(cx);
        self.focus_active(window, cx);
        cx.notify();
        true
    }

    /// Whether the graph that is kept is of the workspace that is shown.
    pub(super) fn graph_is_read(&self) -> bool {
        self.diff.graph.read.is_some()
            && self.workspace().path.as_ref() == Some(&self.diff.graph.directory)
    }

    fn read_graph(&mut self, cx: &Context<Self>) {
        let (directory, all) = (self.diff.graph.directory.clone(), self.diff.graph.all);
        let limit = self.diff.graph.limit.max(GRAPH_PAGE);
        self.diff.graph.limit = limit;
        let reading = cx.background_spawn(async move {
            let found = graph(&directory, all, limit);
            found.map(|found| {
                let rows = lanes(&found);
                (found, rows)
            })
        });
        self.diff.graph.reading = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((found, rows)) => {
                        this.diff.graph.read = Some(Ok(Rc::new(found)));
                        this.diff.graph.rows = Rc::new(rows);
                    }
                    Err(error) => {
                        this.diff.graph.read = Some(Err(error.to_string().into()));
                        this.diff.graph.rows = Rc::default();
                    }
                }
                cx.notify();
            });
        }));
    }

    fn selected_node(&self) -> Option<&Node> {
        let id = self.diff.graph.selected?;
        match &self.diff.graph.read {
            Some(Ok(found)) => found.commits.iter().find(|node| node.id == id),
            _ => None,
        }
    }

    pub(super) fn select_commit(&mut self, id: CommitId, cx: &mut Context<Self>) {
        self.diff.graph.selected = Some(id);
        self.diff.graph.files.clear();
        self.diff.graph.name = None;
        let directory = self.diff.graph.directory.clone();
        let reading =
            cx.background_spawn(async move { changed_files(&directory, Scope::Commit(id)) });
        self.diff.graph.listing = Some(cx.spawn(async move |this, cx| {
            let files = reading.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.diff.graph.files = files;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Show what the selected commit changed: all of it, or the file at `path`.
    fn open_commit_diff(
        &mut self,
        path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let commit = Commit {
            id: node.id,
            short: node.short.clone(),
            subject: node.subject.clone(),
            author: node.author.clone(),
            when: node.when,
        };
        if !self.open_changes(window, cx) {
            return;
        }
        self.pick_commit_elsewhere(commit, window, cx);
        match path {
            Some(path) => self.show_file(path, window, cx),
            None => self.show_all(window, cx),
        }
    }

    /// Ask before doing `action` with the commit `id`.
    pub(super) fn ask_commit_action(
        &mut self,
        action: CommitAction,
        id: CommitId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.diff.graph.busy {
            return;
        }
        self.diff.graph.said = None;
        let Some(Ok(found)) = &self.diff.graph.read else {
            return;
        };
        let subject = found.commits.iter().find(|node| node.id == id);
        let subject = subject.map_or_default(|node| node.subject.clone());
        let current = found
            .branch
            .clone()
            .unwrap_or_else(|| tr("detached HEAD").to_owned());
        let label = action_label(&action);
        let title = named(
            "$action $commit?",
            &[("action", tr(label)), ("commit", &short(id))],
        );
        let effect = match &action {
            CommitAction::CheckoutBranch { name, .. } => named(
                "The checkout will move from $from to $to.",
                &[("from", &current), ("to", name)],
            ),
            CommitAction::CreateBranch(name) => {
                trf("A branch named {} will be created at this commit.", &[name])
            }
            CommitAction::Checkout => trf(
                "The checkout will leave {} and stand at this commit, on no branch.",
                &[&current],
            ),
            CommitAction::CherryPick | CommitAction::Revert => {
                trf("This adds a commit to {}.", &[&current])
            }
        };
        let lines = vec![Line::Text(subject), Line::Text(effect)];
        let choice = Choice::new("commit-action", label, false, move |this, window, cx| {
            this.act_on_commit(action.clone(), id, window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn act_on_commit(
        &mut self,
        action: CommitAction,
        id: CommitId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.diff.graph.busy = true;
        self.diff.graph.name = None;
        let directory = self.diff.graph.directory.clone();
        let acting = cx.background_spawn({
            let action = action.clone();
            async move { commit_action(&directory, &action, id) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = acting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Another workspace may be shown by now; what was done is said all the same.
                this.diff.graph.busy = false;
                this.diff.graph.said = Some(match done {
                    Ok(outcome) => outcome_text(&action, &outcome).into(),
                    Err(error) => error.to_string().into(),
                });
                this.read_graph(cx);
                if this.diff.is_read() {
                    this.read_changes(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ask_branch_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Branch name")));
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let name = input.read(cx).value().trim().to_owned();
                if let Some(id) = this.diff.graph.selected
                    && !name.is_empty()
                {
                    this.ask_commit_action(CommitAction::CreateBranch(name), id, window, cx);
                }
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.diff.graph.name = Some((input, events));
        cx.notify();
    }

    fn graph_row(&self, number: usize, found: &Graph, cx: &Context<Self>) -> Stateful<Div> {
        let node = &found.commits[number];
        let row = self.diff.graph.rows[number].clone();
        let lanes = row.above.len().max(row.below.len()).max(row.lane + 1);
        let width = across(lanes).min(WIDEST);
        let column = self.lanes_width();
        let dark = cx.theme().is_dark();
        let muted = cx.theme().muted_foreground;
        let id = node.id;
        let drawn = node.clone();
        let lanes = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    draw(&row, &drawn, bounds, dark, window);
                });
            },
        )
        .w(px(width))
        .h(px(ROW));
        let names = node.refs.iter().map(|one| {
            let current = one.kind == RefKind::Branch && found.branch.as_ref() == Some(&one.name);
            div()
                .flex_none()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .when(current, |name| name.font_weight(FontWeight::BOLD))
                .when(one.kind == RefKind::Remote, |name| name.text_color(muted))
                .child(if one.kind == RefKind::Tag {
                    format!("⌂ {}", one.name)
                } else {
                    one.name.clone()
                })
        });
        div()
            .id(("graph-commit", number))
            .debug_selector(move || format!("graph-commit-{number}"))
            .flex()
            .items_center()
            .h(px(ROW))
            .gap_2()
            .px_2()
            .w_full()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .when(self.diff.graph.selected == Some(id), |row| {
                row.bg(cx.theme().list_active)
            })
            .child(
                div()
                    .w(px(NAMES))
                    .flex_none()
                    .flex()
                    .gap_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_xs()
                    .children(names),
            )
            .child(
                div()
                    .w(px(column))
                    .flex_none()
                    .overflow_hidden()
                    .child(lanes),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(node.subject.clone()),
            )
            .child(
                div()
                    .w(px(AUTHOR))
                    .flex_none()
                    .truncate()
                    .text_color(muted)
                    .child(node.author.clone()),
            )
            .child(
                div()
                    .w(px(DATE))
                    .flex_none()
                    .truncate()
                    .text_color(muted)
                    .child(time_ago(node.when, super::now())),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select_commit(id, cx)))
    }

    /// The width of the column of the lanes, for all that are read.
    fn lanes_width(&self) -> f32 {
        let lanes = |row: &GraphRow| row.above.len().max(row.below.len()).max(row.lane + 1);
        let most = self.diff.graph.rows.iter().map(lanes).max().unwrap_or(1);
        across(most).clamp(NARROWEST, WIDEST)
    }

    /// The buttons that act on the selected commit.
    fn commit_buttons(&self, node: &Node, found: &Graph, cx: &Context<Self>) -> Div {
        let id = node.id;
        let merge = node.parents.len() > 1;
        let busy = self.diff.graph.busy;
        let button = |name: &'static str, label: SharedString| {
            Button::new(name)
                .outline()
                .xsmall()
                .label(label)
                .disabled(busy)
        };
        let act = |action: CommitAction| {
            cx.listener(move |this, _, window, cx| {
                this.ask_commit_action(action.clone(), id, window, cx);
            })
        };
        let mut buttons = div().flex().flex_wrap().gap_1();
        let branches = node.refs.iter().filter(|one| match one.kind {
            RefKind::Branch => found.branch.as_ref() != Some(&one.name),
            RefKind::Remote => true,
            RefKind::Tag => false,
        });
        for (number, one) in branches.enumerate() {
            let action = CommitAction::CheckoutBranch {
                name: one.name.clone(),
                remote: one.kind == RefKind::Remote,
            };
            let label = format!("{} {}", tr("Check out branch"), one.name);
            buttons = buttons.child(
                Button::new(("check-out-branch", number))
                    .outline()
                    .xsmall()
                    .label(label)
                    .disabled(busy)
                    .on_click(act(action)),
            );
        }
        buttons
            .child(
                button("create-branch", tr("Create branch here").into())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_branch_name(window, cx))),
            )
            .child(
                button("check-out-commit", tr("Check out commit").into())
                    .on_click(act(CommitAction::Checkout)),
            )
            .child(
                button("cherry-pick", tr("Cherry-pick").into())
                    .disabled(busy || merge)
                    .on_click(act(CommitAction::CherryPick)),
            )
            .child(
                button("revert", tr("Revert").into())
                    .disabled(busy || merge)
                    .on_click(act(CommitAction::Revert)),
            )
    }

    /// What the selected commit changed, each file showing its diff.
    fn commit_files(&self, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let muted = cx.theme().muted_foreground;
        self.diff
            .graph
            .files
            .iter()
            .enumerate()
            .map(|(number, file)| {
                let path = file.path.clone();
                div()
                    .id(("commit-file", number))
                    .debug_selector(move || format!("commit-file-{number}"))
                    .flex()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .child(
                        div()
                            .w_3()
                            .flex_none()
                            .text_color(muted)
                            .child(file.status.to_string()),
                    )
                    .child(div().min_w_0().truncate().child(file.path.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_commit_diff(Some(path.clone()), window, cx);
                    }))
            })
            .collect()
    }

    fn commit_details(&self, found: &Graph, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let node = self.selected_node()?;
        let muted = cx.theme().muted_foreground;
        let id = node.id;
        let parents = node.parents.iter().enumerate().map(|(number, &parent)| {
            div()
                .id(("parent", number))
                .cursor_pointer()
                .text_color(cx.theme().link)
                .child(short(parent))
                .on_click(cx.listener(move |this, _, _, cx| this.select_commit(parent, cx)))
        });
        let name = self
            .diff
            .graph
            .name
            .as_ref()
            .map(|(input, _)| Input::new(input).into_any_element());
        Some(
            div()
                .id("commit-details")
                .w(px(320.0))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .border_l_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(node.subject.clone()),
                )
                .children((!node.body.is_empty()).then(|| div().text_xs().child(node.body.clone())))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("{} <{}>", node.author, node.email))
                        .child(time_ago(node.when, super::now())),
                )
                .child(div().text_xs().child(id.as_str().to_owned()))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(
                            Button::new("copy-hash")
                                .ghost()
                                .xsmall()
                                .label(tr("Copy commit hash"))
                                .on_click(move |_, _, cx| {
                                    let hash = id.as_str().to_owned();
                                    cx.write_to_clipboard(ClipboardItem::new_string(hash));
                                }),
                        )
                        .child(
                            Button::new("open-diff")
                                .ghost()
                                .xsmall()
                                .label(tr("Open diff"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_commit_diff(None, window, cx);
                                })),
                        ),
                )
                .children((!node.parents.is_empty()).then(|| {
                    div()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .child(tr("Parents"))
                        .children(parents)
                }))
                .child(self.commit_buttons(node, found, cx))
                .children(name)
                .child(div().text_xs().text_color(muted).child(tr("Files")))
                .children(self.commit_files(cx)),
        )
    }

    /// The title, what is shown and the way to read it again.
    fn graph_header(&self, cx: &Context<Self>) -> Div {
        let scope = |name: &'static str, label: &'static str, all: bool| {
            Button::new(name)
                .ghost()
                .xsmall()
                .selected(self.diff.graph.all == all)
                .label(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.diff.graph.all = all;
                    this.read_graph(cx);
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Git Graph")),
            )
            .child(scope("graph-current", "Current branch", false))
            .child(scope("graph-all", "All branches", true))
            .child(div().flex_1())
            .child(
                Button::new("graph-refresh")
                    .ghost()
                    .xsmall()
                    .label(tr("Refresh commits"))
                    .on_click(cx.listener(|this, _, _, cx| this.read_graph(cx))),
            )
    }

    fn graph_columns(lanes: f32, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_none()
            .gap_2()
            .px_2()
            .text_xs()
            .text_color(muted)
            .child(div().w(px(NAMES)).flex_none().child(tr("Branch / Tag")))
            .child(div().w(px(lanes)).flex_none().child(tr("Graph")))
            .child(div().flex_1().child(tr("Message")))
            .child(div().w(px(AUTHOR)).flex_none().child(tr("Author")))
            .child(div().w(px(DATE)).flex_none().child(tr("Date")))
    }

    /// The names of the columns and the commits, which scroll sideways in a narrow tab.
    fn graph_table(&self, rows: UniformList, more: Option<Button>, cx: &App) -> Stateful<Div> {
        let lanes = self.lanes_width();
        // With the four gaps between the columns and the padding.
        let least = NAMES + lanes + MESSAGE + AUTHOR + DATE + 48.0;
        div()
            .id("graph-table")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h_full()
                    .min_w(px(least))
                    .child(Self::graph_columns(lanes, cx))
                    .child(rows)
                    .children(more),
            )
    }

    pub(super) fn graph_view(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let said = self.diff.graph.said.clone().map(|said| {
            div()
                .debug_selector(|| "graph-said".to_owned())
                .px_2()
                .py_1()
                .text_xs()
                .child(said)
        });
        let note = |text: SharedString| div().p_2().text_color(muted).child(text);
        let body = match &self.diff.graph.read {
            None => note(tr("Loading commits…").into()).into_any_element(),
            Some(Err(error)) => note(error.clone()).into_any_element(),
            Some(Ok(found)) if found.commits.is_empty() => {
                note(tr("No commits yet").into()).into_any_element()
            }
            Some(Ok(found)) => {
                let listed = found.clone();
                let rows = uniform_list(
                    "graph-rows",
                    found.commits.len(),
                    cx.processor(
                        move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                            // The list may have been read anew since this was drawn.
                            range
                                .filter(|&number| number < this.diff.graph.rows.len())
                                .filter(|&number| number < listed.commits.len())
                                .map(|number| this.graph_row(number, &listed, cx))
                                .collect()
                        },
                    ),
                )
                .track_scroll(&self.diff.graph.scroll)
                .flex_1();
                let more = found.has_more.then(|| {
                    Button::new("graph-more")
                        .ghost()
                        .xsmall()
                        .label(tr("Load more"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.diff.graph.limit += GRAPH_PAGE;
                            this.read_graph(cx);
                        }))
                });
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.graph_table(rows, more, cx))
                    .children(self.commit_details(found, cx))
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_sm()
            .child(self.graph_header(cx))
            .children(said)
            .child(body)
            .into_any_element()
    }
}
