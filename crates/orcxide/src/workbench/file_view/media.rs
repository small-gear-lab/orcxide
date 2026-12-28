// Sound and video in a tab are ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/document-media/MediaViewer.tsx
//   src/shared/file-preview/media-mime-types.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A file of sound or video in its tab: the picture, the bar that plays and moves it, and the notes of a video.

mod notes;
mod viewer;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_media::{Frame, Player, Run, Sound, State};

use super::{Content, FileView};
use crate::groups::Item;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::status::Status;
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};

/// How often a player that plays or moves is looked at.
const TICK: Duration = Duration::from_millis(33);

/// The speeds that the menu of the player offers, as that of the player of Orca, which is Chromium's.
const SPEEDS: [f64; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

/// Whether a file with the extension `kind` is played, and then whether it is a sound only. Orca's list.
pub(super) fn audio_only(kind: &str) -> Option<bool> {
    match kind {
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "oga" | "flac" | "opus" => Some(true),
        "mp4" | "m4v" | "mov" | "webm" => Some(false),
        _ => None,
    }
}

/// How loud media is played, the same for every tab.
#[derive(Clone, Copy)]
struct Loudness {
    volume: f64,
    muted: bool,
}

impl Default for Loudness {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
        }
    }
}

impl Global for Loudness {}

fn loudness(cx: &App) -> Loudness {
    cx.try_global::<Loudness>().copied().unwrap_or_default()
}

/// Where a bar is, as it was drawn last, and whether it is being dragged.
#[derive(Clone, Default)]
struct Bar {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    held: Rc<Cell<bool>>,
}

