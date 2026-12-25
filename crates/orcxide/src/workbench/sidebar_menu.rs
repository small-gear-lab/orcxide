// The entries of the menus, their order and the wording of the question follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuPopup.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuDeleteItems.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuSubMenus.tsx
//   src/renderer/src/components/sidebar/worktree-list/rows/RepoHeaderProjectActionsMenuContent.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/RemoveFolderDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menus of a right click on the rows of the sidebar.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Details, Removal, Status};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::details::name_of;
use super::settings::Section;
use crate::backend::Change;
use crate::config::OpenInApplication;
use crate::i18n::{tr, trf};
use crate::saved::Asleep;
use crate::status::session_file;

/// An entry that does something with the window.
pub(super) fn entry(
    workbench: &WeakEntity<Workbench>,
    label: &'static str,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
        // The window may be gone by then.
        let _ = workbench.update(cx, |this, cx| run(this, window, cx));
    })
}

/// What removing a workspace from its menu would be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Removes {
    Worktree,
    /// git cannot remove the primary checkout, so only the project can go.
    Primary,
    /// A folder is nothing but its project.
    Folder,
}

/// What the menu of a workspace shows of it.
struct Shown {
    repository: PathBuf,
    removes: Removes,
    name: String,
    details: Details,
    open: bool,
    unread: bool,
    external: bool,
    apps: Vec<OpenInApplication>,
}

impl Workbench {
    fn shown_of(&self, path: &Path) -> Option<Shown> {
        self.sidebar.projects.iter().find_map(|project| {
            let at = project.worktrees.iter().position(|w| w.path == path)?;
            Some(Shown {
                repository: project.repository.path.clone(),
                removes: match (at, project.repository.folder) {
                    (_, true) => Removes::Folder,
                    (0, false) => Removes::Primary,
                    _ => Removes::Worktree,
                },
                name: name_of(project, &project.worktrees[at]),
                details: project.details.get(path).cloned().unwrap_or_default(),
                open: self
                    .workspaces
                    .iter()
                    .any(|w| w.path.as_deref() == Some(path) && !w.tabs.is_empty()),
                unread: self.is_unread(&path.to_owned()),
                external: !self.prefs.editor.is_empty(),
                apps: self.prefs.open_in.clone(),
            })
        })
    }

    pub(super) fn workspace_menu(
        workbench: &WeakEntity<Self>,
        path: &Path,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(shown) = workbench
            .upgrade()
            .and_then(|this| this.read(cx).shown_of(path))
        else {
            return menu;
        };
        let menu = Self::state_entries(workbench, path, &shown, menu);
        let menu = Self::delete_entries(workbench, path, &shown, menu);
        let menu = Self::details_entries(workbench, path, &shown, menu, window, cx);
        // Only a git checkout can be handed over, as in Orca.
        let menu = match workbench.upgrade() {
            Some(this) if shown.removes != Removes::Folder => {
                this.read(cx).hand_entry(workbench, path, menu)
            }
            _ => menu,
        };
        let menu = Self::window_entries(workbench, path, menu.separator(), window, cx);
        Self::elsewhere_entries(workbench, path, shown, menu, window, cx)
    }

