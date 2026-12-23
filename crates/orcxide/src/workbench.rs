//! The window: terminals in tabs, each tab split into panes.

use std::collections::HashMap;

use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::{BACKGROUND, FOREGROUND, SpawnOptions};

use crate::config::FontConfig;
use crate::layout::{Direction, Id, Node};
use crate::terminal_view::{PaneEvent, TerminalView};

#[cfg(test)]
mod tests;

const CONTEXT: &str = "Workbench";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        workbench,
        [
            NewTab,
            ClosePane,
            NextTab,
            PreviousTab,
            SplitRight,
            SplitDown,
            NextPane,
            PreviousPane,
            ZoomPane
        ]
    );
}
use keys::{
    ClosePane, NewTab, NextPane, NextTab, PreviousPane, PreviousTab, SplitDown, SplitRight,
    ZoomPane,
};

pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-t", NewTab, context),
        KeyBinding::new("ctrl-shift-w", ClosePane, context),
        // With Shift, some keyboards report the character above the bracket.
        KeyBinding::new("ctrl-shift-]", NextTab, context),
        KeyBinding::new("ctrl-}", NextTab, context),
        KeyBinding::new("ctrl-pagedown", NextTab, context),
        KeyBinding::new("ctrl-shift-[", PreviousTab, context),
        KeyBinding::new("ctrl-{", PreviousTab, context),
        KeyBinding::new("ctrl-pageup", PreviousTab, context),
        KeyBinding::new("ctrl-shift-d", SplitRight, context),
        KeyBinding::new("alt-shift-d", SplitDown, context),
        KeyBinding::new("ctrl-alt-]", NextPane, context),
        KeyBinding::new("ctrl-alt-[", PreviousPane, context),
        KeyBinding::new("ctrl-shift-enter", ZoomPane, context),
    ]);
}

struct Tab {
    id: Id,
    layout: Node,
    /// The pane that has, or had last, the focus.
    active: Id,
    /// Only the active pane is shown.
    zoomed: bool,
}

struct Pane {
    view: Entity<TerminalView>,
    _events: Subscription,
}

pub struct Workbench {
    tabs: Vec<Tab>,
    current: usize,
    panes: HashMap<Id, Pane>,
    last_id: Id,
    font: FontConfig,
}

