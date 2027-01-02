// The tab of a device, its toolbar, its menu and its words follow Orca (https://github.com/stablyai/orca), commit
// 219953a35e:
//   src/renderer/src/components/emulator-pane/EmulatorPane.tsx
//   src/renderer/src/components/emulator-pane/devices/emulator-pane-toolbar.tsx
//   src/renderer/src/components/emulator-pane/devices/emulator-more-actions-menu.tsx
//   src/renderer/src/components/emulator-pane/session/emulator-opening-message.ts
//   src/renderer/src/components/emulator-pane/session/emulator-pane-error-copy.ts
//   src/renderer/src/components/emulator-pane/session/save-emulator-screenshot.ts
//   src/main/emulator/emulator-opening-preference.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Mobile Emulator": the screen of an Android device in a tab, which is touched and typed into.
//!
//! The device of the tab is the one of the workspace, which `orcxide emulator` commands are about too. Its screen is
//! read with `screencap`, a picture after the other: Orca streams it with scrcpy.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::confirm::{Choice, Confirmation, Line};
use super::{Overlay, Workbench};
use crate::cli::Failure;
use crate::cli::emulator::{World, names_device};
use crate::config::{EmulatorOpening, MobileEmulatorConfig};
use crate::groups::Item;
use crate::i18n::{tr, trf};

/// Between two pictures of the screen.
const PAUSE: Duration = Duration::from_millis(250);
/// A press that moved less than this part of the screen is a tap.
const STILL: f32 = 0.02;
/// How many devices are remembered as used.
const REMEMBERED: usize = 20;

/// The tab of the window, whatever the workspace.
#[derive(Default)]
pub(super) struct Emulator {
    /// The workspace whose device is shown.
    place: PathBuf,
    devices: Vec<Value>,
    /// The name or id of the device of the list.
    chosen: Option<String>,
    /// The serial of the device whose screen is shown.
    pub(super) serial: Option<String>,
    pub(super) picture: Option<Arc<RenderImage>>,
    /// Why a device has to be chosen, or what went wrong.
    pub(super) said: Option<SharedString>,
    /// While a device is listed or started.
    pub(super) busy: bool,
    work: Option<Task<()>>,
    /// Reads the screen, while the tab shows it.
    stream: Option<Task<()>>,
    focus: Option<FocusHandle>,
    /// Where the picture was drawn.
    drawn: Rc<Cell<Bounds<Pixels>>>,
    /// Where on the screen the pointer went down, as parts of it.
    pressed: Option<(Point<f32>, Instant)>,
    /// "Open URL…".
    url: Option<Entity<InputState>>,
    /// In place of the runtime directory, for tests.
    pub(super) state: Option<PathBuf>,
}

/// The place of `at` on the picture drawn at `drawn`, as parts from 0 to 1; none outside of it.
fn part_of(at: Point<Pixels>, drawn: Bounds<Pixels>) -> Option<Point<f32>> {
    if drawn.size.width <= px(0.) || drawn.size.height <= px(0.) || !drawn.contains(&at) {
        return None;
    }
    Some(point(
        (at.x - drawn.origin.x) / drawn.size.width,
        (at.y - drawn.origin.y) / drawn.size.height,
    ))
}

/// Where a picture of `width` by `height` stands in `room` when all of it shows.
fn fitted(room: Bounds<Pixels>, width: u32, height: u32) -> Bounds<Pixels> {
    #[allow(clippy::cast_precision_loss)]
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (f32::from(room.size.width) / width).min(f32::from(room.size.height) / height);
    let size = size(px(width * scale), px(height * scale));
    let origin = point(
        room.origin.x + (room.size.width - size.width) / 2.,
        room.origin.y + (room.size.height - size.height) / 2.,
    );
    Bounds { origin, size }
}

/// What a key of a keyboard is on the device: a key it has, or text.
#[derive(Debug, PartialEq, Eq)]
enum Typed {
    Key(u32),
    Text(String),
}

fn typed(keystroke: &Keystroke) -> Option<Typed> {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform {
        return None;
    }
    let key = match keystroke.key.as_str() {
        "backspace" => 67,
        "delete" => 112,
        "enter" => 66,
        "tab" => 61,
        "escape" => 111,
        "up" => 19,
        "down" => 20,
        "left" => 21,
        "right" => 22,
        "home" => 122,
        "end" => 123,
        "pageup" => 92,
        "pagedown" => 93,
        "space" => 62,
        _ => {
            let text = keystroke.key_char.clone()?;
            // `adb` types US ASCII only.
            let ascii = text.bytes().all(|b| (0x21..=0x7e).contains(&b));
            return ascii.then_some(Typed::Text(text));
        }
    };
    Some(Typed::Key(key))
}

