// Moving panes by dragging them: which side of a pane takes the dragged one, which moves change nothing, and what a
// strip of tabs does with a pane, follow Orca (https://github.com/stablyai/orca), commit 51bdb5677fed:
//   src/renderer/src/lib/pane-manager/pane-layout/pane-drag-reorder.ts
//   src/renderer/src/lib/pane-manager/pane-layout/pane-drag-pointer.ts
//   src/renderer/src/components/terminal-pane/layout/detach/terminal-pane-tab-drag.ts
//   src/renderer/src/components/terminal-pane/layout/detach/terminal-tab-strip-drop-target.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A pane is taken by the line over it: to another place beside the panes, to a tab of its own, or into another tab.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::{Tab, Workbench};
use crate::groups::{Item, Side, nearest_side};
use crate::layout::{Id, Node};
use crate::saved::OnHost;
use crate::status::Status;

/// How near to an end of a tab a pane goes beside it, rather than into it.
const EDGE: f32 = 14.;

/// A pane that is dragged, drawn under the pointer.
#[derive(Clone)]
pub(super) struct DraggedPane {
    pub(super) pane: Id,
    pub(super) title: SharedString,
}

impl Render for DraggedPane {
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

/// What goes with the pane that the agent of a tab runs in.
struct OfAgent {
    status_file: Option<std::path::PathBuf>,
    status: Option<Status>,
    unread: bool,
    agent: Option<String>,
    name: Option<String>,
    idle_since: Option<std::time::Instant>,
    resting: Option<String>,
    chat_name: Option<String>,
}

/// A pane that left its tab.
struct Taken {
    agent: Option<OfAgent>,
    host: Option<OnHost>,
}

impl Workbench {
    /// The pane of the tab that its agent runs in: the one that reports in the file of the tab, or else the first.
    pub(super) fn agent_pane(&self, tab: &Tab) -> Option<Id> {
        let panes = tab.layout.panes();
        let reports = |id: &Id| {
            let file = self
                .panes
                .get(id)
                .and_then(|pane| pane.status_file.as_ref());
            file.is_some() && file == tab.status_file.as_ref()
        };
        let found = panes.iter().copied().find(reports);
        found.or_else(|| panes.first().copied())
    }

    /// The tab of the workspace that is shown that has the pane.
    fn tab_of(&self, pane: Id) -> Option<&Tab> {
        let tabs = self.workspace().tabs.iter();
        tabs.into_iter()
            .find(|tab| tab.layout.panes().contains(&pane))
    }

    /// Whether the pane may leave its tab for the tab `to`, or for one of its own.
    fn may_leave(&self, pane: Id, to: Option<&Tab>) -> bool {
        let Some(from) = self.tab_of(pane) else {
            return false;
        };
        // A pinned tab does not go with its last pane, and a pane stays on its host.
        let emptied = from.layout.panes().len() < 2;
        !(emptied && from.pinned)
            && to.is_none_or(|to| {
                let host = |tab: &Tab| tab.host.as_ref().map(|on| on.host.clone());
                to.id != from.id && host(to) == host(from)
            })
    }

    /// Whether letting go of the pane `source` on this side of the pane `target` changes anything.
    fn can_move(&self, source: Id, target: Id, side: Side) -> bool {
        let (Some(from), Some(to)) = (self.tab_of(source), self.tab_of(target)) else {
            return false;
        };
        if from.id == to.id {
            let moved = from
                .layout
                .moved(source, target, side.direction(), side.before(), 0);
            moved.is_some()
        } else {
            self.may_leave(source, Some(to))
        }
    }

    /// Take the dragged pane over the pane `id`: the half it would take is marked, and letting go moves it there.
    pub(super) fn pane_drop(&self, frame: Div, id: Id, cx: &Context<Self>) -> Div {
        let hint = self
            .drop_hint
            .pane
            .filter(|&(pane, _)| pane == id && cx.has_active_drag())
            .map(|(_, side)| side);
        frame
            .relative()
            .debug_selector(move || format!("pane-{id}"))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPane>, _, cx| {
                    let source = event.drag(cx).pane;
                    let at = event.event.position - event.bounds.origin;
                    let area = event.bounds.size;
                    let side = nearest_side(
                        (at.x.into(), at.y.into()),
                        (area.width.into(), area.height.into()),
                    )
                    .filter(|&side| this.can_move(source, id, side));
                    let hint = side.map(|side| (id, side));
                    let mine = this.drop_hint.pane.is_some_and(|(pane, _)| pane == id);
                    if (hint.is_some() || mine) && this.drop_hint.pane != hint {
                        this.drop_hint.pane = hint;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                if let Some((_, side)) = this.drop_hint.pane.take().filter(|&(pane, _)| pane == id)
                {
                    this.move_pane(dragged.pane, id, side, window, cx);
                }
                cx.notify();
            }))
            .children(hint.map(|side| {
                let part = div()
                    .debug_selector(move || format!("pane-drop-{side:?}"))
                    .absolute()
                    .bg(cx.theme().drop_target)
                    .border_2()
                    .border_color(cx.theme().drag_border);
                match side {
                    Side::Left => part.top_0().bottom_0().left_0().w(relative(0.5)),
                    Side::Right => part.top_0().bottom_0().right_0().w(relative(0.5)),
                    Side::Up => part.top_0().left_0().right_0().h(relative(0.5)),
                    Side::Down => part.bottom_0().left_0().right_0().h(relative(0.5)),
                }
            }))
    }

