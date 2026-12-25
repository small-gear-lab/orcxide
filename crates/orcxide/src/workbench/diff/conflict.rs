// The row of a paused operation, the card of conflicts, what a row in conflict offers and the questions follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/source-control/panel/panel-operation-row.tsx
//   src/renderer/src/components/right-sidebar/source-control/listing/conflict-status-cards.tsx
//   src/renderer/src/components/right-sidebar/source-control/listing/conflict-label.ts
//   src/renderer/src/components/right-sidebar/source-control/sync/use-conflict-abort.ts
//   src/renderer/src/components/right-sidebar/source-control/listing/use-sequencer-recovery.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Conflicts and the operation that stopped on them: solving them, going on, or giving up after what that loses was
//! named.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::{
    Abort, ChangedFile, Conflict, ConflictKind, Operation, Resolution, Scope, Source, abort,
    abort_plan, conflict_prompt, resolve,
};

use super::Act;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::file_name;

const fn kind_label(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothModified => "both modified",
        ConflictKind::BothAdded => "both added",
        ConflictKind::DeletedByUs => "deleted by us",
        ConflictKind::DeletedByThem => "deleted by them",
        ConflictKind::AddedByUs => "added by us",
        ConflictKind::AddedByThem => "added by them",
        ConflictKind::BothDeleted => "both deleted",
    }
}

