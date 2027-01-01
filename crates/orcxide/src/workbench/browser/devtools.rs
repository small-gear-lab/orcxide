// The docked developer tools follow Orca (https://github.com/stablyai/orca), commit 16eda7de0:
//   src/renderer/src/components/browser-pane/devtools-dock/BrowserDevToolsDock.tsx
//   src/shared/browser/devtools/browser-devtools-dock.ts
//   src/main/browser/guest-lifecycle/devtools/browser-guest-devtools-close-shortcut.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The developer tools of a tab, under its page or at the right of it. Orca puts the view of Chromium there; the
//! browser here has no window, so what the tools draw is streamed as the page is, and what is typed and pointed at is
//! sent to them.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use serde_json::{Value, json};

use super::context::Wanted;
use super::keys::{PageBackTab, PageTab};
use super::{Ask, CONTEXT, LINE, live, page_key};
use crate::browser::key_events;
use crate::groups::Item;
use crate::i18n::tr;
use crate::workbench::Workbench;

/// The least and the most of the pane that the tools take, in percent.
const SHARE: (f32, f32) = (15., 85.);
/// The room before the dock was drawn.
const USUAL: (u32, u32) = (800, 300);

/// The edge between the page and the tools, while it is dragged.
#[derive(Debug, Clone, Copy)]
struct Edge;

struct Dragging;

impl Render for Dragging {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Default)]
pub(super) struct Tools {
    /// The tools that are docked, by the tab that they are of.
    pub(super) open: BTreeMap<String, String>,
    page: live::Page,
    /// Where they are on the screen, as drawn last.
    area: Rc<Cell<Bounds<Pixels>>>,
    focus: Option<FocusHandle>,
}

impl Tools {
    fn room(&self) -> (u32, u32) {
        let room = self.area.get().size;
        let whole = |length: Pixels, usual: u32| {
            let length = f32::from(length).floor().clamp(0., 4096.);
            // Not negative and in range, after the clamp.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let length = length as u32;
            if length < 50 { usual } else { length }
        };
        (whole(room.width, USUAL.0), whole(room.height, USUAL.1))
    }

    /// Where in the tools a point of the window is.
    fn at(&self, point: Point<Pixels>) -> (f32, f32) {
        let at = point - self.area.get().origin;
        (f32::from(at.x), f32::from(at.y))
    }

    fn mouse(
        &self,
        kind: &str,
        at: Point<Pixels>,
        button: Option<MouseButton>,
        more: (&str, Value),
    ) {
        let (x, y) = self.at(at);
        let (button, held) = match button {
            Some(MouseButton::Left) => ("left", 1),
            Some(MouseButton::Right) => ("right", 2),
            Some(MouseButton::Middle) => ("middle", 4),
            _ => ("none", 0),
        };
        let mut event = json!({ "type": kind, "x": x, "y": y, "button": button, "buttons": held });
        event[more.0] = more.1;
        self.page.input("Input.dispatchMouseEvent", event);
    }
}

