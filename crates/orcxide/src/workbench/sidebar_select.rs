// Picking several workspaces, what their menu offers and its words follow Orca (https://github.com/stablyai/orca),
// commit 2d3012bf3b93:
//   src/renderer/src/lib/list-interaction/list-multi-selection.ts
//   src/renderer/src/components/sidebar/worktree-list/navigation/use-selection.ts
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuPopup.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/workspace-batch-action-labels.ts
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeBatchWindowMenuItems.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/delete-worktree-dialog-copy.ts
//   src/renderer/src/components/sidebar/workspace-actions/deletion/workspace-delete-lineage.ts (commit 544803b9c3fb)
//   src/renderer/src/components/sidebar/workspace-actions/deletion/DeleteWorktreeKeepChildren.tsx (commit 544803b9c3fb)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Several workspaces at once, picked with Ctrl or Shift: putting them to sleep, removing them, setting their status
//! and moving them to another window.

use crate::config::{BoardConfig, status_name};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Changes, ChatWithin, Loss, Removal, Status, whole_loss};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::removal::{chat_lines, found_lines};
use super::windows::{Destination, Moved};
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// A worktree that is to be removed: its repository, its path and the name the list gives it.
#[derive(Clone)]
pub(super) struct Picked {
    repository: PathBuf,
    pub(super) path: PathBuf,
    name: String,
}

/// What was agreed to be removed, with the chats that the question named for each.
#[derive(Default)]
pub(super) struct Agreed {
    pub(super) removals: Vec<(PathBuf, PathBuf, Changes)>,
    pub(super) chats: Vec<(PathBuf, Vec<ChatWithin>)>,
    /// The terminals, agents and unsaved files the question named.
    pub(super) marks: Vec<String>,
}

/// "{}" of `many`, or `one` of a single one.
fn counted(one: &'static str, many: &'static str, count: usize) -> String {
    trf(if count == 1 { one } else { many }, &[&count.to_string()])
}

/// An entry whose label is made as the menu opens.
fn item(
    workbench: &WeakEntity<Workbench>,
    label: String,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        // The window may be gone by then.
        let _ = workbench.update(cx, |this, cx| run(this, window, cx));
    })
}

impl Workbench {
    /// A click on the row of a workspace: with Ctrl it is picked or let go, with Shift all from the last one to it
    /// are picked, and otherwise the workspace is shown.
    pub(super) fn click_workspace(
        &mut self,
        path: &Path,
        held: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if held.secondary(cx) {
            if !self.sidebar.selected.remove(path) {
                self.sidebar.selected.insert(path.to_owned());
            }
            self.sidebar.anchor = Some(path.to_owned());
        } else if held.shift {
            let shown = self.listed_workspaces(cx);
            let at = |wanted: &Path| shown.iter().position(|p| p == wanted);
            let from = self.sidebar.anchor.as_deref().and_then(at);
            if let (Some(from), Some(to)) = (from, at(path)) {
                let range = from.min(to)..=from.max(to);
                self.sidebar.selected = shown[range].iter().cloned().collect();
            } else {
                self.sidebar.selected = [path.to_owned()].into();
                self.sidebar.anchor = Some(path.to_owned());
            }
        } else {
            self.sidebar.selected = [path.to_owned()].into();
            self.sidebar.anchor = Some(path.to_owned());
            self.show_workspace(Some(path.to_owned()), window, cx);
        }
        cx.notify();
    }

    /// Let go of the picked rows.
    /// A press anywhere else lets go of the picked rows, but not on the board, whose cards are picked too.
    pub(super) fn pressed_outside_sidebar(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(super::Overlay::Board) {
            self.unpick_workspaces(cx);
        }
    }

    pub(super) fn unpick_workspaces(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar.selected.is_empty() {
            self.sidebar.selected.clear();
            cx.notify();
        }
    }

    /// Whether the row of `path` is highlighted as one of several.
    pub(super) fn is_picked(&self, path: &Path) -> bool {
        self.sidebar.selected.len() > 1 && self.sidebar.selected.contains(path)
    }

    /// The picked workspaces that are listed, in the order of the list.
    pub(super) fn picked_workspaces(&self, cx: &App) -> Vec<PathBuf> {
        let mut listed = self.listed_workspaces(cx);
        listed.retain(|path| self.sidebar.selected.contains(path));
        listed
    }