    /// Put the pane `source` on this side of the pane `target`, which may be of another tab.
    pub(super) fn move_pane(
        &mut self,
        source: Id,
        target: Id,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_move(source, target, side) {
            return;
        }
        let split = self.next_id();
        let (Some(from), Some(to)) = (
            self.tab_of(source).map(|tab| tab.id),
            self.tab_of(target).map(|tab| tab.id),
        ) else {
            return;
        };
        let taken = (from != to).then(|| self.take_pane(source)).flatten();
        let tabs = &mut self.workspace_mut().tabs;
        let Some(tab) = tabs.iter_mut().find(|tab| tab.id == to) else {
            return;
        };
        if from == to {
            let moved = tab
                .layout
                .moved(source, target, side.direction(), side.before(), split);
            if let Some(layout) = moved {
                tab.layout = layout;
            }
        } else {
            tab.layout
                .split_at(target, side.direction(), source, split, side.before());
        }
        tab.active = source;
        tab.zoomed = false;
        if let Some(Taken {
            agent: Some(agent), ..
        }) = taken
            && tab.status_file.is_none()
        {
            give(tab, agent);
        }
        self.show_tab_of(source, window, cx);
    }

    /// Move the pane `source` into the tab `id`, beside its current pane.
    pub(super) fn pane_to_tab(
        &mut self,
        source: Id,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.workspace().tabs.iter().find(|tab| tab.id == id);
        if let Some(target) = target.map(|tab| tab.active) {
            self.move_pane(source, target, Side::Right, window, cx);
        }
    }

    /// Give the pane `source` a tab of its own, at this place of the strip of a group.
    pub(super) fn pane_to_new_tab(
        &mut self,
        source: Id,
        group: Id,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_leave(source, None) {
            return;
        }
        let Some(from) = self.tab_of(source) else {
            return;
        };
        // A tab of one pane is that pane: it is the tab that moves.
        if from.layout.panes().len() < 2 {
            let item = Item::Terminal(from.id);
            self.move_item(item, group, at, window, cx);
            return;
        }
        let Some(taken) = self.take_pane(source) else {
            return;
        };
        let id = self.next_id();
        let mut tab = Tab {
            id,
            status_file: None,
            status: None,
            unread: false,
            agent: None,
            idle_since: None,
            resting: None,
            to_resume: false,
            name: None,
            custom_title: None,
            chat_name: None,
            host: taken.host,
            layout: Node::Pane(source),
            active: source,
            zoomed: false,
            pinned: false,
            color: None,
            cleared: None,
        };
        if let Some(agent) = taken.agent {
            give(&mut tab, agent);
        }
        self.workspace_mut().tabs.push(tab);
        self.move_item(Item::Terminal(id), group, at, window, cx);
        self.show_tab_of(source, window, cx);
    }

    fn show_tab_of(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &self.workspace().tabs;
        if let Some(index) = tabs
            .iter()
            .position(|tab| tab.layout.panes().contains(&pane))
        {
            self.show_tab(index, window, cx);
            self.remember();
        }
    }

    /// Take the pane out of its tab, which goes with its last one. The terminal runs on.
    fn take_pane(&mut self, id: Id) -> Option<Taken> {
        let own = self.panes.get(&id)?.status_file.clone();
        let at = self.active;
        let workspace = &mut self.workspaces[at];
        let index = workspace
            .tabs
            .iter()
            .position(|tab| tab.layout.panes().contains(&id))?;
        let tab = &mut workspace.tabs[index];
        let runs_the_agent = tab.status_file.is_some() && tab.status_file == own;
        let mut host = tab.host.clone();
        let agent = runs_the_agent.then(|| {
            if let Some(on) = &mut tab.host {
                on.agent = None;
            }
            OfAgent {
                status_file: tab.status_file.take(),
                status: tab.status.take(),
                unread: std::mem::take(&mut tab.unread),
                agent: tab.agent.take(),
                name: tab.name.take(),
                idle_since: tab.idle_since.take(),
                resting: tab.resting.take(),
                chat_name: tab.chat_name.take(),
            }
        });
        if !runs_the_agent && let Some(on) = &mut host {
            on.agent = None;
        }
        let place = tab.layout.panes().iter().position(|&p| p == id)?;
        if let Some(layout) = tab.layout.clone().without(id) {
            if tab.active == id {
                let panes = layout.panes();
                tab.active = panes[place.saturating_sub(1).min(panes.len() - 1)];
                tab.zoomed = false;
            }
            tab.layout = layout;
        } else {
            workspace.tabs.remove(index);
            if index < workspace.current || workspace.current == workspace.tabs.len() {
                workspace.current = workspace.current.saturating_sub(1);
            }
        }
        Some(Taken { agent, host })
    }

    /// What a tab of terminals does with a pane that is let go on it: near its ends the pane gets a tab of its own
    /// there, and in its middle it joins this one.
    pub(super) fn drop_pane_on_tab(
        &mut self,
        source: Id,
        (group, place): (Id, usize),
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self
            .workspace()
            .groups
            .get(group)
            .and_then(|group| group.scroll.bounds_for_item(place));
        let x = window.mouse_position().x;
        let middle = bounds.is_some_and(|bounds| {
            let edge = px(EDGE).min(bounds.size.width * 0.2);
            x >= bounds.left() + edge && x <= bounds.right() - edge
        });
        let own = self.tab_of(source).is_some_and(|tab| tab.id == id);
        if middle && !own {
            self.pane_to_tab(source, id, window, cx);
        } else {
            let after = bounds.is_some_and(|bounds| x > bounds.center().x);
            self.pane_to_new_tab(source, group, place + usize::from(after), window, cx);
        }
    }
}

fn give(tab: &mut Tab, agent: OfAgent) {
    tab.status_file = agent.status_file;
    tab.status = agent.status;
    tab.unread = agent.unread;
    tab.agent = agent.agent;
    tab.name = agent.name;
    tab.idle_since = agent.idle_since;
    tab.resting = agent.resting;
    tab.chat_name = agent.chat_name;
}
