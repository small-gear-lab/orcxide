// The picker of branches follows Orca (https://github.com/stablyai/orca), commit 2f0351315a:
//   src/renderer/src/components/right-sidebar/source-control/branches/BranchPicker.tsx
//   src/renderer/src/components/right-sidebar/source-control/branches/WorkspaceBranchPicker.tsx
//   src/renderer/src/components/right-sidebar/source-control/branches/use-branch-picker.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The picker of branches, in Source Control and under the field of a chat: search, local and remote branches,
//! "Create branch X from Y", and why a switch is held back.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window, div, px,
};
use orcxide_core::{
    LocalBranch, PickerRow, RemoteBranch, SwitchFailure, SwitchTarget, changed_count,
    local_branches, paused, picker_rows, remote_branches, switch_guarded,
};

use super::Workbench;
use crate::dashboard::ago;
use crate::i18n::{tr, trf};
use crate::status::Status;

/// Where a picker stands. Only one is open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Surface {
    Source,
    Chat,
}

/// The picker while it is open.
pub(super) struct BranchList {
    surface: Surface,
    directory: PathBuf,
    query: Entity<InputState>,
    _events: Subscription,
    local: Option<Result<Vec<LocalBranch>, String>>,
    /// What was found on the remotes, with the query it is of.
    remote: Option<(String, Result<Vec<RemoteBranch>, String>)>,
    /// How many files are changed, or that they could not be read.
    changed: Option<Result<usize, String>>,
    /// The merge or rebase that stopped.
    paused: Option<&'static str>,
    highlighted: usize,
    pending: bool,
    /// Enter was pressed while the name may still turn out to be an existing branch.
    queued: Option<String>,
    opened_at: u64,
}

/// What came of the last switch, until it is closed.
pub(super) struct SwitchNotice {
    pub(super) directory: PathBuf,
    pub(super) surface: Surface,
    pub(super) title: String,
    pub(super) reason: String,
    /// The local branch that already has the name.
    pub(super) existing: Option<String>,
}

fn changed_reason(count: usize) -> String {
    if count == 1 {
        tr("Commit or discard 1 changed file before switching branches.").to_owned()
    } else {
        trf(
            "Commit or discard {} changed files before switching branches.",
            &[&count.to_string()],
        )
    }
}

/// No branch name can hold a space, so typed words stand for the dashed name.
fn branch_query(typed: &str) -> String {
    typed.split_whitespace().collect::<Vec<_>>().join("-")
}

impl BranchList {
    /// The remote branches of exactly this query.
    fn remote_of(&self, query: &str) -> Option<&Result<Vec<RemoteBranch>, String>> {
        self.remote
            .as_ref()
            .filter(|(of, _)| of == query)
            .map(|(_, found)| found)
    }

    fn rows(&self, query: &str) -> Vec<PickerRow> {
        let local = self.local.as_ref().and_then(|l| l.as_ref().ok());
        let remote = self.remote_of(query).and_then(|r| r.as_ref().ok());
        picker_rows(
            local.map_or(&[][..], Vec::as_slice),
            remote.map_or(&[][..], Vec::as_slice),
            query,
        )
    }

    /// Whether all that can be known of the branches is known.
    fn settled(&self, query: &str) -> bool {
        self.local.is_some() && self.remote_of(query).is_some()
    }
}

impl Workbench {
    /// Why nothing can be switched to, or made, in `directory` as it is; and whether it is only changed files,
    /// with which a branch can still be made.
    fn switch_blocker(&self, list: &BranchList) -> Option<(String, bool)> {
        if self.agent_status(&list.directory) == Some(Status::Working) {
            return Some((tr("Wait for the agent to finish.").to_owned(), false));
        }
        match &list.changed {
            Some(Err(_)) => Some((
                tr(
                    "orcxide couldn't read this checkout's changes. Refresh Source Control before switching.",
                )
                .to_owned(),
                false,
            )),
            None => Some((
                tr("Read this checkout’s changes before switching.").to_owned(),
                false,
            )),
            Some(Ok(count)) => list.paused.map_or_else(
                || (*count > 0).then(|| (changed_reason(*count), true)),
                |operation| {
                    let said = trf(
                        "Finish or abort the {} before switching branches.",
                        &[operation],
                    );
                    Some((said, false))
                },
            ),
        }
    }

    fn row_blocked(blocker: Option<&(String, bool)>, row: &PickerRow) -> bool {
        blocker.is_some_and(|(_, dirty_only)| {
            !(*dirty_only && matches!(row.target, SwitchTarget::New(_)))
        })
    }