    /// Sleep, read and unread, and the notifications.
    fn state_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        shown: &Shown,
        menu: PopupMenu,
    ) -> PopupMenu {
        let at = path.to_owned();
        let sleep = entry(workbench, "Sleep", move |this, window, cx| {
            this.sleep_workspace(&at, window, cx);
        });
        let (at, unread) = (path.to_owned(), shown.unread);
        let read = entry(
            workbench,
            if unread { "Mark Read" } else { "Mark Unread" },
            move |this, _, cx| this.mark_unread(&at, !unread, cx),
        );
        let (at, muted) = (path.to_owned(), shown.details.muted);
        let mute = entry(
            workbench,
            if muted {
                "Unmute Notifications"
            } else {
                "Mute Notifications"
            },
            move |this, window, cx| {
                this.change_details(at.clone(), |details| details.muted = !muted, window, cx);
            },
        );
        menu.item(sleep.disabled(!shown.open))
            .item(read.disabled(!shown.open))
            .item(mute)
    }

    fn delete_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        shown: &Shown,
        menu: PopupMenu,
    ) -> PopupMenu {
        let (repository, removed) = (shown.repository.clone(), path.to_owned());
        if shown.removes == Removes::Worktree {
            return menu.item(entry(workbench, "Delete", move |this, window, cx| {
                this.ask_removal(
                    repository.clone(),
                    removed.clone(),
                    Removal::default(),
                    window,
                    cx,
                );
            }));
        }
        let mut menu = menu;
        if shown.removes == Removes::Primary {
            menu = menu.item(PopupMenuItem::new(tr("Delete Worktree")).disabled(true));
        }
        menu.item(entry(
            workbench,
            "Remove Project",
            move |this, window, cx| {
                this.ask_forget(repository.clone(), window, cx);
            },
        ))
    }

    /// Edit, pin and the status.
    fn details_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        shown: &Shown,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let at = path.to_owned();
        let edit = entry(workbench, "Edit Details…", move |this, window, cx| {
            this.edit_details(at.clone(), window, cx);
        });
        let (at, pinned) = (path.to_owned(), shown.details.pinned);
        let pin = entry(
            workbench,
            if pinned { "Unpin" } else { "Pin" },
            move |this, window, cx| {
                this.change_details(at.clone(), |details| details.pinned = !pinned, window, cx);
            },
        );
        let (of, at, now) = (workbench.clone(), path.to_owned(), shown.details.status);
        menu.separator().item(edit).item(pin).submenu(
            tr("Move to Status"),
            window,
            cx,
            move |mut menu, _, _| {
                for status in Status::ALL {
                    let at = at.clone();
                    let item = PopupMenuItem::new(status.label()).checked(status == now);
                    let of = of.clone();
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = of.update(cx, |this, cx| {
                            this.change_details(
                                at.clone(),
                                |details| details.status = status,
                                window,
                                cx,
                            );
                        });
                    }));
                }
                menu
            },
        )
    }

    /// Open in and copy.
    fn elsewhere_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        shown: Shown,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let (of, at, external) = (workbench.clone(), path.to_owned(), shown.external);
        let apps = shown.apps;
        let menu = menu
            .separator()
            .submenu(tr("Open in"), window, cx, move |mut menu, _, _| {
                let folder = at.clone();
                let manager = entry(&of, "File Manager", move |_, _, cx| {
                    cx.open_with_system(&folder);
                });
                let folder = at.clone();
                let editor = entry(&of, "External Editor", move |this, _, cx| {
                    this.open_externally(Some(folder.clone()), cx);
                });
                menu = menu.item(manager);
                if external {
                    menu = menu.item(editor);
                }
                for app in &apps {
                    let (of, at, command) = (of.clone(), at.clone(), app.command.clone());
                    let item = PopupMenuItem::new(app.label.clone());
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = of.update(cx, |this, cx| this.open_in_app(&command, &at, cx));
                    }));
                }
                menu.separator()
                    .item(entry(&of, "Customize apps...", |this, window, cx| {
                        this.open_settings_at(Section::General, window, cx);
                    }))
            });
        let (of, at, name) = (workbench.clone(), path.to_owned(), shown.name);
        menu.submenu(tr("Copy"), window, cx, move |menu, _, _| {
            let path = at.display().to_string();
            let copy_path = entry(&of, "Path", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            });
            let name = name.clone();
            let copy_name = entry(&of, "Worktree Name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
            });
            menu.item(copy_path).item(copy_name)
        })
    }

    pub(super) fn project_menu(
        workbench: &WeakEntity<Self>,
        repository: &Path,
        folder: bool,
        menu: PopupMenu,
    ) -> PopupMenu {
        let mut menu = menu;
        if !folder {
            let at = repository.to_owned();
            menu = menu.item(entry(
                workbench,
                "New Workspace",
                move |this, window, cx| {
                    this.ask_worktree(at.clone(), window, cx);
                },
            ));
        }
        let at = repository.to_owned();
        let manager = entry(workbench, "Open in File Manager", move |_, _, cx| {
            cx.open_with_system(&at);
        });
        let path = repository.display().to_string();
        let copy = entry(workbench, "Copy Path", move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        });
        let at = repository.to_owned();
        let remove = entry(workbench, "Remove Project", move |this, window, cx| {
            this.ask_forget(at.clone(), window, cx);
        });
        menu.item(manager).item(copy).separator().item(remove)
    }

    /// Change what the user says about a workspace.
    fn change_details(
        &mut self,
        path: PathBuf,
        change: impl FnOnce(&mut Details),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.shown_of(&path) else {
            return;
        };
        let mut details = shown.details;
        change(&mut details);
        let change = Change::Details { path, details };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    pub(super) fn mark_unread(&mut self, path: &Path, unread: bool, cx: &mut Context<Self>) {
        for workspace in &mut self.workspaces {
            if workspace.path.as_deref() != Some(path) {
                continue;
            }
            // Marked on one tab, which is read again when it is chosen.
            let current = workspace.current;
            for (index, tab) in workspace.tabs.iter_mut().enumerate() {
                tab.unread = unread && index == current;
            }
        }
        cx.notify();
    }

    /// Close the terminals of a workspace, keeping what continues the conversations of its agents. Asks first when
    /// something runs in them.
    fn sleep_workspace(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<_> = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_deref() == Some(path))
            .flat_map(|w| &w.tabs)
            .flat_map(|tab| tab.layout.panes())
            .collect();
        let path = path.to_owned();
        self.request_stop(&panes, window, cx, move |this, window, cx| {
            this.put_to_sleep(&path, window, cx);
        });
    }

    fn put_to_sleep(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self
            .workspaces
            .iter()
            .position(|w| w.path.as_deref() == Some(path))
        else {
            return;
        };
        let asleep: Vec<Asleep> = self.workspaces[at]
            .tabs
            .iter()
            .filter_map(|tab| {
                let agent = tab.agent.clone()?;
                let session = fs::read_to_string(session_file(tab.status_file.as_deref()?)).ok()?;
                // The agent runs in the first pane of its tab; the others were split off it.
                let pane = tab.layout.panes().first().copied()?;
                Some(Asleep {
                    name: tab
                        .custom_title
                        .clone()
                        .or_else(|| tab.name.clone())
                        .unwrap_or_else(|| agent.clone()),
                    agent,
                    session,
                    directory: self
                        .panes
                        .get(&pane)
                        .and_then(|pane| pane.view.read(cx).working_directory()),
                })
            })
            .collect();
        self.workspaces[at].asleep.extend(asleep);
        let panes: Vec<_> = self.workspaces[at]
            .tabs
            .iter()
            .flat_map(|tab| tab.layout.panes())
            .collect();
        // Elsewhere first, so that the window does not end with the last tab of the one that goes to sleep.
        if self.active == at {
            let elsewhere = self
                .workspaces
                .iter()
                .enumerate()
                .position(|(i, w)| i != at && !w.tabs.is_empty());
            match elsewhere {
                Some(other) => self.active = other,
                None => self.show_workspace(None, window, cx),
            }
            // The home workspace is the one that sleeps, and nothing else is open.
            if self.active == at {
                return;
            }
        }
        self.end_sessions(self.sessions_in(&panes));
        for pane in panes {
            self.close_pane(pane, window, cx);
        }
        self.focus_active(window, cx);
        self.remember();
        cx.notify();
    }

    /// Ask before a project is taken off the list.
    fn ask_forget(&mut self, repository: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // What would refuse it is said at once.
        if self.has_terminals_anywhere(&repository, cx) {
            self.forget_repository(repository, window, cx);
            return;
        }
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
        let remove = Choice::new("remove-project", "Remove", true, move |this, window, cx| {
            this.forget_repository(repository.clone(), window, cx);
        });
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[&name]);
        let confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }
}
