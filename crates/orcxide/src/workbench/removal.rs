// The wording of the question follows Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/sidebar/workspace-actions/deletion/delete-worktree-dialog-copy.ts
//   src/renderer/src/components/sidebar/workspace-actions/deletion/DeleteWorktreeDirtyChangeHint.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/DeleteWorktreeLocalFilesHint.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before a workspace is removed, and saying what goes with it.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_core::{Changes, Loss, Removal, loss};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::details::name_of;
use crate::i18n::{tr, trf};

impl Workbench {
    /// Ask before a workspace is removed. `how.force` and `how.skip_archive` are kept for the removal.
    pub(super) fn ask_removal(
        &mut self,
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Nothing that only the window holds goes unasked.
        let unsaved = self.unsaved_files(cx);
        let held = self.notes_under(&path) > 0 || unsaved.iter().any(|f| f.starts_with(&path));
        if self.prefs.confirmations.workspaces || held {
            self.ask_removal_of(repository, path, how, window, cx);
            return;
        }
        let looked_at = path.clone();
        let looking = cx.background_spawn(async move { loss(&looked_at) });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Work that is not committed is never thrown away without the question.
                let clean = found.is_ok_and(|l| l.changed.is_empty() && l.untracked.is_empty());
                if clean {
                    let changes = Changes::Keep;
                    let how = Removal { changes, ..how };
                    this.remove_worktree(repository, path, how, window, cx);
                } else {
                    this.ask_removal_of(repository, path, how, window, cx);
                }
            });
        })
        .detach();
    }

    fn ask_removal_of(
        &mut self,
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[&self.workspace_name(&path)]);
        let mut lines = self.going_with(&path, cx);
        lines.insert(0, Line::Text(tr("Checking for changes…").to_owned()));
        let remove = Choice::new("remove", "Remove", true, {
            let (repository, path) = (repository, path.clone());
            move |this, window, cx| {
                let changes = this.discards;
                let how = Removal { changes, ..how };
                this.remove_worktree(repository.clone(), path.clone(), how, window, cx);
            }
        });
        let mut confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx)
            .skippable("confirmations.workspaces");
        confirmation.waiting = true;
        self.discards = Changes::Keep;
        self.ask_confirmation(confirmation, window, cx);
        let looked_at = path.clone();
        let looking = cx.background_spawn(async move { loss(&looked_at) });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update(cx, |this, cx| {
                this.say_loss(ticket, &path, found.as_ref().ok(), cx);
            });
        })
        .detach();
    }

    /// The name the list gives a workspace.
    pub(super) fn workspace_name(&self, path: &Path) -> String {
        self.sidebar
            .projects
            .iter()
            .find_map(|project| {
                let found = project.worktrees.iter().find(|w| w.path == path)?;
                Some(name_of(project, found))
            })
            .unwrap_or_else(|| file_name(path))
    }

    /// Put what git found in the question, when it is still the one that asked for it.
    fn say_loss(&mut self, ticket: u64, path: &Path, found: Option<&Loss>, cx: &mut Context<Self>) {
        // Only changes that the question names are thrown away.
        let discards = match found {
            Some(loss) if !loss.changed.is_empty() || !loss.untracked.is_empty() => {
                Changes::Discard
            }
            _ => Changes::Keep,
        };
        let mut lines = vec![
            Line::Text(path.display().to_string()),
            Line::Text(
                tr("Deletes this workspace from disk. Merged branches are deleted too.").to_owned(),
            ),
        ];
        lines.extend(found_lines(found));
        lines.extend(self.going_with(path, cx));
        if let Some(confirmation) = self.confirmation.as_mut().filter(|c| c.ticket == ticket) {
            confirmation.lines = lines;
            confirmation.waiting = false;
            self.discards = discards;
            cx.notify();
        }
    }

    /// What the window itself holds of a workspace: its terminals, its agents and a file that is not saved.
    pub(super) fn going_with(&self, path: &Path, cx: &App) -> Vec<Line> {
        let mut terminals = Vec::new();
        for workspace in &self.workspaces {
            if workspace.path.as_deref() != Some(path) {
                continue;
            }
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let title = self.tab_title(tab, index, cx);
                let title = if tab.agent.is_some() {
                    trf("{} (agent)", &[&title])
                } else {
                    title
                };
                // Each pane of a split tab is a terminal of its own.
                terminals.extend(tab.layout.panes().iter().map(|_| title.clone()));
            }
            terminals.extend(
                workspace
                    .asleep
                    .iter()
                    .map(|asleep| trf("{} (agent)", &[&asleep.name])),
            );
        }
        let mut lines = listed("Terminals and agents that will be closed: {}", &terminals);
        let notes = self.notes_under(path);
        if notes > 0 {
            lines.push(Line::Warning(trf(
                "Review notes that will be deleted: {}",
                &[&notes.to_string()],
            )));
        }
        for file in self.unsaved_files(cx) {
            if file.starts_with(path) {
                lines.push(Line::Warning(trf(
                    "Unsaved changes of {} will be lost",
                    &[&file_name(&file)],
                )));
            }
        }
        lines
    }
}

/// The lines for what git found would be lost with a workspace; absent when it could not say.
pub(super) fn found_lines(found: Option<&Loss>) -> Vec<Line> {
    let Some(loss) = found else {
        return vec![Line::Warning(tr("Changes could not be checked").to_owned())];
    };
    if *loss == Loss::default() {
        return vec![Line::Text(
            tr("No uncommitted, untracked or ignored files").to_owned(),
        )];
    }
    let mut lines = listed("Uncommitted changes that will be lost: {}", &loss.changed);
    lines.extend(listed(
        "Untracked files that will be lost: {}",
        &loss.untracked,
    ));
    lines.extend(listed(
        "Ignored files that will be deleted: {}",
        &loss.ignored,
    ));
    if loss.commits > 0 {
        lines.push(Line::Warning(trf(
            "Commits on no branch that will be lost: {}",
            &[&loss.commits.to_string()],
        )));
    }
    lines
}

/// The last part of a path, or all of it when it has none.
pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
