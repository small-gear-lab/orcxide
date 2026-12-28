// The floating terminal follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/floating-terminal/FloatingTerminalPanel.tsx
//   src/renderer/src/components/floating-terminal/FloatingTerminalWindowControls.tsx
//   src/renderer/src/components/floating-terminal/geometry/floating-terminal-panel-bounds.ts
//   src/renderer/src/components/floating-terminal/trigger/FloatingTerminalToggleButton.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A terminal that is shown over any workspace: a panel with tabs of its own, which keep running while it is hidden.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use super::tours::TourTarget;
use super::{ClosePane, NewTab, ToggleFloatingTerminal, Workbench};
use crate::backend::Missing;
use crate::config::{FloatingConfig, FloatingTrigger};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::saved::SavedFloating;

const WIDTH: f32 = 920.;
const HEIGHT: f32 = 560.;
const MIN_WIDTH: f32 = 420.;
const MIN_HEIGHT: f32 = 280.;
const MAXIMIZED_MARGIN: f32 = 12.;
const MAXIMIZED_BOTTOM: f32 = 36.;
const TOP: f32 = 36.;
const RIGHT: f32 = 24.;
const BOTTOM: f32 = 84.;
const EDGE: f32 = 8.;

/// Where the panel is, from the lower right corner of the window, which it stays by when the window changes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    right: f32,
    bottom: f32,
    width: f32,
    height: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            right: RIGHT,
            bottom: BOTTOM,
            width: WIDTH,
            height: HEIGHT,
        }
    }
}

impl Place {
    /// Inside a window of this size, and not smaller than it can be.
    fn within(self, window: (f32, f32)) -> Self {
        let width = self.width.min(EDGE.mul_add(-2., window.0)).max(MIN_WIDTH);
        let height = self.height.min(window.1 - TOP - EDGE).max(MIN_HEIGHT);
        let at = |from: f32, most: f32| from.min(most).max(EDGE);
        Self {
            right: at(self.right, window.0 - width - EDGE),
            bottom: at(self.bottom, window.1 - height - TOP),
            width,
            height,
        }
    }

    /// Moved, or with an edge or a corner held made larger or smaller, by how far the mouse went.
    fn dragged(self, what: Grip, (x, y): (f32, f32), window: (f32, f32)) -> Self {
        let Grip::Edge { across, down } = what else {
            let moved = Self {
                right: self.right - x,
                bottom: self.bottom - y,
                ..self
            };
            return moved.within(window);
        };
        let mut next = self;
        match across {
            -1 => next.width = self.width - x,
            1 => {
                next.width = (self.width + x).max(MIN_WIDTH);
                next.right = self.right - (next.width - self.width);
            }
            _ => {}
        }
        match down {
            -1 => next.height = self.height - y,
            1 => {
                next.height = (self.height + y).max(MIN_HEIGHT);
                next.bottom = self.bottom - (next.height - self.height);
            }
            _ => {}
        }
        next.within(window)
    }
}

/// What of the panel the mouse holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    /// Its title bar.
    Move,
    /// An edge or a corner: -1 for the left or the upper side, 1 for the right or the lower, 0 for neither.
    Edge { across: i8, down: i8 },
}

