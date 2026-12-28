// Notes on a video are ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/native-chat/media/notes/NativeChatMediaViewer.tsx
//   src/renderer/src/components/native-chat/media/notes/NativeChatMediaNoteBubble.tsx
//   src/renderer/src/components/native-chat/media/notes/NativeChatMediaMarks.tsx
//   src/renderer/src/components/native-chat/media/notes/use-native-chat-notes-editor.ts
//   src/renderer/src/components/native-chat/media/notes/video/NativeChatVideoTransport.tsx
//   src/renderer/src/components/native-chat/media/notes/video/VideoTabSendMenu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The window over a video where a pin or a box is put on a frame, with words, and from which all of them are sent to
//! an agent.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_media::Run;

use super::notes::{self, Mark, Note};
use super::{Bar, Media, bar};
use crate::i18n::{tr, trf};

/// The speeds that the button of the bar goes through.
const SPEEDS: [f64; 4] = [1.0, 1.5, 2.0, 0.5];
/// A number that is let go this close to where it was pressed is opened, not moved.
const STILL: f32 = 5.0;
/// The size of the number of a note.
const BADGE: f32 = 20.0;
/// The width of a note that is being written.
const BUBBLE: f32 = 260.0;

/// The note that is being written.
struct Open {
    note: Note,
    /// It is not among the notes yet.
    new: bool,
}

/// What the pointer drags.
enum Drag {
    /// A mark that is being made, from and to.
    Place((f32, f32), (f32, f32)),
    /// The number of a note.
    Move {
        note: Note,
        from: Point<Pixels>,
        to: Point<Pixels>,
        moved: bool,
    },
}

pub(super) struct Viewer {
    input: Entity<TextareaState>,
    open: Option<Open>,
    drag: Option<Drag>,
    /// The room for the picture, and where the picture is in it.
    area: Rc<Cell<Bounds<Pixels>>>,
    picture: Rc<Cell<Bounds<Pixels>>>,
    bar: Bar,
    focus: FocusHandle,
    /// The list of the notes is shown.
    list: bool,
    /// A note was removed or a new one dropped, which can be undone.
    removed: bool,
    /// Why something could not be done.
    said: Option<SharedString>,
    _events: Subscription,
}

