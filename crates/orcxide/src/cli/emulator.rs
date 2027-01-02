//! `orcxide emulator`: Android devices and emulators, for a person and for agents.
//!
//! The commands, their words and codes follow Orca (<https://github.com/stablyai/orca>) at commit 219953a35e:
//! `src/cli/specs/emulator.ts`, `src/cli/emulator/emulator.ts`, `emulator-label-commands.ts`,
//! `emulator-label-wait.ts` and `emulator-logcat-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
//!
//! orcxide shows no screen of a device in a pane, so a virtual device is started with its own window, and "attach"
//! only says which device the commands of a worktree are about.

pub mod android;
mod ax;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use self::android::{Adb, Sdk, button_code, error, key_code, pixel, quoted};
use super::files::worktree_of;
use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use crate::config::{AndroidGraphics, Config, EmulatorOpening, MobileEmulatorConfig};

const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(500);

/// The commands that the settings show, as they are typed.
pub const EXAMPLES: [&str; 4] = [
    "orcxide emulator devices --json",
    "orcxide emulator attach \"Pixel_8\" --json",
    "orcxide emulator tap 0.5 0.7 --json",
    "orcxide emulator type \"hello\" --json",
];

/// The SDK, and where what is remembered of devices is kept.
pub struct World {
    sdk: Sdk,
    state: PathBuf,
    settings: MobileEmulatorConfig,
}

/// Nothing is asked of `adb`, which starts a server, while the mobile emulator is off.
fn enabled(settings: &MobileEmulatorConfig) -> Result<(), Failure> {
    if settings.enabled {
        return Ok(());
    }
    Err(Failure::new(
        "emulator_disabled",
        "Mobile Emulator is disabled in Settings.",
    ))
}

fn world() -> Result<World, Failure> {
    let settings = Config::load().map_err(Failure::runtime)?.mobile_emulator;
    World::of(settings, None)
}

/// Whether `device`, one of [`Adb::devices`], is what `name` names: its id, or the name of a virtual device.
pub fn names_device(device: &Value, name: &str) -> bool {
    device["id"] == name || (device["detail"] != "device" && device["name"] == name)
}

/// What the window asks of a device, as the commands do.
impl World {
    /// What `settings` say; `state` in place of the runtime directory.
    ///
    /// # Errors
    ///
    /// When the emulator is off or there is no SDK.
    pub fn of(settings: MobileEmulatorConfig, state: Option<PathBuf>) -> Result<Self, Failure> {
        enabled(&settings)?;
        let sdk = Sdk::configured(&settings.android_sdk_path, |name| std::env::var_os(name))
            .ok_or_else(|| {
                Failure::new(
                    "emulator_unavailable",
                    "No Android SDK was found: set ANDROID_HOME, install it in ~/Android/Sdk or put adb on PATH.",
                )
            })?;
        let state = if let Some(state) = state {
            state
        } else {
            let runtime = orcxide_protocol::runtime_directory()
                .ok_or_else(|| Failure::runtime("there is no runtime directory"))?;
            runtime.path().join("emulators")
        };
        Ok(Self {
            sdk,
            state,
            settings,
        })
    }

    /// Connected devices, then the virtual devices that are off.
    ///
    /// # Errors
    ///
    /// When `adb` does not answer.
    pub fn devices(&self) -> Result<Vec<Value>, Failure> {
        self.adb().devices()
    }

    /// The running device of the worktree at `place`.
    pub fn attached_serial(&self, place: &Path) -> Option<String> {
        let named = self.attached().remove(place)?;
        self.adb().running_serial(&named).ok().flatten()
    }

    /// Start `named` if it is off, and make it the device of the worktree at `place`.
    ///
    /// # Errors
    ///
    /// When it cannot be started.
    pub fn connect(&self, place: PathBuf, named: &str) -> Result<String, Failure> {
        fs::create_dir_all(&self.state).map_err(Failure::runtime)?;
        let gpu = (self.settings.android_graphics == AndroidGraphics::Host).then_some("host");
        let serial = self
            .adb()
            .boot(named, gpu, &self.state.join("emulator.log"))?;
        let mut attached = self.attached();
        attached.insert(place, serial.clone());
        self.keep(&attached)?;
        Ok(serial)
    }

