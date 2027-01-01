//! The commands of Orca for computer use, over what `orcxide computer` does already. Keys and the pointer go to
//! whatever has the focus on Wayland, so they are sent only while a window of `--app` has it.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/computer.ts` and
//! `src/cli/computer/computer-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;

use serde_json::{Value, json};

use super::portal::Input;
use super::{Call as Program, Desktop, Window, call, desktop, output, paste, portal, windows};
use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec};
use crate::config::Config;

mod elements;
pub use elements::SPECS as ELEMENT_SPECS;

macro_rules! computer {
    ($path:literal, $summary:literal, $usage:literal, $flags:literal, $run:ident) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: $flags,
            switches: "text-stdin allow-system-shortcut restore-window",
            notes: &[
                "Computer use is off until `enabled = true` under [computer] in the configuration.",
            ],
            run: $run,
            ..SPEC
        }
    };
}

pub const SPECS: &[Spec] = &[
    computer!(
        "computer capabilities",
        "Show computer-use provider capabilities",
        "computer capabilities [--json]",
        "",
        capabilities
    ),
    computer!(
        "computer list-apps",
        "List running apps available to computer-use",
        "computer list-apps [--json]",
        "",
        list_apps
    ),
    computer!(
        "computer list-windows",
        "List windows for an app available to computer-use",
        "computer list-windows --app <name|pid:N> [--json]",
        "app",
        list_windows
    ),
    computer!(
        "computer click",
        "Click a window coordinate",
        "computer click --app <app> (--element-index <n> | --x <x> --y <y>) [--window-id <id> | --window-index <n>] [--click-count <n>] [--mouse-button <left|right|middle>] [--modifiers <modifier-chord>] [--restore-window] [--json]",
        "app element-index x y window-id window-index click-count mouse-button modifiers restore-window",
        click
    ),
    computer!(
        "computer scroll",
        "Scroll at a window coordinate",
        "computer scroll --app <app> (--element-index <n> | --x <x> --y <y>) --direction <up|down|left|right> [--window-id <id> | --window-index <n>] [--pages <n>] [--restore-window] [--json]",
        "app element-index x y direction window-id window-index pages restore-window",
        scroll
    ),
    computer!(
        "computer drag",
        "Drag between window coordinates",
        "computer drag --app <app> --from-x <x> --from-y <y> --to-x <x> --to-y <y> [--window-id <id> | --window-index <n>] [--restore-window] [--json]",
        "app from-x from-y to-x to-y window-id window-index restore-window",
        drag
    ),
    computer!(
        "computer paste-text",
        "Paste exact text at the current app focus",
        "computer paste-text --app <app> (--text <text> | --text-stdin) [--window-id <id> | --window-index <n>] [--restore-window] [--json]",
        "app text text-stdin window-id window-index restore-window",
        paste_text
    ),
    computer!(
        "computer permissions",
        "Show what computer use needs here, and what is missing",
        "computer permissions [--json]",
        "",
        permissions
    ),
    computer!(
        "computer type-text",
        "Type literal text at the current app focus",
        "computer type-text --app <app> (--text <text> | --text-stdin) [--element-index <n>] [--window-id <id> | --window-index <n>] [--restore-window] [--json]",
        "app element-index text text-stdin window-id window-index restore-window",
        type_text
    ),
    computer!(
        "computer press-key",
        "Press a single key such as Return or Escape",
        "computer press-key --app <app> --key <key> [--window-id <id> | --window-index <n>] [--allow-system-shortcut] [--restore-window] [--json]",
        "app key window-id window-index allow-system-shortcut restore-window",
        press_key
    ),
    computer!(
        "computer hotkey",
        "Press a platform-aware key combination",
        "computer hotkey --app <app> --key <key-combo> [--window-id <id> | --window-index <n>] [--allow-system-shortcut] [--restore-window] [--json]",
        "app key window-id window-index allow-system-shortcut restore-window",
        hotkey
    ),
];