/// Keeps the size of what it is drawn over, and draws again when that changed.
fn measure(bounds: Rc<Cell<Bounds<Pixels>>>, media: WeakEntity<Media>) -> impl IntoElement {
    canvas(
        move |drawn, window, cx| {
            if bounds.replace(drawn) != drawn {
                window.defer(cx, move |_, cx| {
                    let _ = media.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}

/// Where a point of the window is on the picture, as parts of its width and height.
fn on_picture(picture: Bounds<Pixels>, at: Point<Pixels>) -> (f32, f32) {
    let part = |at: Pixels, size: Pixels| {
        if size > px(0.0) {
            (f32::from(at) / f32::from(size)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    (
        part(at.x - picture.origin.x, picture.size.width),
        part(at.y - picture.origin.y, picture.size.height),
    )
}

/// The size of a picture of `natural` size in `room`, as large as it fits and no larger than it is.
fn fitted(natural: (u32, u32), room: Size<Pixels>) -> (f32, f32) {
    #[allow(clippy::cast_precision_loss)]
    let (width, height) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    let scale = (f32::from(room.width) / width)
        .min(f32::from(room.height) / height)
        .clamp(0.0, 1.0);
    (width * scale, height * scale)
}

impl Media {
    pub(in crate::workbench) fn can_annotate(&self) -> bool {
        !self.audio && !self.failed()
    }

    pub(in crate::workbench) fn note_count(&self) -> usize {
        self.book.notes().len()
    }

    /// The words that reach an agent.
    pub(in crate::workbench) fn notes_text(&self) -> String {
        notes::text(&self.path.display().to_string(), self.book.notes())
    }

    /// The notes arrived: they are done with.
    pub(in crate::workbench) fn delivered(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.book.clear();
        self.close_viewer(window, cx);
    }

    /// Say in the window of the notes why they were not sent.
    pub(in crate::workbench) fn not_delivered(
        &mut self,
        why: &'static str,
        cx: &mut Context<Self>,
    ) {
        if let Some(viewer) = &mut self.viewer {
            viewer.said = Some(tr(why).into());
            cx.notify();
        }
    }

    /// Keep what is being written, as when the notes are about to be read or lost.
    pub(in crate::workbench) fn keep_open_note(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let Some(Open { mut note, .. }) = viewer.open.take() else {
            return;
        };
        let text = viewer.input.read(cx).value().trim().to_owned();
        // A new note without words goes; one that was emptied stays as it was.
        if !text.is_empty() {
            note.text = text;
            viewer.removed = false;
            self.book.put(note);
        }
        cx.notify();
    }

    pub(in crate::workbench) fn annotate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_annotate() || self.viewer.is_some() {
            return;
        }
        self.pause(cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(tr("Add a note"))
        });
        let events = cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.save_note(window, cx),
                InputEvent::Change => {
                    let text = input.read(cx).value();
                    if let Some((end, _)) = text.char_indices().nth(notes::LONGEST) {
                        let kept = text[..end].to_owned();
                        input.update(cx, |input, cx| input.set_value(kept, window, cx));
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.viewer = Some(Box::new(Viewer {
            input,
            open: None,
            drag: None,
            area: Rc::default(),
            picture: Rc::default(),
            bar: Bar::default(),
            focus,
            list: false,
            removed: false,
            said: None,
            _events: events,
        }));
        cx.notify();
    }

    fn close_viewer(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.keep_open_note(cx);
        if self.viewer.take().is_some() {
            self.pause(cx);
            // The keys go back to the tab.
            let workbench = self.workbench.clone();
            window.defer(cx, move |window, cx| {
                let _ = workbench.update(cx, |workbench, cx| workbench.focus_active(window, cx));
            });
        }
        cx.notify();
    }

    fn focus_viewer(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(viewer) = &self.viewer {
            viewer.focus.clone().focus(window, cx);
        }
    }

    /// Open the note that is being written for the field.
    fn write(&mut self, open: Open, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let text = open.note.text.clone();
        viewer.open = Some(open);
        viewer.list = false;
        viewer.said = None;
        viewer.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Why notes cannot be made on this video; `None` when they can.
    fn refused(&self) -> Option<&'static str> {
        if self.state.size.is_none() {
            None
        } else if self.state.duration.is_none() {
            Some(tr("Notes need a video with a known length."))
        } else {
            (!self.state.seekable).then(|| tr("Notes need a seekable video."))
        }
    }

    /// Start a note on `mark` on the frame that is shown.
    fn place(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.size.is_none() || self.refused().is_some() {
            return;
        }
        self.keep_open_note(cx);
        self.pause(cx);
        // To the millisecond, which names the frame.
        let time = (self.state.position * 1000.0).round() / 1000.0;
        if notes::frame_too_many(self.book.notes(), time) {
            if let Some(viewer) = &mut self.viewer {
                viewer.said =
                    Some(tr("Up to 8 frames. Remove notes from a frame to mark another.").into());
            }
            return cx.notify();
        }
        let note = Note {
            id: self.book.new_id(),
            text: String::new(),
            mark,
            time,
        };
        self.write(Open { note, new: true }, window, cx);
    }

    fn open_note(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.viewer.as_ref().and_then(|viewer| viewer.open.as_ref());
        if open.is_some_and(|open| open.note.id == id) {
            return;
        }
        self.keep_open_note(cx);
        let Some(note) = self.book.notes().iter().find(|note| note.id == id).cloned() else {
            return;
        };
        self.pause(cx);
        if !notes::same_frame(note.time, self.state.position) {
            self.seek(note.time, cx);
        }
        self.write(Open { note, new: false }, window, cx);
    }

    /// Enter and the button: nothing happens without words.
    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else {
            return;
        };
        if viewer.open.is_none() || viewer.input.read(cx).value().trim().is_empty() {
            return;
        }
        self.keep_open_note(cx);
        self.focus_viewer(window, cx);
    }

    /// Drop the new note, or remove the one that is open; either can be undone, with its words as they were typed.
    fn drop_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.viewer.as_ref().and_then(|viewer| viewer.open.as_ref()) else {
            return;
        };
        let (id, new) = (open.note.id, open.new);
        self.keep_open_note(cx);
        if self.book.notes().iter().any(|note| note.id == id) {
            self.book.remove(id);
            if let Some(viewer) = &mut self.viewer {
                viewer.removed = true;
            }
        } else if !new {
            return;
        }
        self.focus_viewer(window, cx);
        cx.notify();
    }

    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        self.keep_open_note(cx);
        if redo {
            self.book.redo();
        } else {
            self.book.undo();
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.removed = false;
        }
        cx.notify();
    }

    /// Play or move, which leaves the frame of the note that is open, so its words are kept.
    fn leave_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.open.is_some())
        {
            self.keep_open_note(cx);
            self.focus_viewer(window, cx);
        }
    }

    /// Whether the key was one of the window of the notes.
    fn viewer_key(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let held = stroke.modifiers;
        if stroke.key == "escape" {
            self.escape(window, cx);
            return true;
        }
        let Some(viewer) = &self.viewer else {
            return false;
        };
        // What is typed into a note is its words.
        if viewer.input.focus_handle(cx).is_focused(window) {
            return false;
        }
        if held.control && stroke.key == "z" {
            self.undo(held.shift, cx);
        } else if held.control || held.alt || held.platform {
            return false;
        } else if stroke.key == "space" {
            self.leave_frame(window, cx);
            self.toggle_play(cx);
        } else if let Some(to) = self.state.duration.and_then(|duration| {
            notes::key_target(&stroke.key, held.shift, self.state.position, duration)
        }) {
            self.leave_frame(window, cx);
            self.seek(to, cx);
        } else {
            return false;
        }
        true
    }

    /// The open note closes first, then the list, then the window.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if viewer.open.is_some() {
            self.keep_open_note(cx);
            self.focus_viewer(window, cx);
        } else if viewer.list {
            viewer.list = false;
            cx.notify();
        } else {
            self.close_viewer(window, cx);
        }
    }

    fn pointer_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let picture = viewer.picture.get();
        match &mut viewer.drag {
            Some(Drag::Place(_, to)) => *to = on_picture(picture, at),
            Some(Drag::Move {
                from, to, moved, ..
            }) => {
                *to = at;
                let by = at - *from;
                *moved |= f32::from(by.x).hypot(f32::from(by.y)) >= STILL;
                if !*moved {
                    return;
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn pointer_up(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let picture = viewer.picture.get();
        match viewer.drag.take() {
            Some(Drag::Place(from, _)) => {
                self.place(Mark::dragged(from, on_picture(picture, at)), window, cx);
            }
            Some(Drag::Move {
                mut note,
                from,
                moved: true,
                ..
            }) => {
                note.mark = shifted(note.mark, picture, at - from);
                match &mut viewer.open {
                    Some(open) if open.note.id == note.id => open.note.mark = note.mark,
                    _ => self.book.put(note),
                }
                cx.notify();
            }
            Some(Drag::Move { note, .. }) => self.open_note(note.id, window, cx),
            None => {}
        }
    }

    /// The marks on the frame that is shown, over the picture.
    fn marks(&self, viewer: &Viewer, shown: (f32, f32), cx: &Context<Self>) -> Vec<AnyElement> {
        if self.state.run == Run::Playing {
            return Vec::new();
        }
        let notes = self.book.notes();
        let pending = viewer.open.as_ref().filter(|open| open.new);
        let mut marks = Vec::new();
        for (at, note) in notes
            .iter()
            .chain(pending.map(|open| &open.note))
            .enumerate()
        {
            if !notes::same_frame(note.time, self.state.position) {
                continue;
            }
            let mark = match &viewer.drag {
                Some(Drag::Move {
                    note: dragged,
                    from,
                    to,
                    moved: true,
                }) if dragged.id == note.id => {
                    shifted(dragged.mark, viewer.picture.get(), *to - *from)
                }
                _ => note.mark,
            };
            marks.extend(box_of(mark, cx));
            let (x, y) = mark.corner();
            let id = note.id;
            let number = at + 1;
            let grabbed = note.clone();
            marks.push(
                div()
                    .id(("video-note", number))
                    .debug_selector(move || format!("video-note-{number}"))
                    .absolute()
                    .left(px(x.mul_add(shown.0, -BADGE / 2.0)))
                    .top(px(y.mul_add(shown.1, -BADGE / 2.0)))
                    .h(px(BADGE))
                    .min_w(px(BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(white())
                    .bg(cx.theme().info)
                    .text_color(cx.theme().info_foreground)
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(number.to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(viewer) = &mut this.viewer
                                && grabbed.id == id
                            {
                                viewer.drag = Some(Drag::Move {
                                    note: grabbed.clone(),
                                    from: event.position,
                                    to: event.position,
                                    moved: false,
                                });
                            }
                        }),
                    )
                    .into_any_element(),
            );
        }
        // The one that is being made.
        if let Some(Drag::Place(from, to)) = viewer.drag {
            marks.extend(box_of(Mark::dragged(from, to), cx));
        }
        marks
    }

    /// The room for the video, the picture in it with its marks, and the note that is being written.
    fn frame_room(&self, viewer: &Viewer, cx: &Context<Self>) -> Div {
        let room = viewer.area.get();
        let size = self.state.size.unwrap_or_default();
        let shown = fitted(size, room.size);
        let left = (f32::from(room.size.width) - shown.0) / 2.0;
        let top = (f32::from(room.size.height) - shown.1) / 2.0;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(measure(viewer.area.clone(), cx.weak_entity()))
            .child(
                div()
                    .debug_selector(|| "video-frame".to_owned())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(shown.0))
                    .h(px(shown.1))
                    .cursor(CursorStyle::Crosshair)
                    .child(measure(viewer.picture.clone(), cx.weak_entity()))
                    .children(self.picture.clone().map(|picture| {
                        img(ImageSource::Render(picture))
                            .absolute()
                            .size_full()
                            .object_fit(ObjectFit::Fill)
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            if let Some(viewer) = &mut this.viewer {
                                let at = on_picture(viewer.picture.get(), event.position);
                                viewer.drag = Some(Drag::Place(at, at));
                                cx.notify();
                            }
                        }),
                    )
                    .children(self.marks(viewer, shown, cx)),
            )
            .children(viewer.open.as_ref().map(|open| {
                let (x, y) = open.note.mark.corner();
                let room_width = f32::from(room.size.width);
                let room_height = f32::from(room.size.height);
                let beside = x.mul_add(shown.0, left + BADGE);
                let beside = beside.min(room_width - BUBBLE - 12.0).max(12.0);
                let below = y.mul_add(shown.1, top + BADGE / 2.0);
                let below = below.min(room_height - 120.0).max(0.0);
                self.bubble(viewer, open, cx)
                    .absolute()
                    .left(px(beside))
                    .top(px(below))
            }))
    }

    /// The field of a note with its buttons.
    fn bubble(&self, viewer: &Viewer, open: &Open, cx: &Context<Self>) -> Div {
        let notes = self.book.notes();
        let number = notes
            .iter()
            .position(|note| note.id == open.note.id)
            .unwrap_or(notes.len())
            + 1;
        let number = number.to_string();
        let text = viewer.input.read(cx).value();
        let long = text.chars().count();
        let new = open.new;
        div()
            .debug_selector(|| "video-note-box".to_owned())
            .w(px(BUBBLE))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .occlude()
            .child(div().text_xs().child(if new {
                SharedString::from(tr("New note"))
            } else {
                trf("Note {}", &[&number]).into()
            }))
            .child(Textarea::new(&viewer.input))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .children((long >= notes::LONG).then(|| {
                        div()
                            .mr_auto()
                            .text_xs()
                            .child(format!("{long} / {}", notes::LONGEST))
                    }))
                    .child(
                        Button::new("video-note-drop")
                            .debug_selector(|| "video-note-drop".to_owned())
                            .ghost()
                            .xsmall()
                            .icon(IconName::Trash)
                            .tooltip(if new {
                                trf("Discard note {}", &[&number])
                            } else {
                                trf("Remove note {}", &[&number])
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.drop_note(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("video-note-save")
                            .debug_selector(|| "video-note-save".to_owned())
                            .xsmall()
                            .icon(IconName::Check)
                            .tooltip(format!("{} (↵)", tr("Save")))
                            .disabled(text.trim().is_empty())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_note(window, cx)),
                            ),
                    ),
            )
    }

    /// The list of the notes.
    fn list(&self, cx: &Context<Self>) -> Div {
        let digits = notes::time_digits(self.book.notes());
        div()
            .absolute()
            .right_3()
            .bottom_16()
            .w(px(280.0))
            .max_h(rems(16.))
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .occlude()
            .children(self.book.notes().iter().enumerate().map(|(at, note)| {
                let id = note.id;
                let number = at + 1;
                Button::new(("video-note-row", at))
                    .debug_selector(move || format!("video-note-row-{number}"))
                    .ghost()
                    .small()
                    .label(format!(
                        "{number}. {}  {}",
                        note.text.lines().next().unwrap_or_default(),
                        notes::time_text(note.time, digits)
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_note(id, window, cx);
                    }))
            }))
    }

    /// Play, the time, the position with a tick at each noted frame, the speed and the number of notes.
    fn transport(&self, viewer: &Viewer, cx: &Context<Self>) -> Div {
        let duration = self.state.duration.unwrap_or_default();
        let time = notes::time_text(self.state.position, 1);
        let time = self.state.duration.map_or_else(
            || time.clone(),
            |duration| format!("{time} / {}", notes::time_text(duration, 0)),
        );
        let noted = notes::frames(self.book.notes());
        let ticks: Vec<f64> = noted
            .iter()
            .filter(|_| duration > 0.0)
            .map(|at| at / duration)
            .collect();
        let speed = self.speed;
        let count = self.note_count();
        let media = cx.weak_entity();
        div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .max_w(rems(32.))
            .child(
                self.play_button("video-play")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.leave_frame(window, cx);
                        this.toggle_play(cx);
                    })),
            )
            .child(div().text_xs().child(time))
            .child(
                bar(
                    "video-position",
                    &viewer.bar,
                    if duration > 0.0 {
                        self.state.position / duration
                    } else {
                        0.0
                    },
                    &ticks,
                    move |part, width, cx| {
                        if duration <= 0.0 {
                            return;
                        }
                        let to = notes::drag_target(part * duration, &noted, duration, width);
                        let _ = media.update(cx, |this, cx| {
                            this.keep_open_note(cx);
                            this.seek(to, cx);
                        });
                    },
                    cx,
                )
                .flex_1()
                .min_w_0(),
            )
            .child(
                Button::new("video-speed")
                    .debug_selector(|| "video-speed".to_owned())
                    .ghost()
                    .small()
                    .label(format!("{speed}×"))
                    .tooltip(trf("Playback speed {}×", &[&speed.to_string()]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let at = SPEEDS
                            .iter()
                            .position(|&of| (of - speed).abs() < f64::EPSILON);
                        let next = SPEEDS[at.map_or(0, |at| (at + 1) % SPEEDS.len())];
                        this.set_speed(next, cx);
                    })),
            )
            .children((count > 0).then(|| {
                Button::new("video-notes-list")
                    .debug_selector(|| "video-notes-list".to_owned())
                    .ghost()
                    .small()
                    .label(format!("{} {count}", tr("Notes")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.keep_open_note(cx);
                        if let Some(viewer) = &mut this.viewer {
                            viewer.list = !viewer.list;
                            cx.notify();
                        }
                    }))
            }))
    }

    /// The menu of the agents of the workspace, to one of which the notes are sent.
    fn send_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = self.workbench.clone();
        let media = cx.entity().downgrade();
        let writing = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.open.is_some());
        Button::new("video-send")
            .debug_selector(|| "video-send".to_owned())
            .primary()
            .small()
            .label(tr("Save & send notes"))
            .dropdown_caret(true)
            .disabled(self.note_count() == 0 && !writing)
            .dropdown_menu(move |built, _, cx| {
                let agents = workbench.upgrade().map_or_else(Vec::new, |workbench| {
                    workbench.read(cx).video_note_agents(cx)
                });
                if agents.is_empty() {
                    return built.label(tr("Start an agent in this workspace first"));
                }
                agents.into_iter().fold(built, |built, (tab, title)| {
                    let (workbench, media) = (workbench.clone(), media.clone());
                    built.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                        if let Some(media) = media.upgrade() {
                            let _ = workbench.update(cx, |workbench, cx| {
                                workbench.send_video_notes(&media, tab, window, cx);
                            });
                        }
                    }))
                })
            })
    }

    pub(super) fn viewer_window(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let size = window.viewport_size();
        let Some(viewer) = &self.viewer else {
            return deferred(anchored());
        };
        let name = super::super::name(&self.path);
        let status = self
            .refused()
            .map(SharedString::from)
            .or_else(|| viewer.said.clone());
        let started = viewer.open.is_some() || self.note_count() > 0;
        let hint = status.is_none() && !viewer.removed && !started;
        let content = div()
            .debug_selector(|| "video-notes".to_owned())
            .track_focus(&viewer.focus)
            .w(size.width)
            .h(size.height)
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .p_3()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            // The field would keep Escape for itself.
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                this.escape(window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // The tab behind has keys of its own; what is typed goes on to the field.
                if this.viewer_key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.pointer_moved(event.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.pointer_up(event.position, window, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(self.send_button(cx))
                    .child(
                        Button::new("video-notes-close")
                            .debug_selector(|| "video-notes-close".to_owned())
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip(tr("Close"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_viewer(window, cx);
                            })),
                    ),
            )
            .child(self.frame_room(viewer, cx))
            .child(
                div()
                    .h_6()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .children(status)
                    .when(hint, |line| line.child(tr("Click to pin, drag to box")))
                    .when(viewer.removed, |line| {
                        line.child(trf("{} removed", &["1"])).child(
                            Button::new("video-undo")
                                .debug_selector(|| "video-undo".to_owned())
                                .ghost()
                                .xsmall()
                                .label(tr("Undo"))
                                .disabled(!self.book.can_undo())
                                .on_click(cx.listener(|this, _, _, cx| this.undo(false, cx))),
                        )
                    }),
            )
            .child(self.transport(viewer, cx))
            .children(viewer.list.then(|| self.list(cx)));
        deferred(anchored().position(point(px(0.0), px(0.0))).child(content)).with_priority(1)
    }
}

