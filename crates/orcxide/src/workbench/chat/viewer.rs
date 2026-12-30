// Enlarging a picture, going through those of the conversation, zooming and saving one follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/media/images/gallery/NativeChatImageGalleryDialog.tsx
//   src/renderer/src/components/native-chat/media/images/NativeChatImageDownloadButton.tsx
// The bar and the gestures over the picture follow commit ac959917b:
//   src/renderer/src/components/editor/document-images/PanZoomImageDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A picture of the chat, enlarged over it.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, ElementExt as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use super::rows::Ready;
use crate::browser::downloads::directory;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::file_view::viewer::{dimensions, dimensions_of};
use crate::workbench::pan_zoom::{Geometry, Pair, STEP, View, wheel_zoom};

/// How far a press moves before it is a drag and no longer a click, in pixels.
const SLOP: f32 = 4.0;

/// The height of a line of a wheel that turns by lines, in pixels.
const LINE: f32 = 16.0;

/// The size a picture is taken for when it says none.
const UNKNOWN: Pair = (640.0, 480.0);

/// A press that is held on the picture.
#[derive(Debug, Clone, Copy)]
struct Held {
    from: Pair,
    last: Pair,
    moved: bool,
}

/// How the enlarged picture is looked at.
#[derive(Default)]
pub(super) struct Looking {
    /// The place of the picture, in the window, as it was last drawn.
    room: Rc<Cell<Bounds<Pixels>>>,
    /// The size of the picture in its own pixels.
    content: Pair,
    /// Absent while it is fitted, so that it follows the size of its place.
    view: Option<View>,
    held: Option<Held>,
}

impl Looking {
    fn geometry(&self) -> Geometry {
        let room = self.room.get().size;
        Geometry {
            content: self.content,
            room: (f32::from(room.width), f32::from(room.height)),
        }
    }

    fn view(&self) -> View {
        self.view.unwrap_or_else(|| self.geometry().fitted())
    }

    /// Where a point of the window is in the place of the picture.
    fn within(&self, point: Point<Pixels>) -> Pair {
        let origin = self.room.get().origin;
        (f32::from(point.x - origin.x), f32::from(point.y - origin.y))
    }

    fn zoom_by(&mut self, factor: f32, anchor: Option<Pair>) {
        let (geometry, view) = (self.geometry(), self.view());
        let anchor = anchor.unwrap_or_else(|| geometry.middle());
        self.view = Some(geometry.zoom_at(view, view.zoom * factor, anchor));
    }
}

/// The size of a picture, in its own pixels.
fn size_of(ready: &Ready) -> Pair {
    match ready {
        Ready::File(path) => dimensions(path),
        Ready::Held(image) => dimensions_of(&image.bytes),
    }
    .unwrap_or(UNKNOWN)
}

/// Where a picture is: the message, and its place among those of the message.
pub(super) type Place = (usize, usize);

/// The place of a picture that is shown large by itself: one that waits to be sent, or a diagram.
const ALONE: Place = (usize::MAX, 0);

/// The pictures of the conversation that can be drawn, in their order; one that stands by itself has no others.
fn gallery(chat: &Chat) -> Vec<(Place, Ready)> {
    if chat.enlarged == Some(ALONE) {
        return chat
            .alone
            .clone()
            .map(|ready| (ALONE, ready))
            .into_iter()
            .collect();
    }
    chat.pictures
        .iter()
        .enumerate()
        .flat_map(|(message, pictures)| {
            pictures
                .iter()
                .enumerate()
                .filter_map(move |(at, ready)| Some(((message, at), ready.clone()?)))
        })
        .collect()
}

/// The name a picture is saved under when its file has none to give.
fn file_name(ready: &Ready) -> String {
    match ready {
        Ready::File(path) => path
            .file_name()
            .map_or_else(|| "image".to_owned(), |n| n.to_string_lossy().into_owned()),
        Ready::Held(image) => format!("image.{}", image.format.extension()),
    }
}

impl Workbench {
    /// What a press on a picture of the message at `index` does.
    pub(super) fn picture_opener(index: usize, cx: &Context<Self>) -> super::rows::PictureOpener {
        let workbench = cx.weak_entity();
        std::rc::Rc::new(move |at, window, cx| {
            let _ = workbench.update(cx, |this, cx| this.enlarge((index, at), window, cx));
        })
    }