/// The desktop, once the person allowed computer use.
fn allowed() -> Result<Desktop, Failure> {
    let config = Config::load().map_err(Failure::runtime)?;
    if !config.computer.enabled {
        return Err(Failure::new("computer_use_disabled", "computer use is off")
            .next("`enabled = true` under [computer] in the configuration allows it."));
    }
    desktop().map_err(Failure::runtime)
}

fn capabilities(_: &Call) -> Result<Reply, Failure> {
    let desktop = allowed()?;
    let provider = match desktop {
        Desktop::Sway => "sway",
        Desktop::Hyprland => "hyprland",
        Desktop::Portal => "xdg-desktop-portal",
    };
    let actions: Vec<&str> = [
        "click",
        "scroll",
        "drag",
        "type-text",
        "paste-text",
        "press-key",
        "hotkey",
    ]
    .into_iter()
    .filter(|&action| action != "drag" || desktop != Desktop::Hyprland)
    .collect();
    let accessibility = super::atspi::Bus::reach().is_ok();
    let mut actions = actions;
    if accessibility {
        actions.extend([
            "get-app-state",
            "wait",
            "perform-secondary-action",
            "set-value",
        ]);
    }
    let text = format!(
        "Provider: {provider} (linux, Wayland)\nActions: {}\nAccessibility tree: {}",
        actions.join(", "),
        if accessibility { "yes" } else { "no" }
    );
    Ok(Reply {
        result: json!({"platform": "linux", "provider": provider, "actions": actions, "accessibility": accessibility}),
        text,
    })
}

fn found() -> Result<(Desktop, Vec<Window>), Failure> {
    let desktop = allowed()?;
    Ok((desktop, windows(desktop).map_err(Failure::runtime)?))
}

/// Whether `--app` names the program of a window: by its name, or as `pid:N`.
fn is_of(window: &Window, app: &str) -> bool {
    app.strip_prefix("pid:").map_or_else(
        || window.app.eq_ignore_ascii_case(app),
        |pid| pid.parse().is_ok_and(|pid| window.pid == Some(pid)),
    )
}

