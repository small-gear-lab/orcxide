// The wording of the question follows Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/sidebar/workspace-actions/deletion/delete-worktree-dialog-copy.ts
//   src/renderer/src/components/sidebar/workspace-actions/deletion/DeleteWorktreeDirtyChangeHint.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/DeleteWorktreeLocalFilesHint.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/removal-unsaved-files.ts (commit 1cabaf6c6)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before a workspace is removed, and saying what goes with it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::*;
use orcxide_core::{Changes, ChatWithin, Loss, Removal, Roots, chats_within, delete_chat, loss};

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
        self.care.doomed.clear();
        if self.refuses_unsaved(std::slice::from_ref(&path), cx) {
            return;
        }
        // A parent is never removed without saying what becomes of its children.
        if !orcxide_core::descendants(&self.parents(), &path).is_empty() {
            self.ask_parent_removal(repository, path, how, window, cx);
            return;
        }
        // Every checkout of a task folder is looked at, and this question cannot be turned off.
        if let Some(folder) = self.task_folder(&path).cloned() {
            self.ask_task_removal(repository, path, folder, how, window, cx);
            return;
        }
        // Nothing that only the window holds goes unasked.
        let held = self.notes_under(&path) > 0
            || self.noted_files(cx).iter().any(|f| f.starts_with(&path));
        // Chats that would be deleted are always named first. A workspace of a folder takes no files with it.
        if self.prefs.confirmations.workspaces || self.prefs.chat.delete_with_workspace || held {
            self.ask_removal_of(repository, path, how, window, cx);
            return;
        }
        if self.of_folder(&repository) {
            self.remove_worktree(repository, path, how, window, cx);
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

    fn of_folder(&self, repository: &Path) -> bool {
        self.project_at(repository)
            .is_some_and(|project| project.repository.folder)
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
        let folder = self.of_folder(&repository);
        let first = if folder {
            tr("Removes it from orcxide. The folder on disk is kept.")
        } else {
            tr("Checking for changes…")
        };
        lines.insert(0, Line::Text(first.to_owned()));
        // Those that the question names, once it names them.
        let found: Rc<RefCell<Vec<ChatWithin>>> = Rc::default();
        let remove = Choice::new("remove", "Remove", true, {
            let (repository, path) = (repository, path.clone());
            let found = found.clone();
            move |this, window, cx| {
                this.care.doomed = vec![(path.clone(), found.borrow().clone())];
                let changes = this.discards;
                let how = Removal { changes, ..how };
                this.remove_worktree(repository.clone(), path.clone(), how, window, cx);
            }
        });
        let mut confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx)
            .skippable("confirmations.workspaces");
        confirmation.waiting = !folder;
        self.discards = Changes::Keep;
        self.ask_confirmation(confirmation, window, cx);
        // There is nothing of git to look at; the chats of a folder are those of the folder itself, which stays.
        if folder {
            return;
        }
        let looked_at = path.clone();
        let looking = cx.background_spawn(async move { loss(&looked_at) });
        let chats = self.chats_going_with(&path, cx);
        cx.spawn_in(window, async move |this, cx| {
            let lost = looking.await;
            let chats = chats.await;
            let _ = this.update(cx, |this, cx| {
                this.say_loss(ticket, &path, lost.as_ref().ok(), &chats, cx);
                found.replace(chats);
            });
        })
        .detach();
    }

    /// The chats that are deleted with the workspace at `path`, when the settings ask for that.
    pub(super) fn chats_going_with(&self, path: &Path, cx: &App) -> Task<Vec<ChatWithin>> {
        if !self.prefs.chat.delete_with_workspace {
            return Task::ready(Vec::new());
        }
        let roots: Vec<Roots> = self
            .distinct_history()
            .into_iter()
            .map(|(_, roots)| roots)
            .collect();
        // A worktree inside this one stays, and its chats with it. The checkout in a task folder goes with its root.
        let others: Vec<PathBuf> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|p| p.worktrees.iter().map(|w| w.path.clone()))
            .filter(|other| other != path)
            .collect();
        let path = self.start_directory(path);
        cx.background_spawn(async move { chats_within(&roots, &path, &others) })
    }

    /// Delete the chats that the question named, as the workspace they ran in is gone.
    pub(super) fn delete_doomed_chats(&mut self, removed: &Path, cx: &Context<Self>) {
        let Some(at) = self
            .care
            .doomed
            .iter()
            .position(|(path, _)| path == removed)
        else {
            return;
        };
        let (_, chats) = self.care.doomed.swap_remove(at);
        let deleting = cx.background_spawn(async move {
            chats
                .iter()
                .filter_map(|chat| {
                    let error = delete_chat(chat).err()?;
                    Some(format!("{}: {error}", chat.file.display()))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let failed = deleting.await;
            if failed.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.sidebar.report(failed.join("\n"));
                cx.notify();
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
    fn say_loss(
        &mut self,
        ticket: u64,
        path: &Path,
        found: Option<&Loss>,
        chats: &[ChatWithin],
        cx: &mut Context<Self>,
    ) {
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
        lines.extend(chat_lines(chats));
        if let Some(confirmation) = self.confirmation.as_mut().filter(|c| c.ticket == ticket) {
            confirmation.lines = lines;
            confirmation.waiting = false;
            self.discards = discards;
            cx.notify();
        }
    }

    /// Whether a removal of these is refused, and says so, because a file of one of them is not saved.
    pub(super) fn refuses_unsaved(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> bool {
        let Some(said) = paths.iter().find_map(|path| self.unsaved_refusal(path, cx)) else {
            return false;
        };
        self.sidebar.report(said);
        cx.notify();
        true
    }

    /// Why a workspace is not removed, when a file of it is not saved in this window or another. As in Orca, text that
    /// is only in an editor is never thrown away.
    pub(super) fn unsaved_refusal(&self, path: &Path, cx: &App) -> Option<String> {
        let root = self.start_directory(path);
        let unsaved = self.unsaved_anywhere(cx);
        let count = unsaved.iter().filter(|f| f.starts_with(&root)).count();
        let name = self.workspace_name(path);
        match count {
            0 => None,
            1 => Some(trf("Save or close 1 unsaved file in {} first", &[&name])),
            many => Some(trf(
                "Save or close {} unsaved files in {} first",
                &[&many.to_string(), &name],
            )),
        }
    }

    /// What the window itself holds of a workspace: its terminals and its agents, and notes that are not sent.
    pub(super) fn going_with(&self, path: &Path, cx: &App) -> Vec<Line> {
        let mut terminals = self.terminals_of(path, cx);
        // What other windows hold of it goes too.
        for other in self.other_windows(cx) {
            terminals.extend(other.workbench.read(cx).terminals_of(path, cx));
        }
        let mut lines = listed("Terminals and agents that will be closed: {}", &terminals);
        let notes = self.notes_under(&self.start_directory(path));
        if notes > 0 {
            lines.push(Line::Warning(trf(
                "Review notes that will be deleted: {}",
                &[&notes.to_string()],
            )));
        }
        let root = self.start_directory(path);
        for file in self.noted_anywhere(cx) {
            if file.starts_with(&root) {
                lines.push(Line::Warning(trf(
                    "Unsent notes on {} will be lost",
                    &[&file_name(&file)],
                )));
            }
        }
        lines
    }

    /// The names of the terminals and agents of a workspace that are in this window.
    pub(super) fn terminals_of(&self, path: &Path, cx: &App) -> Vec<String> {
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
        terminals
    }
}

/// The chats that a removal deletes, by their titles.
pub(super) fn chat_lines(chats: &[ChatWithin]) -> Vec<Line> {
    let titles: Vec<String> = chats
        .iter()
        .map(|chat| {
            if chat.title.is_empty() {
                file_name(&chat.file)
            } else {
                chat.title.clone()
            }
        })
        .collect();
    listed(
        "Chats that will be deleted and can’t be recovered: {}",
        &titles,
    )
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
            "Commits on no branch, which are kept on a new branch: {}",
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