    /// The screen as `screencap` writes it, a PNG.
    ///
    /// # Errors
    ///
    /// When `adb` fails.
    pub fn screen_png(&self, serial: &str) -> Result<Vec<u8>, Failure> {
        self.adb().screen_png(serial)
    }

    /// Touch the place given as parts, 0 to 1, of the screen.
    ///
    /// # Errors
    ///
    /// When `adb` fails.
    pub fn tap(&self, serial: &str, (x, y): (f64, f64)) -> Result<(), Failure> {
        tap_at(self, serial, x, y)
    }

    /// A finger from one place to another in the time `held`.
    ///
    /// # Errors
    ///
    /// When `adb` fails.
    pub fn swipe(
        &self,
        serial: &str,
        from: (f64, f64),
        to: (f64, f64),
        held: Duration,
    ) -> Result<(), Failure> {
        swipe_at(self, serial, from, to, held)
    }

    /// # Errors
    ///
    /// When `adb` fails.
    pub fn key(&self, serial: &str, code: u32) -> Result<(), Failure> {
        press(self, serial, code).map(drop)
    }

    /// Type US ASCII text.
    ///
    /// # Errors
    ///
    /// When `adb` fails, or the text is of other characters.
    pub fn text(&self, serial: &str, text: &str) -> Result<(), Failure> {
        type_into(self, serial, text)
    }

    /// A quarter turn from how the screen stands.
    ///
    /// # Errors
    ///
    /// When `adb` fails.
    pub fn turn(&self, serial: &str, left: bool) -> Result<(), Failure> {
        self.adb().turn(serial, left)
    }

    /// # Errors
    ///
    /// When `adb` fails.
    pub fn open_url(&self, serial: &str, url: &str) -> Result<(), Failure> {
        self.adb().open_url(serial, url)
    }

    /// # Errors
    ///
    /// When `adb` fails.
    pub fn screenshot(&self, serial: &str, to: &Path) -> Result<(), Failure> {
        self.adb().screenshot(serial, to)
    }

    /// Stop the emulator `serial`, and forget it in every worktree. The user has said yes.
    ///
    /// # Errors
    ///
    /// When it is a physical device, or `adb` fails.
    pub fn shut_down(&self, serial: &str) -> Result<(), Failure> {
        if !serial.starts_with("emulator-") {
            return Err(Failure::new(
                "emulator_unsupported",
                format!("{serial} is a physical device, which is not shut down from here."),
            ));
        }
        self.adb()
            .adb(&["-s", serial, "emu", "kill"], Duration::from_secs(30))?
            .checked("adb emu kill")?;
        let mut attached = self.attached();
        attached.retain(|_, attached| *attached != serial);
        self.keep(&attached)
    }

