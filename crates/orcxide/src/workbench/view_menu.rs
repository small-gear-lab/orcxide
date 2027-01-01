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
use crate::config::CardStyle;
use crate::i18n::{tr, trf};

/// How long the card that says that the sort changed stays, as in Orca.
const RESORTED_SAID: std::time::Duration = std::time::Duration::from_secs(8);

/// A workspace, or else a repository or a group of them, that is dragged to another place in the list.
#[derive(Clone)]
pub(super) struct Row {
    pub(super) path: PathBuf,
    pub(super) project: bool,
    /// The group that is dragged by its heading; `path` is its first project then.
    pub(super) group: Option<String>,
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
        let style = this.prefs.card_style;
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
        menu = Self::card_menus(workbench, cards, style, menu, window, cx);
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

    /// How the cards look and what they say.
    fn card_menus(
        workbench: &WeakEntity<Self>,
        cards: Cards,
        style: CardStyle,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let of = workbench.clone();
        let mut menu = menu.submenu(tr("Card style"), window, cx, move |mut menu, _, _| {
            for chosen in CardStyle::ALL {
                let of = of.clone();
                let item = PopupMenuItem::new(tr(chosen.name())).checked(chosen == style);
                menu = menu.item(item.on_click(move |_, window, cx| {
                    let _ = of.update(cx, |this, cx| {
                        let value = Some(chosen.code().into());
                        this.put_setting("appearance.card_style", value, window, cx);
                    });
                }));
            }
            menu
        });
        let classic = style == CardStyle::Classic;
        // The newer designs have one layout each.
        if classic {
            let (of, layout) = (workbench.clone(), cards.layout);
            menu = menu.submenu(tr("Card layout"), window, cx, move |mut menu, _, _| {
                for chosen in Layout::ALL {
                    let is = chosen == layout;
                    menu = menu.item(choice(&of, chosen.name(), is, move |this, cx| {
                        this.arrange_window(|view| view.cards.set_layout(chosen), cx);
                    }));
                }
                menu
            });
        }
        let of = workbench.clone();
        let words = if classic {
            "Show properties"
        } else {
            "Card display"
        };
        menu.submenu(tr(words), window, cx, move |mut menu, _, _| {
            if style == CardStyle::PrFocused {
                let on = cards.details_row;
                menu = menu.item(choice(&of, "Details row", on, |this, cx| {
                    this.arrange_window(|view| view.cards.details_row ^= true, cx);
                }));
            }
            let branch = (!classic).then_some(Property::Branch);
            // A "PR focused" card always has the pull request in its status lane.
            let listed = Property::ALL
                .into_iter()
                .filter(|&p| style != CardStyle::PrFocused || p != Property::Pull);
            for property in branch.into_iter().chain(listed) {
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
        self.sidebar.resorted = None;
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
        // Dragged while sorted otherwise: the order becomes the user's own, from what was seen.
        let previous = self.kept.view.list.sort_by;
        let resorts = !row.project && previous != SortBy::Manual && row.path != target;
        if resorts {
            let seen = shown.clone();
            self.arrange_window(
                |view| {
                    let mut order = seen;
                    let old = std::mem::take(&mut view.list.workspaces);
                    for path in old {
                        if !order.contains(&path) {
                            order.push(path);
                        }
                    }
                    view.list.workspaces = order;
                    view.list.sort_by = SortBy::Manual;
                },
                cx,
            );
            self.say_resorted(previous, cx);
        }
        // A picked row takes the other picked ones with it.
        let mut picked = self.picked_workspaces(cx);
        let mut together = !row.project && picked.contains(&row.path);
        let mut target = target;
        // A group moves with all its projects, and passes the whole of another group.
        if let Some(dragged) = &row.group {
            let group_of = |path: &Path| {
                let project = self.project_at(path)?;
                project.repository.settings.group.as_ref().map(|g| &g.id)
            };
            let of = |group| shown.iter().filter(move |p| group_of(p) == Some(group));
            picked = of(dragged).cloned().collect();
            together = true;
            if let Some(other) = group_of(target) {
                let at = |path: &PathBuf| shown.iter().position(|p| p == path);
                let down = picked.first().and_then(at) < at(&target.to_path_buf());
                let edge = if down {
                    of(other).next_back()
                } else {
                    of(other).next()
                };
                target = edge.map_or(target, PathBuf::as_path);
            }
        }
        let target = target.to_path_buf();
        let target = target.as_path();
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

    /// Say that a drop made the order the user's own, with the way back, for a while.
    fn say_resorted(&mut self, previous: SortBy, cx: &Context<Self>) {
        let turn = self.next_id();
        self.sidebar.resorted = Some((previous, turn));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESORTED_SAID).await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar.resorted.is_some_and(|(_, said)| said == turn) {
                    this.sidebar.resorted = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The card that says that the sort changed to Manual.
    pub(super) fn resorted_card(&self, cx: &Context<Self>) -> Option<Div> {
        let (previous, _) = self.sidebar.resorted?;
        if self.kept.view.list.sort_by != SortBy::Manual {
            return None;
        }
        let theme = cx.theme();
        let back = Button::new("resorted-back")
            .outline()
            .small()
            .label(trf("Back to {}", &[tr(previous.name())]))
            .on_click(cx.listener(move |this, _, _, cx| this.sort_by(previous, cx)));
        let close = Button::new("resorted-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.resorted = None;
                cx.notify();
            }));
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::BOLD)
                    .child(tr("Sort changed to Manual")),
            )
            .child(close);
        Some(
            div()
                .debug_selector(|| "resorted".to_owned())
                .absolute()
                .left_4()
                .bottom(px(180.))
                .w(px(320.))
                .occlude()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .child(heading.w_full())
                .child(tr("Manual keeps workspaces where you drop them."))
                .child(
                    div()
                        .debug_selector(|| "resorted-back".to_owned())
                        .child(back),
                ),
        )
    }

    /// The row of a workspace can be dragged onto another to be nested under it, to the columns of the board, and to
    /// another place in the list.
    pub(super) fn draggable_workspace(
        row: Stateful<Div>,
        path: &Path,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        draggable(row, path, false, None, true, cx)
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
        draggable(row, path, true, None, true, cx)
    }

    /// As [`Self::draggable_project`], for the heading of a group, whose first project is at `path`.
    pub(super) fn draggable_group(
        &self,
        row: Stateful<Div>,
        path: &Path,
        group: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if self.kept.view.list.project_order != ProjectOrder::Manual {
            return row;
        }
        draggable(row, path, true, Some(group.to_owned()), true, cx)
    }
}

fn draggable(
    row: Stateful<Div>,
    path: &Path,
    project: bool,
    group: Option<String>,
    reorders: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    let heading_of_group = group.is_some();
    let dragged = Row {
        path: path.to_owned(),
        project,
        group,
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
        // A project does not go into a group by being dragged, as in Orca.
        if dragged.project == project && (!heading_of_group || dragged.group.is_some()) {
            style.bg(lit)
        } else {
            style
        }
    })
    .on_drop(cx.listener(move |this, dragged: &Row, _, cx| {
        if dragged.project == project && (!heading_of_group || dragged.group.is_some()) {
            this.drop_row(dragged, &target, cx);
        }
    }))
}
