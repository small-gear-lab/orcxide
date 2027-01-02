// "Attached worktrees" and "PR Checks" of a folder workspace follow Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/right-sidebar/folder-workspaces/FolderWorkspaceWorktreesPanel.tsx
//   src/renderer/src/components/right-sidebar/folder-workspaces/folder-workspace-attached-worktrees.ts
//   src/renderer/src/components/right-sidebar/hosted-review/folder-checks/FolderWorkspacePrChecksPanel.tsx
//   src/renderer/src/components/right-sidebar/hosted-review/folder-checks/parent-pr-checks-row-status.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

//! The right sidebar of the workspace of a plain folder: the worktrees that are nested under it, and how the pull
//! request of each stands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::LinkSource;

use super::Workbench;
use super::details::name_of;
use crate::github::branch::{self, Pull, State};
use crate::github::hosted;
use crate::i18n::{tr, trf};

/// What was asked about the pull requests of the attached worktrees.
#[derive(Default)]
pub(super) struct Attached {
    /// By the directory of the worktree; nothing while it is being asked.
    pulls: BTreeMap<PathBuf, Option<Result<Option<Pull>, SharedString>>>,
    /// Those whose checks are listed.
    opened: BTreeSet<PathBuf>,
}

/// A worktree that is nested under the folder workspace, however deep.
struct Row {
    depth: usize,
    path: PathBuf,
    name: String,
    branch: Option<String>,
}

/// What a row of "PR Checks" says under its name, as `parent-pr-checks-row-status.ts` of Orca does.
fn summary(pull: Option<&Option<Result<Option<Pull>, SharedString>>>) -> String {
    let pull = match pull {
        None => return tr("Status not fetched yet").to_owned(),
        Some(None) => return tr("Checking review status…").to_owned(),
        Some(Some(Err(_))) => return tr("Refresh failed").to_owned(),
        Some(Some(Ok(None))) => return tr("No PR linked").to_owned(),
        Some(Some(Ok(Some(pull)))) => pull,
    };
    let said = match pull.state.as_str() {
        _ if conflicts(pull) => "Merge conflicts",
        "MERGED" => "Merged",
        "CLOSED" => "Closed without merge",
        _ if pull.draft => "Draft review",
        _ => {
            let count = |state| pull.checks.iter().filter(|c| c.state == state).count();
            match hosted::worst(&pull.checks) {
                Some(State::Failed) => {
                    return trf("{} failing", &[&count(State::Failed).to_string()]);
                }
                Some(State::Running) => {
                    return trf("{} pending", &[&count(State::Running).to_string()]);
                }
                Some(State::Cancelled) => "Cancelled",
                Some(State::Passed) => "Checks passing",
                Some(State::Neutral) | None => "No check signal",
            }
        }
    };
    tr(said).to_owned()
}

fn conflicts(pull: &Pull) -> bool {
    let standing = pull.standing.as_ref();
    pull.state == "OPEN" && standing.is_some_and(|s| s.mergeable == "CONFLICTING")
}

/// The line over the rows: what fails and what waits, and how many there are.
fn header<'a>(attached: usize, pulls: impl Iterator<Item = &'a Pull>) -> String {
    let (mut failing, mut pending, mut passing) = (0, 0, 0);
    for pull in pulls {
        let open = pull.state == "OPEN" && !pull.draft;
        match hosted::worst(&pull.checks) {
            _ if conflicts(pull) || pull.state == "CLOSED" => failing += 1,
            Some(State::Failed) if open => failing += 1,
            Some(State::Running) if open => pending += 1,
            Some(State::Passed) if open => passing += 1,
            _ => {}
        }
    }
    let worktrees = if attached == 1 {
        trf("{} worktree", &["1"])
    } else {
        trf("{} worktrees", &[&attached.to_string()])
    };
    let mut parts = Vec::new();
    if failing > 0 {
        parts.push(trf("{} failing", &[&failing.to_string()]));
    }
    if pending > 0 {
        parts.push(trf("{} pending", &[&pending.to_string()]));
    }
    let urgent = !parts.is_empty();
    parts.push(worktrees);
    if !urgent && passing == attached {
        parts.push(tr("all checks passing").to_owned());
    }
    parts.join(" · ")
}

impl Workbench {
    /// The directory of the workspace that is shown, when it is that of a project that is a plain folder.
    pub(super) fn folder_here(&self) -> Option<PathBuf> {
        let here = self.workspace().path.as_ref()?;
        let mut folders = self.sidebar.projects.iter().filter(|p| p.repository.folder);
        folders
            .any(|p| p.worktrees.iter().any(|w| &w.path == here))
            .then(|| here.clone())
    }