fn list_apps(_: &Call) -> Result<Reply, Failure> {
    let (_, windows) = found()?;
    let mut apps: Vec<(&str, Option<u32>)> =
        windows.iter().map(|w| (w.app.as_str(), w.pid)).collect();
    apps.sort_unstable();
    apps.dedup();
    let text = if apps.is_empty() {
        "No apps found.".to_owned()
    } else {
        apps.iter()
            .map(|(name, pid)| {
                pid.map_or_else(|| (*name).to_owned(), |pid| format!("{name}  pid:{pid}"))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let apps: Vec<Value> = apps
        .iter()
        .map(|(name, pid)| json!({"name": name, "pid": pid}))
        .collect();
    Ok(Reply {
        result: json!({ "apps": apps }),
        text,
    })
}

fn of_app(windows: Vec<Window>, app: &str) -> Vec<Window> {
    windows.into_iter().filter(|w| is_of(w, app)).collect()
}

fn list_windows(call: &Call) -> Result<Reply, Failure> {
    let app = call.required("app")?;
    let windows = of_app(found()?.1, app);
    let text = if windows.is_empty() {
        format!("No windows found for {app}.")
    } else {
        windows
            .iter()
            .enumerate()
            .map(|(index, w)| {
                let [x, y, width, height] = w.at;
                let id = w.id.map_or_else(|| "none".to_owned(), |id| id.to_string());
                format!(
                    "[{index}] id:{id} \"{}\" ({width}x{height} @ {x},{y})",
                    w.title
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let windows: Vec<Value> = windows
        .iter()
        .enumerate()
        .map(|(index, w)| {
            let [x, y, width, height] = w.at;
            json!({"index": index, "id": w.id, "title": w.title, "x": x, "y": y, "width": width, "height": height, "focused": w.focused})
        })
        .collect();
    Ok(Reply {
        result: json!({"app": {"name": app}, "windows": windows}),
        text,
    })
}

/// Which window of an app is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    /// The focused one, else the first.
    Any,
    Index(usize),
    Id(u64),
}

/// The window of `--app` that is acted on.
fn chosen(windows: Vec<Window>, app: &str, which: Which) -> Result<Window, Failure> {
    let mut windows = of_app(windows, app);
    let index = match which {
        Which::Any => Some(windows.iter().position(|w| w.focused).unwrap_or(0)),
        Which::Index(index) => Some(index),
        Which::Id(id) => windows.iter().position(|w| w.id == Some(id)),
    };
    index.filter(|&index| index < windows.len()).map_or_else(
        || {
            Err(
                Failure::new("window_not_found", format!("No such window of {app}."))
                    .next("Run `orcxide computer list-windows --app <app>`."),
            )
        },
        |index| Ok(windows.swap_remove(index)),
    )
}

fn which(call: &Call) -> Result<Which, Failure> {
    let number = |flag: &str| {
        call.optional(flag)
            .map(|text| {
                text.parse::<u64>()
                    .map_err(|_| Failure::argument(format!("--{flag} must be a whole number")))
            })
            .transpose()
    };
    match (number("window-id")?, number("window-index")?) {
        (Some(_), Some(_)) => Err(Failure::argument(
            "Window targeting accepts either --window-id or --window-index, not both",
        )),
        (Some(id), None) => Ok(Which::Id(id)),
        (None, Some(index)) => Ok(Which::Index(usize::try_from(index).unwrap_or(usize::MAX))),
        (None, None) => Ok(Which::Any),
    }
}

/// Ask the compositor to give the window the focus.
fn restore(desktop: Desktop, window: &Window) -> Result<(), Failure> {
    let pid = window
        .pid
        .ok_or_else(|| Failure::new("unsupported", "the window cannot be brought forward here"))?;
    let program = match desktop {
        Desktop::Sway => call(&["swaymsg", &format!("[pid={pid}]"), "focus"]),
        Desktop::Hyprland => call(&["hyprctl", "dispatch", "focuswindow", &format!("pid:{pid}")]),
        Desktop::Portal => {
            return Err(Failure::new(
                "unsupported",
                "--restore-window needs sway or Hyprland",
            ));
        }
    };
    output(&program).map(drop).map_err(Failure::runtime)
}

/// The window that the input of the command reaches.
fn target(call: &Call) -> Result<(Desktop, Window), Failure> {
    let app = call.required("app")?;
    let which = which(call)?;
    let (desktop, windows) = found()?;
    let mut window = chosen(windows, app, which)?;
    if !window.focused && call.has("restore-window") {
        restore(desktop, &window)?;
        window = chosen(found()?.1, app, which)?;
    }
    if !window.focused {
        return Err(Failure::new(
            "window_not_focused",
            format!("The window of {app} does not have the focus; input would reach another."),
        )
        .next("Pass --restore-window, or focus the window first."));
    }
    Ok((desktop, window))
}

/// The point of the screen that `--x` and `--y` name within the window.
fn point(call: &Call, window: &Window, (x, y): (&str, &str)) -> Result<(u16, u16), Failure> {
    let [left, top, width, height] = window.at;
    let within = |flag: &str, start: i64, length: i64| {
        let given: i64 = call
            .required(flag)?
            .parse()
            .map_err(|_| Failure::argument(format!("--{flag} must be a whole number")))?;
        if !(0..length).contains(&given) {
            return Err(Failure::argument(format!(
                "--{flag} {given} is outside the window ({width}x{height})"
            )));
        }
        u16::try_from(start + given).map_err(|_| Failure::argument("the point is off the screen"))
    };
    Ok((within(x, left, width)?, within(y, top, height)?))
}

/// The point of the screen that is `x` and `y` of the window.
fn screen_point(window: &Window, (x, y): (i64, i64)) -> Result<(u16, u16), Failure> {
    let [left, top, ..] = window.at;
    let on =
        |at: i64| u16::try_from(at).map_err(|_| Failure::argument("the point is off the screen"));
    Ok((on(left + x)?, on(top + y)?))
}

/// What is done with the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pointing {
    Click {
        at: (u16, u16),
        button: u8,
        count: u32,
    },
    Scroll {
        at: (u16, u16),
        direction: Direction,
        steps: u32,
    },
    Drag {
        from: (u16, u16),
        to: (u16, u16),
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// A command for the pointer of sway.
fn cursor(words: &[&str]) -> Program {
    let mut all = call(&["swaymsg", "seat", "-", "cursor"]);
    all.extend(call(words));
    all
}

fn set((x, y): (u16, u16)) -> Program {
    cursor(&["set", &x.to_string(), &y.to_string()])
}

/// The programs of the compositor that move and press the pointer.
fn programs(desktop: Desktop, pointing: Pointing) -> Result<Vec<Program>, Failure> {
    let sway = desktop == Desktop::Sway;
    let go = |at: (u16, u16)| {
        if sway {
            set(at)
        } else {
            let (x, y) = (at.0.to_string(), at.1.to_string());
            call(&["hyprctl", "dispatch", "movecursor", &x, &y])
        }
    };
    let press = |button: &str| [cursor(&["press", button]), cursor(&["release", button])];
    Ok(match pointing {
        Pointing::Click { at, button, count } => {
            let mut all = vec![go(at)];
            for _ in 0..count {
                if sway {
                    all.extend(press(&format!("button{button}")));
                } else {
                    let name = ["left", "middle", "right"][usize::from(button) - 1];
                    all.push(call(&["wlrctl", "pointer", "click", name]));
                }
            }
            all
        }
        Pointing::Scroll {
            at,
            direction,
            steps,
        } => {
            let mut all = vec![go(at)];
            // sway does not turn a press of its wheel buttons into a scroll, so both ask `wlrctl`.
            let (down, right) = match direction {
                Direction::Up => ("-15", "0"),
                Direction::Down => ("15", "0"),
                Direction::Left => ("0", "-15"),
                Direction::Right => ("0", "15"),
            };
            for _ in 0..steps {
                all.push(call(&["wlrctl", "pointer", "scroll", down, right]));
            }
            all
        }
        Pointing::Drag { from, to } => {
            if !sway {
                return Err(Failure::new(
                    "unsupported",
                    "drag is not possible on Hyprland",
                ));
            }
            // sway tells the window of no motion when its cursor is set, so the pointer is moved by `wlrctl`, in two
            // steps.
            let across = i32::from(to.0) - i32::from(from.0);
            let down = i32::from(to.1) - i32::from(from.1);
            let step = |x: i32, y: i32| {
                call(&["wlrctl", "pointer", "move", &x.to_string(), &y.to_string()])
            };
            vec![
                set(from),
                cursor(&["press", "button1"]),
                step(across / 2, down / 2),
                step(across - across / 2, down - down / 2),
                cursor(&["release", "button1"]),
            ]
        }
    })
}

/// The inputs of the desktop portal that do the same.
fn inputs(pointing: Pointing) -> Vec<Input> {
    match pointing {
        Pointing::Click { at, button, count } => {
            let name = ["left", "middle", "right"][usize::from(button) - 1];
            (0..count)
                .flat_map(|_| portal::click(at.0, at.1, name))
                .collect()
        }
        Pointing::Scroll {
            at,
            direction,
            steps,
        } => {
            let (horizontal, sign) = match direction {
                Direction::Up => (false, -1),
                Direction::Down => (false, 1),
                Direction::Left => (true, -1),
                Direction::Right => (true, 1),
            };
            let mut all = vec![Input::Move(at.0, at.1)];
            all.extend((0..steps).map(|_| Input::Scroll(horizontal, sign)));
            all
        }
        Pointing::Drag { from, to } => vec![
            Input::Move(from.0, from.1),
            Input::Button(0x110, true),
            Input::Move(from.0.midpoint(to.0), from.1.midpoint(to.1)),
            Input::Move(to.0, to.1),
            Input::Button(0x110, false),
        ],
    }
}

fn cosmic() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("COSMIC"))
}

/// What is told of an input that was sent: nothing says what it did.
fn attempted(verb: &str, app: &str) -> Reply {
    Reply {
        result: json!({"app": {"name": app}, "action": {"path": "synthetic", "verification": {"state": "unverified"}}}),
        text: format!(
            "{verb} attempted. Use `orcxide computer screenshot <file>` before assuming it worked."
        ),
    }
}

fn run_all(programs: &[Program]) -> Result<(), Failure> {
    programs
        .iter()
        .try_for_each(|words| output(words).map(drop))
        .map_err(Failure::runtime)
}

fn pointed(
    call: &Call,
    desktop: Desktop,
    pointing: Pointing,
    verb: &str,
) -> Result<Reply, Failure> {
    if desktop == Desktop::Portal {
        portal::send(&inputs(pointing), cosmic()).map_err(Failure::runtime)?;
    } else {
        run_all(&programs(desktop, pointing)?)?;
    }
    Ok(attempted(verb, call.required("app")?))
}

fn click(call: &Call) -> Result<Reply, Failure> {
    let button = match call.optional("mouse-button").unwrap_or("left") {
        "left" => 1,
        "middle" => 2,
        "right" => 3,
        _ => return Err(Failure::argument("--mouse-button is left, right or middle")),
    };
    let count = call.positive("click-count")?.unwrap_or(1).min(3);
    let count = u32::try_from(count).unwrap_or(1);
    let held = match call.optional("modifiers") {
        None | Some("") => None,
        // A key is added so that the chord is read, and is taken off again.
        Some(modifiers) => Some(chord(&format!("{modifiers}+a"))?.0),
    };
    let held: Vec<&str> = held
        .as_deref()
        .and_then(|chord| chord.rsplit_once('+'))
        .map_or_else(Vec::new, |(held, _)| held.split('+').collect());
    // An element is pressed through accessibility where that is the same as the click.
    let middle = if call.has("element-index") {
        let plain = button == 1 && count == 1 && held.is_empty();
        match elements::pressed(call, plain)? {
            Ok(reply) => return Ok(reply),
            Err(middle) => Some(middle),
        }
    } else {
        None
    };
    let (desktop, window) = target(call)?;
    let at = match middle {
        Some(middle) => screen_point(&window, middle)?,
        None => point(call, &window, ("x", "y"))?,
    };
    let pointing = Pointing::Click { at, button, count };
    if held.is_empty() {
        return pointed(call, desktop, pointing, "Click");
    }
    if desktop == Desktop::Portal {
        let key = |pressed| held.iter().map(move |name| portal::modifier(name, pressed));
        let mut all = key(true)
            .collect::<Result<Vec<_>, _>>()
            .map_err(Failure::runtime)?;
        all.extend(inputs(pointing));
        let up: Result<Vec<_>, _> = key(false).collect();
        all.extend(up.map_err(Failure::runtime)?);
        portal::send(&all, cosmic()).map_err(Failure::runtime)?;
    } else {
        // `wtype` holds them for as long as it runs, which is longer than the click takes.
        let mut wtype = std::process::Command::new("wtype");
        wtype.args(held.iter().flat_map(|name| ["-M", name]));
        let mut holding = wtype
            .args(["-s", "600"])
            .spawn()
            .map_err(|error| Failure::runtime(format!("wtype: {error}")))?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        let done = programs(desktop, pointing).and_then(|programs| run_all(&programs));
        let _ = holding.wait();
        done?;
    }
    Ok(attempted("Click", call.required("app")?))
}

fn scroll(call: &Call) -> Result<Reply, Failure> {
    let direction = match call.required("direction")? {
        "up" => Direction::Up,
        "down" => Direction::Down,
        "left" => Direction::Left,
        "right" => Direction::Right,
        _ => return Err(Failure::argument("--direction is up, down, left or right")),
    };
    let pages = call.positive("pages")?.unwrap_or(1).min(20);
    // A page is about ten steps of a wheel.
    let steps = u32::try_from(pages * 10).unwrap_or(10);
    let middle = if call.has("element-index") {
        elements::pressed(call, false)?.err()
    } else {
        None
    };
    let (desktop, window) = target(call)?;
    let at = match middle {
        Some(middle) => screen_point(&window, middle)?,
        None => point(call, &window, ("x", "y"))?,
    };
    let pointing = Pointing::Scroll {
        at,
        direction,
        steps,
    };
    pointed(call, desktop, pointing, "Scroll")
}

fn drag(call: &Call) -> Result<Reply, Failure> {
    let (desktop, window) = target(call)?;
    let from = point(call, &window, ("from-x", "from-y"))?;
    let to = point(call, &window, ("to-x", "to-y"))?;
    pointed(call, desktop, Pointing::Drag { from, to }, "Drag")
}

fn given_text(call: &Call) -> Result<String, Failure> {
    match (call.optional("text"), call.has("text-stdin")) {
        (Some(text), false) => Ok(text.to_owned()),
        (None, true) => std::io::read_to_string(std::io::stdin())
            .map_err(|error| Failure::runtime(error.to_string())),
        _ => Err(Failure::argument("Pass --text or --text-stdin")),
    }
}

fn type_text(call: &Call) -> Result<Reply, Failure> {
    let text = given_text(call)?;
    let (desktop, _) = target(call)?;
    if call.has("element-index") {
        elements::focus(call)?;
    }
    if desktop == Desktop::Portal {
        let inputs = portal::typing(&text).map_err(Failure::runtime)?;
        portal::send(&inputs, cosmic()).map_err(Failure::runtime)?;
    } else {
        run_all(&[crate::cli::computer::call(&["wtype", "--", &text])])?;
    }
    Ok(attempted("Type text", call.required("app")?))
}

fn paste_text(call: &Call) -> Result<Reply, Failure> {
    let text = given_text(call)?;
    let (desktop, _) = target(call)?;
    let press = || {
        if desktop == Desktop::Portal {
            portal::send(&portal::chord("ctrl+v")?, cosmic())
        } else {
            output(&super::key("ctrl+v")?).map(drop)
        }
    };
    paste::WAYLAND
        .paste_text(&text, press)
        .map_err(Failure::runtime)?;
    Ok(attempted("Paste text", call.required("app")?))
}

/// The programs that computer use runs on this desktop, and what each is for.
const fn needed(desktop: Desktop) -> &'static [(&'static str, &'static str)] {
    match desktop {
        Desktop::Sway => &[
            ("swaymsg", "windows and clicks"),
            ("grim", "screenshots"),
            ("wtype", "text and keys"),
            ("wlrctl", "scroll and drag"),
            ("wl-copy", "paste-text"),
        ],
        Desktop::Hyprland => &[
            ("hyprctl", "windows and the pointer"),
            ("grim", "screenshots"),
            ("wtype", "text and keys"),
            ("wlrctl", "clicks and scroll"),
            ("wl-copy", "paste-text"),
        ],
        Desktop::Portal => &[("wl-copy", "paste-text")],
    }
}

fn there(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(program).is_file()))
}

fn permissions(_: &Call) -> Result<Reply, Failure> {
    let desktop = allowed()?;
    let found: Vec<(&str, &str, bool)> = needed(desktop)
        .iter()
        .map(|&(program, what)| (program, what, there(program)))
        .collect();
    let mut text = "Computer use is allowed in the configuration.".to_owned();
    for (program, what, there) in &found {
        let state = if *there { "found" } else { "missing" };
        let _ = write!(text, "\n{program} ({what}): {state}");
    }
    if desktop == Desktop::Portal {
        text.push_str("\nThe desktop asks for the screen and for input when they are first used.");
    }
    let programs: Vec<Value> = found
        .iter()
        .map(|(program, what, there)| json!({"name": program, "for": what, "found": there}))
        .collect();
    Ok(Reply {
        result: json!({"enabled": true, "programs": programs}),
        text,
    })
}

/// The chord of Orca's names (`CmdOrCtrl+Shift+Enter`) as `orcxide computer key` takes it (`ctrl+shift+Return`),
/// and whether it is one that the desktop is likely to take for itself.
fn chord(keys: &str) -> Result<(String, bool), Failure> {
    let mut parts: Vec<&str> = keys.split('+').collect();
    let key = parts
        .pop()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| Failure::argument("--key names no key"))?;
    let mut held = Vec::new();
    for part in parts {
        held.push(match part.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" | "ctrl" | "control" => "ctrl",
            "shift" => "shift",
            "alt" | "option" => "alt",
            "cmd" | "command" | "meta" | "super" | "win" | "logo" => "logo",
            _ => return Err(Failure::argument(format!("{part} is not a modifier"))),
        });
    }
    let key = match key.to_ascii_lowercase().as_str() {
        "enter" | "return" => "Return",
        "esc" | "escape" => "Escape",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "tab" => "Tab",
        "space" => "space",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Prior",
        "pagedown" => "Next",
        _ => key,
    };
    let system = held.contains(&"logo")
        || (held.contains(&"alt") && (held.contains(&"ctrl") || key == "Tab" || key == "F4"));
    held.push(key);
    Ok((held.join("+"), system))
}