    pub(super) fn open_branches(
        &mut self,
        surface: Surface,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search branches")));
        let events = cx.subscribe_in(&query, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.search_branches(window, cx),
            InputEvent::PressEnter { .. } => this.pick_highlighted(window, cx),
            _ => {}
        });
        query.update(cx, |input, cx| input.focus(window, cx));
        let opened_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.sidebar.branch_notice = None;
        self.sidebar.branches = Some(BranchList {
            surface,
            directory: directory.clone(),
            query,
            _events: events,
            local: None,
            remote: None,
            changed: None,
            paused: None,
            highlighted: 0,
            pending: false,
            queued: None,
            opened_at,
        });
        let at = directory.clone();
        let reading = cx.background_spawn(async move {
            let local = local_branches(&at).map_err(|e| e.to_string());
            let changed = changed_count(&at).map_err(|e| e.to_string());
            let paused = paused(&at).ok().flatten().map(|p| p.operation.command());
            (local, changed, paused)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (local, changed, paused) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(list) = &mut this.sidebar.branches
                    && list.directory == directory
                {
                    list.local = Some(local);
                    list.changed = Some(changed);
                    list.paused = paused;
                    this.run_queued(window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        self.search_branches(window, cx);
        cx.notify();
    }

    pub(super) fn close_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.branches.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    fn search_branches(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(list) = &mut self.sidebar.branches else {
            return;
        };
        let query = branch_query(&list.query.read(cx).value());
        list.highlighted = usize::from(!query.is_empty());
        list.queued = None;
        let (directory, asked) = (list.directory.clone(), query.clone());
        let searching = cx.background_spawn(async move {
            remote_branches(&directory, &asked).map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = searching.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(list) = &mut this.sidebar.branches
                    && branch_query(&list.query.read(cx).value()) == query
                {
                    list.remote = Some((query, found));
                    this.run_queued(window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn move_highlight(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(list) = &mut self.sidebar.branches else {
            return;
        };
        let count = list.rows(&branch_query(&list.query.read(cx).value())).len();
        list.highlighted = if down {
            (list.highlighted + 1).min(count.saturating_sub(1))
        } else {
            list.highlighted.saturating_sub(1)
        };
        cx.notify();
    }

    fn pick_highlighted(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(list) = &self.sidebar.branches else {
            return;
        };
        let rows = list.rows(&branch_query(&list.query.read(cx).value()));
        // The first that is not the current one, when the highlight is past the end.
        let row = rows.get(list.highlighted).or_else(|| rows.last()).cloned();
        if let Some(row) = row {
            self.pick_branch(&row, window, cx);
        }
    }

    /// Switch to what the row names; a name that may yet be an existing branch waits for the search to end.
    fn pick_branch(&mut self, row: &PickerRow, window: &Window, cx: &mut Context<Self>) {
        let Some(list) = &self.sidebar.branches else {
            return;
        };
        if row.current || list.pending {
            return;
        }
        let query = branch_query(&list.query.read(cx).value());
        if matches!(row.target, SwitchTarget::New(_)) && !list.settled(&query) {
            let name = row.target.name().to_owned();
            if let Some(list) = &mut self.sidebar.branches {
                list.queued = Some(name);
            }
            return;
        }
        if Self::row_blocked(self.switch_blocker(list).as_ref(), row) {
            return;
        }
        let (surface, directory) = (list.surface, list.directory.clone());
        self.switch_to(surface, directory, row.target.clone(), window, cx);
    }

    /// What Enter asked for before the search had ended.
    fn run_queued(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(list) = &self.sidebar.branches else {
            return;
        };
        let query = branch_query(&list.query.read(cx).value());
        if list.queued.as_ref() != Some(&query) || !list.settled(&query) {
            return;
        }
        let exact: Vec<PickerRow> = list.rows(&query).into_iter().filter(|r| r.exact).collect();
        let found = list.remote_of(&query).is_some_and(Result::is_ok);
        if let Some(list) = &mut self.sidebar.branches {
            list.queued = None;
        }
        // A failed lookup, or the name on two remotes, leaves the choice to the user.
        if found && let [row] = exact.as_slice() {
            self.pick_branch(&row.clone(), window, cx);
        }
    }

    pub(super) fn switch_to(
        &mut self,
        surface: Surface,
        directory: PathBuf,
        target: SwitchTarget,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(list) = &mut self.sidebar.branches {
            list.pending = true;
        }
        self.sidebar.branch_notice = None;
        let at = directory.clone();
        let switching = cx.background_spawn(async move { switch_guarded(&at, &target) });
        cx.spawn_in(window, async move |this, cx| {
            let done = switching.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.close_branches(window, cx);
                let (title, reason, existing) = match done {
                    Ok(()) => (None, String::new(), None),
                    Err(SwitchFailure::Refused(reason, existing)) => {
                        (Some(tr("Couldn't switch branches")), reason, existing)
                    }
                    Err(SwitchFailure::Landed(warning)) => (Some(""), warning, None),
                };
                this.sidebar.branch_notice = title.map(|title| SwitchNotice {
                    directory,
                    surface,
                    title: title.to_owned(),
                    reason,
                    existing,
                });
                if this.diff.shown() {
                    this.read_changes(window, cx);
                }
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The branch that is checked out, as the button that opens the picker.
    pub(super) fn branch_button(
        &self,
        surface: Surface,
        directory: &Path,
        branch: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let branch = branch.map_or_else(|| tr("(detached)").to_owned(), str::to_owned);
        let (id, selector) = match surface {
            Surface::Source => ("source-branches", "source-branch"),
            Surface::Chat => ("chat-branches", "chat-place-branch"),
        };
        let trigger = Button::new(selector)
            .debug_selector(move || selector.to_owned())
            .ghost()
            .xsmall()
            .icon(gpui_kit::assets::IconName::GitBranch)
            .label(branch.clone())
            .tooltip(trf("Switch branch: {}", &[&branch]));
        let list = self
            .sidebar
            .branches
            .as_ref()
            .filter(|list| list.surface == surface && list.directory == directory);
        let open = list.is_some();
        let content = list.map(|list| self.branch_list(list, &branch, cx));
        let content = std::cell::RefCell::new(content);
        let workbench = cx.weak_entity();
        let at = directory.to_path_buf();
        let changed = workbench.clone();
        let popover = Popover::new(id)
            .trigger(trigger)
            .open(open)
            .on_open_change(move |open, window, cx| {
                let (open, at) = (*open, at.clone());
                let _ = changed.update(cx, |this, cx| {
                    if open {
                        this.open_branches(surface, at, window, cx);
                    } else {
                        this.close_branches(window, cx);
                    }
                });
            })
            .content(move |_, _, _| {
                content
                    .borrow_mut()
                    .take()
                    .map_or_else(|| div().into_any_element(), |list| list.render(&workbench))
            });
        let notice = self
            .sidebar
            .branch_notice
            .as_ref()
            .filter(|n| n.surface == surface && n.directory == directory)
            .map(|notice| Self::switch_notice(notice, cx));
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(div().flex().child(popover))
            .children(notice)
    }

    fn switch_notice(notice: &SwitchNotice, cx: &Context<Self>) -> Div {
        let (surface, directory) = (notice.surface, notice.directory.clone());
        let recover = notice.existing.clone().map(|existing| {
            Button::new("switch-existing-branch")
                .debug_selector(|| "switch-existing-branch".to_owned())
                .xsmall()
                .label(trf("Switch to {}", &[&existing]))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let target = SwitchTarget::Local(existing.clone());
                    this.switch_to(surface, directory.clone(), target, window, cx);
                }))
        });
        div()
            .debug_selector(|| "switch-notice".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .max_w(px(420.))
            .border_1()
            .rounded_md()
            .border_color(cx.theme().border)
            .text_xs()
            .children((!notice.title.is_empty()).then(|| notice.title.clone()))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(notice.reason.clone()),
            )
            .child(
                div().flex().gap_2().children(recover).child(
                    Button::new("close-switch-notice")
                        .ghost()
                        .xsmall()
                        .label(tr("Dismiss"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar.branch_notice = None;
                            cx.notify();
                        })),
                ),
            )
    }

    /// What the open picker shows, taken now so that the popover can draw it.
    fn branch_list(&self, list: &BranchList, branch: &str, cx: &Context<Self>) -> Listed {
        let typed = list.query.read(cx).value().to_string();
        let query = branch_query(&typed);
        let blocker = self.switch_blocker(list);
        let mut errors = Vec::new();
        if matches!(list.local, Some(Err(_))) {
            errors.push(tr(
                "orcxide couldn't list local branches. Try reopening the picker.",
            ));
        } else if matches!(list.remote_of(&query), Some(Err(_))) {
            errors.push(tr(
                "orcxide couldn't find remote branches. You can still switch local branches or create a branch.",
            ));
        }
        let rows = list
            .rows(&query)
            .into_iter()
            .map(|row| {
                let held = list.pending || Self::row_blocked(blocker.as_ref(), &row);
                (row, held)
            })
            .collect();
        Listed {
            field: list.query.clone(),
            reasons: blocker
                .map(|(said, _)| said)
                .into_iter()
                .chain(errors.into_iter().map(str::to_owned))
                .collect(),
            rows,
            highlighted: list.highlighted,
            searching: !list.settled(&query),
            branch: branch.to_owned(),
            opened_at: list.opened_at,
            copies: list.surface == Surface::Chat,
            colors: Colors {
                accent: cx.theme().accent,
                muted: cx.theme().muted_foreground,
                banner: cx.theme().muted,
            },
        }
    }
}

#[derive(Clone, Copy)]
struct Colors {
    accent: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
    banner: gpui_kit::Hsla,
}

/// The content of the popover.
struct Listed {
    field: Entity<InputState>,
    reasons: Vec<String>,
    /// Each row, and whether it is held back.
    rows: Vec<(PickerRow, bool)>,
    highlighted: usize,
    searching: bool,
    branch: String,
    opened_at: u64,
    copies: bool,
    colors: Colors,
}

impl Listed {
    fn row(
        &self,
        index: usize,
        row: PickerRow,
        held: bool,
        workbench: &WeakEntity<Workbench>,
    ) -> Stateful<Div> {
        let colors = self.colors;
        let name = row.target.name().to_owned();
        let label = if matches!(row.target, SwitchTarget::New(_)) && !self.searching {
            trf("Create branch {} from {}", &[&name, &self.branch])
        } else {
            name.clone()
        };
        let trailing: AnyElement = if row.current {
            let copied = name.clone();
            div()
                .flex()
                .items_center()
                .gap_1()
                .when(self.copies, |side| {
                    side.child(
                        Button::new("copy-branch")
                            .debug_selector(|| "copy-branch".to_owned())
                            .ghost()
                            .xsmall()
                            .icon(IconName::Copy)
                            .tooltip(tr("Copy branch name"))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            }),
                    )
                })
                .child(Icon::new(IconName::Check).size_3())
                .into_any_element()
        } else {
            let said = match (&row.target, row.committed_at) {
                (SwitchTarget::Remote(_), _) => Some(tr("remote").to_owned()),
                (SwitchTarget::Local(_), Some(at)) if at > 0 => {
                    Some(ago(at, self.opened_at).map_or_else(
                        || tr("just now").to_owned(),
                        |(count, unit)| format!("{count}{unit}"),
                    ))
                }
                _ => None,
            };
            div()
                .text_xs()
                .text_color(colors.muted)
                .children(said)
                .into_any_element()
        };
        let workbench = workbench.clone();
        let selector = SharedString::from(format!("branch-row-{name}"));
        let debug = selector.clone();
        div()
            .id(selector)
            .debug_selector(move || debug.to_string())
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .when(index == self.highlighted, |line| line.bg(colors.accent))
            .when(held && !row.current, |line| line.opacity(0.5))
            .hover(move |line| line.bg(colors.accent))
            .child(div().min_w_0().truncate().child(label))
            .child(trailing)
            .on_click(move |_, window, cx| {
                let row = row.clone();
                let _ = workbench.update(cx, |this, cx| {
                    this.pick_branch(&row, window, cx);
                });
            })
    }

    fn render(mut self, workbench: &WeakEntity<Workbench>) -> AnyElement {
        let colors = self.colors;
        let (up, down) = (workbench.clone(), workbench.clone());
        let mut list = div()
            .id("branch-rows")
            .flex()
            .flex_col()
            .max_h(px(300.))
            .overflow_y_scroll();
        for (index, (row, held)) in std::mem::take(&mut self.rows).into_iter().enumerate() {
            list = list.child(self.row(index, row, held, workbench));
        }
        div()
            .id("branch-picker")
            .debug_selector(|| "branch-picker".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .w(px(320.))
            .text_sm()
            .capture_action(move |_: &MoveUp, _, cx| {
                let _ = up.update(cx, |this, cx| this.move_highlight(false, cx));
            })
            .capture_action(move |_: &MoveDown, _, cx| {
                let _ = down.update(cx, |this, cx| this.move_highlight(true, cx));
            })
            .child(Input::new(&self.field))
            .children(self.reasons.into_iter().map(|reason| {
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .bg(colors.banner)
                    .text_xs()
                    .text_color(colors.muted)
                    .child(Icon::new(IconName::Info).size_3p5())
                    .child(div().min_w_0().child(reason))
            }))
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
