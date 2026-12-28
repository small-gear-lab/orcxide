// The options of the list of workspaces, their order and words, follow Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/shared/workspace-view/workspace-view-options.ts
//   src/renderer/src/components/sidebar/worktree-list/controls/workspace-options-menu-items.tsx
//   src/renderer/src/components/sidebar/worktree-list/controls/workspace-filter-option-row.tsx
//   src/renderer/src/components/sidebar/worktree-list/controls/SidebarWorkspaceOptionsMenu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu that groups, sorts and filters the list of workspaces, and dragging it into an order.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::card::{Cards, Layout, Property};
use super::listing::{Arrangement, Filter, GroupBy, ProjectOrder, SortBy, moved, moved_together};
use crate::i18n::{tr, trf};

/// A workspace, or else a repository, that is dragged to another place in the list.
#[derive(Clone)]
pub(super) struct Row {
    pub(super) path: PathBuf,
    pub(super) project: bool,
}

impl Row {
    /// The workspace that is dragged, when it is not a repository.
    pub(super) fn workspace(&self) -> Option<&Path> {
        (!self.project).then_some(&self.path)
    }
}

/// What is drawn under the pointer meanwhile.
struct Ghost(SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .child(self.0.clone())
    }
}

/// An entry that changes how the list is arranged, with a mark while that is so.
fn choice(
    workbench: &WeakEntity<Workbench>,
    label: &'static str,
    chosen: bool,
    run: impl Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    PopupMenuItem::new(tr(label))
        .checked(chosen)
        .on_click(move |_, _, cx| {
            // The window may be gone by then.
            let _ = workbench.update(cx, |this, cx| run(this, cx));
        })
}

