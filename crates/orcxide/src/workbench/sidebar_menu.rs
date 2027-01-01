// The entries of the menus, their order and the wording of the question follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuPopup.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuDeleteItems.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuSubMenus.tsx
//   src/renderer/src/components/sidebar/worktree-list/rows/RepoHeaderProjectActionsMenuContent.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/RemoveFolderDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menus of a right click on the rows of the sidebar.

use crate::config::status_name;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Details, Removal, descendants};

use super::Workbench;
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
                    (0, true) => Removes::Folder,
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
        deletes: bool,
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
        let menu = Self::state_entries(workbench, path, &shown, menu, window, cx);
        let menu = if deletes {
            Self::delete_entries(workbench, path, &shown, menu)
        } else {
            menu
        };
        let menu = Self::details_entries(workbench, path, &shown, menu, window, cx);
        // Only a git checkout can be handed over, as in Orca.
        let menu = match workbench.upgrade() {
            Some(this)
                if this
                    .read(cx)
                    .project_at(&shown.repository)
                    .is_some_and(|project| !project.repository.folder) =>
            {
                this.read(cx).hand_entry(workbench, path, menu)
            }
            _ => menu,
        };
        let menu = Self::window_entries(workbench, path, menu.separator(), window, cx);
        Self::elsewhere_entries(workbench, path, shown, menu, window, cx)
    }

    /// "Sleep", which for a parent also offers its descendants.
    fn sleep_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        open: bool,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let at = path.to_owned();
        let sleeps = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.sleep_workspace(&at, window, cx);
        };
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let below = descendants(&this.parents(), path);
        if below.is_empty() {
            return menu.item(entry(workbench, "Sleep", sleeps).disabled(!open));
        }
        let count = below.len();
        let mut all = below;
        all.push(path.to_owned());
        let any = this
            .workspaces
            .iter()
            .any(|w| !w.tabs.is_empty() && w.path.as_ref().is_some_and(|p| all.contains(p)));
        if !any {
            return menu.item(PopupMenuItem::new(tr("Sleep")).disabled(true));
        }
        let (of, sleeps) = (workbench.clone(), Rc::new(sleeps));
        menu.submenu(tr("Sleep"), window, cx, move |menu, _, _| {
            let sleeps = sleeps.clone();
            let this_one = entry(&of, "This Workspace", move |this, window, cx| {
                sleeps(this, window, cx);
            });
            let label = trf("With Descendants ({})", &[&count.to_string()]);
            let (of, all) = (of.clone(), all.clone());
            let item = PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let _ = of.update(cx, |this, cx| {
                    this.sleep_workspaces(all.clone(), window, cx);
                });
            });
            menu.item(this_one.disabled(!open)).item(item)
        })
    }

    /// Read and unread, and the notifications.
    fn state_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        shown: &Shown,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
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
        let menu = Self::sleep_entries(workbench, path, shown.open, menu, window, cx);
        menu.item(read.disabled(!shown.open)).item(mute)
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
                this.ask_to_remove_project(repository.clone(), window, cx);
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
        let board = workbench
            .upgrade()
            .map(|this| this.read(cx).prefs.board.clone());
        let board = board.unwrap_or_default();
        let (of, at) = (workbench.clone(), path.to_owned());
        let now = board.column(shown.details.status);
        menu.separator().item(edit).item(pin).submenu(
            tr("Move to Status"),
            window,
            cx,
            move |mut menu, _, _| {
                for defined in &board.statuses {
                    let (at, status) = (at.clone(), defined.id);
                    let item = PopupMenuItem::new(status_name(defined)).checked(status == now);
                    let of = of.clone();
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = of.update(cx, |this, cx| {
                            let moved = std::slice::from_ref(&at);
                            this.sync_linear(moved, status, window, cx);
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
        let failed = workbench.upgrade().and_then(|this| {
            let unnamed = &this.read(cx).sidebar.unnamed;
            unnamed.get(path).map(|failed| failed.error.clone())
        });
        let menu = menu.submenu(tr("Copy"), window, cx, move |menu, _, _| {
            let path = at.display().to_string();
            let copy_path = entry(&of, "Path", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            });
            let name = name.clone();
            let copy_name = entry(&of, "Worktree Name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
            });
            let menu = menu.item(copy_path).item(copy_name);
            let Some(error) = failed.clone() else {
                return menu;
            };
            menu.item(entry(&of, "Auto-Name Error", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(error.clone()));
            }))
        });
        let menu = Self::lineage_entries(workbench, path, menu, window, cx);
        let repository = workbench.upgrade().and_then(|this| {
            let projects = &this.read(cx).sidebar.projects;
            let of = projects
                .iter()
                .find(|p| p.worktrees.iter().any(|w| w.path == path));
            of.map(|p| p.repository.path.clone())
        });
        match repository {
            Some(repository) => {
                Self::project_group_entries(workbench, &repository, menu, window, cx)
            }
            None => menu,
        }
    }

    pub(super) fn project_menu(
        workbench: &WeakEntity<Self>,
        repository: &Path,
        folder: bool,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let at = repository.to_owned();
        let menu = menu.item(entry(
            workbench,
            "New Workspace",
            move |this, window, cx| {
                this.start_workspace(at.clone(), window, cx);
            },
        ));
        let at = repository.to_owned();
        let manager = entry(workbench, "Open in File Manager", move |_, _, cx| {
            cx.open_with_system(&at);
        });
        let path = repository.display().to_string();
        let copy = entry(workbench, "Copy Path", move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        });
        let at = repository.to_owned();
        let settings = entry(workbench, "Project Settings", move |this, window, cx| {
            this.open_project_settings(at.clone(), window, cx);
        });
        let at = repository.to_owned();
        let icon = entry(workbench, "Change Project Icon", move |this, window, cx| {
            this.open_project_settings(at.clone(), window, cx);
        });
        let at = repository.to_owned();
        let hide = entry(workbench, "Hide from Sidebar", move |this, window, cx| {
            this.set_project_hidden(&at, true, window, cx);
        });
        let at = repository.to_owned();
        let remove = entry(workbench, "Remove Project", move |this, window, cx| {
            this.ask_to_remove_project(at.clone(), window, cx);
        });
        let mut menu = menu.item(settings).item(icon);
        if !folder && let Some(this) = workbench.upgrade() {
            let label = this.read(cx).outside_menu_label(repository);
            let at = repository.to_owned();
            menu = menu.item(entry(workbench, label, move |this, window, cx| {
                this.open_outside_list(at.clone(), window, cx);
            }));
        }
        let menu = menu.item(manager).item(copy);
        let menu = Self::project_window_entries(workbench, repository, menu, window, cx);
        let menu = Self::project_group_entries(workbench, repository, menu, window, cx);
        menu.separator().item(hide).item(remove)
    }

    /// Change what the user says about a workspace.
    pub(super) fn change_details(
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
        // A bot with no terminal open keeps the mark itself.
        let bot = self.bots.list.iter().find(|bot| bot.home == path);
        if let Some(folder) = bot.map(|bot| bot.folder.clone()) {
            let open = self
                .workspaces
                .iter()
                .any(|w| w.path.as_deref() == Some(path) && !w.tabs.is_empty());
            let mark = unread && !open;
            self.change_folders(
                move |layout| {
                    if mark {
                        layout.unread.insert(folder);
                    } else {
                        layout.unread.remove(&folder);
                    }
                },
                cx,
            );
        }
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

    pub(super) fn put_to_sleep(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                let pane = self.agent_pane(tab)?;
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
}
