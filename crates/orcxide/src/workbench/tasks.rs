//! The open pull requests and issues of the repository that is shown.

use crate::i18n::tr;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::NewWorktree;

use super::{Overlay, Workbench};
use crate::backend::Change;
use crate::github::items::{Act, Item, Kind, act, feedback, fetch_pull, list};

/// The list that is shown.
#[derive(Default)]
pub(super) struct Tasks {
    pub(super) repository: Option<PathBuf>,
    pub(super) items: Vec<Item>,
    pub(super) said: Option<SharedString>,
    /// What is done when its button is pressed once more.
    pub(super) asked: Option<(u64, Act)>,
}

impl Workbench {
    pub(super) fn toggle_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Tasks);
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay != Some(Overlay::Tasks) {
            return;
        }
        let Some(directory) = self.workspace().path.clone() else {
            self.tasks = Tasks {
                said: Some(tr("Choose a workspace of a repository first").into()),
                ..Tasks::default()
            };
            return;
        };
        self.tasks = Tasks {
            repository: Some(directory.clone()),
            items: Vec::new(),
            said: Some(tr("Asking…").into()),
            asked: None,
        };
        let asking = cx.background_spawn({
            let directory = directory.clone();
            async move { list(&directory) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                // Another repository may be asked about by now.
                if this.tasks.repository.as_ref() != Some(&directory) {
                    return;
                }
                match found {
                    Ok(items) => {
                        this.tasks.said = items.is_empty().then(|| tr("Nothing is open").into());
                        this.tasks.items = items;
                    }
                    Err(error) => this.tasks.said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Make a worktree for an item; that of a pull request starts from its commits.
    fn work_on(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(item) = self.tasks.items.get(index).cloned() else {
            return;
        };
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        let Some(repository) = self.sidebar.repository_of(Some(&directory)) else {
            self.tasks.said = Some(tr("Add this repository to orcxide first").into());
            cx.notify();
            return;
        };
        let fetching = cx.background_spawn({
            let repository = repository.clone();
            let (kind, number) = (item.kind, item.number);
            async move {
                matches!(kind, Kind::Pull | Kind::MergeRequest)
                    .then(|| fetch_pull(&repository, kind, number))
                    .transpose()
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let start = fetching.await;
            let _ = this.update_in(cx, |this, window, cx| match start {
                Ok(start) => {
                    let wanted = NewWorktree {
                        name: item.workspace_name(),
                        start,
                        ..NewWorktree::default()
                    };
                    let change = Change::Create {
                        repository: repository.clone(),
                        wanted,
                    };
                    this.change(change, window, cx, |this, result, window, cx| {
                        if let Ok(path) = result {
                            this.overlay = None;
                            this.start_worktree(repository, path, None, window, cx);
                        }
                    });
                }
                Err(error) => {
                    this.tasks.said = Some(error.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The first press asks again, the second one does it.
    pub(super) fn act_on_pull(
        &mut self,
        number: u64,
        how: Act,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.asked != Some((number, how)) {
            self.tasks.asked = Some((number, how));
            cx.notify();
            return;
        }
        self.tasks.asked = None;
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        self.tasks.said = Some(tr("Telling GitHub…").into());
        cx.notify();
        let acting = cx.background_spawn(async move { act(&directory, number, how) });
        cx.spawn_in(window, async move |this, cx| {
            let done = acting.await;
            let _ = this.update(cx, |this, cx| {
                let said = done.map_or_else(|error| error, |()| tr("Done").to_owned());
                this.tasks.said = Some(said.into());
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask what stands against a pull request, and tell the agent of the tab where to read it.
    fn send_feedback(&mut self, number: u64, window: &Window, cx: &mut Context<Self>) {
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        self.tasks.said = Some(tr("Asking…").into());
        cx.notify();
        let asking = cx.background_spawn(async move { feedback(&directory, number) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match found {
                    Ok(report) => this.hand_over(number, &report, window, cx),
                    Err(error) => this.tasks.said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Write the report to a file, and put one line about it in the input of the agent. The text of others is not
    /// pasted into a terminal, where a line of it could run as a command.
    pub(super) fn hand_over(
        &mut self,
        number: u64,
        report: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab().is_none_or(|tab| tab.agent.is_none()) {
            self.tasks.said = Some(tr("Show the tab of an agent first").into());
            return;
        }
        let written = self.status_directory.clone().map(|directory| {
            let file = directory.join(format!("feedback-{number}.md"));
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&directory)
                .and_then(|()| {
                    fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&file)
                })
                .and_then(|mut open| open.write_all(report.as_bytes()))
                .map(|()| file)
        });
        let Some(Ok(file)) = written else {
            self.tasks.said = Some(tr("The report cannot be written").into());
            return;
        };
        if let Some(view) = self.active_view() {
            view.read(cx).paste_line(&format!(
                "Read {} and address the failed checks and review comments in it. ",
                file.display()
            ));
        }
        self.overlay = None;
        self.focus_active(window, cx);
    }

    pub(super) fn tasks_view(&self, cx: &Context<Self>) -> AnyElement {
        let rows = self
            .tasks
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| self.task_row(index, item, cx));
        div()
            .id("tasks")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_1()
            .text_sm()
            .children(self.tasks.said.clone())
            .child(
                div()
                    .id("task-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn task_row(&self, index: usize, item: &Item, cx: &Context<Self>) -> Div {
        let button = |id: (&'static str, usize), label: &'static str| {
            div().id(id).px_2().cursor_pointer().child(label)
        };
        let url = item.url.clone();
        let number = item.number;
        let kind = match item.kind {
            Kind::Pull | Kind::Review => "PR",
            Kind::Issue => "Issue",
            Kind::Run => tr("Run"),
            Kind::MergeRequest => "MR",
        };
        let pull = item.kind == Kind::Pull;
        let acts = [
            (
                ("task-approve", index),
                Act::Approve,
                tr("Approve"),
                tr("Approve now?"),
            ),
            (
                ("task-merge", index),
                Act::Merge,
                tr("Merge"),
                tr("Merge now?"),
            ),
            (
                ("task-auto", index),
                Act::AutoMerge,
                tr("Auto-merge"),
                tr("Auto-merge now?"),
            ),
        ];
        div()
            .flex()
            .gap_3()
            .whitespace_nowrap()
            .child(div().opacity(0.6).child(format!("{kind} #{number}")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(item.title.clone()),
            )
            .child(item.checks.name())
            .child(
                button(("task-open", index), tr("Open"))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .children((!matches!(item.kind, Kind::Run | Kind::Review)).then(|| {
                button(("task-work", index), tr("Workspace")).on_click(
                    cx.listener(move |this, _, window, cx| this.work_on(index, window, cx)),
                )
            }))
            .children(pull.then(|| {
                button(("task-feedback", index), tr("Send feedback")).on_click(
                    cx.listener(move |this, _, window, cx| this.send_feedback(number, window, cx)),
                )
            }))
            .children(
                acts.into_iter()
                    .filter(|_| pull)
                    .map(|(id, how, label, again)| {
                        let asked = self.tasks.asked == Some((number, how));
                        button(id, if asked { again } else { label }).on_click(cx.listener(
                            move |this, _, window, cx| this.act_on_pull(number, how, window, cx),
                        ))
                    }),
            )
    }
}