    /// Whether the menu of the row of `path` is that of the picked ones. A right click on another lets them go.
    pub(super) fn picked_with_workspace(
        workbench: &WeakEntity<Self>,
        path: &Path,
        cx: &mut Context<PopupMenu>,
    ) -> bool {
        workbench
            .update(cx, |this, cx| {
                let picked = this.sidebar.selected.contains(path);
                if !picked {
                    this.unpick_workspaces(cx);
                }
                picked && this.picked_workspaces(cx).len() > 1
            })
            .unwrap_or_default()
    }

    /// What of `paths` can be removed, and the names of those that cannot: a primary checkout or a folder.
    pub(super) fn removable(&self, paths: &[PathBuf]) -> (Vec<Picked>, Vec<String>) {
        let mut removable = Vec::new();
        let mut kept = Vec::new();
        for path in paths {
            let found = self.sidebar.projects.iter().find_map(|project| {
                let at = project.worktrees.iter().position(|w| w.path == *path)?;
                Some((project, at))
            });
            let Some((project, at)) = found else {
                continue;
            };
            let name = self.workspace_name(path);
            if at == 0 || project.repository.folder {
                kept.push(name);
            } else {
                removable.push(Picked {
                    repository: project.repository.path.clone(),
                    path: path.clone(),
                    name,
                });
            }
        }
        (removable, kept)
    }

    /// The statuses that the picked workspaces can be moved to; the one that all have is ticked.
    fn statuses_entries(
        of: WeakEntity<Self>,
        paths: Vec<PathBuf>,
        statuses: &[Status],
        board: BoardConfig,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let shared = statuses
            .first()
            .map(|first| board.column(*first))
            .filter(|first| statuses.iter().all(|s| board.column(*s) == *first));
        move |mut menu, _, _| {
            for defined in &board.statuses {
                let status = defined.id;
                let entry =
                    PopupMenuItem::new(status_name(defined)).checked(shared == Some(status));
                let (of, paths) = (of.clone(), paths.clone());
                menu = menu.item(entry.on_click(move |_, window, cx| {
                    let _ = of.update(cx, |this, cx| {
                        this.set_statuses(paths.clone(), status, window, cx);
                    });
                }));
            }
            menu
        }
    }

    /// What a right click on one of several picked workspaces offers.
    pub(super) fn workspaces_menu(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let picked = this.picked_workspaces(cx);
        let sleepable: Vec<PathBuf> = picked
            .iter()
            .filter(|path| {
                let mut all = this.workspaces.iter();
                all.any(|w| w.path.as_deref() == Some(path.as_path()) && !w.tabs.is_empty())
            })
            .cloned()
            .collect();
        let deletable = this.removable(&picked).0.len();
        let statuses: Vec<Status> = picked
            .iter()
            .map(|path| {
                let projects = this.sidebar.projects.iter();
                let mut details = projects.filter_map(|p| p.details.get(path));
                details.next().map_or_else(Status::default, |d| d.status)
            })
            .collect();
        let away: Vec<(u32, PathBuf)> = picked
            .iter()
            .filter_map(|path| Some((this.elsewhere(path, cx)?.number, path.clone())))
            .collect();
        let movable: Vec<Option<PathBuf>> = picked
            .iter()
            .filter(|path| !away.iter().any(|(_, other)| other == *path))
            .cloned()
            .map(Some)
            .collect();
        let unnest = this.unnest_entry(workbench, &picked);
        let secondary = this.is_secondary();
        let destinations = this.destinations(cx);

        let sleep = if sleepable.is_empty() {
            PopupMenuItem::new(tr("Sleep")).disabled(true)
        } else {
            let label = counted("Sleep {} Workspace", "Sleep {} Workspaces", sleepable.len());
            item(workbench, label, move |this, window, cx| {
                this.sleep_workspaces(sleepable.clone(), window, cx);
            })
        };
        let delete = if deletable == 0 {
            PopupMenuItem::new(tr("Delete Selected")).disabled(true)
        } else {
            let label = counted("Delete {} Workspace", "Delete {} Workspaces", deletable);
            let paths = picked.clone();
            item(workbench, label, move |this, window, cx| {
                this.ask_workspaces_removal(&paths, window, cx);
            })
        };
        let status = Self::statuses_entries(
            workbench.clone(),
            picked,
            &statuses,
            this.prefs.board.clone(),
        );
        let menu = menu
            .label(tr("Workspace"))
            .item(sleep)
            .item(delete)
            .separator()
            .submenu(tr("Move to Status"), window, cx, status);
        let mut menu = match unnest {
            Some(unnest) => menu.item(unnest),
            None => menu,
        }
        .separator();
        if !secondary && !away.is_empty() {
            let label = if away.len() == 1 {
                tr("Move to Main Window").to_owned()
            } else {
                trf("Move {} to Main Window", &[&away.len().to_string()])
            };
            menu = menu.item(item(workbench, label, move |this, _, cx| {
                for (number, path) in away.clone() {
                    this.bring_back(number, path, cx);
                }
            }));
        }
        if movable.is_empty() {
            return menu;
        }
        let label = counted(
            "Open {} Workspace in New Window",
            "Open {} Workspaces in New Window",
            movable.len(),
        );
        let moved = Moved::Workspaces(movable);
        let new = moved.clone();
        menu = menu.item(item(workbench, label, move |this, _, cx| {
            this.move_to_window(new.clone(), Destination::New, cx);
        }));
        Self::destination_entries(workbench, moved, destinations, menu, window, cx)
    }

