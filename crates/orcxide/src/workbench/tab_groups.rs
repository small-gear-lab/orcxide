// The groups of tabs side by side, the menu that moves a tab into a new split, closing a split and what its texts say
// follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/tab-group/TabGroupSplitNodeTree.tsx
//   src/renderer/src/components/tab-group/drag/TabGroupDropOverlay.tsx
//   src/renderer/src/components/tab-group/panel/TabGroupPaneActionsMenu.tsx
//   src/renderer/src/components/tab-group/workspace-model/useTabGroupCloseScopeCommands.ts
//   src/renderer/src/components/tab-bar/pane-actions/TabWorkspaceLayoutMenuSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The tab groups of the workspace that is shown.
//!
//! The focused group shows what the window says is in front: its current terminal, its file or a chat. The others
//! keep showing what they did. [`Workbench::sync_groups`] brings the two in line after a change.

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::frame::pill;
use super::pane_drag::DraggedPane;
use super::tab_card::{Card, url_label, with_card};
use super::tabs::Dragged;
use super::windows::Moved;
use super::{Overlay, Workbench};
use crate::groups::{Group, Item, Side, Zone, drop_zone};
use crate::i18n::tr;
use crate::layout::{Direction, Id, Node};

/// What something that is dragged would take.
#[derive(Default)]
pub(super) struct DropHint {
    /// The group, and the zone of it, that a tab would take.
    item: Option<(Id, Zone)>,
    /// The pane, and the side of it, that a pane would take.
    pub(super) pane: Option<(Id, Side)>,
    /// The strip that moves on while a tab rests on one of its buttons.
    pub(super) strip: Option<super::tab_scroll::Moving>,
}