impl Workbench {
    /// The button that opens the options of the list, with the number of filters that are on.
    pub(super) fn options_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let active = self.kept.view.list.filters.active();
        let workbench = cx.weak_entity();
        let tooltip = if active == 0 {
            tr("Workspace options").to_owned()
        } else {
            trf("Workspace options ({} filters)", &[&active.to_string()])
        };
        let button = Button::new("workspace-options")
            .ghost()
            .xsmall()
            .icon(IconName::ListFilter)
            .tooltip(tooltip)
            .when(active > 0, |button| button.label(active.to_string()))
            .dropdown_menu(move |menu, window, cx| {
                Self::options_menu(&workbench, menu, window, cx)
            });
        div()
            .debug_selector(|| "workspace-options".to_owned())
            .child(button)
    }

    fn options_menu(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let list = this.kept.view.list.clone();
        let cards = this.kept.view.cards.clone();
        let secondary = this.is_secondary();
        let repositories: Vec<(PathBuf, String)> = this
            .sidebar
            .projects
            .iter()
            .map(|p| (p.repository.path.clone(), p.repository.name.clone()))
            .collect();
        let mut menu = menu;
        if repositories.len() > 1 {
            let (of, chosen) = (workbench.clone(), list.filters.projects.clone());
            menu = menu.label(tr("Selection")).submenu(
                tr("Projects"),
                window,
                cx,
                move |menu, _, _| Self::project_entries(&of, &repositories, &chosen, menu),
            );
            menu = menu.separator();
        }
        menu = menu.label(tr("Group by"));
        for group_by in GroupBy::ALL {
            menu = menu.item(choice(
                workbench,
                group_by.name(),
                group_by == list.group_by,
                move |this, cx| {
                    this.arrange_window(|view| view.list.group_by = group_by, cx);
                },
            ));
        }
        let of = workbench.clone();
        menu = menu
            .separator()
            .submenu(tr("Sort by"), window, cx, move |mut menu, _, _| {
                for sort_by in SortBy::ALL {
                    menu = menu.item(choice(
                        &of,
                        sort_by.name(),
                        sort_by == list.sort_by,
                        move |this, cx| this.sort_by(sort_by, cx),
                    ));
                }
                menu
            });
        if list.group_by == GroupBy::Project {
            let (of, now) = (workbench.clone(), list.project_order);
            menu = menu.submenu(tr("Project order"), window, cx, move |mut menu, _, _| {
                for order in ProjectOrder::ALL {
                    menu = menu.item(choice(&of, order.name(), order == now, move |this, cx| {
                        this.arrange_window(|view| view.list.project_order = order, cx);
                    }));
                }
                menu
            });
        }
        menu = Self::card_menus(workbench, cards, menu, window, cx);
        menu = menu.separator().label(tr("Filters"));
        for filter in Filter::ALL {
            // A window beside the main one lists only what it has.
            if matches!(filter, Filter::HidePoppedOut) && secondary {
                continue;
            }
            // The exemption only matters while the sleeping ones are hidden.
            if matches!(filter, Filter::ExceptDefaultBranch)
                && !list.filters.get(Filter::HideSleeping)
            {
                continue;
            }
            menu = menu.item(choice(
                workbench,
                filter.name(),
                list.filters.get(filter),
                move |this, cx| {
                    this.arrange_window(|view| view.list.filters.toggle(filter), cx);
                },
            ));
        }
        menu = Self::bot_workspaces_entry(workbench, &list, secondary, menu, cx);
        Self::section_entries(workbench, menu, window, cx)
    }

    /// "Hide bot workspaces", where the list of bots is shown. With no bot it stays while it is off, so that it can be
    /// turned on again.
    fn bot_workspaces_entry(
        workbench: &WeakEntity<Self>,
        list: &Arrangement,
        secondary: bool,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let hide = !list.filters.list_bot_workspaces;
        let offered = workbench.upgrade().is_some_and(|workbench| {
            let this = workbench.read(cx);
            !secondary && this.sections().bots && (!this.bots.list.is_empty() || !hide)
        });
        if !offered {
            return menu;
        }
        menu.item(choice(
            workbench,
            "Hide bot workspaces",
            hide,
            |this, cx| {
                this.arrange_window(|view| view.list.filters.list_bot_workspaces ^= true, cx);
            },
        ))
    }

    /// What the cards say.
    fn card_menus(
        workbench: &WeakEntity<Self>,
        cards: Cards,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let (of, layout) = (workbench.clone(), cards.layout);
        let menu = menu.submenu(tr("Card layout"), window, cx, move |mut menu, _, _| {
            for chosen in Layout::ALL {
                let is = chosen == layout;
                menu = menu.item(choice(&of, chosen.name(), is, move |this, cx| {
                    this.arrange_window(|view| view.cards.set_layout(chosen), cx);
                }));
            }
            menu
        });
        let of = workbench.clone();
        menu.submenu(tr("Show properties"), window, cx, move |mut menu, _, _| {
            for property in Property::ALL {
                let shown = cards.shows(property);
                menu = menu.item(choice(&of, property.name(), shown, move |this, cx| {
                    this.arrange_window(|view| view.cards.toggle(property), cx);
                }));
            }
            menu
        })
    }

    /// The repositories to list, any number of them; all without a choice.
    fn project_entries(
        workbench: &WeakEntity<Self>,
        repositories: &[(PathBuf, String)],
        chosen: &[PathBuf],
        mut menu: PopupMenu,
    ) -> PopupMenu {
        menu = menu.item(choice(
            workbench,
            "All projects",
            chosen.is_empty(),
            |this, cx| this.arrange_window(|view| view.list.filters.projects.clear(), cx),
        ));
        for (path, name) in repositories {
            let (of, path) = (workbench.clone(), path.clone());
            let item = PopupMenuItem::new(name.clone()).checked(chosen.contains(&path));
            menu = menu.item(item.on_click(move |_, _, cx| {
                let _ = of.update(cx, |this, cx| this.filter_project(path.clone(), cx));
            }));
        }
        menu
    }

    pub(super) fn filter_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.arrange_window(
            |view| {
                let chosen = &mut view.list.filters.projects;
                if let Some(at) = chosen.iter().position(|p| *p == path) {
                    chosen.remove(at);
                } else {
                    chosen.push(path);
                }
            },
            cx,
        );
    }

    /// Sort the list so. What is dragged by hand starts from what was seen.
    pub(super) fn sort_by(&mut self, sort_by: SortBy, cx: &mut Context<Self>) {
        let seen = (sort_by == SortBy::Manual && self.kept.view.list.workspaces.is_empty())
            .then(|| self.listed_workspaces(cx));
        self.arrange_window(
            |view| {
                view.list.sort_by = sort_by;
                if let Some(seen) = seen {
                    view.list.workspaces = seen;
                }
            },
            cx,
        );
    }

    /// Fold or unfold the children of the workspace that is shown, or those it is one of.
    pub(super) fn toggle_child_workspaces(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .workspaces
            .get(self.active)
            .and_then(|w| w.path.clone());
        let Some(shown) = shown else {
            return;
        };
        let projects = &self.sidebar.projects;
        let parents: Vec<PathBuf> = self
            .groups(cx)
            .iter()
            .flat_map(|group| &group.entries)
            .filter(|entry| entry.children > 0)
            .map(|entry| projects[entry.project].worktrees[entry.place].path.clone())
            .collect();
        let of = if parents.contains(&shown) {
            Some(shown)
        } else {
            self.parent_of(&shown).filter(|p| parents.contains(p))
        };
        let Some(of) = of else {
            return;
        };
        let key = super::listing::lineage_key(&of);
        if self.kept.view.list.folded.contains(&key) {
            self.sidebar.hidden = false;
        }
        self.toggle_fold(key, cx);
    }

    pub(super) fn toggle_fold(&mut self, key: String, cx: &mut Context<Self>) {
        self.arrange_window(
            |view| {
                let folded = &mut view.list.folded;
                if let Some(at) = folded.iter().position(|k| *k == key) {
                    folded.remove(at);
                } else {
                    folded.push(key);
                }
            },
            cx,
        );
    }

    /// Put what was dragged where `target` is.
    fn drop_row(&mut self, row: &Row, target: &Path, cx: &mut Context<Self>) {
        let shown: Vec<PathBuf> = if row.project {
            let groups = self.groups(cx);
            groups
                .iter()
                .filter_map(|group| match group.head {
                    super::listing::Head::Project(at) => {
                        Some(self.sidebar.projects[at].repository.path.clone())
                    }
                    _ => None,
                })
                .collect()
        } else {
            self.listed_workspaces(cx)
        };
        // A picked row takes the other picked ones with it.
        let picked = self.picked_workspaces(cx);
        let together = !row.project && picked.contains(&row.path);
        self.arrange_window(
            |view| {
                let order = if row.project {
                    &mut view.list.projects
                } else {
                    &mut view.list.workspaces
                };
                *order = if together {
                    moved_together(order, &shown, &picked, target)
                } else {
                    moved(order, &shown, &row.path, target)
                };
            },
            cx,
        );
    }

    /// The row of a workspace can be dragged onto another to be nested under it, to the columns of the board, and to
    /// another place in the list while that is sorted by hand.
    pub(super) fn draggable_workspace(
        &self,
        row: Stateful<Div>,
        path: &Path,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let manual = self.kept.view.list.sort_by == SortBy::Manual;
        draggable(row, path, false, manual, cx)
            .relative()
            .child(Self::nesting_zone(path, cx))
    }

    /// The heading of a repository can be dragged while the repositories are in an order of their own.
    pub(super) fn draggable_project(
        &self,
        row: Stateful<Div>,
        path: &Path,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if self.kept.view.list.project_order != ProjectOrder::Manual {
            return row;
        }
        draggable(row, path, true, true, cx)
    }
}

fn draggable(
    row: Stateful<Div>,
    path: &Path,
    project: bool,
    reorders: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    let dragged = Row {
        path: path.to_owned(),
        project,
    };
    let target = path.to_owned();
    let lit = cx.theme().drop_target;
    let workbench = cx.weak_entity();
    let row = row.on_drag(dragged, move |row, _, window, cx| {
        if !row.project {
            let workbench = workbench.clone();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |this, cx| this.preview_board(window, cx));
            });
        }
        let name = row
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        cx.new(|_| Ghost(name.unwrap_or_default().into()))
    });
    if !reorders {
        return row;
    }
    row.drag_over::<Row>(move |style, dragged, _, _| {
        if dragged.project == project {
            style.bg(lit)
        } else {
            style
        }
    })
    .on_drop(cx.listener(move |this, dragged: &Row, _, cx| {
        if dragged.project == project {
            this.drop_row(dragged, &target, cx);
        }
    }))
}
