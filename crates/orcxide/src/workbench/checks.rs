// The Checks panel of the right sidebar, how it is laid out, what it does and what it says follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/checks-panel/
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pull request of the branch of the workspace: its checks, the conversations on it, and making one.

mod actions;
mod ai;
mod comments;
mod form;
mod intent;
mod merge_request;
mod stacks;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::*;

use super::Workbench;
use super::side::Side;
use super::write::{Field, Form, Prepared};
use crate::github::branch::{self, Details, Pull, State};
use crate::github::hosted::{self, Provider};
use crate::github::item::clean;
use crate::github::write::Write;
use crate::i18n::tr;

/// How often the pull request is asked about while the panel is shown.
const AGAIN: Duration = Duration::from_secs(30);

/// A check that is opened.
pub(super) struct Opened {
    state: State,
    /// Nothing while it is being read.
    read: Option<Result<Details, SharedString>>,
}

#[derive(Default)]
pub(super) struct Checks {
    pub(super) directory: PathBuf,
    /// The forge of the repository, as it was found when the panel was last read.
    provider: Provider,
    /// Nothing until it was first read; no pull request when the branch has none.
    pull: Option<Result<Option<Pull>, SharedString>>,
    /// The checks that are opened, by their jobs.
    opened: HashMap<u64, Opened>,
    /// The comment whose words are being changed.
    editing: Option<u64>,
    /// The resolved conversations that are opened.
    unfolded: HashSet<String>,
    /// How the comments are listed.
    comments: comments::Shown,
    /// The conversation that is being answered.
    replying: Option<String>,
    /// The pull request that is being written.
    form: Option<Form>,
    /// Changes are being committed, or a pull request described, on the way to making it.
    preparing: Option<PathBuf>,
    /// The title is being changed.
    renaming: bool,
    /// The number or address of a pull request to link is being typed.
    linking: bool,
    /// Tells the last question about it from those before.
    asked: u64,
    /// Asks again for as long as this is of the same directory.
    again: Option<Task<()>>,
    /// The conversations and comments that are to be sent to an agent together.
    queued: std::collections::BTreeSet<ai::Queued>,
    /// The logs of the broken checks are being read for an agent.
    fixing: bool,
    /// The stack whose map is unfolded.
    stack_open: Option<u64>,
    /// The open pull request of the base of the one that is written, by that base.
    parent: Option<(String, u64)>,
    /// Watches the field of the base, and the question about it that waits to be asked.
    base_watch: Option<Subscription>,
    parent_lookup: Option<Task<()>>,
}

impl Workbench {
    /// Show the pull request of the workspace's branch; no, when there is no directory to ask at.
    pub(super) fn open_checks(&mut self, window: &Window, cx: &Context<Self>) -> bool {
        let directory = self
            .workspace()
            .path
            .clone()
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(directory) = directory else {
            return false;
        };
        if self.checks.directory != directory {
            self.checks = Checks {
                directory,
                ..Checks::default()
            };
        }
        self.read_checks(window, cx);
        if self.checks.again.is_none() {
            self.checks.again = Some(Self::keep_checking(window, cx));
        }
        true
    }

