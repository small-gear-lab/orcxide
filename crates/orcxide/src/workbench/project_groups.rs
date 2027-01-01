//! Groups of projects: several projects listed together under a name.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 544803b9c3fb:
//! `src/shared/project/groups/project-groups.ts`,
//! `src/renderer/src/components/sidebar/worktree-list/rows/ProjectGroupHeaderMenuContent.tsx`,
//! `src/renderer/src/components/sidebar/worktree-list/rows/use-project-group-dialogs.ts`,
//! `src/renderer/src/components/sidebar/worktree-list/rows/ProjectGroupDeleteDialog.tsx` and
//! `src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeContextMenuSubMenus.tsx`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::ProjectGroup;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::removal::file_name;
use super::sidebar::Question;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// What the field for the name of a group is for.
#[derive(Debug, Clone)]
pub(super) enum Naming {
    /// A new group, with this project in it.
    New(PathBuf),
    /// Of the group with this id.
    Rename(String),
}

impl Naming {
    pub(super) const fn title(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::New(_) => (
                "New Project Group",
                "Create a group and move this project into it.",
                "Create",
            ),
            Self::Rename(_) => (
                "Rename Project Group",
                "Update the group name shown in the sidebar.",
                "Rename",
            ),
        }
    }
}

/// The key under which a folded group is kept.
pub(super) fn fold_key(id: &str) -> String {
    format!("project-group:{id}")
}

/// Bring those of one group together, where the first of them is. The others keep their places.
pub(super) fn clustered<T>(items: Vec<T>, group_of: impl Fn(&T) -> Option<String>) -> Vec<T> {
    let mut places: Vec<(Option<String>, Vec<T>)> = Vec::new();
    for item in items {
        let group = group_of(&item);
        let found = group
            .as_ref()
            .and_then(|group| places.iter_mut().find(|(g, _)| g.as_ref() == Some(group)));
        match found {
            Some((_, members)) => members.push(item),
            None => places.push((group, vec![item])),
        }
    }
    places
        .into_iter()
        .flat_map(|(_, members)| members)
        .collect()
}

/// A name for a group, as Orca gives one that was left empty.
fn group_name(typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() {
        tr("Untitled group").to_owned()
    } else {
        typed.to_owned()
    }
}

pub(super) fn new_id() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    format!("{:x}", now.map_or(0, |now| now.as_nanos()))
}

impl Workbench {
    /// The group of the project at `number` of the list.
    pub(super) fn group_of_project(&self, number: usize) -> Option<&ProjectGroup> {
        let project = self.sidebar.projects.get(number)?;
        project.repository.settings.group.as_ref()
    }

    /// The groups there are, each once, in the order of their first project.
    pub(super) fn project_groups(&self) -> Vec<ProjectGroup> {
        let mut groups: Vec<ProjectGroup> = Vec::new();
        for project in &self.sidebar.projects {
            if let Some(group) = &project.repository.settings.group
                && !groups.iter().any(|g| g.id == group.id)
            {
                groups.push(group.clone());
            }
        }
        groups
    }

    fn members(&self, id: &str) -> Vec<(PathBuf, String)> {
        let projects = self.sidebar.projects.iter();
        projects
            .filter(|p| {
                let group = p.repository.settings.group.as_ref();
                group.is_some_and(|g| g.id == id)
            })
            .map(|p| (p.repository.path.clone(), p.repository.name.clone()))
            .collect()
    }

