//! "Draw on screenshot": the page is frozen as a picture, drawn on, and copied for the agent.
//!
//! The tools and their wording follow Orca (<https://github.com/stablyai/orca>) at commit ac959917b:
//! `src/renderer/src/components/browser-pane/annotate/{MarkupOverlay,markup-tools/MarkupToolbar,
//! markup-tools/MarkupDrawButton}.tsx`, `capture/{useMarkupMode,markup-clipboard-delivery}.ts`,
//! `drawing/useMarkupKeyboardShortcuts.ts` and `palette/discarded-drawing-undo-toast.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Ask, length, queue};
use crate::design::markup::{
    self, COLORS, Drawing, FONT_SIZE, FONT_SIZES, Kind, Point as Spot, Shape, Tool, WIDTH, WIDTHS,
};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

const TOOLS: [(Tool, &str); 7] = [
    (Tool::Pen, "Pen"),
    (Tool::Highlight, "Highlighter"),
    (Tool::Arrow, "Arrow"),
    (Tool::Rect, "Rectangle"),
    (Tool::Ellipse, "Ellipse"),
    (Tool::Text, "Text"),
    (Tool::Eraser, "Eraser"),
];

/// A text that is being typed where it was placed.
struct Typing {
    at: Spot,
    input: Entity<InputState>,
    _events: Subscription,
}

/// The drawing on one frozen page.
pub(in crate::workbench) struct Markup {
    /// The tab of the browser that was frozen.
    tab: String,
    /// The picture of the page, as PNG.
    base: Arc<Image>,
    /// How large it is shown.
    size: (f32, f32),
    pub(in crate::workbench) drawing: Drawing,
    tool: Tool,
    color: &'static str,
    width: f32,
    font: f32,
    /// What is drawn, as a picture over the page.
    shown: Option<Arc<RenderImage>>,
    typing: Option<Typing>,
}

impl Markup {
    pub(in crate::workbench) fn new(tab: String, picture: Vec<u8>, size: (f32, f32)) -> Self {
        Self {
            tab,
            base: Arc::new(Image::from_bytes(ImageFormat::Png, picture)),
            size,
            drawing: Drawing::default(),
            tool: Tool::Pen,
            color: COLORS[0],
            width: WIDTH,
            font: FONT_SIZE,
            shown: None,
            typing: None,
        }
    }
}

#[derive(Default)]
pub(in crate::workbench) struct Marking {
    pub(in crate::workbench) open: Option<Box<Markup>>,
    /// The last drawing that was left without being copied, to be had back.
    pub(in crate::workbench) discarded: Option<Box<Markup>>,
}

fn color_of(hex: &str) -> Hsla {
    u32::from_str_radix(hex.trim_start_matches('#'), 16)
        .map_or_else(|_| black(), |value| rgb(value).into())
}

impl Workbench {
    /// The drawing of the tab that is shown.
    fn markup(&self) -> Option<&Markup> {
        let open = self.browser.marking.open.as_deref();
        open.filter(|markup| markup.tab == self.browser.shown)
    }

    fn markup_mut(&mut self) -> Option<&mut Markup> {
        let shown = &self.browser.shown;
        let open = self.browser.marking.open.as_deref_mut();
        open.filter(|markup| markup.tab == *shown)
    }

    /// Whether the tab that is shown is drawn on.
    pub(super) fn is_marking(&self) -> bool {
        self.markup().is_some()
    }