/// The edges and corners that resize the panel, as in Orca: the corners over the ends of the edges.
const EDGES: [(i8, i8); 8] = [
    (0, -1),
    (0, 1),
    (-1, 0),
    (1, 0),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

#[derive(Clone, Copy)]
struct Drag {
    what: Grip,
    from: (f32, f32),
    place: Place,
}

#[derive(Default)]
pub(super) struct Floating {
    pub(super) config: FloatingConfig,
    pub(super) open: bool,
    pub(super) maximized: bool,
    /// The panes of its tabs.
    tabs: Vec<Id>,
    current: usize,
    place: Place,
    drag: Option<Drag>,
}

/// Where the terminals of the panel start.
pub fn start_directory(config: &FloatingConfig) -> PathBuf {
    super::expanded(match config.directory.trim() {
        "" | "~" => "~/",
        directory => directory,
    })
}

fn pair(point: Point<Pixels>) -> (f32, f32) {
    (point.x.into(), point.y.into())
}

impl Floating {
    pub(super) fn set(&mut self, config: FloatingConfig) {
        self.open &= config.enabled;
        self.config = config;
    }

    /// What is remembered of it; `session` gives the session of a pane.
    pub(super) fn saved(&self, session: impl Fn(Id) -> Option<Id>) -> Option<SavedFloating> {
        let sessions: Vec<Id> = self.tabs.iter().filter_map(|&pane| session(pane)).collect();
        #[expect(clippy::cast_possible_truncation, reason = "whole pixels of a window")]
        let whole = |of: f32| of.round() as i32;
        let place = self.place;
        (!sessions.is_empty()).then(|| SavedFloating {
            sessions,
            current: self.current,
            open: self.open,
            maximized: self.maximized,
            place: [place.right, place.bottom, place.width, place.height].map(whole),
        })
    }
}

impl Workbench {
    pub(super) fn floating_actions(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &ToggleFloatingTerminal, window, cx| {
            // While it is off the keys are those of the terminal.
            if this.prefs.floating.config.enabled {
                this.toggle_floating(window, cx);
            } else {
                cx.propagate();
            }
        }))
    }

    pub(super) fn toggle_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let floating = &mut self.prefs.floating;
        floating.open = !floating.open;
        floating.drag = None;
        if floating.open && floating.tabs.is_empty() {
            self.new_floating_tab(window, cx);
        } else if floating.open {
            self.focus_floating(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        self.remember();
        cx.notify();
    }

    pub(super) fn floating_shell(&self) -> SpawnOptions {
        SpawnOptions {
            command: self.local_shell(),
            working_directory: Some(start_directory(&self.prefs.floating.config))
                .filter(|d| d.is_dir()),
            environment: Vec::new(),
        }
    }

    /// Take a terminal of the daemon that the command line started as a tab, without showing the panel or taking
    /// the keys.
    pub(super) fn float_session(
        &mut self,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(opened) = self.backend.attach(session) else {
            return;
        };
        let pane = self.add_pane(Ok(opened), Some(session), window, cx);
        self.prefs.floating.tabs.push(pane);
        self.remember();
        cx.notify();
    }

    fn new_floating_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.open_pane(self.floating_shell(), None, window, cx);
        self.prefs.floating.tabs.push(pane);
        self.prefs.floating.current = self.prefs.floating.tabs.len() - 1;
        self.focus_floating(window, cx);
        self.remember();
        cx.notify();
    }

    fn focus_floating(&self, window: &mut Window, cx: &mut Context<Self>) {
        let floating = &self.prefs.floating;
        let shown = floating.tabs.get(floating.current);
        if let Some(pane) = shown.and_then(|id| self.panes.get(id)) {
            pane.view.update(cx, |view, cx| view.focus(window, cx));
        }
    }

    /// Take a pane of the panel away, with the panel when it was the last one. Whether it was one of them.
    pub(super) fn drop_floating(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let floating = &mut self.prefs.floating;
        let Some(at) = floating.tabs.iter().position(|pane| *pane == id) else {
            return false;
        };
        floating.tabs.remove(at);
        if at < floating.current || floating.current == floating.tabs.len() {
            floating.current = floating.current.saturating_sub(1);
        }
        floating.open &= !floating.tabs.is_empty();
        if let Some(pane) = self.panes.remove(&id) {
            pane.view.update(cx, |view, _| view.close());
            if let Some(file) = &pane.status_file {
                let _ = std::fs::remove_file(file);
            }
        }
        if self.prefs.floating.open {
            self.focus_floating(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        self.remember();
        cx.notify();
        true
    }

    /// The terminals of the panel, by their panes.
    pub(super) fn floating_panes(&self) -> &[Id] {
        &self.prefs.floating.tabs
    }

    /// Bring the tabs back: those whose programs still run, and a new shell for one that went with the daemon.
    pub(super) fn restore_floating(
        &mut self,
        saved: &SavedFloating,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for &session in &saved.sessions {
            let pane = match self.backend.attach(session) {
                Ok(opened) => self.add_pane(Ok(opened), Some(session), window, cx),
                Err(Missing::Lost(lost)) => {
                    let mut options = self.floating_shell();
                    if let Some(directory) = lost.directory.filter(|d| d.is_dir()) {
                        options.working_directory = Some(directory);
                    }
                    self.refuse_pictures(&mut options);
                    let (opened, number) = self.backend.restore(options, session);
                    self.add_pane(opened, number, window, cx)
                }
                Err(Missing::Gone) => continue,
            };
            self.prefs.floating.tabs.push(pane);
        }
        let floating = &mut self.prefs.floating;
        #[expect(clippy::cast_precision_loss, reason = "whole pixels of a window")]
        let [right, bottom, width, height] = saved.place.map(|of| of as f32);
        floating.place = Place {
            right,
            bottom,
            width,
            height,
        };
        floating.current = saved.current.min(floating.tabs.len().saturating_sub(1));
        floating.maximized = saved.maximized;
        floating.open = saved.open && floating.config.enabled && !floating.tabs.is_empty();
    }

    /// The button that shows and hides it, when the settings put it over the window.
    fn floating_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let label = if self.prefs.floating.open {
            tr("Minimize floating terminal")
        } else {
            tr("Show floating terminal")
        };
        div()
            .id("floating-button")
            .debug_selector(|| "floating-button".to_owned())
            .absolute()
            .right_3()
            .bottom_8()
            .size_9()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .cursor_pointer()
            .occlude()
            .child(Icon::new(IconName::PanelsTopLeft).size_4())
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_floating(window, cx)))
    }

    /// The button of the status bar, when the settings put it there.
    pub(super) fn floating_status(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let config = &self.prefs.floating.config;
        (config.enabled && config.trigger == FloatingTrigger::StatusBar).then(|| {
            div()
                .id("floating-status")
                .debug_selector(|| "floating-status".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .child(Icon::new(IconName::PanelsTopLeft).size_3())
                .child(tr("Floating terminal"))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_floating(window, cx)))
        })
    }

    fn floating_tabs(&self, cx: &Context<Self>) -> Div {
        let floating = &self.prefs.floating;
        let tabs = floating.tabs.iter().enumerate().map(|(at, &id)| {
            let title = self.panes.get(&id).map(|pane| pane.view.read(cx).title());
            let title = title.filter(|title| !title.is_empty()).map_or_else(
                || trf("Terminal {}", &[&(at + 1).to_string()]),
                str::to_owned,
            );
            div()
                .id(("floating-tab", at))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .max_w(px(180.))
                .cursor_pointer()
                .when(at == floating.current, |tab| tab.bg(cx.theme().accent))
                .child(div().truncate().child(title))
                .child(
                    div()
                        .id(("floating-close", at))
                        .debug_selector(move || format!("floating-close-{at}"))
                        .child(Icon::new(IconName::X).size_3())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.request_close(vec![id], window, cx);
                        })),
                )
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        this.request_close(vec![id], window, cx);
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.prefs.floating.current = at;
                    this.focus_floating(window, cx);
                    this.remember();
                    cx.notify();
                }))
        });
        div().flex().min_w_0().gap_1().children(tabs)
    }

    fn floating_control(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        cx: &Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .p_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|control| control.bg(cx.theme().accent))
            .child(Icon::new(icon).size_3p5())
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tr(label)).build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
    }

    fn floating_title(&self, cx: &Context<Self>) -> Div {
        let maximized = self.prefs.floating.maximized;
        let (icon, label) = if maximized {
            (IconName::Minimize2, "Restore")
        } else {
            (IconName::Maximize2, "Maximize")
        };
        let new = Self::floating_control(
            "floating-new",
            IconName::Plus,
            "New terminal tab",
            cx,
            Self::new_floating_tab,
        );
        let size = Self::floating_control("floating-size", icon, label, cx, |this, _, cx| {
            this.prefs.floating.maximized = !this.prefs.floating.maximized;
            this.remember();
            cx.notify();
        });
        let hide = Self::floating_control(
            "floating-hide",
            IconName::Minus,
            "Minimize",
            cx,
            Self::toggle_floating,
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .p_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.grab_floating(Grip::Move, event.position, cx);
                }),
            )
            .child(self.floating_tabs(cx))
            .child(new)
            .child(div().flex_1())
            .child(size)
            .child(hide)
    }

    fn grab_floating(&mut self, what: Grip, at: Point<Pixels>, cx: &mut Context<Self>) {
        let floating = &mut self.prefs.floating;
        if !floating.maximized {
            floating.drag = Some(Drag {
                what,
                from: pair(at),
                place: floating.place,
            });
            cx.notify();
        }
    }

    /// The veil that follows the mouse while the panel is held, wherever it goes.
    fn floating_hold(drag: Drag, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    let now = pair(event.position);
                    let moved = (now.0 - drag.from.0, now.1 - drag.from.1);
                    let size = pair(Point {
                        x: window.viewport_size().width,
                        y: window.viewport_size().height,
                    });
                    this.prefs.floating.place = drag.place.dragged(drag.what, moved, size);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.prefs.floating.drag = None;
                    this.remember();
                    cx.notify();
                }),
            )
    }

    fn floating_edge((across, down): (i8, i8), cx: &Context<Self>) -> Stateful<Div> {
        let name = format!("floating-edge-{across}-{down}");
        let edge = div()
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name)
            .absolute()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.grab_floating(Grip::Edge { across, down }, event.position, cx);
                }),
            );
        let edge = match across {
            -1 => edge.left_0(),
            1 => edge.right_0(),
            _ => edge.left_2().right_2(),
        };
        let edge = match down {
            -1 => edge.top_0(),
            1 => edge.bottom_0(),
            _ => edge.top_2().bottom_2(),
        };
        match (across, down) {
            (0, -1) => edge.h_2().cursor_n_resize(),
            (0, _) => edge.h_2().cursor_s_resize(),
            (-1, 0) => edge.w_2().cursor_w_resize(),
            // Narrower, so that the bar of the scrollback stays clear.
            (_, 0) => edge.w_1().cursor_e_resize(),
            (-1, -1) | (1, 1) => edge.size_3().cursor_nwse_resize(),
            _ => edge.size_3().cursor_nesw_resize(),
        }
    }

    fn floating_panel(&self, window: &Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let floating = &self.prefs.floating;
        if !floating.open {
            return None;
        }
        let pane = self.panes.get(floating.tabs.get(floating.current)?)?;
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let place = if floating.maximized {
            Place {
                right: MAXIMIZED_MARGIN,
                bottom: MAXIMIZED_BOTTOM,
                width: MAXIMIZED_MARGIN.mul_add(-2., width),
                height: height - TOP - MAXIMIZED_BOTTOM,
            }
        } else {
            floating.place.within((width, height))
        };
        let edges = (!floating.maximized).then(|| EDGES.map(|edge| Self::floating_edge(edge, cx)));
        Some(
            div()
                .id("floating-panel")
                .debug_selector(|| "floating-panel".to_owned())
                .child(self.tour_anchor(TourTarget::FloatingPanel))
                .absolute()
                .right(px(place.right))
                .bottom(px(place.bottom))
                .w(px(place.width))
                .h(px(place.height))
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .shadow_lg()
                .occlude()
                // The keys for tabs are about its tabs while it has the focus.
                .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                    this.new_floating_tab(window, cx);
                }))
                .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                    let floating = &this.prefs.floating;
                    if let Some(&id) = floating.tabs.get(floating.current) {
                        this.request_close(vec![id], window, cx);
                    }
                }))
                .child(self.floating_title(cx))
                .child(div().flex_1().min_h_0().child(pane.view.clone()))
                .children(edges.into_iter().flatten()),
        )
    }

    /// The panel, its button and what follows the mouse, over the window.
    pub(super) fn floating_layer(&self, window: &Window, cx: &Context<Self>) -> Vec<AnyElement> {
        let config = &self.prefs.floating.config;
        if !config.enabled {
            return Vec::new();
        }
        let panel = self.floating_panel(window, cx);
        let button =
            (config.trigger == FloatingTrigger::FloatingButton).then(|| self.floating_button(cx));
        let hold = self.prefs.floating.drag;
        let hold = hold.map(|drag| Self::floating_hold(drag, cx));
        panel
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain(button.map(IntoElement::into_any_element))
            .chain(hold.map(IntoElement::into_any_element))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Grip, Place};

    #[test]
    fn the_panel_stays_in_the_window() {
        let window = (1280., 800.);
        let place = Place::default();
        assert_eq!(place.within(window), place);
        let moved = place.dragged(Grip::Move, (5000., 5000.), window);
        assert_eq!((moved.right, moved.bottom), (8., 8.));
        let corner = |across, down| Grip::Edge { across, down };
        let smaller = place.dragged(corner(-1, -1), (900., 900.), window);
        assert_eq!((smaller.width, smaller.height), (420., 280.));
        let grown = place.dragged(corner(1, 1), (10., 20.), window);
        assert_eq!((grown.width, grown.right), (930., 14.));
        // An edge changes one side only; the one across from it stays where it is.
        let wider = place.dragged(corner(-1, 0), (-30., 50.), window);
        assert_eq!((wider.width, wider.height, wider.right), (950., 560., 24.));
        let taller = place.dragged(corner(0, -1), (50., -30.), window);
        assert_eq!(
            (taller.width, taller.height, taller.bottom),
            (920., 590., 84.)
        );
    }
}