/// `mark` moved by `by` pixels of the picture, kept on it.
fn shifted(mark: Mark, picture: Bounds<Pixels>, by: Point<Pixels>) -> Mark {
    let part = |by: Pixels, of: Pixels| {
        if of > px(0.0) {
            f32::from(by) / f32::from(of)
        } else {
            0.0
        }
    };
    let (dx, dy) = (
        part(by.x, picture.size.width),
        part(by.y, picture.size.height),
    );
    match mark {
        Mark::Pin { x, y } => Mark::Pin {
            x: (x + dx).clamp(0.0, 1.0),
            y: (y + dy).clamp(0.0, 1.0),
        },
        Mark::Box {
            x,
            y,
            width,
            height,
        } => Mark::Box {
            x: (x + dx).min(1.0 - width).max(0.0),
            y: (y + dy).min(1.0 - height).max(0.0),
            width,
            height,
        },
    }
}

/// The edges of a box; a pin has none.
fn box_of(mark: Mark, cx: &App) -> Option<AnyElement> {
    let Mark::Box {
        x,
        y,
        width,
        height,
    } = mark
    else {
        return None;
    };
    Some(
        div()
            .absolute()
            .left(relative(x))
            .top(relative(y))
            .w(relative(width))
            .h(relative(height))
            .border_2()
            .border_color(cx.theme().info)
            .into_any_element(),
    )
}
