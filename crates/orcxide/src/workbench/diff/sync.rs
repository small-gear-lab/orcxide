// The actions of the remote and of the commit button, and which of them are offered, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/source-control/dropdown/source-control-dropdown-remote-items.ts
//   src/shared/source-control/dropdown/source-control-dropdown-commit-items.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Sync, a push with a lease, a rebase from the base and amending. What rewrites commits, or removes them from the
//! remote, is asked about first with those commits named.

use std::path::Path;

use gpui_kit::*;
use orcxide_core::{Error, Pulling, amend_plan, overwrite_plan, pull_plan, rebase_plan};

use super::Act;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};

/// What follows a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Follow {
    Push,
    Sync,
}

type Asked = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);

impl Workbench {
    /// Find out in the background what something would do, and go on with that while the same directory is shown.
    fn planned<T: Send + 'static>(
        &self,
        plan: fn(&Path) -> Result<T, Error>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let directory = self.diff.directory.clone();
        let looking = cx.background_spawn({
            let directory = directory.clone();
            async move { plan(&directory) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Something else may have been asked, or another workspace shown, in the meantime.
                if this.confirmation.is_some() || this.diff.directory != directory {
                    return;
                }
                match found {
                    Ok(found) => then(this, found, window, cx),
                    Err(error) => this.diff.problem = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask a question whose only answer, other than to cancel, does `act`.
    fn ask_act(
        &mut self,
        title: String,
        lines: Vec<Line>,
        (id, label): (&'static str, &'static str),
        act: Act,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.diff.directory.clone();
        let choice = Choice::new(id, label, true, move |this, window, cx| {
            if this.diff.directory == directory {
                this.act(act.clone(), window, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Pull, and with `sync` push after it; first asked about when it takes a rebase.
    pub(super) fn ask_pull(&self, sync: bool, window: &Window, cx: &Context<Self>) {
        let then =
            move |this: &mut Self, found: Pulling, window: &mut Window, cx: &mut Context<Self>| {
                let plain = if sync { Act::Sync } else { Act::Pull };
                match found {
                    Pulling::Freely => this.act(plain, window, cx),
                    Pulling::Rewriting(commits) => this.ask_act(
                        tr("Pull with a rebase?").to_owned(),
                        listed("Commits that will be rewritten: {}", &commits),
                        ("pull-rebase", "Pull"),
                        plain,
                        window,
                        cx,
                    ),
                }
            };
        self.planned(pull_plan, then, window, cx);
    }

    fn ask_force_push(&self, window: &Window, cx: &Context<Self>) {
        let then = |this: &mut Self,
                    plan: orcxide_core::Overwrite,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let title = trf("Force push “{}” to {}?", &[&plan.branch, &plan.upstream]);
            let mut lines = listed("Commits on the remote that will be removed: {}", &plan.lost);
            if lines.is_empty() {
                lines.push(Line::Text(tr("Nothing on the remote is lost.").to_owned()));
            }
            let choice = ("force-push-yes", "Force Push");
            this.ask_act(title, lines, choice, Act::ForcePush(plan), window, cx);
        };
        self.planned(overwrite_plan, then, window, cx);
    }

    fn ask_rebase(&self, window: &Window, cx: &Context<Self>) {
        let then = |this: &mut Self,
                    plan: orcxide_core::Rebase,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            // Without commits of its own the branch only moves forward.
            if plan.rewritten.is_empty() {
                return this.act(Act::Rebase(plan), window, cx);
            }
            let title = trf("Rebase onto {}?", &[&plan.base]);
            let mut lines = listed("Commits that will be rewritten: {}", &plan.rewritten);
            if plan.pushed > 0 {
                lines.push(Line::Warning(trf(
                    "Already on the remote, to be overwritten there by the next push: {}",
                    &[&plan.pushed.to_string()],
                )));
            }
            let choice = ("rebase-yes", "Rebase");
            this.ask_act(title, lines, choice, Act::Rebase(plan), window, cx);
        };
        self.planned(rebase_plan, then, window, cx);
    }

    pub(super) fn ask_amend(&self, window: &Window, cx: &Context<Self>) {
        let then = |this: &mut Self,
                    (last, pushed): (String, bool),
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let mut lines = listed("Commits that will be replaced: {}", &[last]);
            if pushed {
                lines.push(Line::Warning(
                    tr("It is on the remote already: pushing will then overwrite it there.")
                        .to_owned(),
                ));
            }
            let title = tr("Amend the last commit?").to_owned();
            let act = Act::Commit { amend: true };
            this.ask_act(title, lines, ("amend-yes", "Amend"), act, window, cx);
        };
        self.planned(amend_plan, then, window, cx);
    }

    /// What goes to and comes from the remote.
    pub(super) fn remote_buttons(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let source = &self.diff.source;
        let pull = div()
            .id("pull")
            .debug_selector(|| "pull".to_owned())
            .px_2()
            .border_1()
            .rounded_md()
            .child(tr("Pull"))
            .on_click(cx.listener(|this, _, window, cx| this.ask_pull(false, window, cx)));
        // As in Orca, only where there is something to move on to.
        let behind = source.apart.is_some_and(|(_, behind)| behind > 0);
        let fast_forward = behind.then(|| {
            Self::act_button("fast-forward", tr("Fast-forward"), Act::FastForward, cx)
                .into_any_element()
        });
        // Without an upstream a push makes one, which Orca says on the button.
        let push = if source.apart.is_none() && source.branch.is_some() {
            tr("Publish Branch")
        } else {
            tr("Push")
        };
        let mut buttons = vec![
            Self::act_button("fetch", tr("Fetch"), Act::Fetch, cx).into_any_element(),
            pull.into_any_element(),
        ];
        buttons.extend(fast_forward);
        buttons.push(Self::act_button("push", push, Act::Push, cx).into_any_element());
        buttons.extend(self.sync_buttons(cx));
        buttons
    }

    /// The actions that are offered only where they can do something.
    fn sync_buttons(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let source = &self.diff.source;
        let mut buttons = Vec::new();
        let mut add = |id: &'static str, label: String, asked: Asked| {
            let button = div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .border_1()
                .rounded_md()
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    asked(this, window, cx);
                }));
            buttons.push(button.into_any_element());
        };
        let staged = !source.staged.is_empty() && source.branch.is_some();
        if staged {
            add(
                "commit-push",
                tr("Commit & Push").to_owned(),
                |this, window, cx| {
                    this.act(Act::CommitThen(Follow::Push), window, cx);
                },
            );
        }
        let apart = source.apart.unwrap_or_default();
        if staged && apart.1 > 0 {
            add(
                "commit-sync",
                tr("Commit & Sync").to_owned(),
                |this, window, cx| {
                    this.act(Act::CommitThen(Follow::Sync), window, cx);
                },
            );
        }
        if apart != (0, 0) {
            add("sync", tr("Sync").to_owned(), |this, window, cx| {
                this.ask_pull(true, window, cx);
            });
            add(
                "force-push",
                tr("Force Push").to_owned(),
                |this, window, cx| {
                    this.ask_force_push(window, cx);
                },
            );
        }
        if let Some(base) = &source.base {
            add(
                "rebase-base",
                trf("Rebase from {}", &[base]),
                |this, window, cx| {
                    this.ask_rebase(window, cx);
                },
            );
        }
        buttons
    }
}