    fn enlarge(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.show_large(place);
            // The keys that go through the pictures are not for the field.
            chat.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Show large a picture that is not one of the conversation's.
    pub(in crate::workbench) fn enlarge_alone(
        &mut self,
        ready: Ready,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = &mut self.chat {
            chat.alone = Some(ready);
            chat.enlarged = Some(ALONE);
            chat.show_large(ALONE);
            chat.focus.focus(window, cx);
            cx.notify();
        }
    }

    fn close_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.enlarged = None;
            chat.composer.input.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    fn step_picture(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let pictures = gallery(chat);
        let Some(at) = chat
            .enlarged
            .and_then(|place| pictures.iter().position(|(p, _)| *p == place))
        else {
            return;
        };
        // The ends are ends; the gallery does not go around.
        if let Some((place, _)) = at
            .checked_add_signed(by)
            .and_then(|next| pictures.get(next))
        {
            let place = *place;
            chat.show_large(place);
            cx.notify();
        }
    }

    /// A step of the zoom of the enlarged picture, or back to fitted; false when there is none.
    pub(in crate::workbench) fn zoom_chat_picture(
        &mut self,
        steps: Option<f32>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = self.chat.as_mut().filter(|c| c.enlarged.is_some()) else {
            return false;
        };
        match steps {
            Some(steps) => chat.looking.zoom_by(STEP.powf(steps), None),
            None => chat.looking.view = None,
        }
        cx.notify();
        true
    }

    fn picture_pressed(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            let from = chat.looking.within(event.position);
            chat.looking.held = Some(Held {
                from,
                last: from,
                moved: false,
            });
            cx.stop_propagation();
        }
    }