    /// The worktrees that are nested under `folder`, each after what it is under.
    fn attached_rows(&self, folder: &Path) -> Vec<Row> {
        let parents = self.parents();
        let mut rows = Vec::new();
        let mut open = vec![(0, folder.to_owned())];
        while let Some((depth, path)) = open.pop() {
            if depth > 0 {
                let mut listed = (self.sidebar.projects.iter())
                    .flat_map(|p| p.worktrees.iter().map(move |w| (p, w)));
                if let Some((project, worktree)) = listed.find(|(_, w)| w.path == path) {
                    rows.push(Row {
                        depth: depth - 1,
                        name: name_of(project, worktree),
                        branch: worktree.branch.clone(),
                        path: path.clone(),
                    });
                }
            }
            let children = self.sidebar.worktree_paths().into_iter().rev();
            let children = children.filter(|child| parents.get(child) == Some(&path));
            open.extend(children.map(|child| (depth + 1, child)));
        }
        rows
    }

    /// Ask about the pull request of every attached worktree.
    pub(super) fn read_attached_pulls(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(folder) = self.folder_here() else {
            return;
        };
        for row in self.attached_rows(&folder) {
            let path = row.path;
            // One that is being asked about is left to answer.
            if matches!(self.sidebar.attached.pulls.get(&path), Some(None)) {
                continue;
            }
            self.sidebar.attached.pulls.insert(path.clone(), None);
            let gh = self.gh_at(path.clone());
            let glab = self.glab_at(path.clone());
            let vars = self.forge_vars.clone();
            let links = self.details_of(&path).links.into_iter();
            let links: Vec<String> = links
                .filter(|link| link.source == LinkSource::Pull)
                .map(|link| link.url)
                .collect();
            let reading = cx.background_spawn(async move {
                let merge_request = links.iter().find(|url| url.contains("/-/merge_requests/"));
                hosted::place(&glab, &vars).map_or_else(
                    || branch::read(&gh, links.first().map(String::as_str)),
                    |place| hosted::read(&place, merge_request.map(String::as_str)),
                )
            });
            cx.spawn_in(window, async move |this, cx| {
                let read = reading.await.map_err(SharedString::from);
                let _ = this.update(cx, |this, cx| {
                    this.sidebar.attached.pulls.insert(path, Some(read));
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// The name of the folder over what a panel of it says, and the room for its rows.
    fn attached_frame(folder: &Path, said: String, cx: &Context<Self>) -> Div {
        let name = folder.file_name().map_or_else(
            || folder.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        div().size_full().flex().flex_col().text_xs().child(
            div()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                .child(div().text_color(cx.theme().muted_foreground).child(said)),
        )
    }

    fn attached_empty(copy: &'static str, cx: &Context<Self>) -> Div {
        div()
            .debug_selector(|| "attached-empty".to_owned())
            .p_4()
            .flex()
            .flex_col()
            .gap_1()
            .items_center()
            .child(tr("No attached worktrees yet"))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(copy)),
            )
    }

    /// The name and the branch of a row, which goes to its workspace.
    fn attached_name(at: usize, row: &Row, cx: &Context<Self>) -> Stateful<Div> {
        let path = row.path.clone();
        div()
            .id(("attached-worktree", at))
            .debug_selector(move || format!("attached-worktree-{at}"))
            .min_w_0()
            .cursor_pointer()
            .child(div().truncate().child(row.name.clone()))
            .children(row.branch.clone().map(|branch| {
                div()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(branch)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_workspace(Some(path.clone()), window, cx);
            }))
    }

    /// "Attached worktrees".
    pub(super) fn attached_panel(&self, cx: &Context<Self>) -> AnyElement {
        let Some(folder) = self.folder_here() else {
            return div()
                .child(tr("Workspaces are only shown for folder workspaces."))
                .into_any_element();
        };
        let rows = self.attached_rows(&folder);
        let said = if rows.len() == 1 {
            trf("{} attached worktree", &["1"])
        } else {
            trf("{} attached worktrees", &[&rows.len().to_string()])
        };
        let frame = Self::attached_frame(&folder, said, cx);
        if rows.is_empty() {
            let copy = "Worktrees created from this workspace will show up here.";
            return frame
                .child(Self::attached_empty(copy, cx))
                .into_any_element();
        }
        let list = rows.iter().enumerate().map(|(at, row)| {
            #[allow(clippy::cast_precision_loss)]
            let inset = px(14f32.mul_add(row.depth as f32, 12.));
            div()
                .py_1()
                .pl(inset)
                .pr_3()
                .child(Self::attached_name(at, row, cx))
        });
        frame
            .child(
                div()
                    .id("attached-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(list),
            )
            .into_any_element()
    }

    /// The checks of one row, once it is opened.
    fn attached_checks(at: usize, pull: &Pull) -> impl Iterator<Item = Stateful<Div>> {
        pull.checks
            .iter()
            .enumerate()
            .map(move |(check_at, check)| {
                let mark = match check.state {
                    State::Failed => "✗",
                    State::Running => "●",
                    State::Cancelled | State::Neutral => "○",
                    State::Passed => "✓",
                };
                let url = check.url.clone();
                div()
                    .id(SharedString::from(format!(
                        "attached-check-{at}-{check_at}"
                    )))
                    .pl_3()
                    .truncate()
                    .cursor_pointer()
                    .child(format!("{mark} {}", check.name))
                    .on_click(move |_, _, cx| cx.open_url(&url))
            })
    }

    /// A worktree of "PR Checks": how its pull request stands, and its checks once that is pressed.
    fn attached_check_row(&self, at: usize, row: &Row, cx: &Context<Self>) -> Div {
        let state = self.sidebar.attached.pulls.get(&row.path);
        let pull = match state {
            Some(Some(Ok(Some(pull)))) => Some(pull),
            _ => None,
        };
        let path = row.path.clone();
        let open = self.sidebar.attached.opened.contains(&path);
        let toggle = div()
            .id(("attached-summary", at))
            .debug_selector(move || format!("attached-summary-{at}"))
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(summary(state))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.sidebar.attached.opened.remove(&path) {
                    this.sidebar.attached.opened.insert(path.clone());
                }
                cx.notify();
            }));
        let review = pull.map(|pull| {
            let url = pull.url.clone();
            let words = if url.contains("/-/merge_requests/") {
                "MR !{}"
            } else {
                "PR #{}"
            };
            div()
                .id(("attached-review", at))
                .flex_none()
                .cursor_pointer()
                .child(trf(words, &[&pull.target.number.to_string()]))
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let checks = pull.filter(|_| open);
        div()
            .py_1()
            .px_3()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .child(Self::attached_name(at, row, cx))
                    .children(review),
            )
            .child(toggle)
            .children(
                checks
                    .into_iter()
                    .flat_map(|p| Self::attached_checks(at, p)),
            )
    }

    /// "PR Checks".
    pub(super) fn attached_checks_panel(&self, cx: &Context<Self>) -> AnyElement {
        let Some(folder) = self.folder_here() else {
            return div()
                .child(tr("PR checks are only shown for folder workspaces."))
                .into_any_element();
        };
        let rows = self.attached_rows(&folder);
        let read = |path: &Path| self.sidebar.attached.pulls.get(path);
        let found = rows.iter().filter_map(|row| match read(&row.path) {
            Some(Some(Ok(Some(pull)))) => Some(pull),
            _ => None,
        });
        let said = if rows.is_empty() {
            String::new()
        } else {
            header(rows.len(), found)
        };
        let refresh = Button::new("attached-refresh")
            .debug_selector(|| "attached-refresh".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::RefreshCw)
            .tooltip(tr("Refresh PR checks"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.read_attached_pulls(window, cx);
            }));
        let frame = Self::attached_frame(&folder, said, cx).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_1()
                .child(tr("Review checks"))
                .child(refresh),
        );
        if rows.is_empty() {
            let copy =
                "PR checks will appear here after worktrees are attached to this folder workspace.";
            return frame
                .child(Self::attached_empty(copy, cx))
                .into_any_element();
        }
        let list = rows.iter().enumerate();
        let list = list.map(|(at, row)| self.attached_check_row(at, row, cx));
        frame
            .child(
                div()
                    .id("attached-checks-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(list),
            )
            .into_any_element()
    }
}

#[cfg(test)]
impl Workbench {
    /// What the rows of "PR Checks" say, in their order.
    pub(super) fn attached_said_for_test(&self) -> Vec<String> {
        let rows = self.folder_here().map(|folder| self.attached_rows(&folder));
        let rows = rows.into_iter().flatten();
        rows.map(|row| summary(self.sidebar.attached.pulls.get(&row.path)))
            .collect()
    }
}
