// The row and the panel of a workspace that is being made follow Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/sidebar/worktree-list/rows/PendingWorktreeRow.tsx
//   src/renderer/src/components/worktree-creation/WorktreeCreationPanel.tsx
//   src/renderer/src/components/worktree-creation/WorktreeCreationTabStrip.tsx
//   src/renderer/src/components/worktree-creation/worktree-creation-clock.ts
//   src/renderer/src/lib/workspace/creation/pending-worktree-creation.ts
//   src/renderer/src/lib/workspace/creation/worktree-creation-flow.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The workspaces that are being made: their rows in the sidebar, and the panel that is shown for one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Job, MakingPhase, NewWorktree};

use super::Workbench;
use super::sidebar::small;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// What is done once the workspace is there.
pub(super) type Then =
    Box<dyn FnOnce(&mut Workbench, Result<PathBuf, String>, &mut Window, &mut Context<Workbench>)>;

/// A workspace that is being made, or could not be.
pub(super) struct Pending {
    pub(super) ticket: u64,
    pub(super) repository: PathBuf,
    pub(super) wanted: NewWorktree,
    /// Kept until the workspace is there, so that "Retry" goes on to the same.
    then: Option<Then>,
    job: Arc<Job>,
    since: Instant,
    /// Why it could not be made.
    pub(super) error: Option<SharedString>,
}

impl Pending {
    /// What is being done, as Orca says it.
    fn progress(&self) -> String {
        let step = self.job.step();
        match (step.percent, step.phase) {
            (Some(percent), MakingPhase::Creating) => {
                trf("Checking out files… {}%", &[&percent.to_string()])
            }
            (_, MakingPhase::Creating) => tr("Creating worktree…").to_owned(),
            (_, MakingPhase::Fetching) => tr("Fetching base branch…").to_owned(),
        }
    }

    fn title(&self) -> String {
        if self.wanted.name.is_empty() {
            tr("Creating new workspace").to_owned()
        } else {
            self.wanted.name.clone()
        }
    }
}

fn elapsed(since: Instant) -> String {
    let seconds = since.elapsed().as_secs();
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    if minutes == 0 {
        trf("{}s", &[&seconds.to_string()])
    } else {
        trf("{}m {}s", &[&minutes.to_string(), &format!("{seconds:02}")])
    }
}

/// The bar of the checkout, while `git` says how far it is.
fn bar(job: &Job, cx: &App) -> Option<Div> {
    let percent = job.step().percent?;
    let theme = cx.theme();
    Some(
        div()
            .debug_selector(|| "pending-bar".to_owned())
            .h_1p5()
            .max_w_80()
            .rounded_full()
            .bg(theme.muted)
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(theme.primary)
                    .w(relative(f32::from(percent) / 100.)),
            ),
    )
}

impl Workbench {
    /// Make a workspace in the background, with a row of its own. `reveal`: its panel is shown meanwhile.
    pub(super) fn make_workspace(
        &mut self,
        repository: PathBuf,
        wanted: NewWorktree,
        reveal: bool,
        window: &Window,
        cx: &mut Context<Self>,
        then: Then,
    ) {
        let ticket = self.next_id();
        let job = Arc::new(self.job_of(ticket));
        self.sidebar.pending.push(Pending {
            ticket,
            repository,
            wanted,
            then: Some(then),
            job,
            since: Instant::now(),
            error: None,
        });
        if reveal {
            self.show_pending(ticket, window, cx);
        }
        self.run_pending(ticket, window, cx);
    }

    fn job_of(&mut self, ticket: u64) -> Job {
        // Never that of an earlier try, whose request to stop may still lie there.
        let another = self.next_id();
        let name = format!("creating-{}-{ticket}-{another}", std::process::id());
        self.backend.job(&name)
    }