    /// A press that moves drags what is larger than its fitted size, or with Alt.
    fn picture_dragged(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let looking = &mut chat.looking;
        let at = looking.within(event.position);
        let Some(held) = &mut looking.held else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            looking.held = None;
            return;
        }
        held.moved |= (at.0 - held.from.0).hypot(at.1 - held.from.1) >= SLOP;
        let by = (at.0 - held.last.0, at.1 - held.last.1);
        held.last = at;
        let zoomed = looking.view.is_some_and(|v| (v.zoom - 1.0).abs() >= 1e-3);
        if held.moved && (zoomed || event.modifiers.alt) {
            looking.view = Some(looking.geometry().pan(looking.view(), by));
            cx.notify();
        }
    }

    /// A click on the picture zooms to its own size and back; one beside it closes.
    fn picture_let_go(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let looking = &mut chat.looking;
        let Some(held) = looking.held.take().filter(|held| !held.moved) else {
            return;
        };
        let at = looking.within(event.position);
        let (geometry, view) = (looking.geometry(), looking.view());
        if geometry.on_content(view, held.from) {
            looking.view = geometry.pressed(view, at);
            cx.notify();
        } else {
            self.close_picture(window, cx);
        }
    }

    /// The wheel moves over the picture; with control held it zooms at the pointer.
    fn picture_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let by = event.delta.pixel_delta(px(LINE));
        let (across, down) = (f32::from(by.x), f32::from(by.y));
        let looking = &mut chat.looking;
        if event.modifiers.control {
            let at = looking.within(event.position);
            looking.zoom_by(wheel_zoom(down), Some(at));
        } else {
            let (geometry, view) = (looking.geometry(), looking.view());
            looking.view = Some(geometry.pan(view, (across, down)));
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Take the keys of the enlarged picture; false when there is none.
    pub(super) fn picture_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.chat.as_ref().is_none_or(|c| c.enlarged.is_none()) {
            return false;
        }
        match key {
            "escape" => self.close_picture(window, cx),
            "left" => self.step_picture(-1, cx),
            "right" => self.step_picture(1, cx),
            _ => return false,
        }
        true
    }

    /// Ask where to save the enlarged picture, and save it there.
    fn save_picture(ready: Ready, window: &Window, cx: &Context<Self>) {
        let home = std::env::home_dir().unwrap_or_default();
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.filter(|path| path.is_absolute());
        let directory = directory(&home, &config.unwrap_or_else(|| home.join(".config")));
        let asked = cx.prompt_for_new_path(&directory, Some(&file_name(&ready)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = asked.await else {
                return;
            };
            let saved = cx
                .background_spawn(async move {
                    match ready {
                        Ready::File(path) => fs::copy(path, &target).map(drop),
                        Ready::Held(image) => fs::write(&target, &image.bytes),
                    }
                    .map_err(|error| format!("{}: {error}", target.display()))
                })
                .await;
            if let Err(error) = saved {
                let _ = this.update(cx, |this, cx| {
                    this.sidebar.report(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// What can be done with the enlarged picture, the one at `at` of `count`.
    fn picture_bar(
        looking: &Looking,
        (at, count): (usize, usize),
        ready: &Ready,
        cx: &Context<Self>,
    ) -> Div {
        let tool = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .small()
                .icon(icon)
                .tooltip(tr(label))
        };
        let (geometry, view) = (looking.geometry(), looking.view());
        let saved = ready.clone();
        let copied = ready.clone();
        div()
            .flex()
            .items_center()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            // A press on the bar is none on the picture.
            .occlude()
            .child(
                tool("picture-previous", IconName::ChevronLeft, "Previous image")
                    .disabled(at == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_picture(-1, cx))),
            )
            .child(
                tool("picture-next", IconName::ChevronRight, "Next image")
                    .disabled(at + 1 == count)
                    .on_click(cx.listener(|this, _, _, cx| this.step_picture(1, cx))),
            )
            .child(div().px_1().text_xs().child(trf(
                "{} of {}",
                &[&(at + 1).to_string(), &count.to_string()],
            )))
            .child(
                tool("picture-zoom-out", IconName::ZoomOut, "Zoom out")
                    .disabled(!geometry.can_zoom_out(view))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_chat_picture(Some(-1.0), cx);
                    })),
            )
            .child(
                tool("picture-zoom-in", IconName::ZoomIn, "Zoom in")
                    .disabled(!geometry.can_zoom_in(view))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_chat_picture(Some(1.0), cx);
                    })),
            )
            .child(
                tool("picture-fit", IconName::Maximize, "Fit to screen")
                    .disabled(looking.view.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_chat_picture(None, cx);
                    })),
            )
            .child(
                tool("picture-copy", IconName::Copy, "Copy as PNG").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.copy_shown_picture(&copied.clone().into(), cx);
                    },
                )),
            )
            .child(
                tool("picture-download", IconName::Download, "Download").on_click(cx.listener(
                    move |_, _, window, cx| Self::save_picture(saved.clone(), window, cx),
                )),
            )
            .child(
                tool("picture-close", IconName::Close, "Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close_picture(window, cx))),
            )
    }

    /// The place of the enlarged picture, which takes the gestures.
    fn picture_canvas(looking: &Looking, ready: Ready, cx: &Context<Self>) -> Stateful<Div> {
        let (geometry, view) = (looking.geometry(), looking.view());
        let room = looking.room.clone();
        let workbench = cx.weak_entity();
        let (left, top) = geometry.offset(view);
        let scale = geometry.scale(view);
        let dragging = looking.held.is_some_and(|held| held.moved);
        let zoomed = looking.view.is_some_and(|v| (v.zoom - 1.0).abs() >= 1e-3);
        let drawn = geometry.room.0 > 0.0;
        div()
            .id("picture-canvas")
            .debug_selector(|| "picture-canvas".to_owned())
            .absolute()
            .inset_0()
            .overflow_hidden()
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else if zoomed {
                CursorStyle::OpenHand
            } else {
                CursorStyle::PointingHand
            })
            .on_prepaint(move |bounds, window, cx| {
                if room.replace(bounds) != bounds {
                    // Draw again with the size that fits.
                    window.defer(cx, move |_, cx| {
                        let _ = workbench.update(cx, |_, cx| cx.notify());
                    });
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, _, cx| this.picture_pressed(event, cx)),
            )
            .on_mouse_move(cx.listener(|this, event, _, cx| this.picture_dragged(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::picture_let_go))
            .on_scroll(cx.listener(|this, event, _, cx| this.picture_wheel(event, cx)))
            .when(drawn, |canvas| {
                canvas.child(
                    img(ImageSource::from(ready))
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(geometry.content.0 * scale))
                        .h(px(geometry.content.1 * scale)),
                )
            })
    }

    pub(super) fn enlarged_view(chat: &Chat, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let place = chat.enlarged?;
        let pictures = gallery(chat);
        let at = pictures.iter().position(|(p, _)| *p == place)?;
        let ready = pictures[at].1.clone();
        let count = pictures.len();
        let looking = &chat.looking;
        let bar = Self::picture_bar(looking, (at, count), &ready, cx);
        let named = file_name(&ready);
        let canvas = Self::picture_canvas(looking, ready, cx);
        let title = div()
            .id("picture-title")
            .min_w_0()
            .truncate()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_sm()
            .tooltip({
                let named = named.clone();
                move |window, cx| Tooltip::new(named.clone()).build(window, cx)
            })
            .child(named);
        Some(
            div()
                .id("enlarged-picture")
                .debug_selector(|| "enlarged-picture".to_owned())
                .absolute()
                .inset_0()
                .occlude()
                .bg(cx.theme().background.opacity(0.96))
                .child(canvas)
                .child(
                    div()
                        .absolute()
                        .left_3()
                        .right_3()
                        .top_3()
                        .flex()
                        .flex_wrap()
                        .justify_between()
                        .items_start()
                        .gap_3()
                        .child(title)
                        .child(bar),
                ),
        )
    }
}

impl Chat {
    #[cfg(test)]
    pub(super) fn picture_zoom(&self) -> Option<f32> {
        self.looking.view.map(|view| view.zoom)
    }

    /// Show the picture at `place` large; each starts fitted.
    fn show_large(&mut self, place: Place) {
        let pictures = gallery(self);
        let Some((_, ready)) = pictures.iter().find(|(p, _)| *p == place) else {
            return;
        };
        self.looking.content = size_of(ready);
        self.looking.view = None;
        self.looking.held = None;
        self.enlarged = Some(place);
    }
}