impl Workbench {
    /// Whether a page takes the place of the tabs and what they show.
    pub(super) const fn covers(&self) -> bool {
        self.cleanup.is_some()
            || !matches!(
                self.overlay,
                None | Some(
                    Overlay::File
                        | Overlay::Diff
                        | Overlay::Graph
                        | Overlay::Browser
                        | Overlay::Emulator
                        | Overlay::Chat
                        | Overlay::Guide
                        | Overlay::SetupGuide
                        | Overlay::FeatureTour
                        | Overlay::StartPage
                )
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
            Some(Overlay::Diff) => Some(Item::Diff),
            Some(Overlay::Graph) => Some(Item::Graph),
            Some(Overlay::Browser) => Some(Item::Browser),
            Some(Overlay::Emulator) => Some(Item::Emulator),
            None
            | Some(
                Overlay::Chat
                | Overlay::Guide
                | Overlay::SetupGuide
                | Overlay::FeatureTour
                | Overlay::StartPage,
            ) => terminal().or_else(file),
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
        if let Some(next) = groups.retain(|item| item.is_view() || here.contains(&item)) {
            self.bring_forward(next);
        }
        for item in here {
            self.workspaces[self.active].groups.add(item);
        }
        if let Some(front) = self.front_item() {
            self.workspaces[self.active].groups.show(front);
        }
        self.settle_chat();
        self.pins_first();
    }

    /// Make a tab the one that is in front, as far as no page covers it.
    pub(super) fn bring_forward(&mut self, item: Item) {
        let paged = self.covers();
        let front = match item {
            Item::Terminal(id) => {
                let workspace = self.workspace_mut();
                let Some(at) = workspace.tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                workspace.current = at;
                // A tab in chat view is shown as one again.
                None
            }
            Item::File(id) => {
                self.shown_file = Some(id);
                Some(Overlay::File)
            }
            Item::Diff => Some(Overlay::Diff),
            Item::Graph => Some(Overlay::Graph),
            Item::Browser => Some(Overlay::Browser),
            Item::Emulator => Some(Overlay::Emulator),
        };
        if !paged {
            self.overlay = front;
        }
    }

    /// Close the tab of the diffs or of the browser. What it showed stays, to be opened again.
    pub(super) fn close_view(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_groups();
        let groups = &mut self.workspace_mut().groups;
        let next = groups.retain(|other| other != item);
        if let Some(next) = next {
            self.bring_forward(next);
        }
        // With no other tab to go to, the terminals or nothing.
        if self.front_item() == Some(item) {
            self.overlay = None;
        }
        if self.is_secondary() && self.is_empty_window() {
            self.leave(window, cx);
            return;
        }
        self.focus_active(window, cx);
    }

    /// Whether a group shows the tab, or it is the one in front.
    pub(super) fn view_shown(&self, item: Item) -> bool {
        self.front_item() == Some(item)
            || item == Item::Browser && self.browser_shown_in_panel()
            || self.split_shown()
                && self
                    .workspace()
                    .groups
                    .iter()
                    .any(|group| group.shown == Some(item))
    }

    /// Read what the diffs and the browser need when a group shows them, as after going to another workspace.
    pub(super) fn ready_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_shown(Item::Diff) {
            self.open_changes(window, cx);
        }
        // It takes the overlay, which stays as it is here.
        if self.view_shown(Item::Graph) && !self.graph_is_read() {
            let front = self.overlay;
            self.open_graph(window, cx);
            self.overlay = front;
        }
        if self.view_shown(Item::Emulator) {
            self.follow_emulator(cx);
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
        self.ready_views(window, cx);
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
        self.pins_first();
        self.order_tabs();
        self.bring_focused_forward();
        self.focus_active(window, cx);
    }

    /// Keep the terminal tabs in the order of the strips, which is the order they come back in.
    pub(super) fn order_tabs(&mut self) {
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
        if self.holds_a_pinned_tab(id) {
            self.confirm_pinned(window, cx, move |this, window, cx| {
                this.close_group_now(id, window, cx);
            });
        } else {
            self.close_group_now(id, window, cx);
        }
    }

    fn holds_a_pinned_tab(&self, id: Id) -> bool {
        let workspace = self.workspace();
        let items = workspace.groups.get(id).into_iter().flat_map(|g| &g.items);
        items.into_iter().any(|&item| match item {
            Item::Terminal(id) => workspace.tabs.iter().any(|t| t.id == id && t.pinned),
            Item::File(id) => self.files.iter().any(|f| f.id == id && f.pinned),
            Item::Diff | Item::Graph | Item::Browser | Item::Emulator => false,
        })
    }

    fn close_group_now(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace();
        let Some(group) = workspace.groups.get(id) else {
            return;
        };
        let (mut panes, mut files, mut views) = (Vec::new(), Vec::new(), Vec::new());
        for &item in &group.items {
            match item {
                Item::Terminal(id) => {
                    let tab = workspace.tabs.iter().find(|tab| tab.id == id);
                    panes.extend(tab.into_iter().flat_map(|tab| tab.layout.panes()));
                }
                Item::File(id) => files.push(id),
                Item::Diff | Item::Graph | Item::Browser | Item::Emulator => views.push(item),
            }
        }
        // First what runs, then what is not saved: the terminals stay while the user may still cancel.
        self.request_stop(&panes.clone(), window, cx, move |this, window, cx| {
            let (panes, views) = (panes.clone(), views.clone());
            let terminals = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                for &view in &views {
                    this.close_view(view, window, cx);
                }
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
            .child(self.drop_body(id, self.group_body(group, focused, cx), cx))
            .into_any_element()
    }

    /// What a group shows, onto which tabs can be dragged: into the group, or into a new one at an edge of it.
    pub(super) fn drop_body(&self, id: Id, content: AnyElement, cx: &Context<Self>) -> Div {
        let hint = self
            .drop_hint
            .item
            .filter(|&(group, _)| group == id && cx.has_active_drag())
            .map(|(_, zone)| zone);
        // A terminal takes the paths itself, and so does a chat.
        let shows = self
            .workspace()
            .groups
            .get(id)
            .and_then(|group| group.shown);
        let body = div();
        let body = if matches!(shows, Some(Item::Terminal(_))) {
            body
        } else {
            Self::takes_files(body, id, cx)
        };
        Self::takes_pages(body, cx)
            .relative()
            .flex_1()
            .min_h_0()
            .debug_selector(move || format!("group-body-{id}"))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                    let item = event.drag(cx).item;
                    let at = event.event.position - event.bounds.origin;
                    let size = event.bounds.size;
                    let zone = this.zone_of(
                        item,
                        id,
                        (at.x.into(), at.y.into()),
                        (size.width.into(), size.height.into()),
                    );
                    this.hint_drop(id, zone, cx);
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                if !this.brought_over(dragged.item, window, cx) {
                    this.drop_on_group(dragged.item, id, window, cx);
                }
            }))
            .child(content)
            .children(hint.map(|zone| Self::drop_overlay(zone, cx)))
    }

