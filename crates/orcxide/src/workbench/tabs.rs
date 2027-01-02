// The entries of the menu of a tab, the renaming of one and what a closed one comes back with follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/tab-bar/terminal-tabs/SortableTabContextMenu.tsx
//   src/renderer/src/components/tab-bar/terminal-tabs/use-sortable-tab-rename.ts
//   src/renderer/src/store/terminals/tabs/recently-closed-terminal-tabs.ts
// and, at commit 51bdb5677fed:
//   src/renderer/src/components/tab-bar/pane-actions/TerminalTabSplitMenuSection.tsx
//   src/renderer/src/components/tab-bar/pane-actions/CopyTabIdMenuItem.tsx
//   src/renderer/src/components/tab-bar/pane-actions/tab-reference.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is done with the tabs as a whole: moving, renaming, closing the others and bringing a closed one back.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use super::windows::Moved;
use crate::groups::Item;
use crate::i18n::tr;
use crate::layout::{Direction, Id};

/// How many closed tabs of a workspace can be brought back.
const KEPT: usize = 10;

/// A tab that the user closed.
pub(super) struct Closed {
    workspace: Option<PathBuf>,
    /// The group it was in, and its place in the strip.
    group: Id,
    index: usize,
    custom_title: Option<String>,
    /// Where its shell was.
    directory: Option<PathBuf>,
    pinned: bool,
    color: Option<String>,
}

/// What gets a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Named {
    Tab(Id),
    Pane(Id),
    /// The file of a tab, which is renamed on disk.
    File(Id),
}

/// The name of a tab or a pane while it is typed.
pub(super) struct Rename {
    pub(super) of: Named,
    pub(super) input: Entity<InputState>,
    /// What the field held at first.
    initial: String,
    _events: Subscription,
}

/// A tab that is dragged, drawn under the pointer.
#[derive(Clone)]
pub(super) struct Dragged {
    pub(super) item: Item,
    pub(super) title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .bg(cx.theme().muted)
            .text_color(cx.theme().foreground)
            .child(self.title.clone())
    }
}

