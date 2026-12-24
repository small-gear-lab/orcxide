// The groups of tabs side by side, the menu that moves a tab into a new split, closing a split and what its texts say
// follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/tab-group/TabGroupSplitNodeTree.tsx
//   src/renderer/src/components/tab-group/panel/TabGroupPaneActionsMenu.tsx
//   src/renderer/src/components/tab-group/workspace-model/useTabGroupCloseScopeCommands.ts
//   src/renderer/src/components/tab-bar/pane-actions/TabWorkspaceLayoutMenuSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The tab groups of the workspace that is shown.
//!
//! The focused group shows what the window says is in front: its current terminal, its file or a chat. The others
//! keep showing what they did. [`Workbench::sync_groups`] brings the two in line after a change.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::*;

use super::{Overlay, Workbench};
use crate::groups::{Group, Item, Side};
use crate::i18n::tr;
use crate::layout::{Direction, Id, Node};

impl Workbench {
    /// Whether a page takes the place of the tabs and what they show.
    pub(super) const fn covers(&self) -> bool {
        self.cleanup.is_some()
            || !matches!(
                self.overlay,
                None | Some(Overlay::File | Overlay::Chat | Overlay::Guide)
            )
    }

    /// Whether the groups are drawn side by side.
    pub(super) fn split_shown(&self) -> bool {
        self.workspace().groups.is_split() && !self.covers()
    }

    /// Whether the terminal tab is one the user sees, in front or in another group.
    pub(super) fn on_screen(&self, at: usize, index: usize) -> bool {
        let workspace = &self.workspaces[at];
        let shown = |group: &Group| {
            let tab = workspace.tabs.get(index);
            tab.is_some_and(|tab| group.shown == Some(Item::Terminal(tab.id)))
        };
        at == self.active
            && (index == workspace.current
                || self.split_shown() && workspace.groups.iter().any(shown))
    }

    /// The tab that is in front in the focused group, when no page covers it.
    pub(super) fn front_item(&self) -> Option<Item> {
        let terminal = || self.tab().map(|tab| Item::Terminal(tab.id));
        let file = || self.shown_here().map(Item::File);
        match self.overlay {
            Some(Overlay::File) => self.file().map(|file| Item::File(file.id)),
            None | Some(Overlay::Chat | Overlay::Guide) => terminal().or_else(file),
            Some(_) => None,
        }
    }

    /// The tabs that there are in the workspace that is shown.
    fn items_here(&self) -> Vec<Item> {
        let terminals = self.workspace().tabs.iter();
        terminals
            .map(|tab| Item::Terminal(tab.id))
            .chain(self.files_here().map(|file| Item::File(file.id)))
            .collect()
    }

    /// Bring the groups in line with what there is and what is in front.
    pub(super) fn sync_groups(&mut self) {
        let here = self.items_here();
        let groups = &mut self.workspaces[self.active].groups;
        // The tab in front of the focused group went: its neighbor in the strip takes its place.
        if let Some(next) = groups.retain(|item| here.contains(&item)) {
            self.bring_forward(next);
        }
        for item in here {
            self.workspaces[self.active].groups.add(item);
        }
        if let Some(front) = self.front_item() {
            let chat = self.overlay == Some(Overlay::Chat);
            self.workspaces[self.active].groups.show(front, chat);
        }
    }

    /// Make a tab the one that is in front, as far as no page covers it.
    fn bring_forward(&mut self, item: Item) {
        let paged = self.covers();
        let groups = &self.workspace().groups;
        let chat = groups
            .of(item)
            .and_then(|id| groups.get(id))
            .is_some_and(|group| group.chat && group.shown == Some(item));
        let front = match item {
            Item::Terminal(id) => {
                let workspace = self.workspace_mut();
                let Some(at) = workspace.tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                workspace.current = at;
                let chatting = chat && self.chat_is_of(&self.workspace().tabs[at]);
                chatting.then_some(Overlay::Chat)
            }
            Item::File(id) => {
                self.shown_file = Some(id);
                Some(Overlay::File)
            }
        };
        if !paged {
            self.overlay = front;
        }
    }

