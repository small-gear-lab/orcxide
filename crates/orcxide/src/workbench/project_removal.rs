// The question before a project is removed, and that its terminals are closed with it, follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/sidebar/workspace-actions/deletion/RemoveFolderDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Taking a project off the list: what goes with it is named first, and its terminals are closed with it. Nothing on
//! disk changes.

use std::path::{Path, PathBuf};

use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::project_settings::set;
use super::removal::file_name;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// What a removal of a project would close or lose.
pub(super) struct Lost {
    /// The names of its terminals and agents, in every window.
    pub(super) terminals: Vec<String>,
    /// Its files with changes that are not on disk.
    pub(super) unsaved: Vec<PathBuf>,
    /// Videos with notes that were not sent.
    pub(super) noted: Vec<PathBuf>,
    /// Tells each of them apart from one that was opened since: titles change while programs run.
    pub(super) marks: Vec<String>,
}

impl Workbench {
    /// Ask before a project leaves the list, naming what is closed and forgotten with it.
    pub(super) fn ask_to_remove_project(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .sidebar
            .projects
            .iter()
            .find(|p| p.repository.path == repository)
        else {
            return;
        };
        let name = project.repository.name.clone();
        let linked = project.worktrees.len().saturating_sub(1);
        let forgotten = set(&project.repository.settings);
        let paths: Vec<PathBuf> = project.worktrees.iter().map(|w| w.path.clone()).collect();
        let lost = self.lost_with(&paths, cx);

        let mut lines = vec![
            Line::Text(repository.display().to_string()),
            Line::Text(trf(
                "This only removes {} from orcxide. It is still on your disk.",
                &[&name],
            )),
        ];
        if linked > 0 {
            lines.push(Line::Warning(trf(
                "Other workspaces removed from orcxide with it: {}",
                &[&linked.to_string()],
            )));
        }
        lines.extend(listed(
            "Terminals and agents that will be closed: {}",
            &lost.terminals,
        ));
        for file in &lost.unsaved {
            lines.push(Line::Warning(trf(
                "Unsaved changes of {} will be lost",
                &[&file_name(file)],
            )));
        }
        for file in &lost.noted {
            lines.push(Line::Warning(trf(
                "Unsent notes on {} will be lost",
                &[&file_name(file)],
            )));
        }
        if !forgotten.is_empty() {
            lines.push(Line::Warning(
                tr("These settings of the project are forgotten:").to_owned(),
            ));
            lines.extend(forgotten.into_iter().map(Line::Item));
        }
        let named = lost.marks;
        let remove = Choice::new(
            "confirm-remove-project",
            "Remove",
            true,
            move |this, window, cx| {
                // Only what the question named is closed: with more since, it is asked again.
                let now = this.lost_with(&paths, cx).marks;
                if now.iter().any(|mark| !named.contains(mark)) {
                    this.ask_to_remove_project(repository.clone(), window, cx);
                    return;
                }
                this.remove_project(repository.clone(), paths.clone(), window, cx);
            },
        );
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[&name]);
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    pub(super) fn lost_with(&self, paths: &[PathBuf], cx: &App) -> Lost {
        let mut lost = Lost {
            terminals: Vec::new(),
            unsaved: Vec::new(),
            noted: Vec::new(),
            marks: Vec::new(),
        };
        self.add_lost(paths, &mut lost, cx);
        for other in self.other_windows(cx) {
            other.workbench.read(cx).add_lost(paths, &mut lost, cx);
        }
        lost
    }

    /// What this window holds of the workspaces of `paths`.
    fn add_lost(&self, paths: &[PathBuf], lost: &mut Lost, cx: &App) {
        for path in paths {
            lost.terminals.extend(self.terminals_of(path, cx));
            for workspace in &self.workspaces {
                if workspace.path.as_deref() != Some(path) {
                    continue;
                }
                let panes = workspace.tabs.iter().flat_map(|tab| tab.layout.panes());
                lost.marks
                    .extend(panes.map(|pane| format!("pane {} {pane}", self.window_number())));
                lost.marks.extend(
                    workspace
                        .asleep
                        .iter()
                        .map(|asleep| format!("asleep {} {}", path.display(), asleep.session)),
                );
            }
        }
        for file in &self.files {
            if file.unsaved(cx) && file.workspace.as_ref().is_some_and(|w| paths.contains(w)) {
                lost.unsaved.push(file.path.clone());
                lost.marks.push(format!("file {}", file.path.display()));
            }
            if file.has_notes(cx) && file.workspace.as_ref().is_some_and(|w| paths.contains(w)) {
                lost.noted.push(file.path.clone());
                lost.marks.push(format!("notes {}", file.path.display()));
            }
        }
    }

    /// Forget the project, and then close what was open of it in every window.
    pub(super) fn remove_project(
        &mut self,
        repository: PathBuf,
        paths: Vec<PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let change = Change::Forget(repository);
        self.change(change, window, cx, move |this, result, window, cx| {
            if result.is_err() {
                return;
            }
            for other in this.other_windows(cx) {
                let paths = paths.clone();
                cx.defer(move |cx| {
                    let _ = other.window.update(cx, |_, window, cx| {
                        other.workbench.update(cx, |this, cx| {
                            this.close_project_views(&paths, window, cx);
                        });
                    });
                });
            }
            this.close_project_views(&paths, window, cx);
        });
    }

    /// Close the files and terminals this window has of the workspaces of `paths`.
    fn close_project_views(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of = |workspace: Option<&Path>| workspace.is_some_and(|w| paths.iter().any(|p| p == w));
        self.drop_files(|file| of(file.workspace.as_deref()), cx);
        for path in paths {
            self.drop_workspace(path, window, cx);
        }
    }
}