impl Workbench {
    /// What the menu of a right click on the tab `id` offers.
    pub(super) fn tab_menu(
        workbench: &WeakEntity<Self>,
        id: Id,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let beside = this.tabs_beside(id);
        let alone = (this.workspace().tabs.iter())
            .all(|tab| tab.id == id || tab.pinned || !beside.contains(&tab.id));
        let none_closed = this.closed_to_reopen().is_none();
        let tab = this.workspace().tabs.iter().find(|tab| tab.id == id);
        let chats = tab.is_some_and(Self::can_chat);
        let chatting = tab.is_some_and(|tab| this.chat_pane_of(tab).is_some());
        let item = |label: &'static str,
                    run: fn(&mut Self, Id, &mut Window, &mut Context<Self>)| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                // The window is gone with its last tab.
                let _ = workbench.update(cx, |this, cx| run(this, id, window, cx));
            })
        };
        let held = this.held_conversation(id);
        let moves = held.map(|held| held.structured);
        let kept = tab.is_some_and(|tab| this.holds_kept_worker(tab));
        let pinned = tab.is_some_and(|tab| tab.pinned);
        let color = tab.and_then(|tab| tab.color.clone());
        let pin = if pinned { "Unpin Tab" } else { "Pin Tab" };
        let menu = Self::split_terminal_entries(workbench, id, menu, window, cx).separator();
        let menu = menu
            .item(item(pin, Self::toggle_tab_pin))
            .when(kept, |menu| {
                menu.item(item("Allow Auto-Close", Self::allow_auto_close))
            })
            .item(item("Copy Tab ID", Self::copy_tab_id))
            .separator()
            .item(item("Close", Self::close_tab))
            .item(item("Close Others", Self::close_other_tabs).disabled(alone))
            .separator()
            .when(chats, |menu| {
                let label = if chatting {
                    "Show terminal"
                } else {
                    "Switch to chat view"
                };
                menu.item(item(label, Self::switch_view))
            })
            .when(moves == Some(false), |menu| {
                menu.item(item("Resume in New Chat", Self::resume_in_chat))
            })
            .when(moves == Some(true), |menu| {
                menu.item(item("Open a copy in terminal", Self::copy_to_terminal))
            })
            .item(item("Change Title", Self::rename_tab))
            .item(Self::color_row(workbench, id, color))
            .item(
                item("Reopen Closed Tab", |this, _, window, cx| {
                    this.reopen_closed_tab(window, cx);
                })
                .disabled(none_closed),
            );
        let menu = Self::moved_entries(workbench, Moved::Tab(id), menu.separator(), window, cx);
        let menu = Self::move_entry(workbench, Item::Terminal(id), menu, cx);
        Self::split_entries(workbench, Item::Terminal(id), menu.separator(), window, cx)
    }

    /// The entry of the menu of a terminal tab that splits its current pane.
    fn split_terminal_entries(
        workbench: &WeakEntity<Self>,
        id: Id,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let workbench = workbench.clone();
        menu.submenu(tr("Split terminal"), window, cx, move |menu, _, _| {
            [
                ("Split Pane Right", IconName::Columns2, Direction::Right),
                ("Split Pane Down", IconName::Rows2, Direction::Down),
            ]
            .into_iter()
            .fold(menu, |menu, (label, icon, direction)| {
                let workbench = workbench.clone();
                menu.item(PopupMenuItem::new(tr(label)).icon(icon).on_click(
                    move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.split_tab(id, direction, window, cx);
                        });
                    },
                ))
            })
        })
    }

    /// Split the current pane of the tab `id`, which is brought to the front for that.
    fn split_tab(
        &mut self,
        id: Id,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = &self.workspace().tabs;
        if let Some(index) = tabs.iter().position(|tab| tab.id == id) {
            self.show_tab(index, window, cx);
            self.split(direction, window, cx);
        }
    }

    /// Put what names the tab on the clipboard, in Orca's form.
    fn copy_tab_id(&mut self, id: Id, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.copied_tab_id(id);
        self.copy_tab_reference(format!("orcxideTabId: {id}\ntabKind: terminal"), cx);
    }

    pub(super) fn copy_tab_reference(&mut self, reference: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(reference));
        self.sidebar.report(tr("Tab ID copied").to_owned());
        cx.notify();
    }

    /// Show the agent of the tab `id` as a chat, or as its terminal again.
    fn switch_view(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &self.workspace().tabs;
        let Some(index) = tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let chatting = self.chat_pane_of(&self.workspace().tabs[index]).is_some();
        let agent = self.agent_pane(&self.workspace().tabs[index]);
        self.show_tab(index, window, cx);
        if chatting {
            self.leave_chat(window, cx);
        } else if let Some(pane) = agent {
            self.show_chat_of(pane, window, cx);
        }
    }

    fn close_tab(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.workspace().tabs.iter().find(|tab| tab.id == id);
        if let Some(panes) = tab.map(|tab| tab.layout.panes()) {
            self.request_close(panes, window, cx);
        }
    }

    /// The terminal tabs of the group that has the tab `id`, that one among them.
    fn tabs_beside(&self, id: Id) -> Vec<Id> {
        let groups = &self.workspace().groups;
        let group = groups
            .of(Item::Terminal(id))
            .and_then(|group| groups.get(group));
        let Some(group) = group else {
            return vec![id];
        };
        group
            .items
            .iter()
            .filter_map(|&item| match item {
                Item::Terminal(tab) => Some(tab),
                Item::File(_) | Item::Diff | Item::Graph | Item::Browser | Item::Emulator => None,
            })
            .collect()
    }

    /// Close every other tab of the group, asking first about what runs in them.
    fn close_other_tabs(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let beside = self.tabs_beside(id);
        let tabs = &self.workspace().tabs;
        let Some(kept) = tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let panes = tabs
            .iter()
            .filter(|tab| tab.id != id && !tab.pinned && beside.contains(&tab.id))
            .flat_map(|tab| tab.layout.panes())
            .collect();
        self.show_tab(kept, window, cx);
        self.request_close(panes, window, cx);
    }

    /// Take the title of the tab `id` into a field, to be changed.
    pub(super) fn rename_tab(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &self.workspace().tabs;
        let Some((index, tab)) = tabs.iter().enumerate().find(|(_, tab)| tab.id == id) else {
            return;
        };
        let initial = self.tab_title(tab, index, cx);
        self.type_name(Named::Tab(id), initial, window, cx);
    }

    /// Show a field for the name of a tab or a pane, with `initial` in it.
    pub(super) fn type_name(
        &mut self,
        of: Named,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.clone()));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                this.commit_rename(window, cx);
                this.focus_active(window, cx);
            }
            // The keys went elsewhere: keep what was typed.
            InputEvent::Blur => this.commit_rename(window, cx),
            InputEvent::Change | InputEvent::Focus => {}
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.renaming = Some(Rename {
            of,
            input,
            initial,
            _events: events,
        });
        cx.notify();
    }

    fn commit_rename(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(rename) = self.renaming.take() else {
            return;
        };
        let typed = rename.input.read(cx).value().trim().to_owned();
        let id = match rename.of {
            Named::Tab(id) => id,
            Named::Pane(id) => {
                self.title_pane(id, (!typed.is_empty()).then_some(typed), cx);
                return;
            }
            Named::File(id) => {
                // A name that was only looked at renames nothing.
                if typed != rename.initial.trim() {
                    self.rename_file_tab(id, &typed, window, cx);
                }
                cx.notify();
                return;
            }
        };
        let tab = self
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.tabs)
            .find(|tab| tab.id == id);
        // A title that was only looked at stays the one of the terminal.
        if let Some(tab) = tab
            && (tab.custom_title.is_some() || typed != rename.initial.trim())
        {
            tab.custom_title = (!typed.is_empty()).then_some(typed);
            self.remember();
        }
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        self.focus_active(window, cx);
    }

    /// Note the tabs that closing `panes` takes away, so that they can be brought back.
    pub(super) fn note_closed(&mut self, panes: &[Id], cx: &App) {
        let mut noted = Vec::new();
        for workspace in &self.workspaces {
            // The rightmost first, so that bringing them back one by one puts each where it was.
            for (index, tab) in workspace.tabs.iter().enumerate().rev() {
                if !tab.layout.panes().iter().all(|pane| panes.contains(pane)) {
                    continue;
                }
                let item = Item::Terminal(tab.id);
                let groups = &workspace.groups;
                let group = groups.of(item).and_then(|id| groups.get(id));
                noted.push(Closed {
                    workspace: workspace.path.clone(),
                    group: group.map_or(0, |group| group.id),
                    index: group
                        .and_then(|group| group.items.iter().position(|&i| i == item))
                        .unwrap_or(index),
                    custom_title: tab.custom_title.clone(),
                    pinned: tab.pinned,
                    color: tab.color.clone(),
                    directory: self
                        .panes
                        .get(&tab.active)
                        .and_then(|pane| pane.view.read(cx).working_directory()),
                });
            }
        }
        for closed in noted {
            let workspace = closed.workspace.clone();
            self.closed.push(closed);
            let of_it = |c: &Closed| c.workspace == workspace;
            if self.closed.iter().filter(|c| of_it(c)).count() > KEPT
                && let Some(oldest) = self.closed.iter().position(of_it)
            {
                self.closed.remove(oldest);
            }
        }
    }

    /// Where in the list the tab is that would come back now: the last one closed of this workspace, or the very
    /// last one when closing it left its workspace without tabs, which leads away from it.
    fn closed_to_reopen(&self) -> Option<usize> {
        let newest = self.closed.last()?;
        let left_empty = !self
            .workspaces
            .iter()
            .any(|w| w.path == newest.workspace && !w.tabs.is_empty());
        if left_empty {
            return Some(self.closed.len() - 1);
        }
        let here = &self.workspace().path;
        self.closed.iter().rposition(|c| c.workspace == *here)
    }

    /// Bring back a closed tab as a new shell, where the old one was and with the title it was given.
    pub(super) fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closed = loop {
            let Some(at) = self.closed_to_reopen() else {
                return;
            };
            let closed = self.closed.remove(at);
            // The workspace may be removed by now.
            if closed.workspace.as_ref().is_none_or(|path| path.is_dir()) {
                break closed;
            }
        };
        if self.workspace().path != closed.workspace {
            // Not `show_workspace`: that would open a shell of its own in an empty one.
            self.active = self.workspace_of(closed.workspace.clone());
            self.sidebar.reveal();
            self.refresh_side(window, cx);
        }
        let options = SpawnOptions {
            environment: Vec::new(),
            working_directory: closed
                .directory
                .filter(|directory| directory.is_dir())
                .or(closed.workspace),
            ..self.new_shell()
        };
        self.open_tab(options, None, window, cx);
        if let Some(id) = self.tab_mut().map(|tab| {
            tab.custom_title = closed.custom_title;
            tab.pinned = closed.pinned;
            tab.color = closed.color;
            tab.id
        }) {
            let groups = &self.workspace().groups;
            // Its group may be gone: then it stays in the focused one.
            let group = if groups.get(closed.group).is_some() {
                closed.group
            } else {
                groups.focused_id()
            };
            self.move_item(Item::Terminal(id), group, closed.index, window, cx);
        }
    }
}
