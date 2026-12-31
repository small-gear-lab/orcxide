// Nesting a workspace under another, what its menu offers and the words follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuSubMenus.tsx
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/worktree-context-menu-policy.ts
//   src/renderer/src/components/sidebar/workspace-actions/parenting/worktree-parent-candidates.ts
// and the field of the dialog of a new workspace that names its parent (commit 219953a35e):
//   src/renderer/src/components/new-workspace/branch-selection/ComposerParentWorktreePicker.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Workspaces nested under others: the entries of the menu, choosing a parent and making a child.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Removal, can_nest, descendants, resolved_parents, whole_loss};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::details::name_of;
use super::palette::{Kind, Target};
use super::sidebar_menu::entry;
use super::sidebar_select::Agreed;
use super::view_menu::Row;
use crate::i18n::{tr, trf};

fn name_in(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

impl Workbench {
    /// Every workspace that is nested under another, by its path. Only where both are listed.
    pub(super) fn parents(&self) -> BTreeMap<PathBuf, PathBuf> {
        let projects = &self.sidebar.projects;
        let said = projects
            .iter()
            .flat_map(|project| &project.details)
            .filter_map(|(child, details)| Some((child.clone(), details.parent.clone()?)))
            .collect();
        let listed: BTreeSet<PathBuf> = self.sidebar.worktree_paths().into_iter().collect();
        resolved_parents(&said, &listed)
    }

    pub(super) fn parent_of(&self, path: &Path) -> Option<PathBuf> {
        self.parents().remove(path)
    }

    /// The workspaces that the one at `child` can be put under, with what the list says of each.
    pub(super) fn parent_choices(&self, child: &Path) -> Vec<(String, Target)> {
        let parents = self.parents();
        let projects = self.sidebar.projects.iter();
        projects
            .flat_map(|project| {
                project.worktrees.iter().filter(|w| !w.bare).map(|w| {
                    let name = name_of(project, w);
                    let branch = w.branch.as_deref().filter(|branch| *branch != name);
                    let mut label = format!("{name} — {}", project.repository.name);
                    if let Some(branch) = branch {
                        label = format!("{label} ({branch})");
                    }
                    (label, w.path.clone())
                })
            })
            .filter(|(_, parent)| can_nest(&parents, child, parent))
            .map(|(label, parent)| (label, Target::Parent(parent)))
            .collect()
    }

    pub(super) fn ask_parent(
        &mut self,
        child: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.parenting = Some(child);
        self.palette = None;
        self.open_palette(Kind::Parent, window, cx);
    }

    /// Put the workspace that was asked about under `parent`.
    pub(super) fn take_parent(&mut self, parent: PathBuf, window: &Window, cx: &mut Context<Self>) {
        if let Some(child) = self.sidebar.parenting.take() {
            self.set_parent(child, Some(parent), window, cx);
        }
    }

    pub(super) fn set_parent(
        &mut self,
        child: PathBuf,
        parent: Option<PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.change_details(child, |details| details.parent = parent, window, cx);
    }

    /// What a drag of `dragged` onto `parent` would nest: the picked rows with a picked one. Nothing when one of
    /// them cannot go there, as then none does.
    fn nested_by_a_drop(&self, dragged: &Path, parent: &Path, cx: &App) -> Vec<PathBuf> {
        let picked = self.picked_workspaces(cx);
        let children = if picked.iter().any(|p| p == dragged) {
            picked
        } else {
            vec![dragged.to_owned()]
        };
        let parents = self.parents();
        let fits = |child: &PathBuf| {
            parents.get(child).map(PathBuf::as_path) != Some(parent)
                && can_nest(&parents, child, parent)
        };
        if children.iter().all(fits) {
            children
        } else {
            Vec::new()
        }
    }

    /// The middle of a row, where a dropped workspace is put under this one; at its edges the drop is the row's, as
    /// Orca's gutters of at most 8 pixels are.
    pub(super) fn nesting_zone(parent: &Path, cx: &Context<Self>) -> Div {
        let (of, onto, dropped_on) = (cx.weak_entity(), parent.to_owned(), parent.to_owned());
        let lit = cx.theme().drop_target;
        let selector = format!("nest-onto:{}", name_in(parent));
        let fits = move |dragged: &dyn std::any::Any, _: &mut Window, cx: &mut App| {
            let row = dragged.downcast_ref::<Row>().filter(|row| !row.project);
            row.zip(of.upgrade()).is_some_and(|(row, this)| {
                !this
                    .read(cx)
                    .nested_by_a_drop(&row.path, &onto, cx)
                    .is_empty()
            })
        };
        div()
            .debug_selector(move || selector)
            .absolute()
            .left_0()
            .right_0()
            .top_2()
            .bottom_2()
            .rounded_md()
            .can_drop(fits)
            .drag_over::<Row>(move |style, _, _, _| style.bg(lit).border_1())
            .on_drop(cx.listener(move |this, row: &Row, window, cx| {
                for child in this.nested_by_a_drop(&row.path, &dropped_on, cx) {
                    this.set_parent(child, Some(dropped_on.clone()), window, cx);
                }
            }))
    }

    /// Ask for a workspace of `repository` that is made under the one at `parent`.
    pub(super) fn ask_child(
        &mut self,
        repository: PathBuf,
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_worktree(repository, window, cx);
        self.sidebar.child_of = Some(parent);
    }

    /// The field of the dialog that says under which workspace the new one goes: "None", or any that is listed.
    pub(super) fn nest_under(&self, cx: &Context<Self>) -> Div {
        let parent = self.sidebar.child_of.as_ref();
        let said = parent.map_or_else(|| tr("None").to_owned(), |p| self.workspace_name(p));
        let choices: Vec<(String, PathBuf)> = (self.sidebar.projects.iter())
            .flat_map(|project| {
                project.worktrees.iter().filter(|w| !w.bare).map(|w| {
                    let label = format!("{} — {}", name_of(project, w), project.repository.name);
                    (label, w.path.clone())
                })
            })
            .collect();
        let chosen = parent.cloned();
        let workbench = cx.weak_entity();
        let button = Button::new("nest-under")
            .outline()
            .small()
            .label(said)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let none = PopupMenuItem::new(tr("None")).checked(chosen.is_none());
                let of = workbench.clone();
                let none = none.on_click(move |_, _, cx| {
                    let _ = of.update(cx, |this, cx| this.choose_parent(None, cx));
                });
                choices.iter().fold(
                    menu.scrollable(true).max_h(px(352.)).item(none),
                    |menu, (label, path)| {
                        let (of, path) = (workbench.clone(), path.clone());
                        let item = PopupMenuItem::new(label.clone())
                            .checked(chosen.as_ref() == Some(&path));
                        menu.item(item.on_click(move |_, _, cx| {
                            let _ = of
                                .update(cx, |this, cx| this.choose_parent(Some(path.clone()), cx));
                        }))
                    },
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Nest under")),
            )
            .child(
                div()
                    .debug_selector(|| "nest-under".to_owned())
                    .child(button),
            )
    }

    /// Put the workspace that is being made under `parent`, or under none.
    pub(super) fn choose_parent(&mut self, parent: Option<PathBuf>, cx: &mut Context<Self>) {
        self.sidebar.child_of = parent;
        cx.notify();
    }

    /// "Parent & Children" of the menu of a workspace.
    pub(super) fn lineage_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let found = this.sidebar.projects.iter().find_map(|project| {
            let worktree = project.worktrees.iter().find(|w| w.path == path)?;
            let linked = project
                .details
                .get(path)
                .is_some_and(|d| d.parent.is_some());
            Some((project, worktree.bare, linked))
        });
        let Some((project, bare, linked)) = found else {
            return menu;
        };
        // A plain folder is only ever a parent.
        let git = !project.repository.folder && !bare;
        let repository = project.repository.path.clone();
        let parent = this.parent_of(path);
        let choices = git && !this.parent_choices(path).is_empty();
        if !git && !linked {
            return menu;
        }
        let (of, at) = (workbench.clone(), path.to_owned());
        menu.submenu(
            tr("Parent & Children"),
            window,
            cx,
            move |mut menu, _, _| {
                if git {
                    let (repository, under) = (repository.clone(), at.clone());
                    menu = menu.item(entry(
                        &of,
                        "New Child Worktree...",
                        move |this, window, cx| {
                            this.ask_child(repository.clone(), under.clone(), window, cx);
                        },
                    ));
                    let child = at.clone();
                    let label = if parent.is_some() {
                        "Change Parent Worktree..."
                    } else {
                        "Set Parent Worktree..."
                    };
                    let set = entry(&of, label, move |this, window, cx| {
                        this.ask_parent(child.clone(), window, cx);
                    });
                    menu = menu.item(set.disabled(!choices));
                }
                if let Some(parent) = parent.clone() {
                    menu = menu.item(entry(
                        &of,
                        "Open Parent Worktree",
                        move |this, window, cx| {
                            this.show_workspace(Some(parent.clone()), window, cx);
                            this.reveal_current(window, cx);
                        },
                    ));
                }
                if linked {
                    let child = at.clone();
                    menu = menu.item(entry(&of, "Remove from Parent", move |this, window, cx| {
                        this.set_parent(child.clone(), None, window, cx);
                    }));
                }
                menu
            },
        )
    }

    /// "Remove from Parent" for the picked rows, when any of them has one.
    pub(super) fn unnest_entry(
        &self,
        workbench: &WeakEntity<Self>,
        picked: &[PathBuf],
    ) -> Option<PopupMenuItem> {
        let nested: Vec<PathBuf> = picked
            .iter()
            .filter(|path| {
                let projects = &self.sidebar.projects;
                let details = projects.iter().find_map(|p| p.details.get(*path));
                details.is_some_and(|d| d.parent.is_some())
            })
            .cloned()
            .collect();
        (!nested.is_empty()).then(|| {
            entry(workbench, "Remove from Parent", move |this, window, cx| {
                for path in &nested {
                    this.set_parent(path.clone(), None, window, cx);
                }
            })
        })
    }

    /// Ask before a workspace with others nested under it is removed: all of them, or it alone.
    pub(super) fn ask_parent_removal(
        &mut self,
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let below = descendants(&self.parents(), &path);
        // The one that is asked about goes last.
        let mut paths = below.clone();
        paths.push(path.clone());
        let (chosen, kept) = self.removable(&paths);
        // git cannot remove a primary checkout, and a folder is not removed: neither goes with its parent.
        if !chosen.iter().any(|picked| picked.path == path) {
            return;
        }
        let going: Vec<PathBuf> = chosen.iter().map(|picked| picked.path.clone()).collect();
        if self.refuses_unsaved(&going, cx) {
            return;
        }
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[&self.workspace_name(&path)]);
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let mut confirmation = Confirmation::new(title, lines, Vec::new(), ticket, cx);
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
                if this.confirmation.as_ref().is_none_or(|c| c.ticket != ticket) {
                    return;
                }
                let (mut lines, agreed) = this.losses(found, going, &kept, cx);
                let others = agreed.removals.len() - 1;
                let also = match others {
                    1 => trf("Also deletes {} child workspace.", &["1"]),
                    more => trf("Also deletes {} child workspaces.", &[&more.to_string()]),
                };
                lines.insert(1, Line::Warning(also));
                // A child inside the folder of its parent would go with it.
                let inside = below.iter().any(|child| child.starts_with(&path));
                let keeps = if inside {
                    tr("Child workspace folders inside this workspace must be moved outside it before they can be kept.").to_owned()
                } else if below.len() == 1 {
                    tr("Keep children: the child workspace stays and becomes top-level.").to_owned()
                } else {
                    trf(
                        "Keep children: {} child workspaces stay; those right under this one become top-level.",
                        &[&below.len().to_string()],
                    )
                };
                lines.insert(2, Line::Text(keeps));
                let choices = parent_choices(repository, path, how, below, agreed, inside);
                if let Some(confirmation) = this.confirmation.as_mut() {
                    confirmation.answerable(lines, choices);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// "Delete all" and, where the children can stay, "Keep children".
fn parent_choices(
    repository: PathBuf,
    path: PathBuf,
    how: Removal,
    below: Vec<PathBuf>,
    agreed: Agreed,
    inside: bool,
) -> Vec<Choice> {
    let agreed = Rc::new(agreed);
    let answer = move |all: bool| {
        let (repository, path) = (repository.clone(), path.clone());
        let (below, agreed) = (below.clone(), agreed.clone());
        move |this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            let named: Vec<PathBuf> = agreed.removals.iter().map(|r| r.1.clone()).collect();
            // Only what the question named is removed and closed: with more since, it is asked again.
            let marks = this.lost_with(&named, cx).marks;
            if descendants(&this.parents(), &path) != below
                || marks.iter().any(|mark| !agreed.marks.contains(mark))
            {
                this.ask_parent_removal(repository.clone(), path.clone(), how, window, cx);
                return;
            }
            this.sidebar.selected.clear();
            if all {
                this.care.doomed.clone_from(&agreed.chats);
                this.remove_each(agreed.removals.clone(), Vec::new(), window, cx);
                return;
            }
            let own = |chats: &&(PathBuf, _)| chats.0 == path;
            this.care.doomed = agreed.chats.iter().filter(own).cloned().collect();
            let changes = agreed.removals.iter().find(|r| r.1 == path);
            let changes = changes.map_or(how.changes, |r| r.2);
            let how = Removal { changes, ..how };
            this.remove_worktree(repository.clone(), path.clone(), how, window, cx);
        }
    };
    let mut choices = vec![Choice::new("remove", "Delete all", true, answer(true))];
    if !inside {
        choices.push(Choice::new(
            "keep-children",
            "Keep children",
            true,
            answer(false),
        ));
    }
    choices
}