/// A bar that is pressed or dragged to the part `filled` of it, with marks at `ticks`. `moved` hears the part that
/// was chosen and the width of the bar.
fn bar(
    name: &'static str,
    held: &Bar,
    filled: f64,
    ticks: &[f64],
    moved: impl Fn(f64, f64, &mut App) + 'static,
    cx: &App,
) -> Div {
    let moved = Rc::new(moved);
    let choose = {
        let bounds = held.bounds.clone();
        move |x: Pixels, cx: &mut App| {
            let bounds = bounds.get();
            let width = f64::from(f32::from(bounds.size.width));
            if width > 0.0 {
                let part = f64::from(f32::from(x - bounds.origin.x)) / width;
                moved(part.clamp(0.0, 1.0), width, cx);
            }
        }
    };
    #[allow(clippy::cast_possible_truncation)]
    let part = |of: f64| relative(of.clamp(0.0, 1.0) as f32);
    let (bounds, dragging) = (held.bounds.clone(), held.held.clone());
    let follow = choose.clone();
    div()
        .debug_selector(move || name.to_owned())
        .relative()
        .h_4()
        .flex()
        .items_center()
        .cursor_pointer()
        .child(
            div()
                .w_full()
                .h_1()
                .rounded_full()
                .bg(cx.theme().muted)
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(cx.theme().primary)
                        .w(part(filled)),
                ),
        )
        .children(ticks.iter().map(|&at| {
            div()
                .absolute()
                .top_0()
                .left(part(at))
                .w_0p5()
                .h_1p5()
                .bg(cx.theme().info)
        }))
        .child(
            canvas(
                move |drawn, _, _| bounds.set(drawn),
                move |_, (), window, _| {
                    // A drag goes on outside the bar, until the button is let go.
                    let held = dragging.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble && held.get() {
                            if event.pressed_button == Some(MouseButton::Left) {
                                follow(event.position.x, cx);
                            } else {
                                held.set(false);
                            }
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
        .on_mouse_down(MouseButton::Left, {
            let held = held.held.clone();
            move |event, _, cx| {
                held.set(true);
                choose(event.position.x, cx);
                cx.stop_propagation();
            }
        })
}

/// The picture as GPUI takes it.
fn rendered(frame: Frame) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

pub(in crate::workbench) struct Media {
    /// The tab of the file.
    tab: Id,
    path: PathBuf,
    audio: bool,
    player: Option<Player>,
    state: State,
    picture: Option<Arc<RenderImage>>,
    speed: f64,
    /// What looks at the player while it plays or moves.
    ticking: Option<Task<()>>,
    seek_bar: Bar,
    volume_bar: Bar,
    workbench: WeakEntity<Workbench>,
    /// The notes of a video.
    book: notes::Book,
    /// The window over the tab where notes are made, while it is open.
    viewer: Option<Box<viewer::Viewer>>,
}

impl Media {
    pub(super) fn new(
        tab: Id,
        path: &Path,
        audio: bool,
        cx: &mut Context<Workbench>,
    ) -> Entity<Self> {
        // Tests make no sound.
        let sound = if cfg!(test) {
            Sound::Silent
        } else {
            Sound::System
        };
        let player = Player::open(path, !audio, sound).ok();
        let loud = loudness(cx);
        if let Some(player) = &player {
            player.set_volume(loud.volume);
            player.set_muted(loud.muted);
        }
        let workbench = cx.weak_entity();
        let media = cx.new(|cx| {
            cx.on_release(|this: &mut Self, cx| {
                if let Some(picture) = this.picture.take() {
                    cx.drop_image(picture, None);
                }
            })
            .detach();
            let mut media = Self {
                tab,
                path: path.to_owned(),
                audio,
                state: State {
                    run: if player.is_some() {
                        Run::Paused
                    } else {
                        Run::Failed
                    },
                    ..State::default()
                },
                player,
                picture: None,
                speed: 1.0,
                ticking: None,
                seek_bar: Bar::default(),
                volume_bar: Bar::default(),
                workbench,
                book: notes::Book::default(),
                viewer: None,
            };
            media.watch(cx);
            media
        });
        // What is under the picture says how the file stands.
        cx.observe(&media, |_, _, cx| cx.notify()).detach();
        media
    }

    /// Take the notes, the speed and the position of `old`, the player of the same file as it was.
    pub(super) fn take_over(&mut self, old: &Entity<Self>, cx: &mut Context<Self>) {
        let (book, speed, position) = old.update(cx, |old, cx| {
            old.keep_open_note(cx);
            (std::mem::take(&mut old.book), old.speed, old.state.position)
        });
        self.book = book;
        self.set_speed(speed, cx);
        self.seek(position, cx);
    }

    pub(super) fn failed(&self) -> bool {
        self.state.run == Run::Failed
    }

    /// Look at the player until it stands still.
    fn watch(&mut self, cx: &Context<Self>) {
        if self.ticking.is_some() || self.failed() {
            return;
        }
        self.ticking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if !this.update(cx, Self::look).unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// Take over how the player stands. Whether it is to be looked at again.
    fn look(&mut self, cx: &mut Context<Self>) -> bool {
        // What is not seen does not play on.
        let tab = self.tab;
        let shown = self
            .workbench
            .upgrade()
            .is_some_and(|workbench| workbench.read(cx).view_shown(Item::File(tab)));
        let Some(player) = &mut self.player else {
            self.ticking = None;
            return false;
        };
        if !shown {
            player.pause();
        }
        let state = player.state();
        let frame = player.frame().and_then(rendered);
        let loud = loudness(cx);
        player.set_volume(loud.volume);
        player.set_muted(loud.muted);
        if let Some(frame) = frame {
            if let Some(before) = self.picture.replace(frame) {
                cx.drop_image(before, None);
            }
            cx.notify();
        }
        if state != self.state {
            self.state = state;
            cx.notify();
        }
        let again = state.run == Run::Playing
            || state.run != Run::Failed && (state.settling || !state.ready);
        if !again {
            self.ticking = None;
        }
        again
    }

    fn tell(&mut self, what: impl FnOnce(&mut Player), cx: &mut Context<Self>) {
        let Some(player) = &mut self.player else {
            return;
        };
        what(player);
        self.state = player.state();
        self.watch(cx);
        cx.notify();
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        let playing = self.state.run == Run::Playing;
        self.tell(
            |player| {
                if playing {
                    player.pause();
                } else {
                    player.play();
                }
            },
            cx,
        );
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        self.tell(Player::pause, cx);
    }

    fn seek(&mut self, to: f64, cx: &mut Context<Self>) {
        self.tell(|player| player.seek(to), cx);
    }

    fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        self.speed = speed;
        self.tell(|player| player.set_rate(speed), cx);
    }

    fn set_loudness(&mut self, loud: Loudness, cx: &mut Context<Self>) {
        cx.set_global(loud);
        self.tell(
            |player| {
                player.set_volume(loud.volume);
                player.set_muted(loud.muted);
            },
            cx,
        );
    }

    /// A key of the player, on its tab. Whether it was one.
    pub(super) fn key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let held = stroke.modifiers;
        if self.failed() || self.viewer.is_some() || held.control || held.alt || held.platform {
            return false;
        }
        if stroke.key == "space" {
            self.toggle_play(cx);
        } else if let Some(to) = self.state.duration.and_then(|duration| {
            notes::key_target(&stroke.key, held.shift, self.state.position, duration)
        }) {
            self.seek(to, cx);
        } else {
            return false;
        }
        true
    }

    fn play_button(&self, name: &'static str) -> Button {
        let playing = self.state.run == Run::Playing;
        Button::new(name)
            .debug_selector(move || name.to_owned())
            .ghost()
            .small()
            .icon(if playing {
                IconName::Pause
            } else {
                IconName::Play
            })
            .tooltip(tr(if playing { "Pause" } else { "Play" }))
    }

    /// The bar under a video, or all of the player of a sound.
    fn controls(&self, cx: &Context<Self>) -> Div {
        let duration = self.state.duration.unwrap_or_default();
        let time = self.state.duration.map_or_else(
            || notes::time_text(self.state.position, 0),
            |duration| {
                format!(
                    "{} / {}",
                    notes::time_text(self.state.position, 0),
                    notes::time_text(duration, 0)
                )
            },
        );
        let this = cx.weak_entity();
        div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                self.play_button("media-play")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(div().debug_selector(|| "media-time".to_owned()).child(time))
            .child(
                bar(
                    "media-position",
                    &self.seek_bar,
                    if duration > 0.0 {
                        self.state.position / duration
                    } else {
                        0.0
                    },
                    &[],
                    move |part, _, cx| {
                        let _ = this.update(cx, |this, cx| this.seek(part * duration, cx));
                    },
                    cx,
                )
                .flex_1()
                .min_w_0(),
            )
            .children(self.sound_controls(cx))
            .child(self.speed_menu(cx))
    }

    fn sound_controls(&self, cx: &Context<Self>) -> [AnyElement; 2] {
        let loud = loudness(cx);
        let volume = cx.weak_entity();
        let mute = Button::new("media-mute")
            .debug_selector(|| "media-mute".to_owned())
            .ghost()
            .small()
            .icon(if loud.muted || loud.volume <= 0.0 {
                IconName::VolumeX
            } else {
                IconName::Volume2
            })
            .tooltip(tr(if loud.muted { "Unmute" } else { "Mute" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                let loud = loudness(cx);
                let muted = !loud.muted;
                this.set_loudness(Loudness { muted, ..loud }, cx);
            }));
        let level = bar(
            "media-volume",
            &self.volume_bar,
            if loud.muted { 0.0 } else { loud.volume },
            &[],
            move |part, _, cx| {
                let _ = volume.update(cx, |this, cx| {
                    let (volume, muted) = (part, false);
                    this.set_loudness(Loudness { volume, muted }, cx);
                });
            },
            cx,
        )
        .w_16();
        [mute.into_any_element(), level.into_any_element()]
    }

    fn speed_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let speed = self.speed;
        let menu = cx.weak_entity();
        Button::new("media-speed")
            .debug_selector(|| "media-speed".to_owned())
            .ghost()
            .small()
            .label(format!("{speed}×"))
            .tooltip(trf("Playback speed {}×", &[&speed.to_string()]))
            .dropdown_menu(move |built, _, _| {
                SPEEDS.into_iter().fold(built, |built, of| {
                    let menu = menu.clone();
                    built.item(
                        PopupMenuItem::new(format!("{of}×"))
                            .checked((of - speed).abs() < f64::EPSILON)
                            .on_click(move |_, _, cx| {
                                let _ = menu.update(cx, |this, cx| this.set_speed(of, cx));
                            }),
                    )
                })
            })
    }
}

impl Render for Media {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4();
        if self.failed() {
            return shown.child(
                div()
                    .debug_selector(|| "media-failed".to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Unable to play this media file. The file may be unavailable or use an unsupported codec.")),
            );
        }
        if self.audio {
            return shown.child(div().w_full().max_w(rems(32.)).child(self.controls(cx)));
        }
        shown
            .child(
                div()
                    .id("media-picture")
                    .debug_selector(|| "media-picture".to_owned())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .cursor_pointer()
                    .children(self.picture.clone().map(|picture| {
                        img(ImageSource::Render(picture))
                            .size_full()
                            .object_fit(ObjectFit::ScaleDown)
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(self.controls(cx))
            .when(self.viewer.is_some(), |shown| {
                shown.child(self.viewer_window(window, cx))
            })
    }
}

impl Workbench {
    /// The player of the file of the tab `id`, when it is a sound or a video.
    fn media_of(&self, id: Id) -> Option<&Entity<Media>> {
        match &self.files.iter().find(|file| file.id == id)?.content {
            Content::Media(media) => Some(media),
            _ => None,
        }
    }

    /// The player, with the buttons of Orca under it: notes on a video, and the application of the system.
    pub(super) fn media_body(id: Id, media: &Entity<Media>, cx: &Context<Self>) -> AnyElement {
        let shown = media.read(cx);
        let count = shown.note_count();
        let annotate = shown.can_annotate().then(|| {
            let media = media.clone();
            Button::new(("media-annotate", id))
                .debug_selector(|| "media-annotate".to_owned())
                .label(if count == 0 {
                    SharedString::from(tr("Annotate"))
                } else {
                    trf("Edit notes ({})", &[&count.to_string()]).into()
                })
                .outline()
                .small()
                .on_click(move |_, window, cx| {
                    media.update(cx, |media, cx| media.annotate(window, cx));
                })
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(media.clone()))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .children(annotate)
                    .child(Self::default_app_button(id, cx)),
            )
            .into_any_element()
    }

    /// A key of the player of the tab `id`. Whether it was one.
    pub(super) fn media_key(&self, id: Id, stroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        self.media_of(id)
            .cloned()
            .is_some_and(|media| media.update(cx, |media, cx| media.key(stroke, cx)))
    }

    /// The tabs of the workspace in which an agent runs, with their names.
    fn video_note_agents(&self, cx: &App) -> Vec<(Id, String)> {
        let workspace = self.workspace();
        workspace
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.agent.is_some())
            .map(|(at, tab)| (tab.id, self.tab_title(tab, at, cx)))
            .collect()
    }

    /// Put the notes of a video to the agent of the tab `tab`. They are kept unless it takes them.
    fn send_video_notes(
        &self,
        media: &Entity<Media>,
        tab: Id,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        media.update(cx, Media::keep_open_note);
        let text = media.read(cx).notes_text();
        if text.is_empty() {
            return;
        }
        let found = self
            .workspace()
            .tabs
            .iter()
            .find(|other| other.id == tab && other.agent.is_some())
            .and_then(|tab| {
                let pane = self.panes.get(&tab.active)?;
                let asks = pane.status == Some(Status::Waiting)
                    || pane.status_file.as_deref().and_then(Status::read) == Some(Status::Waiting);
                Some((pane.view.clone(), asks))
            });
        // As the notes on a diff: not to a shell that is left when the agent ended, and not to a question of the
        // agent, which Enter would answer.
        let refused = match found {
            None => Some("Start an agent in this workspace first"),
            Some((_, true)) => Some("The agent asks something: the notes are kept"),
            Some((view, false)) if view.read(cx).say(&self.reader(None), &text) => None,
            Some(_) => Some("The agent takes no input now: the notes are kept"),
        };
        match refused {
            Some(why) => media.update(cx, |media, cx| media.not_delivered(why, cx)),
            None => media.update(cx, |media, cx| media.delivered(window, cx)),
        }
    }
}

impl FileView {
    /// Whether it is a video with notes that were not sent.
    pub(in crate::workbench) fn has_notes(&self, cx: &App) -> bool {
        matches!(&self.content, Content::Media(media) if media.read(cx).note_count() > 0)
    }

    /// Keep the note that is being written on it, before it is counted.
    pub(in crate::workbench) fn keep_open_note(&self, cx: &mut Context<Workbench>) {
        if let Content::Media(media) = &self.content {
            media.update(cx, Media::keep_open_note);
        }
    }
}

impl Workbench {
    /// The videos with notes that were not sent.
    pub(in crate::workbench) fn noted_files(&self, cx: &App) -> Vec<PathBuf> {
        let noted = self.files.iter().filter(|file| file.has_notes(cx));
        noted.map(|file| file.path.clone()).collect()
    }

    /// The same of every window.
    pub(in crate::workbench) fn noted_anywhere(&self, cx: &App) -> Vec<PathBuf> {
        let mut noted = self.noted_files(cx);
        for other in self.other_windows(cx) {
            noted.extend(other.workbench.read(cx).noted_files(cx));
        }
        noted
    }

    /// Keep what is being written on every video, before the notes are counted.
    pub(in crate::workbench) fn keep_open_notes(&self, cx: &mut Context<Self>) {
        for file in &self.files {
            file.keep_open_note(cx);
        }
    }

    /// Ask before the window goes with notes that were not sent, one video after the other. Unless the user stays,
    /// `panes` are closed and the window goes.
    pub(in crate::workbench) fn ask_unsent_notes(
        &mut self,
        panes: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter().find(|file| file.has_notes(cx)) else {
            return;
        };
        let (id, name) = (file.id, super::name(&file.path));
        let said = trf(
            "“{}” has notes on it that were not sent. Closing it discards them.",
            &[&name],
        );
        let discard = Choice::new("discard", "Discard", true, move |this, window, cx| {
            this.drop_files(|file| file.id == id, cx);
            this.ask_or_end(panes.clone(), window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(
            tr("Discard your notes?").to_owned(),
            vec![Line::Text(said)],
            vec![discard],
            ticket,
            cx,
        );
        self.ask_confirmation(confirmation, window, cx);
    }
}

#[cfg(test)]
impl Workbench {
    fn shown_media(&self) -> &Entity<Media> {
        match &self.file().expect("a file").content {
            Content::Media(media) => media,
            _ => panic!("no sound or video"),
        }
    }

    /// Where the player of the file that is shown is, in seconds.
    pub(in crate::workbench) fn media_position(&self, cx: &App) -> f64 {
        self.shown_media().read(cx).state.position
    }

    /// The words of the notes on the file that is shown.
    pub(in crate::workbench) fn media_notes(&self, cx: &App) -> String {
        self.shown_media().read(cx).notes_text()
    }
}