/// The picture of a PNG of `screencap`, which some devices print a warning before.
fn pictured(bytes: &[u8]) -> Result<Arc<RenderImage>, String> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let at = bytes.windows(SIGNATURE.len()).position(|w| w == SIGNATURE);
    let at = at.ok_or_else(|| "The device sent no picture.".to_owned())?;
    let mut picture = image::load_from_memory_with_format(&bytes[at..], image::ImageFormat::Png)
        .map_err(|why| why.to_string())?
        .into_rgba8();
    // As GPUI takes it.
    for pixel in picture.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(picture)])))
}

/// `recent` with `name` at its front.
fn remembered(recent: &[String], name: &str) -> Vec<String> {
    let rest = recent.iter().filter(|used| *used != name).cloned();
    std::iter::once(name.to_owned())
        .chain(rest)
        .take(REMEMBERED)
        .collect()
}

/// The device that a new tab opens, or why one has to be chosen.
fn opened(
    settings: &MobileEmulatorConfig,
    recent: &[String],
    devices: &[Value],
) -> Result<String, &'static str> {
    const ASK: &str = "Choose a device to open.";
    const MISSING: &str = "The saved device is no longer on this computer. Choose another device.";
    let wanted = match settings.opening {
        EmulatorOpening::Ask => return Err(ASK),
        EmulatorOpening::Specific => Some(&settings.default_device).filter(|d| !d.is_empty()),
        EmulatorOpening::LastUsed => recent.first(),
    };
    let wanted = wanted.ok_or(ASK)?;
    devices
        .iter()
        .any(|device| names_device(device, wanted))
        .then(|| wanted.clone())
        .ok_or(MISSING)
}

/// The name a device is kept by: that of a virtual device, else its serial.
pub(super) fn kept_name(device: &Value) -> &str {
    let key = if device["detail"] == "device" {
        "id"
    } else {
        "name"
    };
    device[key].as_str().unwrap_or_default()
}

impl Workbench {
    /// Whether "New Mobile Emulator" is offered.
    pub(super) fn mobile_emulator_offered(&self) -> bool {
        self.emulator_settings().enabled
    }

    /// The devices and what is kept of them, as the settings say them now.
    fn emulator_world(&self) -> Result<World, String> {
        World::of(self.emulator_settings(), self.emulator.state.clone()).map_err(|why| why.message)
    }