    const fn adb(&self) -> Adb<'_> {
        Adb { sdk: &self.sdk }
    }

    /// By directory: the serial of the device that its commands are about.
    fn attached(&self) -> BTreeMap<PathBuf, String> {
        fs::read(self.state.join("attached.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn keep(&self, attached: &BTreeMap<PathBuf, String>) -> Result<(), Failure> {
        fs::create_dir_all(&self.state).map_err(Failure::runtime)?;
        let text = serde_json::to_vec(attached).map_err(Failure::runtime)?;
        fs::write(self.state.join("attached.json"), text).map_err(Failure::runtime)
    }
}

/// The worktree that the command is about, else the directory it was given in.
fn place(call: &Call) -> Result<PathBuf, Failure> {
    let projects = super::repositories().map_err(Failure::runtime)?.list();
    Ok(worktree_of(call, &projects)?.unwrap_or_else(|| call.here.to_path_buf()))
}

/// The serial of `--device`, else of the device attached to the worktree.
fn device(world: &World, call: &Call, place: &Path) -> Result<String, Failure> {
    let named = call
        .optional("device")
        .or_else(|| call.optional("emulator"));
    let named = named.map(str::to_owned);
    let named = named
        .or_else(|| world.attached().remove(place))
        .ok_or_else(|| {
            Failure::new(
                "emulator_no_active",
                "No device is attached to this worktree.",
            )
            .next("Run `orcxide emulator attach <device>`, or pass --device.")
        })?;
    world.adb().running_serial(&named)?.ok_or_else(|| {
        Failure::new(
            "emulator_device_not_found",
            format!("The Android device {named} is not running."),
        )
        .next("Run `orcxide emulator devices`.")
    })
}

fn said(text: impl Into<String>, result: Value) -> Reply {
    Reply {
        result,
        text: text.into(),
    }
}

fn done(text: impl Into<String>) -> Reply {
    said(text, json!({"ok": true}))
}

fn devices(world: &World) -> Result<Reply, Failure> {
    let all = world.adb().devices()?;
    let mut text = String::new();
    for device in &all {
        let said = |name: &str| device[name].as_str().unwrap_or_default();
        let _ = writeln!(
            text,
            "Android  {:<9} {}  ({})",
            said("state"),
            said("name"),
            said("id")
        );
    }
    if all.is_empty() {
        text.push_str("No emulator devices found.");
    }
    Ok(said(text.trim_end(), Value::Array(all)))
}

fn list(world: &World, call: &Call) -> Result<Reply, Failure> {
    let only = call.optional("worktree").map(|_| place(call)).transpose()?;
    let running = world.adb().running()?;
    let all: Vec<Value> = world
        .attached()
        .into_iter()
        .filter(|(at, serial)| {
            only.as_ref().is_none_or(|only| only == at)
                && running.iter().any(|device| device.serial == *serial)
        })
        .map(|(at, serial)| json!({"worktree": at, "device": serial, "backend": "android"}))
        .collect();
    let text = serde_json::to_string_pretty(&all).map_err(Failure::runtime)?;
    Ok(said(text, Value::Array(all)))
}

/// The device to attach when none was named, as Orca picks it: the one the worktree has while it runs, else the
/// default of the settings, else one that runs, else the first there is.
fn default_device(
    current: Option<&str>,
    configured: Option<&str>,
    devices: &[Value],
) -> Option<String> {
    let booted = |device: &&Value| device["state"] == "booted";
    let id = |device: &Value| device["id"].as_str().map(str::to_owned);
    if let Some(current) = current {
        let held = devices.iter().filter(booted).find(|d| d["id"] == current);
        if let Some(held) = held {
            return id(held);
        }
    }
    if let Some(configured) = configured {
        return Some(configured.to_owned());
    }
    devices
        .iter()
        .find(booted)
        .or_else(|| devices.first())
        .and_then(id)
}

fn attach(world: &World, call: &Call, place: PathBuf) -> Result<Reply, Failure> {
    let adb = world.adb();
    let named = if let Some(named) = call.optional("device") {
        named.to_owned()
    } else {
        let settings = &world.settings;
        let configured = Some(settings.default_device.as_str())
            .filter(|name| settings.opening == EmulatorOpening::Specific && !name.is_empty());
        let current = world.attached().remove(&place);
        default_device(current.as_deref(), configured, &adb.devices()?).ok_or_else(|| {
            Failure::new(
                "emulator_device_not_found",
                "No emulator device specified. Choose a default device in Settings > Mobile Emulator or pass a device.",
            )
        })?
    };
    let gpu = match call.optional("gpu") {
        Some("avd" | "auto") => None,
        Some("host") => Some("host"),
        Some(_) => return Err(Failure::argument("--gpu is avd, auto or host.")),
        None => (world.settings.android_graphics == AndroidGraphics::Host).then_some("host"),
    };
    fs::create_dir_all(&world.state).map_err(Failure::runtime)?;
    let serial = adb.boot(&named, gpu, &world.state.join("emulator.log"))?;
    let mut attached = world.attached();
    attached.insert(place, serial.clone());
    world.keep(&attached)?;
    Ok(said(
        format!("Attached {named} ({serial})"),
        json!({"device": serial, "name": named, "backend": "android"}),
    ))
}

/// Forget the device of the worktree; `--device` forgets it wherever it is attached.
fn detach(world: &World, call: &Call, place: &Path) -> Result<Reply, Failure> {
    let mut attached = world.attached();
    let before = attached.len();
    match call.optional("device") {
        Some(named) => attached.retain(|_, serial| serial != named),
        None => {
            attached.remove(place);
        }
    }
    if attached.len() == before {
        return Err(Failure::new(
            "emulator_no_active",
            "No device is attached to this worktree.",
        ));
    }
    world.keep(&attached)?;
    Ok(done("Detached. The device goes on running."))
}

fn shutdown(world: &World, call: &Call, place: &Path) -> Result<Reply, Failure> {
    let serial = device(world, call, place)?;
    if !serial.starts_with("emulator-") {
        return Err(Failure::new(
            "emulator_unsupported",
            format!("{serial} is a physical device, which is not shut down from here."),
        ));
    }
    confirmed(
        call,
        &format!("what runs on {serial} and was not saved there"),
    )?;
    world.shut_down(&serial)?;
    Ok(done(format!("Shut down {serial}")))
}

/// A number from 0 to 1, as a part of the screen.
fn part(call: &Call, name: &str) -> Result<f64, Failure> {
    let given = call.required(name)?;
    given
        .parse::<f64>()
        .ok()
        .filter(|part| (0.0..=1.0).contains(part))
        .ok_or_else(|| Failure::argument(format!("--{name} must be between 0 and 1")))
}

fn tap_at(world: &World, serial: &str, x: f64, y: f64) -> Result<(), Failure> {
    let adb = world.adb();
    let (width, height) = adb.screen(serial)?;
    let (x, y) = (pixel(x, width).to_string(), pixel(y, height).to_string());
    adb.shell(serial, &["input", "tap", &x, &y])?
        .checked("adb tap")
        .map(drop)
}

/// The tree once it says where things are, read again for a while when it does not.
fn started_tree(adb: &Adb, serial: &str, time: Duration) -> Result<Vec<ax::Node>, Failure> {
    let end = Instant::now() + time;
    loop {
        match adb.tree(serial) {
            Ok(tree) if ax::has_frames(&tree) || Instant::now() >= end => return Ok(tree),
            Err(failure) if Instant::now() >= end => return Err(failure),
            _ => thread::sleep(POLL),
        }
    }
}

fn tap(world: &World, call: &Call, serial: &str) -> Result<Reply, Failure> {
    let Some(label) = call.optional("label") else {
        tap_at(world, serial, part(call, "x")?, part(call, "y")?)?;
        return Ok(done("Tapped"));
    };
    if call.has("x") || call.has("y") {
        return Err(Failure::argument(
            "Pass either --label or <x> <y>, not both",
        ));
    }
    let tree = started_tree(&world.adb(), serial, WAIT)?;
    let found = ax::find(&tree, label);
    let (x, y) = match found[..] {
        [] => {
            let why = if ax::has_frames(&tree) {
                format!(
                    "No element on screen is labelled \"{label}\". Run `orcxide emulator ax` to see the labels, or \
                     scroll to it first."
                )
            } else {
                format!(
                    "\"{label}\" is not in the accessibility tree, which is empty or incomplete. Retry, or tap by \
                     coordinates."
                )
            };
            return Err(Failure::new("emulator_element_not_found", why));
        }
        [(x, y, true)] => (x, y),
        [(_, _, false)] => {
            return Err(Failure::new(
                "emulator_element_disabled",
                format!("\"{label}\" is disabled."),
            ));
        }
        _ => {
            let centers: Vec<String> = found
                .iter()
                .map(|(x, y, _)| format!("{x:.4} {y:.4}"))
                .collect();
            return Err(Failure::new(
                "emulator_element_ambiguous",
                format!(
                    "{} elements are labelled \"{label}\", centered at: {}. Tap one by its coordinates.",
                    found.len(),
                    centers.join(", ")
                ),
            ));
        }
    };
    tap_at(world, serial, x, y)?;
    Ok(said(
        format!("Tapped \"{label}\""),
        json!({"ok": true, "x": x, "y": y}),
    ))
}

fn wait(world: &World, call: &Call, serial: &str) -> Result<Reply, Failure> {
    let label = call.required("label")?;
    let time = call.positive("timeout-ms")?;
    let time = time.map_or(WAIT, Duration::from_millis);
    let gone = call.has("gone");
    let end = Instant::now() + time;
    let adb = world.adb();
    loop {
        let unread = match adb.tree(serial) {
            Ok(tree) => {
                let found = !ax::find(&tree, label).is_empty();
                let whole = ax::has_frames(&tree);
                if if gone { !found && whole } else { found } {
                    let text = if gone {
                        format!("\"{label}\" is gone")
                    } else {
                        format!("\"{label}\" is on screen")
                    };
                    return Ok(done(text));
                }
                (!found && !whole)
                    .then(|| "the accessibility tree is empty or incomplete".to_owned())
            }
            Err(failure) => Some(failure.message),
        };
        if Instant::now() >= end {
            let outcome = match unread {
                Some(why) => format!("could not be checked ({why})"),
                None if gone => "was still on screen".to_owned(),
                None => "did not appear on screen".to_owned(),
            };
            return Err(Failure::new(
                "emulator_wait_timeout",
                format!("\"{label}\" {outcome} after {} ms.", time.as_millis()),
            ));
        }
        thread::sleep(POLL);
    }
}

fn swipe_at(
    world: &World,
    serial: &str,
    first: (f64, f64),
    last: (f64, f64),
    held: Duration,
) -> Result<(), Failure> {
    let adb = world.adb();
    let (width, height) = adb.screen(serial)?;
    let words = [
        pixel(first.0, width),
        pixel(first.1, height),
        pixel(last.0, width),
        pixel(last.1, height),
    ]
    .map(|n| n.to_string());
    let [x1, y1, x2, y2] = &words;
    let held = held.as_millis().to_string();
    adb.shell(serial, &["input", "swipe", x1, y1, x2, y2, &held])?
        .checked("adb swipe")
        .map(drop)
}

/// A touch from the first point of the gesture to its last, which is what `input swipe` can do.
fn gesture(world: &World, call: &Call, serial: &str) -> Result<Reply, Failure> {
    let given: Value = serde_json::from_str(call.required("points")?)
        .map_err(|_| Failure::argument("--points must be valid JSON"))?;
    let points = given.get("points").unwrap_or(&given).as_array();
    let points = points
        .filter(|points| (2..=64).contains(&points.len()))
        .ok_or_else(|| Failure::argument("--points must be an array of 2 to 64 touch points"))?;
    let read = |index: usize, point: &Value| {
        let kind = point["type"].as_str();
        if !matches!(kind, Some("begin" | "move" | "end")) {
            return Err(Failure::argument(format!(
                "gesture point {index} type must be begin, move, or end"
            )));
        }
        let place = |name: &str| {
            let part = point[name].as_f64().filter(|p| (0.0..=1.0).contains(p));
            part.ok_or_else(|| {
                Failure::argument(format!("gesture point {index} {name} must be 0 to 1"))
            })
        };
        Ok((place("x")?, place("y")?))
    };
    let points: Vec<(f64, f64)> = points
        .iter()
        .enumerate()
        .map(|(index, point)| read(index, point))
        .collect::<Result<_, _>>()?;
    let (first, last) = (points[0], points[points.len() - 1]);
    swipe_at(world, serial, first, last, Duration::from_millis(300))?;
    Ok(done("Gesture sent"))
}

fn type_text(world: &World, call: &Call, serial: &str) -> Result<Reply, Failure> {
    type_into(world, serial, call.required("text")?)?;
    Ok(done("Typed"))
}

fn type_into(world: &World, serial: &str, text: &str) -> Result<(), Failure> {
    if !text.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(Failure::new(
            "emulator_unsupported",
            "Nothing was typed: only US ASCII on one line can be typed on Android.",
        ));
    }
    let adb = world.adb();
    // `%s` stands for a space, so a `%` that is before an `s` is sent apart from it.
    let mut start = 0;
    let mut pieces = Vec::new();
    for (at, _) in text.match_indices("%s") {
        pieces.push(&text[start..=at]);
        start = at + 1;
    }
    pieces.push(&text[start..]);
    for piece in pieces {
        let escaped = quoted(&piece.replace(' ', "%s"));
        adb.shell(serial, &["input", "text", &escaped])?
            .checked("adb type")?;
    }
    Ok(())
}