/// The files of the list, with those in conflict that `git diff` does not name, as one that both sides deleted.
pub(super) fn with_conflicts(files: &mut Vec<ChangedFile>, conflicts: &[Conflict]) {
    for conflict in conflicts {
        if !files.iter().any(|file| file.path == conflict.path) {
            files.push(ChangedFile {
                path: conflict.path.clone(),
                status: 'U',
                lines: None,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
}

/// What stopped, with the branch it is about.
fn heading(source: &Source) -> String {
    let Some(paused) = &source.paused else {
        return tr("Conflicts").to_owned();
    };
    let verb = tr(match paused.operation {
        Operation::Merge => "Merging",
        Operation::Rebase => "Rebasing",
        Operation::CherryPick => "Cherry-picking",
        Operation::Revert => "Reverting",
    });
    let branch = paused.branch.as_ref().or(source.branch.as_ref());
    branch.map_or_else(|| verb.to_owned(), |branch| format!("{verb} {branch}"))
}

/// What the question about aborting says, apart from what is lost.
const fn abort_words(operation: Operation) -> [&'static str; 3] {
    match operation {
        Operation::Merge => [
            "Abort merge?",
            "This cancels the merge in progress and can discard conflict resolutions made during this merge.",
            "Abort merge",
        ],
        Operation::Rebase => [
            "Abort rebase?",
            "This cancels the rebase in progress and can discard conflict resolutions made during this rebase.",
            "Abort rebase",
        ],
        Operation::CherryPick => [
            "Abort Cherry-pick?",
            "This cancels the operation in progress and can discard conflict resolutions made during it.",
            "Abort Cherry-pick",
        ],
        Operation::Revert => [
            "Abort Revert?",
            "This cancels the operation in progress and can discard conflict resolutions made during it.",
            "Abort Revert",
        ],
    }
}

impl Workbench {
    /// The conflict of this path, when the uncommitted changes are shown.
    pub(super) fn conflict_of(&self, path: &str) -> Option<&Conflict> {
        let conflicts = &self.diff.source.conflicts;
        conflicts
            .iter()
            .find(|c| c.path == path)
            .filter(|_| self.diff.scope == Scope::Uncommitted)
    }

    /// The editors show what is on disk now, and those whose file is gone are closed.
    pub(super) fn follow_changes(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed: Vec<_> = self
            .files
            .iter()
            .filter(|file| paths.contains(&file.path))
            .map(|file| (file.id, file.path.symlink_metadata().is_ok()))
            .collect();
        for (id, there) in changed {
            if there {
                self.reload_file(id, window, cx);
            } else {
                self.drop_files(|file| file.id == id, cx);
            }
        }
        self.focus_active(window, cx);
    }

    /// The warnings about editors whose unsaved changes go with these files.
    pub(super) fn unsaved_among(&self, paths: &[PathBuf], cx: &App) -> Vec<Line> {
        let unsaved = self.unsaved_anywhere(cx).into_iter();
        unsaved
            .filter(|file| paths.contains(file))
            .map(|file| {
                Line::Warning(trf(
                    "Unsaved changes of {} will be lost",
                    &[&file_name(&file)],
                ))
            })
            .collect()
    }

    /// Solve a conflict as the button says; deleting a file that is there is asked about first.
    pub(in crate::workbench) fn solve(
        &mut self,
        conflict: &Conflict,
        resolution: Resolution,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let act = Act::Resolve {
            path: conflict.path.clone(),
            resolution,
        };
        if resolution != Resolution::KeepDeletion || !conflict.there {
            self.act(act, window, cx);
            return;
        }
        let directory = self.diff.directory.clone();
        let top = self.diff.top.clone();
        let lost = vec![top.join(&conflict.path)];
        let mut lines = listed(
            "Files that will be deleted: {}",
            std::slice::from_ref(&conflict.path),
        );
        lines.extend(self.unsaved_among(&lost, cx));
        lines.push(Line::Text(tr("This cannot be undone.").to_owned()));
        let path = conflict.path.clone();
        let choice = Choice::new("keep-deletion", "Keep deletion", true, {
            move |this, window, cx| {
                if this.diff.directory == directory {
                    this.delete_conflicted(path.clone(), lost.clone(), window, cx);
                }
            }
        });
        let title = trf(
            "Keep deletion of “{}”?",
            &[&file_name(Path::new(&conflict.path))],
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_conflicted(
        &self,
        path: String,
        lost: Vec<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let directory = self.diff.directory.clone();
        let deleting = cx
            .background_spawn(async move { resolve(&directory, &path, Resolution::KeepDeletion) });
        cx.spawn_in(window, async move |this, cx| {
            let done = deleting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.diff.problem = done.as_ref().err().map(|e| e.to_string().into());
                if done.is_ok() {
                    this.follow_changes(&lost, window, cx);
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Find what aborting would lose, and ask with that named.
    pub(in crate::workbench) fn ask_abort(&self, window: &Window, cx: &Context<Self>) {
        let directory = self.diff.directory.clone();
        let looking = cx.background_spawn({
            let directory = directory.clone();
            async move { abort_plan(&directory) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Something else may have been asked, or another workspace shown, in the meantime.
                if this.confirmation.is_some() || this.diff.directory != directory {
                    return;
                }
                match found {
                    Ok(plan) => this.confirm_abort(plan, window, cx),
                    Err(error) => {
                        this.diff.problem = Some(error.to_string().into());
                        this.read_changes(window, cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn confirm_abort(&mut self, plan: Abort, window: &mut Window, cx: &mut Context<Self>) {
        let [title, said, label] = abort_words(plan.operation);
        let mut lines = vec![Line::Text(tr(said).to_owned())];
        lines.extend(listed(
            "Uncommitted changes that will be lost: {}",
            &plan.files,
        ));
        lines.extend(listed(
            "Commits made during it that the branch will lose: {}",
            &plan.commits,
        ));
        let paths: Vec<PathBuf> = plan.files.iter().map(|path| plan.top.join(path)).collect();
        lines.extend(self.unsaved_among(&paths, cx));
        lines.push(Line::Text(tr("This cannot be undone.").to_owned()));
        let directory = self.diff.directory.clone();
        let choice = Choice::new("abort", label, true, move |this, window, cx| {
            if this.diff.directory == directory {
                Self::abort_operation(plan.clone(), paths.clone(), window, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(tr(title).to_owned(), lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn abort_operation(plan: Abort, paths: Vec<PathBuf>, window: &Window, cx: &Context<Self>) {
        let aborting = cx.background_spawn(async move { abort(&plan) });
        cx.spawn_in(window, async move |this, cx| {
            let done = aborting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.diff.problem = done.as_ref().err().map(|e| e.to_string().into());
                if done.is_ok() {
                    this.follow_changes(&paths, window, cx);
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Start an agent in the workspace with the request to resolve what is in conflict.
    pub(super) fn resolve_with(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut launch) = self.launches().into_iter().find(|l| l.name == name) else {
            return;
        };
        let source = &self.diff.source;
        let operation = source.paused.as_ref().map(|p| p.operation);
        launch.prompt = Some(conflict_prompt(
            operation,
            &source.conflicts,
            &self.diff.top,
        ));
        launch.directory = Some(self.diff.directory.clone());
        self.overlay = None;
        self.start_agent(launch, window, cx);
    }

    /// The button that offers the agents for "Resolve with AI"; none when there is no agent.
    fn resolve_button(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let names: Vec<String> = self.launches().into_iter().map(|l| l.name).collect();
        let workbench = cx.weak_entity();
        (!names.is_empty()).then(|| {
            Button::new("resolve-with-ai")
                .primary()
                .small()
                .icon(IconName::Sparkles)
                .label(tr("Resolve with AI"))
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    names.iter().fold(menu, |menu, name| {
                        let (workbench, name) = (workbench.clone(), name.clone());
                        menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, window, cx| {
                                let _ = workbench.update(cx, |this, cx| {
                                    this.resolve_with(&name, window, cx);
                                });
                            },
                        ))
                    })
                })
        })
    }

    fn review_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let first = self.diff.source.conflicts.first().map(|c| c.path.clone());
        Button::new("review-conflicts")
            .outline()
            .small()
            .label(tr("Review conflicts"))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(path) = first.clone() {
                    this.open_conflict(path, window, cx);
                }
            }))
    }

    /// The markers are resolved in the file; where there is none, the diff says what happened.
    pub(super) fn open_conflict(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.diff.top.join(&path);
        if file.is_file() {
            self.view_file(&file, window, cx);
        } else {
            self.show_file(path, window, cx);
        }
    }

    /// What stopped, and how to go on or give up; or else the card of conflicts that nothing is paused on.
    pub(super) fn conflict_rows(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let source = &self.diff.source;
        let count = source.conflicts.len();
        if source.paused.is_none() && count == 0 {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let heading = heading(source);
        let unresolved = (count > 0).then(|| trf("{} unresolved", &[&count.to_string()]));
        let hint = (source.paused.is_none()).then(|| {
            tr("Resolved files move back to normal changes after they leave the live conflict state.")
        });
        let operation = source.paused.as_ref().map(|p| p.operation);
        let proceed = operation.filter(|_| count == 0).map(|operation| {
            Button::new("continue-operation")
                .primary()
                .small()
                .label(tr("Continue"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Act::Proceed(operation), window, cx);
                }))
        });
        let abort = operation.map(|operation| {
            let [_, _, label] = abort_words(operation);
            Button::new("abort-operation")
                .danger()
                .outline()
                .small()
                .label(tr(label))
                .on_click(cx.listener(|this, _, window, cx| this.ask_abort(window, cx)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(cx.theme().warning)
                .rounded_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size_3p5()
                                .text_color(cx.theme().warning),
                        )
                        .child(div().font_weight(FontWeight::MEDIUM).child(heading)),
                )
                .children(unresolved.map(|text| div().text_xs().child(text)))
                .children(hint.map(|text| div().text_xs().text_color(muted).child(text)))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children((count > 0).then(|| self.resolve_button(cx)).flatten())
                        .children((count > 0).then(|| self.review_button(cx)))
                        .children(proceed)
                        .children(abort),
                )
                .into_any_element(),
        )
    }

    /// The buttons of a row in conflict, one for each way it can be solved.
    pub(super) fn resolution_buttons(
        index: usize,
        conflict: &Conflict,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let button = |resolution: Resolution| {
            let (id, icon, label) = match resolution {
                Resolution::MarkResolved => ("mark-resolved", IconName::Check, "Mark as resolved"),
                Resolution::KeepFile => ("keep-file", IconName::FileCheck, "Keep file"),
                Resolution::KeepDeletion => ("keep-deletion", IconName::FileX, "Keep deletion"),
            };
            let conflict = conflict.clone();
            div()
                .id((id, index))
                .debug_selector(move || format!("{id}-{index}"))
                .flex_none()
                .size_5()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .child(Icon::new(icon).size_3p5())
                .tooltip(move |window, cx| Tooltip::new(tr(label)).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.solve(&conflict, resolution, window, cx);
                }))
                .into_any_element()
        };
        conflict.resolutions().iter().copied().map(button).collect()
    }

    /// The kind of the conflict, as its row says it.
    pub(super) fn conflict_label(conflict: &Conflict, cx: &App) -> Div {
        div()
            .text_xs()
            .text_color(cx.theme().danger)
            .child(tr(kind_label(conflict.kind)))
    }
}