    /// Show the tab of the device, which is made if the workspace has none.
    pub(super) fn open_emulator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.emulator_settings().enabled {
            self.sidebar
                .report(tr("Mobile Emulator is disabled in Settings.").to_owned());
            cx.notify();
            return;
        }
        self.overlay = Some(Overlay::Emulator);
        self.cleanup = None;
        self.emulator_focus(cx);
        self.follow_emulator(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The keys of the screen of the device.
    pub(super) fn emulator_focus(&mut self, cx: &App) -> FocusHandle {
        self.emulator
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone()
    }

    fn emulator_place(&self, cx: &App) -> PathBuf {
        (self.workspace().path.clone())
            .or_else(|| self.active_view()?.read(cx).working_directory())
            .unwrap_or_default()
    }

    /// List the devices, and show the one of the workspace, else the one that the settings open.
    pub(super) fn follow_emulator(&mut self, cx: &mut Context<Self>) {
        self.emulator_focus(cx);
        let place = self.emulator_place(cx);
        if self.emulator.busy {
            return;
        }
        if self.emulator.place == place && self.emulator.serial.is_some() {
            self.stream_emulator(cx);
            return;
        }
        if self.emulator.place != place {
            self.drop_emulator_picture(cx);
            self.emulator.serial = None;
            self.emulator.chosen = None;
        }
        self.emulator.place.clone_from(&place);
        let world = match self.emulator_world() {
            Ok(world) => world,
            Err(why) => {
                self.emulator.said = Some(why.into());
                return;
            }
        };
        self.emulator.busy = true;
        let listed = cx.background_executor().spawn(async move {
            let devices = world.devices().map_err(|why| why.message)?;
            let attached = world.attached_serial(&place);
            Ok::<_, String>((devices, attached))
        });
        self.emulator.work = Some(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            let _ = this.update(cx, |this, cx| this.emulator_listed(listed, cx));
        }));
        cx.notify();
    }

    fn emulator_listed(
        &mut self,
        listed: Result<(Vec<Value>, Option<String>), String>,
        cx: &mut Context<Self>,
    ) {
        self.emulator.busy = false;
        cx.notify();
        let (devices, attached) = match listed {
            Ok(listed) => listed,
            Err(why) => {
                self.emulator.devices.clear();
                let what = tr("Could not list emulator devices.");
                self.emulator.said = Some(format!("{what} {why}").into());
                return;
            }
        };
        self.emulator.devices = devices;
        self.emulator.said = None;
        let devices = &self.emulator.devices;
        if devices.is_empty() {
            let none =
                tr("No emulator devices found. Add an Android Virtual Device in Android Studio.");
            self.emulator.said = Some(none.into());
            return;
        }
        // A device that already runs for this workspace is shown without being chosen.
        if let Some(serial) = attached
            && let Some(named) = devices.iter().find(|device| device["id"] == *serial)
        {
            self.emulator.chosen = Some(kept_name(named).to_owned());
            self.emulator.serial = Some(serial);
            self.stream_emulator(cx);
            return;
        }
        let settings = self.emulator_settings();
        match opened(&settings, &self.kept.view.emulator_recent, devices) {
            Ok(name) => {
                self.emulator.chosen = Some(name);
                self.connect_emulator(cx);
            }
            Err(why) => self.emulator.said = Some(tr(why).into()),
        }
    }

    /// Start the chosen device if it is off, and make it the one of the workspace.
    pub(super) fn connect_emulator(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.emulator.chosen.clone() else {
            return;
        };
        let world = match self.emulator_world() {
            Ok(world) => world,
            Err(why) => {
                self.emulator.said = Some(why.into());
                return;
            }
        };
        let recent = remembered(&self.kept.view.emulator_recent, &name);
        self.kept.view.emulator_recent = recent;
        self.remember();
        let place = self.emulator.place.clone();
        self.emulator.busy = true;
        self.emulator.said = None;
        self.emulator.serial = None;
        self.emulator.stream = None;
        self.drop_emulator_picture(cx);
        let started = cx
            .background_executor()
            .spawn(async move { world.connect(place, &name).map_err(|why| why.message) });
        self.emulator.work = Some(cx.spawn(async move |this, cx| {
            let started = started.await;
            let _ = this.update(cx, |this, cx| {
                this.emulator.busy = false;
                match started {
                    Ok(serial) => {
                        this.emulator.serial = Some(serial);
                        this.stream_emulator(cx);
                    }
                    Err(why) => {
                        let what = tr(
                            "Could not start the emulator. Make sure Android Studio is set up, then try another device.",
                        );
                        this.emulator.said = Some(format!("{what} {why}").into());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn emulator_shown(&self, cx: &App) -> bool {
        self.view_shown(Item::Emulator) && self.emulator.place == self.emulator_place(cx)
    }

    fn drop_emulator_picture(&mut self, cx: &mut App) {
        if let Some(picture) = self.emulator.picture.take() {
            cx.drop_image(picture, None);
        }
    }

    /// Read the screen of the device until the tab is no longer shown.
    fn stream_emulator(&mut self, cx: &Context<Self>) {
        let (Some(serial), Ok(world)) = (self.emulator.serial.clone(), self.emulator_world())
        else {
            return;
        };
        let world = Arc::new(world);
        self.emulator.stream = Some(cx.spawn(async move |this, cx| {
            loop {
                let (of, read_from) = (world.clone(), serial.clone());
                let read = cx.background_executor().spawn(async move {
                    let bytes = of.screen_png(&read_from).map_err(|why| why.message)?;
                    pictured(&bytes)
                });
                let read = read.await;
                let go_on = this.update(cx, |this, cx| {
                    let failed = read.is_err();
                    this.drop_emulator_picture(cx);
                    match read {
                        Ok(picture) => this.emulator.picture = Some(picture),
                        Err(why) => {
                            this.emulator.serial = None;
                            this.emulator.said = Some(why.into());
                        }
                    }
                    cx.notify();
                    !failed && this.emulator_shown(cx)
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(PAUSE).await;
            }
        }));
    }

    /// Do something with the device that is shown, and say what went wrong.
    fn on_emulator(
        &self,
        what: impl FnOnce(&World, &str) -> Result<(), Failure> + Send + 'static,
        cx: &Context<Self>,
    ) {
        let (Some(serial), Ok(world)) = (self.emulator.serial.clone(), self.emulator_world())
        else {
            return;
        };
        let done = cx
            .background_executor()
            .spawn(async move { what(&world, &serial).map_err(|why| why.message) });
        cx.spawn(async move |this, cx| {
            if let Err(why) = done.await {
                let _ = this.update(cx, |this, cx| {
                    this.emulator.said = Some(why.into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn press_emulator_key(&self, code: u32, cx: &Context<Self>) {
        self.on_emulator(move |world, serial| world.key(serial, code), cx);
    }

    /// The pointer was let go at `to`: a tap where it hardly moved, else a swipe.
    fn release_emulator(&mut self, to: Point<Pixels>, cx: &Context<Self>) {
        let Some((from, since)) = self.emulator.pressed.take() else {
            return;
        };
        let drawn = self.emulator.drawn.get();
        let to = point(
            ((to.x - drawn.origin.x) / drawn.size.width).clamp(0., 1.),
            ((to.y - drawn.origin.y) / drawn.size.height).clamp(0., 1.),
        );
        let moved = (to.x - from.x).abs().max((to.y - from.y).abs());
        let held = since
            .elapsed()
            .clamp(Duration::from_millis(50), Duration::from_secs(3));
        let at = |p: Point<f32>| (f64::from(p.x), f64::from(p.y));
        let (from, to) = (at(from), at(to));
        if moved < STILL && held < Duration::from_millis(500) {
            self.on_emulator(move |world, serial| world.tap(serial, from), cx);
        } else {
            // A long press is a swipe that goes nowhere.
            self.on_emulator(move |world, serial| world.swipe(serial, from, to, held), cx);
        }
    }

    fn rotate_emulator(&self, left: bool, cx: &Context<Self>) {
        self.on_emulator(move |world, serial| world.turn(serial, left), cx);
    }

    fn ask_emulator_shutdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(serial) = self.emulator.serial.clone() else {
            return;
        };
        let lines = vec![Line::Warning(trf(
            "What runs on {} and was not saved there is lost.",
            &[&serial],
        ))];
        let shut = Choice::new(
            "emulator-shutdown-confirm",
            "Shut down",
            true,
            move |this: &mut Self, _, cx| this.shut_emulator_down(serial.clone(), cx),
        );
        let ticket = self.next_id();
        let title = tr("Shut down emulator").to_owned();
        let asked = Confirmation::new(title, lines, vec![shut], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn shut_emulator_down(&mut self, serial: String, cx: &mut Context<Self>) {
        let Ok(world) = self.emulator_world() else {
            return;
        };
        self.emulator.serial = None;
        self.emulator.stream = None;
        self.drop_emulator_picture(cx);
        let done = cx
            .background_executor()
            .spawn(async move { world.shut_down(&serial).map_err(|why| why.message) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(why) = done {
                    let what = tr(
                        "Could not shut down the emulator. Try again, or stop it from your emulator manager.",
                    );
                    this.emulator.said = Some(format!("{what} {why}").into());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_emulator_screenshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(serial), Ok(world)) = (self.emulator.serial.clone(), self.emulator_world())
        else {
            return;
        };
        let now = jiff::Timestamp::now()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d at %H.%M.%S")
            .to_string();
        let name: String = self
            .emulator
            .chosen
            .as_deref()
            .unwrap_or("Emulator")
            .chars()
            .map(|c| if "\\/:*?\"<>|".contains(c) { ' ' } else { c })
            .collect();
        let home = std::env::var_os("HOME").map_or_else(PathBuf::new, PathBuf::from);
        let picked = cx.prompt_for_new_path(&home, Some(&format!("{name} {now}.png")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let to = path.clone();
            let saved = cx
                .background_executor()
                .spawn(async move { world.screenshot(&serial, &to).map_err(|why| why.message) });
            let saved = saved.await;
            let _ = this.update(cx, |this, cx| {
                match saved {
                    Ok(()) => this
                        .sidebar
                        .report(trf("Saved {}", &[&path.display().to_string()])),
                    Err(why) => this.emulator.said = Some(why.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_emulator_url(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.emulator.url.take() else {
            return;
        };
        let url = field.read(cx).value().trim().to_owned();
        if !url.is_empty() {
            self.on_emulator(move |world, serial| world.open_url(serial, &url), cx);
        }
        cx.notify();
    }

    fn emulator_devices_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let chosen = self.emulator.chosen.clone();
        let choices: Vec<(String, String)> = self
            .emulator
            .devices
            .iter()
            .map(|device| {
                let name = device["name"].as_str().unwrap_or_default();
                let state = if device["state"] == "booted" {
                    tr("Running")
                } else {
                    tr("Off")
                };
                (kept_name(device).to_owned(), format!("{name} · {state}"))
            })
            .collect();
        let name = chosen
            .clone()
            .unwrap_or_else(|| tr("Choose device").to_owned());
        let workbench = cx.weak_entity();
        Button::new("emulator-picker")
            .debug_selector(|| "emulator-picker".to_owned())
            .outline()
            .small()
            .label(name)
            .dropdown_caret(true)
            .disabled(self.emulator.busy)
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, (kept, label)| {
                    let workbench = workbench.clone();
                    let (value, checked) = (kept.clone(), chosen.as_ref() == Some(kept));
                    let item = PopupMenuItem::new(label.clone()).checked(checked);
                    menu.item(item.on_click(move |_, _, cx| {
                        let value = value.clone();
                        let _ = workbench.update(cx, |this, cx| {
                            this.emulator.chosen = Some(value);
                            this.connect_emulator(cx);
                        });
                    }))
                })
            })
    }

    fn emulator_more_menu(workbench: &WeakEntity<Self>, menu: PopupMenu) -> PopupMenu {
        type Run = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);
        let item = |label: &'static str, run: Run| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                let _ = workbench.update(cx, |this, cx| run(this, window, cx));
            })
        };
        menu.item(item("Take screenshot", Self::save_emulator_screenshot))
            .item(item("Open URL…", |this, window, cx| {
                let field = cx.new(|cx| InputState::new(window, cx).placeholder("https://"));
                field.update(cx, |field, cx| field.focus(window, cx));
                this.emulator.url = Some(field);
                cx.notify();
            }))
            .separator()
            .item(item("Rotate left", |this, _, cx| {
                this.rotate_emulator(true, cx);
            }))
            .item(item("Rotate right", |this, _, cx| {
                this.rotate_emulator(false, cx);
            }))
            .separator()
            .item(item("Volume up", |this, _, cx| {
                this.press_emulator_key(24, cx);
            }))
            .item(item("Volume down", |this, _, cx| {
                this.press_emulator_key(25, cx);
            }))
            .item(item("Power button (lock or wake)", |this, _, cx| {
                this.press_emulator_key(26, cx);
            }))
    }

    fn emulator_toolbar(&self, cx: &Context<Self>) -> Div {
        let page = &self.emulator;
        let live = page.serial.is_some();
        let status = if live {
            tr("Connected")
        } else if page.busy {
            tr("Working…")
        } else {
            tr("Not connected")
        };
        let icon = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .icon(icon)
                .tooltip(tr(label))
        };
        let key = |id: &'static str, name: IconName, label: &'static str, code: u32| {
            icon(id, name, label)
                .on_click(cx.listener(move |this, _, _, cx| this.press_emulator_key(code, cx)))
        };
        let connect = (!live && !page.busy).then(|| {
            let (id, label) = if page.devices.is_empty() {
                ("emulator-retry", "Retry")
            } else {
                ("emulator-connect", "Connect")
            };
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .primary()
                .small()
                .label(tr(label))
                .disabled(!page.devices.is_empty() && page.chosen.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.emulator.devices.is_empty() {
                        this.follow_emulator(cx);
                    } else {
                        this.connect_emulator(cx);
                    }
                }))
        });
        let workbench = cx.weak_entity();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .children((!page.devices.is_empty()).then(|| self.emulator_devices_menu(cx)))
            .children(connect)
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(status),
            )
            .when(live, |bar| {
                bar.child(key("emulator-back", IconName::ArrowLeft, "Back", 4))
                    .child(key("emulator-home", IconName::House, "Home", 3))
                    .child(key(
                        "emulator-recents",
                        IconName::Layers,
                        "Recent apps",
                        187,
                    ))
                    .child(
                        icon("emulator-rotate", IconName::RotateCw, "Rotate").on_click(
                            cx.listener(|this, _, _, cx| this.rotate_emulator(false, cx)),
                        ),
                    )
                    .child(
                        icon(
                            "emulator-shutdown",
                            IconName::PowerOff,
                            "Shut down emulator",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_emulator_shutdown(window, cx);
                        })),
                    )
                    .child(
                        icon("emulator-more", IconName::Ellipsis, "More actions").dropdown_menu(
                            move |menu, _, _| Self::emulator_more_menu(&workbench, menu),
                        ),
                    )
            })
    }

    /// The picture of the screen, which takes the pointer and the keys.
    fn emulator_screen(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let picture = self.emulator.picture.clone()?;
        let focus = self.emulator.focus.clone()?;
        let drawn = self.emulator.drawn.clone();
        let size = picture.size(0);
        let (width, height) = (size.width.0.unsigned_abs(), size.height.0.unsigned_abs());
        let paint = canvas(
            |_, _, _| {},
            move |room, (), window, _| {
                let at = fitted(room, width, height);
                drawn.set(at);
                let _ = window.paint_image(at, at, Corners::default(), picture, 0, false);
            },
        )
        .size_full();
        Some(
            div()
                .id("emulator-screen")
                .debug_selector(|| "emulator-screen".to_owned())
                .track_focus(&focus)
                .flex_1()
                .min_h_0()
                .m_2()
                .child(paint)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        window.focus(&focus, cx);
                        this.emulator.pressed = part_of(event.position, this.emulator.drawn.get())
                            .map(|at| (at, Instant::now()));
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseUpEvent, _, cx| {
                        this.release_emulator(event.position, cx);
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    match typed(&event.keystroke) {
                        Some(Typed::Key(code)) => this.press_emulator_key(code, cx),
                        Some(Typed::Text(text)) => {
                            this.on_emulator(move |world, serial| world.text(serial, &text), cx);
                        }
                        None => return,
                    }
                    cx.stop_propagation();
                })),
        )
    }

    /// The tab: the toolbar, what went wrong, and the screen.
    pub(super) fn emulator_view(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let notice = self.emulator.said.clone().map(|said| {
            div()
                .debug_selector(|| "emulator-notice".to_owned())
                .px_3()
                .py_2()
                .text_xs()
                .text_color(theme.danger)
                .child(said)
        });
        let url = self.emulator.url.as_ref().map(|field| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .child(div().flex_1().child(Input::new(field)))
                .child(
                    super::dialog::button("emulator-url-open", tr("Open"), true, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.open_emulator_url(cx))),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(self.emulator_toolbar(cx))
            .children(notice)
            .children(url)
            .children(self.emulator_screen(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, Keystroke, point, px, size};
    use serde_json::json;

    use super::{
        EmulatorOpening, MobileEmulatorConfig, Typed, fitted, opened, part_of, pictured,
        remembered, typed,
    };

    #[test]
    fn a_new_tab_opens_the_device_that_the_settings_say() {
        let devices = [
            json!({"id": "Pixel", "name": "Pixel", "detail": "avd"}),
            json!({"id": "X1", "name": "Phone", "detail": "device"}),
        ];
        let mut settings = MobileEmulatorConfig::default();
        let recent = ["X1".to_owned()];
        assert_eq!(opened(&settings, &recent, &devices), Ok("X1".to_owned()));
        assert!(opened(&settings, &[], &devices).is_err());
        assert!(opened(&settings, &["gone".to_owned()], &devices).is_err());
        settings.opening = EmulatorOpening::Specific;
        settings.default_device = "Pixel".to_owned();
        assert_eq!(opened(&settings, &recent, &devices), Ok("Pixel".to_owned()));
        settings.opening = EmulatorOpening::Ask;
        assert!(opened(&settings, &recent, &devices).is_err());
        assert_eq!(remembered(&["a".into(), "b".into()], "b"), ["b", "a"]);
    }

    #[test]
    fn places_and_keys_are_those_of_the_device() {
        let room = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(400.)));
        let drawn = fitted(room, 100, 200);
        assert_eq!(drawn.origin, point(px(100.), px(0.)));
        assert_eq!(
            part_of(point(px(200.), px(100.)), drawn),
            Some(point(0.5, 0.25))
        );
        assert_eq!(part_of(point(px(10.), px(10.)), drawn), None);
        let key = |text: &'static str| typed(&Keystroke::parse(text).expect("a key"));
        assert_eq!(key("enter"), Some(Typed::Key(66)));
        assert_eq!(key("ctrl-a"), None);
        assert!(pictured(b"warning only").is_err());
    }
}
