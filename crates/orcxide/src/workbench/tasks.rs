//! The open pull requests and issues of the repository that is shown.

use super::dialog::button;
use super::page::nothing;
use crate::i18n::tr;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::NewWorktree;

use super::{Overlay, Workbench};
use crate::backend::Change;
use crate::github::items::{Act, Item, Kind, feedback, fetch_pull, list};
use crate::github::trackers::{self, Ticket};

/// The list that is shown.
#[derive(Default)]
pub(super) struct Tasks {
    pub(super) repository: Option<PathBuf>,
    pub(super) items: Vec<Item>,
    pub(super) said: Option<SharedString>,
    /// Issues of Linear and Jira, which are not of one repository.
    pub(super) tickets: Vec<Ticket>,
    pub(super) tickets_said: Option<SharedString>,
    /// The issue that is being moved, and the states it can be moved to.
    pub(super) moving: Option<(usize, Vec<String>)>,
}

fn environment(name: &str) -> Option<String> {
    // In tests no tracker of whoever runs them is asked.
    if cfg!(test) {
        return None;
    }
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

impl Workbench {
    pub(super) fn toggle_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Tasks);
        self.review.open = None;
        self.review.form = None;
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
            repository: Some(directory),
            items: Vec::new(),
            said: Some(tr("Asking…").into()),
            ..Tasks::default()
        };
        Self::ask_trackers(window, cx);
        self.list_tasks(window, cx);
    }

    /// Ask for the list of the repository anew; what is listed stays until the answer is there.
    pub(super) fn list_tasks(&self, window: &Window, cx: &Context<Self>) {
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        let gh = self.gh_at(directory.clone());
        let asking = cx.background_spawn(async move { list(&gh) });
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

    fn ask_trackers(window: &Window, cx: &Context<Self>) {
        let asking = cx.background_spawn(async { trackers::list(&environment) });
        cx.spawn_in(window, async move |this, cx| {
            let (tickets, errors) = asking.await;
            let _ = this.update(cx, |this, cx| {
                this.tasks.tickets = tickets;
                this.tasks.tickets_said = (!errors.is_empty()).then(|| errors.join("\n").into());
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask where an issue can be moved to.
    fn offer_states(&self, index: usize, window: &Window, cx: &Context<Self>) {
        let Some(ticket) = self.tasks.tickets.get(index).cloned() else {
            return;
        };
        let asking = cx.background_spawn(async move {
            trackers::states(ticket.tracker, &ticket.key, &environment)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(states) => this.tasks.moving = Some((index, states)),
                    Err(error) => this.tasks.tickets_said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn move_ticket(&mut self, index: usize, state: String, window: &Window, cx: &Context<Self>) {
        self.tasks.moving = None;
        let Some(ticket) = self.tasks.tickets.get(index).cloned() else {
            return;
        };
        let moving = cx.background_spawn(async move {
            let wanted = trackers::Change::State(&state);
            trackers::change(ticket.tracker, &ticket.key, wanted, &environment)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = moving.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) => Self::ask_trackers(window, cx),
                Err(error) => {
                    this.tasks.tickets_said = Some(error.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Make a worktree for an issue of a tracker in the repository that is shown.
    fn work_on_ticket(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(ticket) = self.tasks.tickets.get(index).cloned() else {
            return;
        };
        let Some(repository) = self.sidebar.repository_of(self.tasks.repository.as_ref()) else {
            self.tasks.said = Some(tr("Add this repository to orcxide first").into());
            cx.notify();
            return;
        };
        let change = Change::Create {
            repository: repository.clone(),
            wanted: NewWorktree {
                name: ticket.workspace_name(),
                ..NewWorktree::default()
            },
        };
        self.change(change, window, cx, |this, result, window, cx| {
            if let Ok(path) = result {
                this.overlay = None;
                this.start_worktree(repository, path, None, window, cx);
            }
        });
    }

    fn ticket_row(&self, index: usize, ticket: &Ticket, cx: &Context<Self>) -> Div {
        let button = |id: (&'static str, usize), label: SharedString| {
            div().id(id).px_2().cursor_pointer().child(label)
        };
        let url = ticket.url.clone();
        let row = div()
            .flex()
            .gap_3()
            .whitespace_nowrap()
            .child(div().opacity(0.6).child(ticket.key.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(ticket.title.clone()),
            )
            .child(ticket.state.clone())
            .child(
                button(("ticket-open", index), tr("Open").into())
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .child(
                button(("ticket-work", index), tr("Workspace").into()).on_click(
                    cx.listener(move |this, _, window, cx| this.work_on_ticket(index, window, cx)),
                ),
            )
            .child(button(("ticket-move", index), tr("Move").into()).on_click(
                cx.listener(move |this, _, window, cx| this.offer_states(index, window, cx)),
            ));
        let states = self.tasks.moving.as_ref().filter(|(at, _)| *at == index);
        let states = states.map(|(_, states)| {
            div()
                .flex()
                .flex_wrap()
                .pl_4()
                .children(states.iter().enumerate().map(|(n, state)| {
                    let state = state.clone();
                    button(("ticket-state", n), state.clone().into()).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.move_ticket(index, state.clone(), window, cx);
                        },
                    ))
                }))
        });
        div().flex().flex_col().child(row).children(states)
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

    /// Ask what stands against a pull request, and tell the agent of the tab where to read it.
    fn send_feedback(&mut self, number: u64, window: &Window, cx: &mut Context<Self>) {
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        self.tasks.said = Some(tr("Asking…").into());
        cx.notify();
        let gh = self.gh_at(directory);
        let asking = cx.background_spawn(async move { feedback(&gh, number) });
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
        if let Some(open) = &self.review.open {
            return self.item_view(open, cx);
        }
        if let Some(form) = &self.review.form {
            return self.form_view(form, cx);
        }
        let rows = self
            .tasks
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| self.task_row(index, item, cx));
        let tickets = self
            .tasks
            .tickets
            .iter()
            .enumerate()
            .map(|(index, ticket)| self.ticket_row(index, ticket, cx));
        div()
            .id("tasks")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .text_sm()
            .child(Self::page_heading(
                tr("Tasks"),
                self.tasks.items.len() + self.tasks.tickets.len(),
                cx,
            ))
            .children(self.new_buttons(cx))
            .children(self.review.said.clone())
            .children(self.tasks.said.clone().map(|said| {
                if self.tasks.items.is_empty() {
                    nothing(said, cx)
                } else {
                    div().child(said)
                }
            }))
            .child(
                div()
                    .id("task-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .children(self.tasks.tickets_said.clone())
                    .children(tickets),
            )
            .into_any_element()
    }

    /// A new issue or pull request, where the list is of GitHub.
    fn new_buttons(&self, cx: &Context<Self>) -> Option<Div> {
        let elsewhere = |item: &Item| matches!(item.kind, Kind::MergeRequest | Kind::Review);
        let offered = self.tasks.repository.is_some() && !self.tasks.items.iter().any(elsewhere);
        offered.then(|| {
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    button("new-issue", tr("New issue"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.new_item(false, window, cx)),
                    ),
                )
                .child(
                    button("new-pull", tr("New pull request"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.new_item(true, window, cx)),
                    ),
                )
        })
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
            (("task-approve", index), Act::Approve, tr("Approve")),
            (("task-merge", index), Act::Merge, tr("Merge")),
            (("task-auto", index), Act::AutoMerge, tr("Auto-merge")),
        ];
        let acting = pull.then(|| self.shown_target(index)).flatten();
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
            .children(
                matches!(item.kind, Kind::Pull | Kind::Issue)
                    .then(|| self.shown_target(index))
                    .flatten()
                    .map(|(target, directory)| {
                        button(("task-show", index), tr("Show")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.open_item(target.clone(), directory.clone(), window, cx);
                            },
                        ))
                    }),
            )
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
            .children(acting.into_iter().flat_map(|(target, directory)| {
                acts.map(|(id, how, label)| {
                    let (target, directory) = (target.clone(), directory.clone());
                    button(id, label).on_click(cx.listener(move |this, _, window, cx| {
                        this.act_on_pull(&target, how, directory.clone(), window, cx);
                    }))
                })
            }))
    }
}