    /// What letting go of the tab at this point of a group would do.
    fn zone_of(&self, item: Item, id: Id, at: (f32, f32), bounds: (f32, f32)) -> Option<Zone> {
        let groups = &self.workspace().groups;
        let own = groups.of(item) == Some(id);
        let zone = drop_zone(at, bounds, own)?;
        // What would leave everything where it is, is not offered.
        match zone {
            Zone::Split(side) => groups.can_split(item, id, side).then_some(zone),
            Zone::Into => Some(zone),
        }
    }

    /// Note where the dragged tab would go, as far as the group `id` is concerned.
    fn hint_drop(&mut self, id: Id, zone: Option<Zone>, cx: &mut Context<Self>) {
        let hint = zone.map(|zone| (id, zone));
        let mine = self.drop_hint.item.is_some_and(|(group, _)| group == id);
        if (hint.is_some() || mine) && self.drop_hint.item != hint {
            self.drop_hint.item = hint;
            cx.notify();
        }
    }

    fn drop_on_group(&mut self, item: Item, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        match self.drop_hint.item.take().filter(|&(group, _)| group == id) {
            Some((_, Zone::Into)) => self.move_item(item, id, usize::MAX, window, cx),
            Some((_, Zone::Split(side))) => self.move_to_split(item, id, side, window, cx),
            None => {}
        }
        cx.notify();
    }