impl Workbench {
    pub fn new(
        options: SpawnOptions,
        font: FontConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            tabs: Vec::new(),
            current: 0,
            panes: HashMap::new(),
            last_id: 0,
            font,
        };
        this.open_tab(options, window, cx);
        this
    }

    const fn next_id(&mut self) -> Id {
        self.last_id += 1;
        self.last_id
    }

    fn open_pane(
        &mut self,
        options: SpawnOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Id {
        let id = self.next_id();
        let font = self.font.clone();
        let view = cx.new(|cx| TerminalView::new(options, font, window, cx));
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.pane_event(id, *event, window, cx);
        });
        self.panes.insert(
            id,
            Pane {
                view,
                _events: events,
            },
        );
        id
    }

    fn open_tab(&mut self, options: SpawnOptions, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.open_pane(options, window, cx);
        let id = self.next_id();
        self.tabs.push(Tab {
            id,
            layout: Node::Pane(pane),
            active: pane,
            zoomed: false,
        });
        self.show_tab(self.tabs.len() - 1, window, cx);
    }

    /// The shell, in the directory of the active pane.
    fn shell_beside(&self, cx: &App) -> SpawnOptions {
        SpawnOptions {
            command: None,
            working_directory: self
                .active_view()
                .and_then(|view| view.read(cx).working_directory()),
        }
    }

    fn active_view(&self) -> Option<&Entity<TerminalView>> {
        let tab = self.tabs.get(self.current)?;
        self.panes.get(&tab.active).map(|pane| &pane.view)
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view() {
            let view = view.clone();
            view.update(cx, |view, cx| view.focus(window, cx));
        }
        self.name_window(window, cx);
        cx.notify();
    }

    fn name_window(&self, window: &mut Window, cx: &App) {
        let title = self.active_view().map(|view| view.read(cx).title());
        window.set_window_title(title.filter(|t| !t.is_empty()).unwrap_or("orcxide"));
    }

    fn show_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.current = index;
        self.focus_active(window, cx);
    }

    fn step_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let index = around(self.current, step, self.tabs.len());
        self.show_tab(index, window, cx);
    }

    fn split(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.shell_beside(cx);
        let pane = self.open_pane(options, window, cx);
        let split = self.next_id();
        let Some(tab) = self.tabs.get_mut(self.current) else {
            return;
        };
        tab.layout.split(tab.active, direction, pane, split);
        tab.active = pane;
        tab.zoomed = false;
        self.focus_active(window, cx);
    }

    fn step_pane(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.current) else {
            return;
        };
        let panes = tab.layout.panes();
        let at = panes.iter().position(|id| *id == tab.active).unwrap_or(0);
        tab.active = panes[around(at, step, panes.len())];
        self.focus_active(window, cx);
    }

    /// Take a pane away, with its tab when it was the last one there, and the window when that was the last tab.
    fn close_pane(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.layout.panes().contains(&id))
        else {
            return;
        };
        // Dropping the view hangs the program up.
        self.panes.remove(&id);
        let mut tab = self.tabs.remove(index);
        let at = tab
            .layout
            .panes()
            .iter()
            .position(|p| *p == id)
            .unwrap_or(0);
        if let Some(layout) = tab.layout.clone().without(id) {
            if tab.active == id {
                let panes = layout.panes();
                tab.active = panes[at.saturating_sub(1).min(panes.len() - 1)];
                tab.zoomed = false;
            }
            tab.layout = layout;
            self.tabs.insert(index, tab);
        } else if index < self.current || self.current == self.tabs.len() {
            self.current = self.current.saturating_sub(1);
        }
        if self.tabs.is_empty() {
            window.remove_window();
        } else {
            self.focus_active(window, cx);
        }
    }

    fn pane_event(
        &mut self,
        id: Id,
        event: PaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaneEvent::Exited => self.close_pane(id, window, cx),
            PaneEvent::TitleChanged => {
                self.name_window(window, cx);
                cx.notify();
            }
            PaneEvent::Focused => {
                if let Some(tab) = self.tabs.get_mut(self.current)
                    && tab.layout.panes().contains(&id)
                {
                    tab.active = id;
                    self.name_window(window, cx);
                    cx.notify();
                }
            }
        }
    }

    fn tab_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let title = self
                .panes
                .get(&tab.active)
                .map(|pane| pane.view.read(cx).title().to_owned())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| format!("Terminal {}", index + 1));
            let close = tab.layout.panes();
            div()
                .id(("tab", tab.id))
                .flex()
                .gap_2()
                .px_3()
                .max_w_64()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(index != self.current, |this| this.opacity(0.5))
                .on_click(cx.listener(move |this, _, window, cx| this.show_tab(index, window, cx)))
                .child(div().overflow_hidden().child(title))
                .child(div().id(("close", tab.id)).child("×").on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        for pane in &close {
                            this.close_pane(*pane, window, cx);
                        }
                    },
                )))
        });
        div()
            .flex()
            .text_sm()
            .children(tabs)
            .child(div().id("new-tab").px_3().child("+").on_click(cx.listener(
                |this, _, window, cx| {
                    let options = this.shell_beside(cx);
                    this.open_tab(options, window, cx);
                },
            )))
    }

    fn tree(&self, node: &Node) -> AnyElement {
        match node {
            Node::Pane(id) => div()
                .size_full()
                .children(self.panes.get(id).map(|pane| pane.view.clone()))
                .into_any_element(),
            Node::Split {
                id,
                direction,
                children,
            } => {
                let group = match direction {
                    Direction::Right => h_resizable(("split", *id)),
                    Direction::Down => v_resizable(("split", *id)),
                };
                group
                    .children(
                        children
                            .iter()
                            .map(|child| resizable_panel().child(self.tree(child))),
                    )
                    .into_any_element()
            }
        }
    }
}

/// `step` places from `at`, going around a ring of `len`.
const fn around(at: usize, step: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (at + step.rem_euclid(len.cast_signed()).cast_unsigned()) % len
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.tabs.get(self.current).map(|tab| {
            if tab.zoomed {
                self.tree(&Node::Pane(tab.active))
            } else {
                self.tree(&tab.layout)
            }
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND.to_u32()))
            .text_color(rgb(FOREGROUND.to_u32()))
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                let options = this.shell_beside(cx);
                this.open_tab(options, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if let Some(tab) = this.tabs.get(this.current) {
                    this.close_pane(tab.active, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(Direction::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.split(Direction::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextPane, window, cx| this.step_pane(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousPane, window, cx| this.step_pane(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ZoomPane, window, cx| {
                if let Some(tab) = this.tabs.get_mut(this.current) {
                    tab.zoomed = !tab.zoomed;
                }
                this.focus_active(window, cx);
            }))
            .child(self.tab_bar(cx))
            .child(div().flex_1().min_h_0().children(shown))
    }
}