fn keys(call: &Call, single: bool, verb: &str) -> Result<Reply, Failure> {
    let given = call.required("key")?;
    if single && given.len() > 1 && given.contains('+') {
        return Err(Failure::argument("press-key takes one key; use hotkey"));
    }
    let (chord, system) = chord(given)?;
    if system && !call.has("allow-system-shortcut") {
        return Err(Failure::argument(format!(
            "{given} may act on the desktop itself; pass --allow-system-shortcut"
        )));
    }
    let (desktop, _) = target(call)?;
    if desktop == Desktop::Portal {
        let inputs = portal::chord(&chord).map_err(Failure::runtime)?;
        portal::send(&inputs, cosmic()).map_err(Failure::runtime)?;
    } else {
        run_all(&[super::key(&chord).map_err(Failure::runtime)?])?;
    }
    Ok(attempted(verb, call.required("app")?))
}

fn press_key(call: &Call) -> Result<Reply, Failure> {
    keys(call, true, "Press key")
}

fn hotkey(call: &Call) -> Result<Reply, Failure> {
    keys(call, false, "Hotkey")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(app: &str, focused: bool) -> Window {
        Window {
            id: Some(3),
            app: app.to_owned(),
            title: String::new(),
            at: [10, 20, 100, 50],
            focused,
            pid: Some(7),
        }
    }

    #[test]
    fn the_window_of_an_app_is_chosen_by_focus_or_index() {
        let all = || {
            vec![
                window("foot", false),
                window("Foot", true),
                window("x", false),
            ]
        };
        assert!(chosen(all(), "foot", Which::Any).expect("one").focused);
        assert!(
            !chosen(all(), "pid:7", Which::Index(0))
                .expect("one")
                .focused
        );
        assert!(chosen(all(), "foot", Which::Index(2)).is_err());
        assert!(chosen(all(), "gimp", Which::Any).is_err());
    }

    #[test]
    fn keys_are_named_as_orca_names_them() {
        let named = |keys| chord(keys).map_err(|failure| failure.message);
        assert_eq!(
            named("CmdOrCtrl+Shift+Enter"),
            Ok(("ctrl+shift+Return".to_owned(), false))
        );
        assert_eq!(named("Super+l"), Ok(("logo+l".to_owned(), true)));
        assert_eq!(named("Alt+F4"), Ok(("alt+F4".to_owned(), true)));
        assert!(named("Hyper+a").is_err());
    }

    #[test]
    fn the_pointer_is_moved_by_the_compositor_or_the_portal() {
        let drag = Pointing::Drag {
            from: (0, 0),
            to: (10, 20),
        };
        let sway = programs(Desktop::Sway, drag)
            .map_err(|f| f.message)
            .expect("sway");
        assert_eq!(sway.len(), 5);
        assert_eq!(sway[2], call(&["wlrctl", "pointer", "move", "5", "10"]));
        assert!(programs(Desktop::Hyprland, drag).is_err());
        assert_eq!(inputs(drag).len(), 5);
        let scroll = Pointing::Scroll {
            at: (1, 2),
            direction: Direction::Up,
            steps: 2,
        };
        assert_eq!(
            inputs(scroll)[1..],
            [Input::Scroll(false, -1), Input::Scroll(false, -1)]
        );
    }
}