impl Workbench {
    pub(super) fn listen_for_tools(&self, window: &Window, cx: &Context<Self>) {
        let events = self.browser.tools.page.told();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(told) = events.recv().await {
                let shown = this.update_in(cx, |this, window, cx| {
                    let tools = &mut this.browser.tools;
                    // Tools that are gone are docked no longer.
                    if let Some(gone) = tools.page.take(told, window, cx) {
                        tools.open.retain(|_, tools| *tools != gone);
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The tools that the view shows: those of the tab that it shows.
    fn shown_tools(&self) -> Option<&str> {
        let tools = self.browser.tools.open.get(&self.browser.shown);
        tools.map(String::as_str)
    }

    /// Stream the tools while they are seen, in the room that they have.
    pub(in crate::workbench) fn sync_tools(&mut self, cx: &Context<Self>) {
        let seen = self.browser.fields.is_some()
            && self.view_shown(Item::Browser)
            && self.browser.gate.is_none();
        let Some(tools) = self.shown_tools().filter(|_| seen).map(str::to_owned) else {
            self.browser.tools.page.stop();
            return;
        };
        self.browser
            .tools
            .focus
            .get_or_insert_with(|| cx.focus_handle());
        let room = self.browser.tools.room();
        let open = self.browser.listening.open.clone();
        let profile = &self.browser.live.profile;
        self.browser.tools.page.dock(profile, &tools, open, room);
    }

    /// View > "Toggle Developer Tools": those of the page that is shown, docked under or beside it.
    pub(in crate::workbench) fn toggle_developer_tools(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown_tools().is_some() {
            self.close_dock(window, cx);
        } else {
            self.browse(Ask::Context(Wanted::Inspect), window, cx);
        }
        cx.notify();
    }

    fn close_dock(&mut self, window: &Window, cx: &mut Context<Self>) {
        let tab = self.browser.shown.clone();
        if self.browser.tools.open.remove(&tab).is_some() {
            self.browser.tools.page.stop();
            self.browse(Ask::Context(Wanted::CloseTools(tab)), window, cx);
        }
    }

    fn undock(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.browser.tools.open.remove(&self.browser.shown);
        self.browser.tools.page.stop();
        self.browse(Ask::Context(Wanted::ToolsInTab), window, cx);
    }

    fn drag_dock(&mut self, event: &DragMoveEvent<Edge>, cx: &mut Context<Self>) {
        let (bounds, at) = (event.bounds, event.event.position);
        let right = self.kept.view.devtools_right;
        let (part, whole) = if right {
            (bounds.right() - at.x, bounds.size.width)
        } else {
            (bounds.bottom() - at.y, bounds.size.height)
        };
        if whole <= px(0.) {
            return;
        }
        let share = (part / whole * 100.).clamp(SHARE.0, SHARE.1).round();
        // In range, after the clamp.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let share = share as u8;
        self.arrange_window(
            |view| {
                if right {
                    view.devtools_side = share;
                } else {
                    view.devtools_bottom = share;
                }
            },
            cx,
        );
    }

    /// The box of the page, with the tools beside it when they are docked to its tab.
    pub(super) fn with_tools(&self, page: Div, cx: &Context<Self>) -> Div {
        let split = div().flex_1().min_h_0().min_w_0().flex();
        if self.shown_tools().is_none() || self.browser.gate.is_some() {
            return split.flex_col().child(page);
        }
        let right = self.kept.view.devtools_right;
        let share = if right {
            self.kept.view.devtools_side
        } else {
            self.kept.view.devtools_bottom
        };
        let share = relative(f32::from(share).clamp(SHARE.0, SHARE.1) / 100.);
        let edge = div()
            .id("devtools-edge")
            .debug_selector(|| "devtools-edge".to_owned())
            .flex_none()
            .bg(cx.theme().border)
            .hover(|style| style.bg(cx.theme().ring))
            .on_drag(Edge, |_, _, _, cx| cx.new(|_| Dragging));
        let edge = if right {
            edge.w(px(4.)).h_full().cursor_col_resize()
        } else {
            edge.h(px(4.)).w_full().cursor_row_resize()
        };
        let dock = self.dock(cx).flex_none();
        let dock = if right {
            dock.w(share).h_full()
        } else {
            dock.h(share).w_full()
        };
        let split = split.on_drag_move(cx.listener(|this, event: &DragMoveEvent<Edge>, _, cx| {
            this.drag_dock(event, cx);
        }));
        let split = if right {
            split.flex_row()
        } else {
            split.flex_col()
        };
        split.child(page).child(edge).child(dock)
    }

    /// The line over the tools, and the tools.
    fn dock(&self, cx: &Context<Self>) -> Div {
        let right = self.kept.view.devtools_right;
        let action = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(label)
                .debug_selector(move || id.to_owned())
        };
        let (side, side_icon) = if right {
            (tr("Dock to bottom"), IconName::PanelBottom)
        } else {
            (tr("Dock to right"), IconName::PanelRight)
        };
        let head = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_0p5()
            .px_2()
            .h_7()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("DevTools")),
            )
            .child(
                action("devtools-side", side_icon, side).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.arrange_window(|view| view.devtools_right = !right, cx);
                    },
                )),
            )
            .child(
                action(
                    "devtools-tab",
                    IconName::SquareArrowOutUpRight,
                    tr("Open in a tab"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.undock(window, cx))),
            )
            .child(
                action("devtools-close", IconName::X, tr("Close DevTools"))
                    .on_click(cx.listener(|this, _, window, cx| this.close_dock(window, cx))),
            );
        div()
            .debug_selector(|| "devtools-dock".to_owned())
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(head)
            .child(self.tools_picture(cx))
    }

    fn tools_picture(&self, cx: &Context<Self>) -> Stateful<Div> {
        let tools = &self.browser.tools;
        let area = tools.area.clone();
        let (width, height) = tools.room();
        let side = |pixels: u32| px(f32::from(u16::try_from(pixels).unwrap_or(u16::MAX)));
        let frame = self.shown_tools().and_then(|id| tools.page.drawn(id));
        let tab = |shift: bool| {
            let mut stroke = Keystroke {
                key: "tab".to_owned(),
                ..Keystroke::default()
            };
            stroke.modifiers.shift = shift;
            stroke
        };
        let mut view = div()
            .id("devtools-page")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .key_context(CONTEXT);
        if let Some(focus) = &tools.focus {
            view = view.track_focus(focus);
        }
        view = view
            .children(frame.map(|frame| img(frame).w(side(width)).h(side(height))))
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key_in_tools(&event.keystroke, window, cx);
            }))
            .on_action(cx.listener(move |this, _: &PageTab, window, cx| {
                this.key_in_tools(&tab(false), window, cx);
            }))
            .on_action(cx.listener(move |this, _: &PageBackTab, window, cx| {
                this.key_in_tools(&tab(true), window, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                let held = event.pressed_button;
                (this.browser.tools).mouse(
                    "mouseMoved",
                    event.position,
                    held,
                    ("clickCount", json!(0)),
                );
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let delta = event.delta.pixel_delta(LINE);
                // The window says where the content goes; the page is told where the view goes.
                let by = json!(-f32::from(delta.y));
                let tools = &this.browser.tools;
                let (x, y) = tools.at(event.position);
                let event = json!({ "type": "mouseWheel", "x": x, "y": y,
                    "deltaX": -f32::from(delta.x), "deltaY": by });
                tools.page.input("Input.dispatchMouseEvent", event);
            }));
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            view = view
                .on_mouse_down(
                    button,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if let Some(focus) = &this.browser.tools.focus {
                            window.focus(focus, cx);
                        }
                        let count = ("clickCount", json!(event.click_count));
                        (this.browser.tools).mouse(
                            "mousePressed",
                            event.position,
                            Some(button),
                            count,
                        );
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |this, event: &MouseUpEvent, _, _| {
                        let count = ("clickCount", json!(event.click_count));
                        (this.browser.tools).mouse(
                            "mouseReleased",
                            event.position,
                            Some(button),
                            count,
                        );
                    }),
                );
        }
        view
    }

    fn key_in_tools(&mut self, stroke: &Keystroke, window: &Window, cx: &mut Context<Self>) {
        let held = stroke.modifiers;
        // Ctrl+W in the tools closes them, not the tab, as in Orca.
        if stroke.key == "w" && held.control && !held.shift && !held.alt {
            cx.stop_propagation();
            return self.close_dock(window, cx);
        }
        let page = &self.browser.tools.page;
        if stroke.key == "v" && held.control && !held.alt {
            cx.stop_propagation();
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                page.input("Input.insertText", json!({ "text": text }));
            }
        } else if let Some(key) = page_key(stroke) {
            cx.stop_propagation();
            for event in key_events(&key) {
                page.input("Input.dispatchKeyEvent", event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};

    use crate::workbench::tests::{press, workbench};

    #[gpui_kit::test]
    fn docked_developer_tools_stand_under_the_page_or_at_its_right(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        // A browser that answers nothing: the stream of the tools waits for it.
        let profile = std::env::temp_dir().join(format!("orcxide-dock-{}", std::process::id()));
        std::fs::create_dir_all(&profile).expect("directory");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        let said = format!("{port}\n/devtools/browser/x\n");
        std::fs::write(profile.join("DevToolsActivePort"), said).expect("write");
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.toggle_browser(window, cx);
                this.browser.live.profile.clone_from(&profile);
                let shown = this.browser.shown.clone();
                this.browser.tools.open.insert(shown, "T".to_owned());
                cx.notify();
            });
        });
        cx.run_until_parked();
        let page = cx.debug_bounds("browser-page").expect("the page");
        let dock = cx.debug_bounds("devtools-dock").expect("the tools");
        assert!(
            dock.top() >= page.bottom(),
            "under the page: {dock:?} {page:?}"
        );

        press("devtools-side", cx);
        let page = cx.debug_bounds("browser-page").expect("the page");
        let dock = cx.debug_bounds("devtools-dock").expect("the tools");
        assert!(
            dock.left() >= page.right(),
            "at its right: {dock:?} {page:?}"
        );
        assert!(cx.read_entity(&view, |this, _| this.kept.view.devtools_right));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.toggle_developer_tools(window, cx));
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("devtools-dock").is_none(), "closed again");
        drop(listener);
        let _ = std::fs::remove_dir_all(profile);
    }
}