    /// The part of a group that the dragged tab would take.
    fn drop_overlay(zone: Zone, cx: &Context<Self>) -> Div {
        let part = div()
            .debug_selector(move || format!("drop-{zone:?}"))
            .absolute()
            .bg(cx.theme().drop_target)
            .border_2()
            .border_color(cx.theme().drag_border);
        let part = match zone {
            Zone::Into => part.inset_0(),
            Zone::Split(Side::Left) => part.top_0().bottom_0().left_0().w(relative(0.5)),
            Zone::Split(Side::Right) => part.top_0().bottom_0().right_0().w(relative(0.5)),
            Zone::Split(Side::Up) => part.top_0().left_0().right_0().h(relative(0.5)),
            Zone::Split(Side::Down) => part.bottom_0().left_0().right_0().h(relative(0.5)),
        };
        let split = matches!(zone, Zone::Split(_));
        part.children(split.then(|| {
            div()
                .absolute()
                .bottom_2()
                .left_2()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .bg(cx.theme().popover)
                .child(tr("New split"))
        }))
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
                div()
                    .size_full()
                    .child(self.terminals(tab, cx))
                    .into_any_element()
            }
            Some(Item::Diff) => self.diff_view(focused, cx).into_any_element(),
            Some(Item::Graph) => self.graph_view(cx),
            Some(Item::Emulator) => self.emulator_view(cx),
            // The one browser of the window is in the floating terminal while that shows it.
            Some(Item::Browser) if self.browser_shown_in_panel() => div().into_any_element(),
            Some(Item::Browser) => self.browser_view(focused, cx),
            None => div().into_any_element(),
        }
    }

    /// The tab of the diffs or of the browser, at the place `place` of a group.
    pub(super) fn view_pill(
        &self,
        item: Item,
        (group, place): (&Group, usize),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let shown = group.shown == Some(item);
        let group = group.id;
        let (name, icon, title) = match item {
            Item::Diff => ("diff-tab", IconName::GitBranch, self.diff_title()),
            Item::Graph => ("graph-tab", IconName::GitBranch, Self::graph_title()),
            Item::Emulator => (
                "emulator-tab",
                IconName::Smartphone,
                SharedString::from(tr("Mobile Emulator")),
            ),
            _ => ("browser-tab", IconName::Globe, self.browser_title()),
        };
        let dragged = Dragged {
            item,
            title: title.clone(),
        };
        let workbench = cx.weak_entity();
        let icon_of_card = icon;
        let program = match item {
            Item::Browser => {
                let url = self.browser_url();
                url.and_then(|url| url_label(&url))
                    .map_or_else(|| tr("Browser").into(), SharedString::from)
            }
            _ => tr("Editor").into(),
        };
        let card = Card {
            title: title.clone(),
            description: None,
            program,
        };
        pill()
            .id(name)
            .debug_selector(move || name.to_owned())
            .max_w_64()
            .overflow_hidden()
            .cursor_pointer()
            .map(|pill| self.pill_look(pill, shown, group, cx))
            .map(|pill| Self::takes_pages(pill, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.go_to_item(item, window, cx);
            }))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.close_view(item, window, cx);
                }
            }))
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                if !this.brought_over(dragged.item, window, cx) {
                    this.move_item(dragged.item, group, place, window, cx);
                }
            }))
            .drag_over::<DraggedPane>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                this.pane_to_new_tab(dragged.pane, group, place, window, cx);
            }))
            .child(Icon::new(icon).size_3p5().flex_none())
            .child(div().overflow_hidden().child(title))
            .child(
                div()
                    .id("close-view")
                    .debug_selector(move || format!("close-{name}"))
                    .flex_none()
                    .cursor_pointer()
                    .child(Icon::new(IconName::X).size_3())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_view(item, window, cx);
                    })),
            )
            .map(|pill| with_card(pill, card, icon_of_card))
            .context_menu(move |menu, window, cx| {
                let close = workbench.clone();
                let mut menu = menu
                    .item(
                        PopupMenuItem::new(tr("Close")).on_click(move |_, window, cx| {
                            let _ = close.update(cx, |this, cx| this.close_view(item, window, cx));
                        }),
                    )
                    .separator();
                if let Some(this) = workbench.upgrade() {
                    let moved = Moved::View(this.read(cx).workspace().path.clone(), item);
                    menu = Self::moved_entries(&workbench, moved, menu, window, cx).separator();
                }
                Self::split_entries(&workbench, item, menu, window, cx)
            })
    }

    /// The button of the strip of a group for what is done with the group.
    pub(super) fn group_menu(
        &self,
        id: Id,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let split = self.split_shown();
        let moved = Moved::Group(self.workspace().path.clone(), id);
        let has_tabs = (self.workspace().groups.get(id)).is_some_and(|g| !g.items.is_empty());
        let movable = has_tabs
            && !self.covers()
            && (!self.would_only_change_windows(&moved) || !self.destinations(cx).is_empty());
        if !split && !movable {
            return None;
        }
        let workbench = cx.weak_entity();
        let button = Button::new("pane-actions")
            .debug_selector(move || format!("pane-actions-{id}"))
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .tooltip(tr("Pane Actions"))
            .dropdown_menu(move |mut menu: PopupMenu, window, cx| {
                let workbench = workbench.clone();
                if movable {
                    menu = Self::moved_entries(&workbench, moved.clone(), menu, window, cx);
                    if split {
                        menu = menu.separator();
                    }
                }
                if !split {
                    return menu;
                }
                menu.item(
                    PopupMenuItem::new(tr("Close split pane"))
                        .icon(IconName::X)
                        .on_click(move |_, window, cx| {
                            // The window is gone with its last tab.
                            let _ =
                                workbench.update(cx, |this, cx| this.close_group(id, window, cx));
                        }),
                )
            });
        Some(button)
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