    /// Ends when the window is gone, or when the panel is of another directory and the task is dropped.
    fn keep_checking(window: &Window, cx: &Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            // The turns since it was last asked: a slower cadence lets some pass, and none is asked with "Manual".
            let mut passed = 0;
            loop {
                cx.background_executor().timer(AGAIN).await;
                passed += 1;
                let asked = this.update_in(cx, |this, window, cx| {
                    let factor = this.prefs.source_control.pr_auto_refresh.factor();
                    let due = factor.is_some_and(|factor| passed >= factor);
                    if due && window.is_window_active() && this.side == Some(Side::Checks) {
                        passed = 0;
                        this.read_checks(window, cx);
                    }
                });
                if asked.is_err() {
                    break;
                }
            }
        })
    }

    pub(super) fn read_checks(&mut self, window: &Window, cx: &Context<Self>) {
        self.checks.asked = self.next_id();
        let asked = self.checks.asked;
        let gh = self.gh_at(self.checks.directory.clone());
        let glab = self.glab_at(self.checks.directory.clone());
        let vars = self.forge_vars.clone();
        let linked = self.linked_pull();
        let linked_merge_request = self.linked_merge_request();
        let reading = cx.background_spawn(async move {
            match hosted::place(&glab, &vars) {
                Some(place) => {
                    let read = hosted::read(&place, linked_merge_request.as_deref());
                    (place.provider, read)
                }
                None => (Provider::GitHub, branch::read(&gh, linked.as_deref())),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (provider, read) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.checks.asked != asked {
                    return;
                }
                this.checks.provider = provider;
                this.show_pull(read.map_err(SharedString::from), window, cx);
            });
        })
        .detach();
    }

    fn show_pull(
        &mut self,
        read: Result<Option<Pull>, SharedString>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let found = read.as_ref().ok().and_then(Option::as_ref);
        let state_of = |job: u64| {
            let mut checks = found.into_iter().flat_map(|pull| &pull.checks);
            checks
                .find(|check| check.job == Some(job))
                .map(|check| check.state)
        };
        // What was read of a check that has moved on is read anew.
        let moved: Vec<u64> = self
            .checks
            .opened
            .iter()
            .filter(|(job, opened)| state_of(**job) != Some(opened.state))
            .map(|(job, _)| *job)
            .collect();
        let again: Vec<(u64, State)> = moved
            .iter()
            .filter_map(|job| Some((*job, state_of(*job)?)))
            .collect();
        for job in moved {
            self.checks.opened.remove(&job);
        }
        if let Ok(pull) = &read {
            self.follow_review_base(pull.as_ref(), window, cx);
        }
        self.checks.pull = Some(read);
        for (job, state) in again {
            self.read_check(job, state, window, cx);
        }
        cx.notify();
    }

    /// Compare the branch with the base of its open pull request from now on, as Orca does, and read the changes
    /// anew when that is another one.
    fn follow_review_base(&self, pull: Option<&Pull>, window: &Window, cx: &Context<Self>) {
        let base = pull
            .filter(|pull| pull.state == "OPEN" && !pull.base.is_empty())
            .map(|pull| pull.base.clone());
        let directory = self.checks.directory.clone();
        let keeping = cx.background_spawn(async move {
            orcxide_core::set_review_base(&directory, base.as_deref())
        });
        cx.spawn_in(window, async move |this, cx| {
            if matches!(keeping.await, Ok(true)) {
                let _ = this.update_in(cx, |this, window, cx| this.read_changes(window, cx));
            }
        })
        .detach();
    }

    /// The commit of the pull request `target` that the panel shows.
    pub(super) fn panel_head(&self, target: &crate::github::item::Target) -> Option<String> {
        let pull = self.shown_pull().filter(|pull| pull.target == *target)?;
        Some(pull.head_commit.clone()).filter(|head| !head.is_empty())
    }

    #[cfg(test)]
    pub(super) fn panel_target(&self) -> Option<crate::github::item::Target> {
        self.shown_pull().map(|pull| pull.target.clone())
    }

    pub(super) fn shown_pull(&self) -> Option<&Pull> {
        self.checks.pull.as_ref()?.as_ref().ok()?.as_ref()
    }

    /// Open a check, or close it again.
    fn toggle_check(&mut self, job: u64, state: State, window: &Window, cx: &mut Context<Self>) {
        if self.checks.opened.remove(&job).is_none() {
            self.read_check(job, state, window, cx);
        }
        cx.notify();
    }

    fn read_check(&mut self, job: u64, state: State, window: &Window, cx: &Context<Self>) {
        let Some(target) = self.shown_pull().map(|pull| pull.target.clone()) else {
            return;
        };
        let opened = Opened { state, read: None };
        self.checks.opened.insert(job, opened);
        let directory = self.checks.directory.clone();
        let gh = self.gh_at(directory.clone());
        let glab = self.glab_at(directory.clone());
        let vars = self.forge_vars.clone();
        let reading = cx.background_spawn(async move {
            hosted::place(&glab, &vars).map_or_else(
                || branch::details(&gh, &target, job),
                |place| hosted::details(&place, job),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.checks.directory != directory {
                    return;
                }
                if let Some(opened) = this.checks.opened.get_mut(&job) {
                    opened.read = Some(read.map_err(SharedString::from));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Send a write that was made in the panel, asked about where it has to be.
    pub(super) fn ask_checks_write(
        &mut self,
        write: Write,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_write(write, self.checks.directory.clone(), window, cx);
    }

    /// Ask about resolving a conversation, or opening it again.
    fn ask_resolve(
        &mut self,
        thread: String,
        resolve: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pull) = self.shown_pull() else {
            return;
        };
        let (target, provider) = (pull.target.clone(), pull.provider);
        let write = Write::ResolveThread {
            target,
            thread,
            resolve,
        };
        if provider == Provider::GitLab {
            // Sent at once, as in Orca.
            self.resolve_sent(vec![write], self.checks.directory.clone(), window, cx);
        } else {
            self.ask_write(write, self.checks.directory.clone(), window, cx);
        }
    }

    /// Show the field that answers a conversation.
    fn answer(&mut self, thread: String, root: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.shown_pull().map(|pull| pull.target.clone()) else {
            return;
        };
        let field = self.text_field(Field::Reply(target, root), window, cx);
        field.update(cx, |input, cx| input.focus(window, cx));
        self.checks.replying = Some(thread);
        cx.notify();
    }

    /// Ask about the answer to the thread of `root`, or about a comment on the pull request.
    fn ask_said(&mut self, root: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.shown_pull().map(|pull| pull.target.clone()) else {
            return;
        };
        let key = root.map_or_else(
            || Field::Comment(target.clone()),
            |root| Field::Reply(target.clone(), root),
        );
        let body = self.written(&key, cx);
        if body.trim().is_empty() {
            self.tell(tr("Write a comment first"), cx);
            return;
        }
        let write = match root {
            Some(thread) => Write::Reply {
                target,
                thread,
                body,
            },
            None => Write::Comment { target, body },
        };
        self.ask_write(write, self.checks.directory.clone(), window, cx);
    }

    /// Read anew what was written to from here; whether it was the new pull request of the panel.
    pub(super) fn checks_sent(
        &mut self,
        write: &Write,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        let new = matches!(write, Write::NewPull { repository, head, .. }
        if self.checks.form.as_ref().is_some_and(|form| {
            let pull = form.pull.as_ref();
            &form.repository == repository && pull.is_some_and(|pull| &pull.head == head)
        }));
        let target = match write {
            Write::Comment { target, .. }
            | Write::Reply { target, .. }
            | Write::EditComment { target, .. }
            | Write::DeleteComment { target, .. }
            | Write::ResolveThread { target, .. }
            | Write::Close { target, .. }
            | Write::Reopen { target }
            | Write::Ready { target, .. }
            | Write::Merge { target, .. }
            | Write::AutoMerge { target, .. }
            | Write::Rerun { target, .. }
            | Write::Edit { target, .. } => Some(target),
            _ => None,
        };
        let here = target.is_some() && target == self.shown_pull().map(|pull| &pull.target);
        if new {
            self.checks.form = None;
        }
        if matches!(write, Write::Edit { .. }) && here {
            self.checks.renaming = false;
        }
        if matches!(write, Write::EditComment { .. }) && here {
            self.checks.editing = None;
        }
        if matches!(write, Write::Reply { .. }) && here {
            self.checks.replying = None;
        }
        if new || here {
            self.read_checks(window, cx);
        }
        new
    }

    /// What a new pull request of the branch starts with, and whether the checkout has changes that are not
    /// committed.
    fn read_new_pull(&self, cx: &Context<Self>) -> Task<Result<(Prepared, bool), String>> {
        let directory = self.checks.directory.clone();
        let gh = self.gh_at(directory.clone());
        let glab = self.glab_at(directory.clone());
        let vars = self.forge_vars.clone();
        let wanted = self.review_defaults(Some(&directory));
        cx.background_spawn(async move {
            let prepared = hosted::place(&glab, &vars).map_or_else(
                || super::write::prepare(&gh, true, &wanted, None),
                |place| super::write::prepare_at(&place, &wanted),
            )?;
            Ok((prepared, intent::uncommitted(&directory)))
        })
    }

    /// Go on to write a pull request of the branch. Changes that are not committed are committed first.
    fn start_pull(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.checks.preparing.as_ref() == Some(&self.checks.directory) {
            return;
        }
        let directory = self.checks.directory.clone();
        self.tell(tr("Asking…"), cx);
        let asking = self.read_new_pull(cx);
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.checks.directory != directory {
                    return;
                }
                match found {
                    Ok((prepared, true)) => this.commit_then_create(&prepared, window, cx),
                    Ok((prepared, false)) => {
                        this.review.said = None;
                        let form = this.fill_form(prepared, window, cx);
                        this.watch_base(&form, window, cx);
                        this.checks.form = Some(form);
                        cx.notify();
                    }
                    Err(error) => this.tell(clean(&error), cx),
                }
            });
        })
        .detach();
    }
}
