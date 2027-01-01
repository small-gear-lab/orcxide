// The application menu of the title bar, its entries and their order follow Orca (https://github.com/stablyai/orca),
// commit ac959917b:
//   src/renderer/src/app-shell/chrome/TitlebarLeftControls.tsx
//   src/main/menu/register-app-menu.ts
//   src/main/menu/app-menu-quit-item.ts
//   src/main/menu/app-menu-window.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu that Orca has at the left of its title bar: File, Edit, View, Window and Help.

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::keybound::{AppZoomIn, AppZoomOut, AppZoomReset, ToggleFullScreen, ToggleStatusBar};
use super::quit::{Quit, QuitCompletely};
use super::windows::{Destination, MAIN, Moved};
use super::{JumpTo, ShowSettings, ToggleRightSidebar, ToggleSidebar, Workbench};
use crate::i18n::tr;
use crate::terminal_view;

/// An entry that does something to the workbench.
fn entry(
    workbench: &WeakEntity<Workbench>,
    label: &'static str,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
        let _ = workbench.update(cx, |this, cx| run(this, window, cx));
    })
}

/// An entry of the Edit menu: what has the keys does what is its own of the two, a field or a terminal.
fn editing(
    focus: Option<&FocusHandle>,
    label: &'static str,
    field: impl Action + Clone,
    terminal: Option<Box<dyn Action>>,
) -> PopupMenuItem {
    let focus = focus.cloned();
    PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
        if let Some(focus) = &focus {
            focus.focus(window, cx);
        }
        window.dispatch_action(Box::new(field.clone()), cx);
        if let Some(action) = &terminal {
            window.dispatch_action(action.boxed_clone(), cx);
        }
    })
}

fn edit_menu(menu: PopupMenu, focus: Option<&FocusHandle>) -> PopupMenu {
    menu.item(editing(focus, "Undo", input::Undo, None))
        .item(editing(focus, "Redo", input::Redo, None))
        .separator()
        .item(editing(focus, "Cut", input::Cut, None))
        .item(editing(
            focus,
            "Copy",
            input::Copy,
            Some(Box::new(terminal_view::CopySelection)),
        ))
        .item(editing(
            focus,
            "Paste",
            input::Paste,
            Some(Box::new(terminal_view::Paste)),
        ))
        .item(editing(
            focus,
            "Select All",
            input::SelectAll,
            Some(Box::new(terminal_view::SelectAll)),
        ))
}

impl Workbench {
    /// The button that opens the application menu.
    pub(super) fn app_menu_button(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new("app-menu")
            .debug_selector(|| "app-menu".to_owned())
            .icon(IconName::Ellipsis)
            .ghost()
            .small()
            .tooltip(tr("Application menu"))
            .dropdown_menu(move |menu, window, cx| Self::app_menu(&workbench, menu, window, cx))
    }

    fn app_menu(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let focus = window.focused(cx);
        let menu = match &focus {
            Some(focus) => menu.action_context(focus.clone()),
            None => menu,
        };
        let context = focus.clone();
        let within = move |menu: PopupMenu| match &context {
            Some(focus) => menu.action_context(focus.clone()),
            None => menu,
        };
        let view = workbench.clone();
        let shown = within.clone();
        let windows = workbench.clone();
        let help = workbench.clone();
        menu.submenu(tr("File"), window, cx, move |menu, _, _| {
            within(menu)
                .menu(tr("Settings"), Box::new(ShowSettings))
                .separator()
                .menu(tr("Quit Completely..."), Box::new(QuitCompletely))
                .menu(tr("Exit"), Box::new(Quit))
        })
        .submenu(tr("Edit"), window, cx, move |menu, _, _| {
            edit_menu(menu, focus.as_ref())
        })
        .submenu(tr("View"), window, cx, move |menu, window, cx| {
            let appearance = view.clone();
            let inside = shown.clone();
            let browsing = view
                .upgrade()
                .is_some_and(|w| w.read(cx).view_shown(crate::groups::Item::Browser));
            let tools = view.clone();
            shown(menu)
                .menu(tr("Reset Size"), Box::new(AppZoomReset))
                .menu(tr("Zoom In"), Box::new(AppZoomIn))
                .menu(tr("Zoom Out"), Box::new(AppZoomOut))
                .separator()
                .menu(tr("Open Worktree Palette"), Box::new(JumpTo))
                .separator()
                .menu(tr("Toggle Full Screen"), Box::new(ToggleFullScreen))
                .when(browsing, |menu| {
                    menu.item(entry(
                        &tools,
                        "Toggle Developer Tools",
                        |this, window, cx| this.toggle_developer_tools(window, cx),
                    ))
                })
                .separator()
                .submenu(tr("Appearance"), window, cx, move |menu, _, cx| {
                    Self::appearance_menu(&appearance, inside(menu), cx)
                })
        })
        .submenu(tr("Window"), window, cx, move |menu, _, cx| {
            Self::window_menu(&windows, menu, cx)
        })
        .submenu(tr("Help"), window, cx, move |menu, _, _| {
            menu.item(entry(
                &help,
                "Getting Started with Orcxide",
                |this, window, cx| {
                    this.show_setup_guide(None, window, cx);
                },
            ))
            .item(entry(&help, "Explore Orcxide", |this, window, cx| {
                this.show_feature_tour(window, cx);
            }))
            .separator()
            .item(entry(&help, "Report Crash...", |this, window, cx| {
                this.report_crash(window, cx);
            }))
            .item(entry(&help, "About Orcxide", |_, window, cx| {
                let version = crate::updates::CURRENT;
                drop(window.prompt(PromptLevel::Info, "Orcxide", Some(version), &[tr("OK")], cx));
            }))
            .item(entry(&help, "Check for Updates...", |this, window, cx| {
                this.check_for_updates_in_settings(window, cx);
            }))
            .item(entry(&help, "Restart orcxide", |this, _, cx| {
                this.restart(cx);
            }))
        })
    }