    /// Put the project into `group`, or take it out of its group.
    pub(super) fn set_project_group(
        &mut self,
        repository: &Path,
        group: Option<ProjectGroup>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        settings.group = group;
        let change = Change::Configure {
            repository: repository.to_owned(),
            name,
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    pub(super) fn ask_group_name(
        &mut self,
        naming: Naming,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = match &naming {
            Naming::New(_) => None,
            Naming::Rename(id) => self.project_groups().into_iter().find(|g| &g.id == id),
        };
        self.ask(Question::ProjectGroup(naming), tr("Group Name"), window, cx);
        if let (Some(group), Some(field)) = (current, &self.sidebar.field) {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(group.name, window, cx));
        }
    }

    pub(super) fn answer_group_name(
        &mut self,
        naming: &Naming,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = group_name(typed);
        match naming {
            Naming::New(repository) => {
                let group = ProjectGroup {
                    id: new_id(),
                    name,
                    folder: None,
                };
                self.set_project_group(repository, Some(group), window, cx);
            }
            Naming::Rename(id) => {
                let groups = self.project_groups();
                let folder = groups.into_iter().find(|g| g.id == *id);
                let folder = folder.and_then(|group| group.folder);
                for (repository, _) in self.members(id) {
                    let group = ProjectGroup {
                        id: id.clone(),
                        name: name.clone(),
                        folder: folder.clone(),
                    };
                    self.set_project_group(&repository, Some(group), window, cx);
                }
            }
        }
        self.close_field(window, cx);
    }

    /// Ask before a group goes. Its projects stay, unless the box says to take them off the list with it.
    pub(super) fn ask_project_group_deletion(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.project_groups().into_iter().find(|g| g.id == id) else {
            return;
        };
        let members = self.members(&id);
        let paths: Vec<PathBuf> = self
            .sidebar
            .projects
            .iter()
            .filter(|p| members.iter().any(|(m, _)| *m == p.repository.path))
            .flat_map(|p| p.worktrees.iter().map(|w| w.path.clone()))
            .collect();
        let lost = self.lost_with(&paths, cx);
        let mut lines = vec![Line::Heading(tr("Contained projects").to_owned())];
        lines.extend(members.iter().map(|(_, name)| Line::Item(name.clone())));
        lines.push(Line::Text(
            tr("Project folders on disk are not deleted.").to_owned(),
        ));
        lines.extend(listed(
            "Terminals and agents that are closed when the projects are removed: {}",
            &lost.terminals,
        ));
        for file in &lost.unsaved {
            lines.push(Line::Warning(trf(
                "Unsaved changes of {} are lost when the projects are removed",
                &[&file_name(file)],
            )));
        }
        for file in &lost.noted {
            lines.push(Line::Warning(trf(
                "Unsent notes on {} will be lost",
                &[&file_name(file)],
            )));
        }
        let title = trf("Delete “{}”?", &[&group.name]);
        let remove = Rc::new(Cell::new(false));
        let removing = Rc::clone(&remove);
        let count = members.len().to_string();
        let label = if members.len() == 1 {
            trf("Remove {} contained project", &[&count])
        } else {
            trf("Remove {} contained projects", &[&count])
        };
        let named = lost.marks;
        let delete = Choice::new(
            "delete-project-group",
            "Delete",
            true,
            move |this, window, cx| {
                if !removing.get() {
                    for (repository, _) in this.members(&id) {
                        this.set_project_group(&repository, None, window, cx);
                    }
                    return;
                }
                // Only what the question named is closed: with more since, it is asked again.
                let now = this.lost_with(&paths, cx).marks;
                if now.iter().any(|mark| !named.contains(mark)) {
                    this.ask_project_group_deletion(id.clone(), window, cx);
                    return;
                }
                for (repository, _) in &members {
                    let project = this.project_at(repository);
                    let of = project.map_or_else(Vec::new, |p| {
                        p.worktrees.iter().map(|w| w.path.clone()).collect()
                    });
                    this.remove_project(repository.clone(), of, window, cx);
                }
            },
        );
        let ticket = self.next_id();
        let confirmation =
            Confirmation::new(title, lines, vec![delete], ticket, cx).with_option(label, remove);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The heading of a group, above its projects.
    pub(super) fn project_group_row(
        &self,
        group: &ProjectGroup,
        closed: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = fold_key(&group.id);
        let selector = key.clone();
        let count = self.members(&group.id).len();
        let workbench = cx.weak_entity();
        let id = group.id.clone();
        let first = self.members(&group.id).into_iter().next();
        let row = div()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .cursor_pointer()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(super::sidebar::fold_mark(closed))
            .child(div().min_w_0().truncate().child(group.name.clone()))
            .child(div().opacity(0.6).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(key.clone(), cx)));
        let row = match first {
            Some((path, _)) => self.draggable_group(row, &path, &group.id, cx),
            None => row,
        };
        row.context_menu(move |menu, _, cx| Self::group_header_menu(&workbench, &id, menu, cx))
            .into_any_element()
    }

    fn group_header_menu(
        workbench: &WeakEntity<Self>,
        id: &str,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let secondary = workbench
            .upgrade()
            .is_none_or(|this| this.read(cx).is_secondary());
        let upgradable = workbench.upgrade().is_some_and(|this| {
            let groups = this.read(cx).project_groups();
            groups.iter().any(|g| g.id == id && g.folder.is_some())
        });
        // Only a group that a folder's import made has a folder to look at again.
        let menu = if upgradable {
            let (of, refreshed) = (workbench.clone(), id.to_owned());
            let item = PopupMenuItem::new(tr("Refresh projects"));
            let menu = menu.item(item.on_click(move |_, window, cx| {
                let _ = of.update(cx, |this, cx| this.refresh_group(&refreshed, window, cx));
            }));
            let (of, upgraded) = (workbench.clone(), id.to_owned());
            let item = PopupMenuItem::new(tr("Upgrade to Multi-Repo Project"));
            menu.item(item.on_click(move |_, window, cx| {
                let _ = of.update(cx, |this, cx| {
                    this.upgrade_group(&upgraded, window, cx);
                });
            }))
        } else {
            menu
        };
        let (of, renamed) = (workbench.clone(), id.to_owned());
        let menu = menu.item(PopupMenuItem::new(tr("Rename group")).on_click(
            move |_, window, cx| {
                let _ = of.update(cx, |this, cx| {
                    this.ask_group_name(Naming::Rename(renamed.clone()), window, cx);
                });
            },
        ));
        // Another window may show only some of the group's projects.
        if secondary {
            return menu;
        }
        let (of, deleted) = (workbench.clone(), id.to_owned());
        menu.item(
            PopupMenuItem::new(tr("Delete group")).on_click(move |_, window, cx| {
                let _ = of.update(cx, |this, cx| {
                    this.ask_project_group_deletion(deleted.clone(), window, cx);
                });
            }),
        )
    }

    /// "Project Group" in the menu of a project and of a workspace.
    pub(super) fn project_group_entries(
        workbench: &WeakEntity<Self>,
        repository: &Path,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let (of, repository) = (workbench.clone(), repository.to_owned());
        menu.submenu(tr("Project Group"), window, cx, move |menu, _, cx| {
            let Some(this) = of.upgrade() else {
                return menu;
            };
            let this = this.read(cx);
            let Some(project) = this.project_at(&repository) else {
                return menu;
            };
            let current = project.repository.settings.group.clone();
            let (to, at) = (of.clone(), repository.clone());
            let mut menu = menu.item(PopupMenuItem::new(tr("New group from project")).on_click(
                move |_, window, cx| {
                    let _ = to.update(cx, |this, cx| {
                        this.ask_group_name(Naming::New(at.clone()), window, cx);
                    });
                },
            ));
            if current.is_some() {
                let (to, at) = (of.clone(), repository.clone());
                menu = menu.item(PopupMenuItem::new(tr("Remove from group")).on_click(
                    move |_, window, cx| {
                        let _ = to.update(cx, |this, cx| {
                            this.set_project_group(&at, None, window, cx);
                        });
                    },
                ));
            }
            let groups = this.project_groups();
            // With nowhere else to go there is nothing to list.
            if groups
                .iter()
                .all(|g| Some(&g.id) == current.as_ref().map(|c| &c.id))
            {
                return menu;
            }
            menu = menu.separator().label(tr("Move to group"));
            for group in groups {
                let is = current.as_ref().is_some_and(|c| c.id == group.id);
                let (to, at) = (of.clone(), repository.clone());
                let item = PopupMenuItem::new(group.name.clone())
                    .checked(is)
                    .disabled(is);
                menu = menu.item(item.on_click(move |_, window, cx| {
                    let _ = to.update(cx, |this, cx| {
                        this.set_project_group(&at, Some(group.clone()), window, cx);
                    });
                }));
            }
            menu
        })
    }
}

#[cfg(test)]
mod tests {
    // Not all of `super`, which has the `test` macro of GPUI.
    use super::{clustered, group_name};

    #[test]
    fn the_projects_of_a_group_stand_together_where_the_first_is() {
        let group = |item: &&str| item.split_once(':').map(|(group, _)| group.to_owned());
        let listed = vec!["a", "x:b", "c", "y:d", "x:e", "y:f"];
        assert_eq!(
            clustered(listed, group),
            ["a", "x:b", "x:e", "c", "y:d", "y:f"]
        );
    }

    #[test]
    fn a_group_without_a_typed_name_is_untitled() {
        assert_eq!(group_name("  "), "Untitled group");
        assert_eq!(group_name(" web "), "web");
    }
}