    /// Freeze the page to draw on it, or leave the drawing.
    pub(super) fn toggle_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.markup().is_some() {
            return self.discard_markup(window, cx);
        }
        if self.browser.picture.is_none() {
            self.browser.said = Some(tr("Screenshot markup is not available on this page.").into());
            return cx.notify();
        }
        self.browser.marking.discarded = None;
        self.browser.picking = false;
        self.browser.annotations.on = false;
        self.browser.annotations.card = None;
        self.drop_grab(cx);
        self.leave_selection();
        self.redraw_layer(window, cx);
        self.focus_page(window, cx);
        queue(&mut self.browser.waiting, Ask::Freeze);
        self.do_waiting(window, cx);
    }

    /// The picture of the page has come.
    pub(super) fn draw_on(&mut self, picture: Vec<u8>, cx: &mut Context<Self>) {
        let Some((_, size)) = self.browser.picture else {
            return;
        };
        let size = (length(size.0), length(size.1));
        let tab = self.browser.shown.clone();
        self.browser.marking.open = Some(Box::new(Markup::new(tab, picture, size)));
        cx.notify();
    }

    /// Leave the drawing; one with something on it can be had back.
    pub(in crate::workbench) fn discard_markup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut markup) = self.browser.marking.open.take() else {
            return;
        };
        markup.typing = None;
        if !markup.drawing.is_empty() {
            self.browser.marking.discarded = Some(markup);
        }
        self.focus_page(window, cx);
        cx.notify();
    }

    pub(in crate::workbench) fn restore_markup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser.marking.open = self.browser.marking.discarded.take();
        self.focus_page(window, cx);
        cx.notify();
    }

    /// Draw the picture of what is drawn anew.
    fn show_drawing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scale = window.scale_factor();
        let Some(markup) = self.markup_mut() else {
            return;
        };
        let picture = markup::overlay(&markup.drawing.seen(), markup.size, scale)
            .map(|pixels| Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])));
        if let Some(old) = std::mem::replace(&mut markup.shown, picture) {
            cx.drop_image(old, Some(window));
        }
        cx.notify();
    }

    /// Where on the frozen page a point of the window is.
    fn on_drawing(&self, at: Point<Pixels>) -> Spot {
        let at = at - self.browser.area.get().origin;
        let (left, top) = self.browser.placed();
        (f32::from(at.x) - left, f32::from(at.y) - top)
    }

    fn press_drawing(&mut self, at: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let Some(markup) = self.markup_mut() else {
            return;
        };
        if markup.tool != Tool::Text {
            let (tool, color, width) = (markup.tool, markup.color, markup.width);
            markup.drawing.press(tool, color, width, at);
            self.focus_page(window, cx);
            return self.show_drawing(window, cx);
        }
        // A press elsewhere keeps what was typed.
        if markup.typing.is_some() {
            return self.keep_text(window, cx);
        }
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.keep_text(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        if let Some(markup) = self.markup_mut() {
            markup.typing = Some(Typing {
                at,
                input,
                _events: events,
            });
        }
        cx.notify();
    }

    fn keep_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(typing) = self.markup_mut().and_then(|markup| markup.typing.take()) else {
            return;
        };
        let text = typing.input.read(cx).value().trim().to_owned();
        if !text.is_empty()
            && let Some(markup) = self.markup_mut()
        {
            let shape = Shape {
                kind: Kind::Text(typing.at, text),
                color: markup.color,
                size: markup.font,
            };
            markup.drawing.add(shape);
        }
        self.focus_page(window, cx);
        self.show_drawing(window, cx);
    }

    /// The keys while a page is drawn on: all of them, none of them the page's. A key that is typed into a text is
    /// left to go on; none while nothing is drawn on.
    pub(super) fn key_in_markup(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let markup = self.markup_mut()?;
        let held = stroke.modifiers;
        match stroke.key.as_str() {
            "escape" if markup.typing.is_some() => {
                markup.typing = None;
                self.focus_page(window, cx);
                cx.notify();
            }
            // The rest is typed into the text.
            _ if markup.typing.is_some() => return Some(false),
            "escape" => self.discard_markup(window, cx),
            "z" if held.control && !held.alt => {
                if held.shift {
                    markup.drawing.redo();
                } else {
                    markup.drawing.undo();
                }
                self.show_drawing(window, cx);
            }
            _ => {}
        }
        Some(true)
    }

    /// "Copy Markup": the page with what is drawn on it, as a picture on the clipboard.
    fn copy_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_text(window, cx);
        let Some(markup) = self.markup() else {
            return;
        };
        let base = markup.base.clone();
        let size = markup.size;
        let shapes: Vec<Shape> = markup.drawing.seen().into_iter().cloned().collect();
        let composing = cx.background_spawn(async move {
            let shapes: Vec<&Shape> = shapes.iter().collect();
            markup::compose(&base.bytes, &shapes, size)
        });
        cx.spawn_in(window, async move |this, cx| {
            let composed = composing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let said = if let Some(png) = composed {
                    let image = Image::from_bytes(ImageFormat::Png, png);
                    cx.write_to_clipboard(ClipboardItem::new_image(&image));
                    this.browser.marking.open = None;
                    this.focus_page(window, cx);
                    trf("Markup copied — paste it into your agent ({})", &["Ctrl+V"])
                } else {
                    tr("Could not attach the markup screenshot.").to_owned()
                };
                this.browser.said = Some(said.into());
                cx.notify();
            });
        })
        .detach();
    }

    /// The frozen page with the drawing, over the page.
    pub(super) fn markup_over_page(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let markup = self.markup()?;
        let (left, top) = self.browser.placed();
        let (width, height) = markup.size;
        let typing = markup.typing.as_ref().map(|typing| {
            div()
                .absolute()
                .left(px(typing.at.0))
                .top(px(typing.at.1))
                .w(px(240.))
                .bg(cx.theme().popover)
                .child(Input::new(&typing.input))
        });
        let drawn = markup.shown.clone().map(|picture| {
            img(picture)
                .absolute()
                .top_0()
                .left_0()
                .w(px(width))
                .h(px(height))
        });
        Some(
            div()
                .id("markup")
                .debug_selector(|| "markup".to_owned())
                .occlude()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .cursor_crosshair()
                .child(img(markup.base.clone()).w(px(width)).h(px(height)))
                .children(drawn)
                .children(typing)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        // The page under it would take the keys from a text that is being typed.
                        window.prevent_default();
                        let at = this.on_drawing(event.position);
                        this.press_drawing(at, window, cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        let at = this.on_drawing(event.position);
                        if let Some(markup) = this.markup_mut() {
                            markup.drawing.drag(at);
                            this.show_drawing(window, cx);
                        }
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::release_drawing))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_drawing)),
        )
    }

    fn release_drawing(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(markup) = self.markup_mut() {
            markup.drawing.release();
            self.show_drawing(window, cx);
        }
    }

    /// The colors, thicknesses and sizes of letters.
    fn markup_styles(markup: &Markup, cx: &Context<Self>) -> Div {
        let swatches = COLORS.into_iter().enumerate().map(|(at, color)| {
            div()
                .id(("markup-color", at))
                .size_5()
                .flex_none()
                .rounded_full()
                .cursor_pointer()
                .bg(color_of(color))
                .border_2()
                .border_color(if markup.color == color {
                    cx.theme().ring
                } else {
                    cx.theme().border
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(markup) = this.markup_mut() {
                        markup.color = color;
                        cx.notify();
                    }
                }))
        });
        let text = markup.tool == Tool::Text;
        let sizes: &[f32] = if text { &FONT_SIZES } else { &WIDTHS };
        let chosen = if text { markup.font } else { markup.width };
        let sizes = sizes.iter().enumerate().map(|(at, &size)| {
            let label = if text {
                size.to_string()
            } else {
                trf("{} px", &[&size.to_string()])
            };
            button(("markup-size", at), label, (size - chosen).abs() < 0.5, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(markup) = this.markup_mut() {
                        if text {
                            markup.font = size;
                        } else {
                            markup.width = size;
                        }
                        cx.notify();
                    }
                }),
            )
        });
        div()
            .flex()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap_1()
            .children(swatches)
            .children(sizes)
    }

    /// Under the page while it is drawn on: the tools, and what ends it; after it, the way back to it.
    pub(super) fn markup_bar(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let discarded = self.browser.marking.discarded.as_deref();
        let discarded = discarded.filter(|markup| markup.tab == self.browser.shown);
        let panel = || {
            div()
                .id("markup-bar")
                .debug_selector(|| "markup-bar".to_owned())
                .occlude()
                .absolute()
                .bottom_2()
                .left_2()
                .right_2()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
        };
        let row = || div().flex().flex_wrap().justify_center().gap_1();
        let Some(markup) = self.markup() else {
            discarded?;
            return Some(
                panel().child(
                    row()
                        .items_center()
                        .child(tr("Drawing discarded"))
                        .child(button("markup-restore", tr("Undo"), true, cx).on_click(
                            cx.listener(|this, _, window, cx| this.restore_markup(window, cx)),
                        ))
                        .child(
                            button("markup-forget", "×", false, cx).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.browser.marking.discarded = None;
                                    cx.notify();
                                },
                            )),
                        ),
                ),
            );
        };
        let tools = TOOLS.into_iter().enumerate().map(|(at, (tool, name))| {
            button(("markup-tool", at), tr(name), markup.tool == tool, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.keep_text(window, cx);
                    if let Some(markup) = this.markup_mut() {
                        markup.tool = tool;
                        cx.notify();
                    }
                },
            ))
        });
        let (undo, redo) = (markup.drawing.can_undo(), markup.drawing.can_redo());
        let change = |id: &'static str, name: &'static str, on: bool, change: fn(&mut Drawing)| {
            button(id, tr(name), false, cx)
                .when(!on, |button| button.opacity(0.5))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(markup) = this.markup_mut() {
                        change(&mut markup.drawing);
                        this.show_drawing(window, cx);
                    }
                }))
        };
        let history = row()
            .child(change("markup-undo", "Undo", undo, Drawing::undo))
            .child(change("markup-redo", "Redo", redo, Drawing::redo))
            .child(change(
                "markup-clear",
                "Clear all",
                markup.drawing.has_history(),
                Drawing::clear,
            ))
            .child(
                button("markup-cancel", tr("Cancel"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.discard_markup(window, cx))),
            )
            .child(
                button("markup-copy", tr("Copy Markup"), true, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.copy_markup(window, cx))),
            );
        Some(
            panel()
                .child(row().children(tools))
                .child(Self::markup_styles(markup, cx))
                .child(history)
                .child(div().text_color(cx.theme().muted_foreground).child(tr(
                    "Draw on the page, then copy the markup to paste into your agent.",
                ))),
        )
    }
}

#[cfg(test)]
impl Workbench {
    /// A frozen page to draw on, without a browser to take it from.
    pub(in crate::workbench) fn freeze_for_test(&mut self) -> &mut Drawing {
        let tab = self.browser.shown.clone();
        let markup = Markup::new(tab, Vec::new(), (100., 50.));
        &mut self.browser.marking.open.insert(Box::new(markup)).drawing
    }
}