fn press(world: &World, serial: &str, code: u32) -> Result<Reply, Failure> {
    world
        .adb()
        .shell(serial, &["input", "keyevent", &code.to_string()])?
        .checked("adb keyevent")?;
    Ok(done("Sent"))
}

/// Screenshots that were saved without `--out` are removed after a day.
fn captures() -> Result<PathBuf, Failure> {
    let directory = std::env::temp_dir().join("orcxide-emulator-captures");
    fs::create_dir_all(&directory).map_err(Failure::runtime)?;
    let old = SystemTime::now() - Duration::from_hours(24);
    for file in fs::read_dir(&directory).into_iter().flatten().flatten() {
        let modified = file.metadata().and_then(|meta| meta.modified());
        if modified.is_ok_and(|modified| modified < old) {
            let _ = fs::remove_file(file.path());
        }
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    Ok(directory.join(format!("{now}-{}.png", std::process::id())))
}

fn logcat_text(entries: &[Value]) -> String {
    let lines: Vec<String> = entries
        .iter()
        .map(|entry| {
            let word = |name: &str| entry[name].as_str();
            let head = [word("timestamp"), word("level"), word("tag")];
            let head: Vec<&str> = head.into_iter().flatten().collect();
            let message = word("message").unwrap_or_default();
            match (head.join(" "), message) {
                (head, message) if head.is_empty() => message.to_owned(),
                (head, "") => head,
                (head, message) => format!("{head}: {message}"),
            }
        })
        .collect();
    if lines.is_empty() {
        "No logcat output.".to_owned()
    } else {
        lines.join("\n")
    }
}

/// A command that is about one device.
fn on_device(world: &World, call: &Call, place: &Path, what: &str) -> Result<Reply, Failure> {
    let serial = device(world, call, place)?;
    let serial = serial.as_str();
    let adb = world.adb();
    match what {
        "tap" => tap(world, call, serial),
        "wait" => wait(world, call, serial),
        "gesture" => gesture(world, call, serial),
        "type" => type_text(world, call, serial),
        "key" => {
            let name = call.required("key")?;
            let code =
                key_code(name).ok_or_else(|| Failure::argument(format!("Unknown key: {name}")))?;
            press(world, serial, code)
        }
        "button" => {
            let name = call.required("name")?;
            let code = button_code(name)
                .ok_or_else(|| error(format!("Unknown Android hardware button: {name}")))?;
            press(world, serial, code)
        }
        "rotate" => {
            adb.rotate(serial, call.required("orientation")?)?;
            Ok(done("Rotated"))
        }
        "open-url" => {
            let url = call.required("url")?;
            adb.open_url(serial, url)?;
            Ok(done(format!("Opened {url}")))
        }
        "screenshot" => {
            let to = match call.optional("out") {
                Some(out) => call.here.join(out),
                None => captures()?,
            };
            adb.screenshot(serial, &to)?;
            Ok(said(to.display().to_string(), json!({"path": to})))
        }
        "install" => {
            let apk = call.here.join(call.required("path")?);
            if !apk.is_file() {
                return Err(Failure::argument(format!("{}: not a file", apk.display())));
            }
            adb.install(serial, &apk, call.has("reinstall"))?;
            Ok(done(format!("Installed {}", apk.display())))
        }
        "launch" => {
            let package = call.required("package")?;
            adb.launch(serial, package, call.optional("activity"))?;
            Ok(done(format!("Launched {package}")))
        }
        "permissions" => permissions(world, call, serial),
        "ax" => {
            let tree = adb.tree(serial)?;
            let tree = serde_json::to_value(tree).map_err(Failure::runtime)?;
            let text = serde_json::to_string_pretty(&tree).map_err(Failure::runtime)?;
            Ok(said(text, tree))
        }
        "logcat" => {
            let entries = adb.logcat(serial, call.positive("lines")?)?;
            Ok(said(logcat_text(&entries), Value::Array(entries)))
        }
        _ => {
            let command = call.required("command")?;
            let out = adb.shell(serial, &[command])?.checked("adb exec")?;
            Ok(said(out.trim_end(), json!({ "output": out })))
        }
    }
}

fn permissions(world: &World, call: &Call, serial: &str) -> Result<Reply, Failure> {
    let op = call.required("op")?;
    let (words, text) = match op {
        "reset" => (
            vec!["pm".to_owned(), "reset-permissions".to_owned()],
            "Reset runtime permissions".to_owned(),
        ),
        "grant" | "revoke" => {
            let package = call.required("package")?;
            let permission = call.required("permission")?;
            (
                vec![
                    "pm".to_owned(),
                    op.to_owned(),
                    quoted(package),
                    quoted(permission),
                ],
                format!("{op} {package}"),
            )
        }
        _ => return Err(Failure::argument("It is grant, revoke or reset.")),
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    world.adb().shell(serial, &words)?.checked("adb pm")?;
    Ok(done(text))
}

fn one(call: &Call, what: &str) -> Result<Reply, Failure> {
    on_device(&world()?, call, &place(call)?, what)
}

macro_rules! on_one {
    ($what:literal) => {
        |call| one(call, $what)
    };
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "emulator list",
        summary: "List the devices that are attached to worktrees",
        usage: "emulator list [--worktree <selector>] [--json]",
        flags: "worktree",
        run: |call| list(&world()?, call),
        ..SPEC
    },
    Spec {
        path: "emulator devices",
        summary: "List the connected Android devices and the virtual devices",
        usage: "emulator devices [--json]",
        run: |_| devices(&world()?),
        ..SPEC
    },
    Spec {
        path: "emulator attach",
        summary: "Start a device if needed and make it the one of the worktree",
        usage: "emulator attach [device] [--gpu <avd|auto|host>] [--worktree <selector>] [--json]",
        flags: "device gpu worktree",
        positional: &["device"],
        notes: &[
            "A virtual device that is off is started with its own window. --gpu applies only then; without it the \
             graphics of Settings → Mobile Emulator are used.",
            "Without a device: the one of the worktree while it runs, the default device of the settings, a running \
             one, or the first there is.",
        ],
        run: |call| attach(&world()?, call, place(call)?),
        ..SPEC
    },
    Spec {
        path: "emulator kill",
        summary: "Detach the device from the worktree; it goes on running",
        usage: "emulator kill [--device <id>] [--worktree <selector>] [--json]",
        flags: "device worktree",
        run: |call| detach(&world()?, call, &place(call)?),
        ..SPEC
    },
    Spec {
        path: "emulator shutdown",
        summary: "Shut down an Android emulator; needs --force",
        usage: "emulator shutdown [--device <id>] [--worktree <selector>] --force [--json]",
        flags: "device emulator worktree force",
        switches: "force",
        run: |call| shutdown(&world()?, call, &place(call)?),
        ..SPEC
    },
    Spec {
        path: "emulator tap",
        summary: "Tap an element by its label, or at a place given as 0 to 1 of the screen",
        usage: "emulator tap (<x> <y> | --label <text>) [--device <id>] [--worktree <selector>] [--json]",
        flags: "x y label device emulator worktree",
        positional: &["x", "y"],
        run: on_one!("tap"),
        ..SPEC
    },
    Spec {
        path: "emulator wait",
        summary: "Wait until an element with a label is on screen, or with --gone until it is not",
        usage: "emulator wait --label <text> [--gone] [--timeout-ms <ms>] [--device <id>] [--worktree <selector>] [--json]",
        flags: "label gone timeout-ms device emulator worktree",
        switches: "gone",
        notes: &["Waits 10000 ms by default."],
        run: on_one!("wait"),
        ..SPEC
    },
    Spec {
        path: "emulator type",
        summary: "Type US ASCII text on one line",
        usage: "emulator type <text> [--device <id>] [--worktree <selector>] [--json]",
        flags: "text device emulator worktree",
        positional: &["text"],
        notes: &[
            "Success means the keys were sent, not that a field took them. Check with `orcxide emulator ax`.",
        ],
        run: on_one!("type"),
        ..SPEC
    },
    Spec {
        path: "emulator key",
        summary: "Press a keyboard key (Backspace, Enter, Tab, Escape, Delete, arrows)",
        usage: "emulator key <key> [--device <id>] [--worktree <selector>] [--json]",
        flags: "key device emulator worktree",
        positional: &["key"],
        run: on_one!("key"),
        ..SPEC
    },
    Spec {
        path: "emulator button",
        summary: "Press a hardware button (home, back, recents, power, volume_up, volume_down)",
        usage: "emulator button <name> [--device <id>] [--worktree <selector>] [--json]",
        flags: "name device emulator worktree",
        positional: &["name"],
        run: on_one!("button"),
        ..SPEC
    },
    Spec {
        path: "emulator gesture",
        summary: "Swipe from the first point of a gesture to its last",
        usage: "emulator gesture <json> [--device <id>] [--worktree <selector>] [--json]",
        flags: "points device emulator worktree",
        positional: &["points"],
        notes: &[
            "<json> is an array of 2 to 64 touch points {\"type\":\"begin\"|\"move\"|\"end\",\"x\":0..1,\"y\":0..1}. Only the first and the last are used, as adb swipes in a straight line.",
        ],
        run: on_one!("gesture"),
        ..SPEC
    },
    Spec {
        path: "emulator rotate",
        summary: "Rotate the device",
        usage: "emulator rotate <portrait|landscape_left|portrait_upside_down|landscape_right> [--device <id>] [--worktree <selector>] [--json]",
        flags: "orientation device emulator worktree",
        positional: &["orientation"],
        run: on_one!("rotate"),
        ..SPEC
    },
    Spec {
        path: "emulator open-url",
        summary: "Open a web link or deep link on the device",
        usage: "emulator open-url <url> [--device <id>] [--worktree <selector>] [--json]",
        flags: "url device emulator worktree",
        positional: &["url"],
        run: on_one!("open-url"),
        ..SPEC
    },
    Spec {
        path: "emulator screenshot",
        summary: "Save a PNG of the device screen and print its path",
        usage: "emulator screenshot [--out <path>] [--device <id>] [--worktree <selector>] [--json]",
        flags: "out device emulator worktree",
        notes: &[
            "Without --out it goes to a temporary folder, where later screenshots remove files over a day old.",
        ],
        run: on_one!("screenshot"),
        ..SPEC
    },
    Spec {
        path: "emulator install",
        summary: "Install an .apk on the device",
        usage: "emulator install <path> [--reinstall] [--device <id>] [--json]",
        flags: "path reinstall device emulator worktree",
        switches: "reinstall",
        positional: &["path"],
        run: on_one!("install"),
        ..SPEC
    },
    Spec {
        path: "emulator launch",
        summary: "Launch an app by its Android package",
        usage: "emulator launch <package> [--activity <name>] [--device <id>] [--json]",
        flags: "package activity device emulator worktree",
        positional: &["package"],
        run: on_one!("launch"),
        ..SPEC
    },
    Spec {
        path: "emulator permissions",
        summary: "Grant or revoke an Android runtime permission, or reset all grants",
        usage: "emulator permissions (grant|revoke <package> <permission> | reset) [--device <id>] [--json]",
        flags: "op package permission device emulator worktree",
        positional: &["op", "package", "permission"],
        run: on_one!("permissions"),
        ..SPEC
    },
    Spec {
        path: "emulator ax",
        summary: "Print the accessibility tree with frames as 0 to 1 of the screen",
        usage: "emulator ax [--device <id>] [--worktree <selector>] [--json]",
        flags: "device emulator worktree",
        run: on_one!("ax"),
        ..SPEC
    },
    Spec {
        path: "emulator logcat",
        summary: "Print the log of the Android device once",
        usage: "emulator logcat [--lines <n>] [--device <id>] [--worktree <selector>] [--json]",
        flags: "lines device emulator worktree",
        run: on_one!("logcat"),
        ..SPEC
    },
    Spec {
        path: "emulator exec",
        summary: "Run a command in the shell of the device",
        usage: "emulator exec --command <cmd> [--device <id>] [--worktree <selector>] [--json]",
        flags: "command device emulator worktree",
        run: on_one!("exec"),
        ..SPEC
    },
];

#[cfg(test)]
mod tests;