    fn appearance_menu(workbench: &WeakEntity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let prefs = &this.read(cx).prefs;
        let hidden = (prefs.hidden.tasks, prefs.hidden.automations);
        let (status, name) = (prefs.hidden.status_bar, prefs.hidden.app_name);
        let switch = |label: &'static str, on: bool, key: &'static str| {
            entry(workbench, label, move |this, window, cx| {
                this.change_setting(key, None, window, cx);
            })
            .checked(on)
        };
        menu.menu(tr("Toggle Left Sidebar"), Box::new(ToggleSidebar))
            .menu(tr("Toggle Right Sidebar"), Box::new(ToggleRightSidebar))
            .menu_with_check(tr("Show Status Bar"), !status, Box::new(ToggleStatusBar))
            .separator()
            .item(switch(
                "Show Tasks Button",
                !hidden.0,
                "appearance.show_tasks_button",
            ))
            .item(switch(
                "Show Automations Button",
                !hidden.1,
                "appearance.show_automations_button",
            ))
            .item(switch(
                "Show Titlebar App Name",
                !name,
                "appearance.show_titlebar_app_name",
            ))
    }

    fn window_menu(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        cx: &Context<PopupMenu>,
    ) -> PopupMenu {
        let menu = menu
            .item(PopupMenuItem::new(tr("Minimize")).on_click(|_, window, _| {
                window.minimize_window();
            }))
            .item(PopupMenuItem::new(tr("Zoom")).on_click(|_, window, _| {
                window.zoom_window();
            }))
            .separator();
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let held = this.read(cx);
        let secondary = held.is_secondary();
        let tab = held.tab().map(|tab| Moved::Tab(tab.id));
        let path = held
            .workspaces
            .get(held.active)
            .filter(|w| !w.tabs.is_empty())
            .map(|w| Moved::Workspace(w.path.clone()));
        let can = |moved: &Option<Moved>| {
            moved
                .as_ref()
                .is_some_and(|moved| held.refuses_to_move(moved, cx).is_none())
        };
        let (can_path, can_tab) = (can(&path), can(&tab));
        let number = held.number();
        let mut others = held.destinations(cx);
        if secondary {
            others.push((number, held.name_of_held(held)));
        }
        others.retain(|(number, _)| *number != MAIN);
        others.sort_by_key(|(number, _)| *number);
        others.insert(0, (MAIN, tr("Main Window").to_owned()));
        let moving = |label: &'static str, moved: Option<Moved>, can: bool| {
            entry(workbench, label, move |this, _, cx| {
                if let Some(moved) = moved.clone() {
                    this.move_to_window(moved, Destination::New, cx);
                }
            })
            .disabled(!can)
        };
        let mut menu = menu
            .item(moving("Move Workspace to New Window", path, can_path))
            .item(moving("Move Tab to New Window", tab, can_tab))
            .item(
                entry(workbench, "Move to Main Window", |this, _, cx| {
                    this.give_back(cx);
                })
                .disabled(!secondary),
            )
            .separator();
        for (other, name) in others {
            let workbench = workbench.clone();
            let item = PopupMenuItem::new(name).checked(other == number);
            menu = menu.item(item.on_click(move |_, _, cx| {
                let _ = workbench.update(cx, |this, cx| this.show_window(other, cx));
            }));
        }
        menu
    }
}