    /// Put all of them to sleep, after one question for all that runs in them.
    pub(super) fn sleep_workspaces(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panes: Vec<_> = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref().is_some_and(|p| paths.contains(p)))
            .flat_map(|w| &w.tabs)
            .flat_map(|tab| tab.layout.panes())
            .collect();
        self.request_stop(&panes, window, cx, move |this, window, cx| {
            for path in &paths {
                this.put_to_sleep(path, window, cx);
            }
        });
    }

    /// Set the status of one after another: each change reads and writes the list of projects.
    pub(super) fn set_statuses(
        &mut self,
        paths: Vec<PathBuf>,
        status: Status,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_linear(&paths, status, window, cx);
        self.keep_statuses(paths, status, window, cx);
    }

    pub(super) fn keep_statuses(
        &mut self,
        mut paths: Vec<PathBuf>,
        status: Status,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.pop() else {
            return;
        };
        let projects = self.sidebar.projects.iter();
        let mut details = projects.filter_map(|p| p.details.get(&path));
        let mut details = details.next().cloned().unwrap_or_default();
        details.status = status;
        let change = Change::Details { path, details };
        self.change(change, window, cx, move |this, result, window, cx| {
            if result.is_ok() {
                this.keep_statuses(paths, status, window, cx);
            }
        });
    }

    /// Ask before the worktrees among `paths` are removed, and say for each what goes with it.
    pub(super) fn ask_workspaces_removal(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut chosen, kept) = self.removable(paths);
        let going: Vec<PathBuf> = chosen.iter().map(|picked| picked.path.clone()).collect();
        if self.refuses_unsaved(&going, cx) {
            return;
        }
        // What is nested goes before what it is nested under.
        let parents = self.parents();
        let depth = |path: &Path| {
            std::iter::successors(parents.get(path), |above| parents.get(*above)).count()
        };
        chosen.sort_by_key(|picked| std::cmp::Reverse(depth(&picked.path)));
        let title = match chosen.as_slice() {
            [] => return,
            [one] => trf("Remove {}?", &[&one.name]),
            many => trf("Delete {} workspaces?", &[&many.len().to_string()]),
        };
        let ticket = self.next_id();
        let agreed: Rc<RefCell<Agreed>> = Rc::default();
        let remove = Choice::new("remove", "Delete", true, {
            let (agreed, paths) = (agreed.clone(), paths.to_vec());
            move |this, window, cx| {
                let agreed = agreed.take();
                let removed: Vec<PathBuf> = agreed.removals.iter().map(|r| r.1.clone()).collect();
                // Only what the question named is closed: with more since, it is asked again.
                let now = this.lost_with(&removed, cx).marks;
                if now.iter().any(|mark| !agreed.marks.contains(mark)) {
                    this.ask_workspaces_removal(&paths, window, cx);
                    return;
                }
                this.care.doomed = agreed.chats;
                this.sidebar.selected.clear();
                this.remove_each(agreed.removals, Vec::new(), window, cx);
            }
        });
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let mut confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        confirmation.waiting = true;
        self.care.doomed.clear();
        self.ask_confirmation(confirmation, window, cx);
        let chats: Vec<_> = chosen
            .iter()
            .map(|picked| self.chats_going_with(&picked.path, cx))
            .collect();
        let chosen = self.with_task_folders(chosen, |picked| &picked.path);
        let looking = cx.background_spawn(async move {
            chosen
                .into_iter()
                .map(|(picked, folder)| {
                    let found = whole_loss(folder.as_ref(), &picked.path);
                    (picked, found)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let found = looking.await;
            let mut going = Vec::new();
            for chats in chats {
                going.push(chats.await);
            }
            let _ = this.update(cx, |this, cx| {
                let (lines, said) = this.losses(found, going, &kept, cx);
                let open = this.confirmation.as_mut().filter(|c| c.ticket == ticket);
                if let Some(confirmation) = open {
                    confirmation.lines = lines;
                    confirmation.waiting = false;
                    agreed.replace(said);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The lines of the question, and what agreeing to them removes.
    pub(super) fn losses(
        &self,
        found: Vec<(Picked, Option<Loss>)>,
        going: Vec<Vec<ChatWithin>>,
        kept: &[String],
        cx: &App,
    ) -> (Vec<Line>, Agreed) {
        let deletes = if found.len() == 1 {
            tr("Deletes this workspace from disk. Merged branches are deleted too.")
        } else {
            tr("Deletes these workspaces from disk. Merged branches are deleted too.")
        };
        let mut lines = vec![Line::Text(deletes.to_owned())];
        lines.extend(listed("Workspaces that are not deleted: {}", kept));
        let mut agreed = Agreed::default();
        for ((picked, found), chats) in found.into_iter().zip(going) {
            let path = picked.path;
            lines.push(Line::Heading(picked.name));
            lines.push(Line::Text(path.display().to_string()));
            lines.extend(found_lines(found.as_ref()));
            lines.extend(self.going_with(&path, cx));
            lines.extend(chat_lines(&chats));
            // Only changes that the question names are thrown away.
            let changes = match &found {
                Some(loss) if !loss.changed.is_empty() || !loss.untracked.is_empty() => {
                    Changes::Discard
                }
                _ => Changes::Keep,
            };
            agreed.chats.push((path.clone(), chats));
            agreed.removals.push((picked.repository, path, changes));
        }
        let removed: Vec<PathBuf> = agreed.removals.iter().map(|r| r.1.clone()).collect();
        agreed.marks = self.lost_with(&removed, cx).marks;
        (lines, agreed)
    }

    /// Remove one after another, and then say all that failed: each change forgets the problem of the one before.
    /// Nothing is forced, and an archive script that was not accepted keeps its worktree.
    pub(super) fn remove_each(
        &mut self,
        mut queue: Vec<(PathBuf, PathBuf, Changes)>,
        mut failures: Vec<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if queue.is_empty() {
            if !failures.is_empty() {
                self.sidebar.report(failures.join("\n"));
            }
            cx.notify();
            return;
        }
        let (repository, path, changes) = queue.remove(0);
        let how = Removal {
            archive_must_succeed: false,
            force: false,
            delete_branch: true,
            skip_archive: false,
            changes,
        };
        let change = Change::Remove {
            repository,
            path: path.clone(),
            how,
        };
        let parents = self.parents();
        self.change(change, window, cx, move |this, result, window, cx| {
            match result {
                Ok(_) => {
                    this.delete_doomed_chats(&path, cx);
                    this.drop_workspace(&path, window, cx);
                }
                Err(problem) => {
                    failures.push(format!("{}: {problem}", path.display()));
                    // What holds one that stays is not removed from around it.
                    let above: Vec<&PathBuf> =
                        std::iter::successors(parents.get(&path), |above| parents.get(*above))
                            .collect();
                    queue.retain(|(_, queued, _)| !above.contains(&queued));
                }
            }
            this.remove_each(queue, failures, window, cx);
        });
    }
}