    /// Give a group the focus, with what it shows.
    pub(super) fn focus_group(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let groups = &mut self.workspace_mut().groups;
        if groups.focused_id() == id {
            return;
        }
        groups.focus(id);
        self.bring_focused_forward();
        self.focus_active(window, cx);
    }

    /// What the focused group shows is what is in front.
    pub(super) fn bring_focused_forward(&mut self) {
        let shown = self.workspace().groups.focused().and_then(|g| g.shown);
        if let Some(item) = shown {
            self.bring_forward(item);
        }
    }

    /// Put a tab at this place of the strip of a group.
    pub(super) fn move_item(
        &mut self,
        item: Item,
        to: Id,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_groups();
        self.workspace_mut().groups.place(item, to, at);
        self.after_move(window, cx);
    }

    /// Move a tab into a new group beside `target`.
    pub(super) fn move_to_split(
        &mut self,
        item: Item,
        target: Id,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_groups();
        if self.workspace_mut().groups.split(item, target, side) {
            self.after_move(window, cx);
        }
    }

    fn after_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.order_tabs();
        self.bring_focused_forward();
        self.focus_active(window, cx);
    }

    /// Keep the terminal tabs in the order of the strips, which is the order they come back in.
    fn order_tabs(&mut self) {
        let workspace = &mut self.workspaces[self.active];
        let order: Vec<Item> = workspace
            .groups
            .iter()
            .flat_map(|group| group.items.iter().copied())
            .collect();
        let current = workspace.tabs.get(workspace.current).map(|tab| tab.id);
        workspace.tabs.sort_by_key(|tab| {
            let at = order.iter().position(|&i| i == Item::Terminal(tab.id));
            at.unwrap_or(order.len())
        });
        if let Some(at) = workspace.tabs.iter().position(|t| Some(t.id) == current) {
            workspace.current = at;
        }
    }

    /// Close every tab of a group, asking as closing each would. A group goes with its last tab.
    pub(super) fn close_group(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace();
        let Some(group) = workspace.groups.get(id) else {
            return;
        };
        let (mut panes, mut files) = (Vec::new(), Vec::new());
        for &item in &group.items {
            match item {
                Item::Terminal(id) => {
                    let tab = workspace.tabs.iter().find(|tab| tab.id == id);
                    panes.extend(tab.into_iter().flat_map(|tab| tab.layout.panes()));
                }
                Item::File(id) => files.push(id),
            }
        }
        // First what runs, then what is not saved: the terminals stay while the user may still cancel.
        self.request_stop(&panes.clone(), window, cx, move |this, window, cx| {
            let panes = panes.clone();
            let terminals = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if !panes.is_empty() {
                    this.close_panes(&panes, window, cx);
                }
            };
            if files.is_empty() {
                terminals(this, window, cx);
            } else {
                this.close_files_then(files.clone(), std::rc::Rc::new(terminals), window, cx);
            }
        });
    }

    /// The group at the top right, whose strip has the button of the right sidebar.
    fn top_right(node: &Node) -> Id {
        match node {
            Node::Pane(id) => *id,
            Node::Split {
                direction,
                children,
                ..
            } => {
                let child = match direction {
                    Direction::Right => children.last(),
                    Direction::Down => children.first(),
                };
                child.map_or(0, Self::top_right)
            }
        }
    }

    pub(super) fn has_side_button(&self, group: Id) -> bool {
        let groups = &self.workspace().groups;
        !self.split_shown() || Self::top_right(groups.layout()) == group
    }

    /// The groups side by side.
    pub(super) fn group_tree(&self, node: &Node, cx: &Context<Self>) -> AnyElement {
        match node {
            Node::Pane(id) => self.group_column(*id, cx),
            Node::Split {
                id,
                direction,
                children,
                sizes,
            } => {
                let split = *id;
                // Each workspace numbers its own splits.
                let name = SharedString::from(format!("groups-{}-{split}", self.active));
                let resizable = match direction {
                    Direction::Right => h_resizable(name),
                    Direction::Down => v_resizable(name),
                };
                let workbench = cx.weak_entity();
                resizable
                    .on_resize(move |state, _, cx| {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let sizes: Vec<u32> = state
                            .read(cx)
                            .sizes()
                            .iter()
                            .map(|size| size.as_f32().round() as u32)
                            .collect();
                        // The window is gone only when nothing is left to remember.
                        let _ = workbench.update(cx, |this, _| {
                            if this.workspace_mut().groups.resize(split, &sizes) {
                                this.remember();
                            }
                        });
                    })
                    .children(children.iter().enumerate().map(|(at, child)| {
                        let panel = resizable_panel().child(self.group_tree(child, cx));
                        match sizes.get(at) {
                            #[allow(clippy::cast_precision_loss)]
                            Some(&size) => panel.size(px(size as f32)),
                            None => panel,
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    /// The strip of a group and what it shows below.
    fn group_column(&self, id: Id, cx: &Context<Self>) -> AnyElement {
        let Some(group) = self.workspace().groups.get(id) else {
            return div().into_any_element();
        };
        let focused = self.workspace().groups.focused_id() == id;
        div()
            .id(("tab-group", id))
            .debug_selector(move || format!("tab-group-{id}"))
            .size_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(cx.theme().border)
            // Before what is pressed there hears of it: it acts on the tab in front.
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                this.focus_group(id, window, cx);
            }))
            .child(self.tab_bar(group, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.group_body(group, focused, cx)),
            )
            .into_any_element()
    }

    fn group_body(&self, group: &Group, focused: bool, cx: &Context<Self>) -> AnyElement {
        match group.shown {
            Some(Item::File(id)) => self.files_here().find(|file| file.id == id).map_or_else(
                || div().into_any_element(),
                |file| self.file_view_of(file, focused, cx),
            ),
            Some(Item::Terminal(id)) => {
                let tabs = &self.workspace().tabs;
                let Some(tab) = tabs.iter().find(|tab| tab.id == id) else {
                    return div().into_any_element();
                };
                if group.chat && self.chat_is_of(tab) {
                    return self.chat_view(cx);
                }
                div()
                    .size_full()
                    .child(self.terminals(tab, cx))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    /// The button of the strip of a group for what is done with the group.
    pub(super) fn group_menu(id: Id, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new("pane-actions")
            .debug_selector(move || format!("pane-actions-{id}"))
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .tooltip(tr("Pane Actions"))
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let workbench = workbench.clone();
                menu.item(
                    PopupMenuItem::new(tr("Close split pane"))
                        .icon(IconName::X)
                        .on_click(move |_, window, cx| {
                            // The window is gone with its last tab.
                            let _ =
                                workbench.update(cx, |this, cx| this.close_group(id, window, cx));
                        }),
                )
            })
    }

    /// The entry of the menu of a tab that moves it into a new split.
    pub(super) fn split_entries(
        workbench: &WeakEntity<Self>,
        item: Item,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let groups = &this.read(cx).workspace().groups;
        let Some(group) = groups.of(item).and_then(|id| groups.get(id)) else {
            return menu;
        };
        let (id, alone) = (group.id, group.items.len() < 2);
        if alone {
            return menu;
        }
        let workbench = workbench.clone();
        menu.submenu(tr("Move Tab to Split"), window, cx, move |menu, _, _| {
            [
                ("Right", IconName::ArrowRight, Side::Right),
                ("Left", IconName::ArrowLeft, Side::Left),
                ("Down", IconName::ArrowDown, Side::Down),
                ("Up", IconName::ArrowUp, Side::Up),
            ]
            .into_iter()
            .fold(menu, |menu, (label, icon, side)| {
                let workbench = workbench.clone();
                menu.item(PopupMenuItem::new(tr(label)).icon(icon).on_click(
                    move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.move_to_split(item, id, side, window, cx);
                        });
                    },
                ))
            })
        })
    }
}