    fn run_pending(&mut self, ticket: u64, window: &Window, cx: &mut Context<Self>) {
        let Some(one) = self.sidebar.pending.iter().find(|one| one.ticket == ticket) else {
            return;
        };
        let repository = one.repository.clone();
        let change = Change::Create {
            repository: repository.clone(),
            wanted: one.wanted.clone(),
        };
        let job = one.job.clone();
        // A task folder is known before what follows its creation: that starts things at its root.
        let of_several = self
            .project_at(&repository)
            .is_some_and(|project| !project.repository.settings.members.is_empty());
        let repositories = self.backend.repositories();
        self.sidebar.busy = true;
        self.sidebar.problem = None;
        self.sidebar.refused = None;
        cx.notify();
        let making = cx.background_spawn(async move {
            let made = repositories.change_watched(change, &job);
            job.forget();
            let folder = made
                .as_ref()
                .ok()
                .filter(|_| of_several)
                .and_then(|(path, _)| {
                    let listed = repositories.list().into_iter();
                    let mut project = listed.filter(|p| p.repository.path == repository);
                    let folder = project.next()?.task_folders.remove(path)?;
                    Some((repository, path.clone(), folder))
                });
            (made, folder)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (made, folder) = making.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sidebar.busy = false;
                this.pending_done(ticket, made, folder, window, cx);
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
        self.watch_pending(cx);
    }

    fn pending_done(
        &mut self,
        ticket: u64,
        made: Result<crate::backend::Made, String>,
        folder: Option<(PathBuf, PathBuf, orcxide_core::TaskFolder)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A cancelled one has no row any more, and nothing follows it.
        let mut pending = self.sidebar.pending.iter();
        let Some(at) = pending.position(|one| one.ticket == ticket) else {
            return;
        };
        match made {
            Ok((path, notice)) => {
                let one = self.sidebar.pending.remove(at);
                if self.sidebar.pending_shown == Some(ticket) {
                    self.sidebar.pending_shown = None;
                    self.focus_active(window, cx);
                }
                if let Some((repository, path, folder)) = folder {
                    self.learn_task_folder(&repository, path, folder);
                }
                self.say_of_new_base(Some(path.clone()), notice, true, cx);
                if let Some(then) = one.then {
                    then(self, Ok(path), window, cx);
                }
            }
            Err(problem) => self.sidebar.pending[at].error = Some(problem.into()),
        }
    }

    /// Draw again while something is being made, for its percent and the time it has taken.
    fn watch_pending(&mut self, cx: &Context<Self>) {
        if self.sidebar.pending_watch.is_some() {
            return;
        }
        self.sidebar.pending_watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let going = this.update(cx, |this, cx| {
                    let mut pending = this.sidebar.pending.iter();
                    let going = pending.any(|one| one.error.is_none());
                    if !going {
                        this.sidebar.pending_watch = None;
                    }
                    cx.notify();
                    going
                });
                if !going.unwrap_or_default() {
                    break;
                }
            }
        }));
    }

    pub(super) fn show_pending(&mut self, ticket: u64, window: &Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.cleanup = None;
        self.sidebar.pending_shown = Some(ticket);
        // What is typed must not reach the terminal that the panel covers.
        let focus = cx.focus_handle();
        self.sidebar.pending_focus = Some(focus.clone());
        cx.defer_in(window, move |_, window, cx| window.focus(&focus, cx));
        cx.notify();
    }

    /// Give up a workspace that is being made: `git` is ended and what was made for it is taken back. Also takes the
    /// row of one that failed off the list.
    pub(super) fn cancel_pending(
        &mut self,
        ticket: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pending = self.sidebar.pending.iter();
        let Some(at) = pending.position(|one| one.ticket == ticket) else {
            return;
        };
        let one = self.sidebar.pending.remove(at);
        if one.error.is_none() {
            one.job.cancel();
        }
        if self.sidebar.pending_shown == Some(ticket) {
            self.sidebar.pending_shown = None;
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(super) fn retry_pending(&mut self, ticket: u64, window: &Window, cx: &mut Context<Self>) {
        let job = Arc::new(self.job_of(ticket));
        let mut pending = self.sidebar.pending.iter_mut();
        let Some(one) = pending.find(|one| one.ticket == ticket && one.error.is_some()) else {
            return;
        };
        one.error = None;
        one.job = job;
        one.since = Instant::now();
        self.run_pending(ticket, window, cx);
    }

    /// The rows of what is being made in `repository`, or in all of them.
    pub(super) fn pending_rows(
        &self,
        repository: Option<&Path>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let chosen = theme.sidebar_accent;
        let pending = self.sidebar.pending.iter();
        pending
            .filter(|one| repository.is_none_or(|repository| one.repository == repository))
            .map(|one| {
                let ticket = one.ticket;
                let said = div()
                    .id(("pending-said", ticket))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_pending(ticket, window, cx);
                    }));
                let said = match &one.error {
                    Some(error) => said.child(div().truncate().child(one.title())).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(danger)
                            .child(Icon::new(IconName::TriangleAlert).size_3())
                            .child(div().truncate().child(error.clone())),
                    ),
                    // Without a name yet, the progress alone says it.
                    None if one.wanted.name.is_empty() => said.child(one.progress()),
                    None => said
                        .child(div().truncate().child(one.title()))
                        .child(div().text_xs().text_color(muted).child(one.progress())),
                };
                let cancel = small(("cancel-pending", ticket), IconName::X)
                    .debug_selector(move || format!("cancel-pending-{ticket}"))
                    .tooltip(|window, cx| Tooltip::new(tr("Cancel")).build(window, cx))
                    .text_color(muted)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.cancel_pending(ticket, window, cx);
                    }));
                let shown = self.sidebar.pending_shown == Some(ticket);
                div()
                    .debug_selector(move || format!("pending-workspace-{ticket}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .py_1()
                    .pl_8()
                    .pr_2()
                    .text_sm()
                    .when(shown, |row| row.bg(chosen))
                    .child(said)
                    .child(cancel)
                    .into_any_element()
            })
            .collect()
    }

    /// What is shown in place of the panes for a workspace that is being made.
    pub(super) fn pending_panel(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let shown = self
            .sidebar
            .pending_shown
            .filter(|_| self.overlay.is_none())?;
        let mut pending = self.sidebar.pending.iter();
        let one = pending.find(|one| one.ticket == shown)?;
        let ticket = one.ticket;
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let failed = one.error.is_some();
        let cancel = small(("cancel-panel", ticket), IconName::X)
            .debug_selector(|| "cancel-panel".to_owned())
            .tooltip(|window, cx| Tooltip::new(tr("Cancel")).build(window, cx))
            .text_color(muted)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.cancel_pending(ticket, window, cx);
            }));
        let strip = div()
            .flex()
            .flex_none()
            .items_center()
            .h_9()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .max_w(px(240.))
                    .gap_1p5()
                    .px_2p5()
                    .border_r_1()
                    .border_color(theme.border)
                    .child(if failed {
                        Icon::new(IconName::TriangleAlert)
                            .size_3p5()
                            .text_color(danger)
                    } else {
                        Icon::new(IconName::GitBranch).size_3p5().text_color(muted)
                    })
                    .child(div().truncate().child(one.title()))
                    .child(cancel),
            );
        let body = div().flex().flex_col().gap_2().p_3().text_xs();
        let body = match &one.error {
            Some(error) => body.child(Self::pending_failure(ticket, error.clone(), cx)),
            None => body
                .text_color(muted)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().xsmall())
                        .child(one.progress())
                        .child(elapsed(one.since)),
                )
                .children(bar(&one.job, cx)),
        };
        let focus = self.sidebar.pending_focus.clone();
        Some(
            div()
                .id("pending-panel")
                .debug_selector(|| "pending-panel".to_owned())
                .when_some(focus, |panel, focus| panel.track_focus(&focus))
                .size_full()
                .flex()
                .flex_col()
                .bg(theme.background)
                .child(strip)
                .child(body)
                .into_any_element(),
        )
    }

    /// Why it could not be made, with "Retry" and "Dismiss".
    fn pending_failure(ticket: u64, error: SharedString, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let retry = Button::new("retry-pending")
            .debug_selector(|| "retry-pending".to_owned())
            .xsmall()
            .outline()
            .label(tr("Retry"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.retry_pending(ticket, window, cx);
            }));
        let dismiss = Button::new("dismiss-pending")
            .debug_selector(|| "dismiss-pending".to_owned())
            .xsmall()
            .ghost()
            .label(tr("Dismiss"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.cancel_pending(ticket, window, cx);
            }));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                div()
                    .text_color(theme.danger)
                    .child(tr("Couldn’t create worktree")),
            )
            .child(div().text_color(theme.muted_foreground).child(error))
            .child(div().flex().gap_2().child(retry).child(dismiss))
    }

    #[cfg(test)]
    pub(super) fn pending_for_test(&self) -> Vec<String> {
        let pending = self.sidebar.pending.iter();
        pending.map(|one| one.wanted.name.clone()).collect()
    }
}
