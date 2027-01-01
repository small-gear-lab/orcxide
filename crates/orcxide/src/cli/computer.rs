//! `orcxide computer`: what an agent does with the desktop: the list of the windows, a picture of the screen, keys
//! and the pointer. Through the programs of the compositor on sway and Hyprland, and through the desktop portal
//! elsewhere; only once the user allowed it in the configuration.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

mod atspi;
mod keymap;
mod outputs;
mod paste;
mod portal;
pub(super) mod specs;
mod toplevels;
mod tree;

use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Desktop {
    Sway,
    Hyprland,
    /// Any other desktop, through `xdg-desktop-portal`.
    Portal,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
struct Window {
    /// What names the window to the compositor, where there is such a number.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    app: String,
    title: String,
    /// Left, top, width and height on the screen.
    at: [i64; 4],
    focused: bool,
    /// The process of the window, where the desktop tells it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
}

/// A program and its arguments.
type Call = Vec<String>;

fn call(words: &[&str]) -> Call {
    words.iter().map(|&word| word.to_owned()).collect()
}

/// The programs that do what `words` ask for.
fn plan(desktop: Desktop, words: &[&str]) -> Result<Vec<Call>, String> {
    Ok(match words {
        ["screenshot", file] => vec![call(&["grim", "--", file])],
        ["type", text] => vec![call(&["wtype", "--", text])],
        ["key", chord] => vec![key(chord)?],
        ["click", x, y, button @ ..] if button.len() <= 1 => {
            let number = |word: &str| word.parse::<u16>().map_err(|_| usage());
            let (x, y) = (number(x)?.to_string(), number(y)?.to_string());
            let (name, sway) = match button.first().copied().unwrap_or("left") {
                "left" => ("left", "button1"),
                "middle" => ("middle", "button2"),
                "right" => ("right", "button3"),
                _ => return Err(usage()),
            };
            match desktop {
                Desktop::Sway => {
                    let cursor = |words: &[&str]| {
                        let mut all = call(&["swaymsg", "seat", "-", "cursor"]);
                        all.extend(call(words));
                        all
                    };
                    vec![
                        cursor(&["set", &x, &y]),
                        cursor(&["press", sway]),
                        cursor(&["release", sway]),
                    ]
                }
                Desktop::Portal => return Err(usage()),
                Desktop::Hyprland => vec![
                    call(&["hyprctl", "dispatch", "movecursor", &x, &y]),
                    call(&["wlrctl", "pointer", "click", name]),
                ],
            }
        }
        _ => return Err(usage()),
    })
}

/// `ctrl+shift+t` or `Return`, as `wtype` takes it.
fn key(chord: &str) -> Result<Call, String> {
    let mut parts: Vec<&str> = chord.split('+').collect();
    let key = parts
        .pop()
        .filter(|key| !key.is_empty())
        .ok_or_else(usage)?;
    if let Some(unknown) = parts
        .iter()
        .find(|m| !["shift", "ctrl", "alt", "logo"].contains(m))
    {
        return Err(format!("{unknown} is not shift, ctrl, alt or logo"));
    }
    let mut all = call(&["wtype"]);
    all.extend(parts.iter().flat_map(|m| call(&["-M", m])));
    all.extend(call(&["-k", key]));
    all.extend(parts.iter().rev().flat_map(|m| call(&["-m", m])));
    Ok(all)
}

/// The windows in the tree that sway gives.
fn of_sway(node: &Value, found: &mut Vec<Window>) {
    let app = node["app_id"]
        .as_str()
        .or_else(|| node["window_properties"]["class"].as_str());
    if let Some(app) = app {
        let side = |name: &str| node["rect"][name].as_i64().unwrap_or(0);
        found.push(Window {
            id: node["id"].as_u64(),
            app: app.to_owned(),
            title: node["name"].as_str().unwrap_or_default().to_owned(),
            at: [side("x"), side("y"), side("width"), side("height")],
            focused: node["focused"] == true,
            pid: node["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()),
        });
    }
    for children in ["nodes", "floating_nodes"] {
        for child in node[children].as_array().into_iter().flatten() {
            of_sway(child, found);
        }
    }
}

/// The windows in the list that Hyprland gives.
fn of_hyprland(clients: &Value) -> Vec<Window> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let number = |value: &Value| value.as_i64().unwrap_or(0);
    let clients = clients.as_array().into_iter().flatten();
    clients
        .map(|client| Window {
            id: client["address"]
                .as_str()
                .and_then(|address| u64::from_str_radix(address.trim_start_matches("0x"), 16).ok()),
            app: text(&client["class"]),
            title: text(&client["title"]),
            at: [
                number(&client["at"][0]),
                number(&client["at"][1]),
                number(&client["size"][0]),
                number(&client["size"][1]),
            ],
            focused: client["focusHistoryID"] == 0,
            pid: client["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok()),
        })
        .collect()
}

fn output(words: &[String]) -> Result<Vec<u8>, String> {
    let (program, arguments) = words.split_first().ok_or_else(usage)?;
    let done = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if !done.status.success() {
        let said = String::from_utf8_lossy(&done.stderr);
        return Err(format!("{program}: {}", said.trim()));
    }
    Ok(done.stdout)
}

fn windows(desktop: Desktop) -> Result<Vec<Window>, String> {
    if desktop == Desktop::Portal {
        return toplevels::list();
    }
    let ask: &[&str] = match desktop {
        Desktop::Sway => &["swaymsg", "-t", "get_tree", "-r"],
        Desktop::Hyprland => &["hyprctl", "-j", "clients"],
        Desktop::Portal => return Err(usage()),
    };
    let value: Value =
        serde_json::from_slice(&output(&call(ask))?).map_err(|error| error.to_string())?;
    Ok(match desktop {
        Desktop::Sway => {
            let mut found = Vec::new();
            of_sway(&value, &mut found);
            found
        }
        Desktop::Hyprland => of_hyprland(&value),
        Desktop::Portal => Vec::new(),
    })
}

fn usage() -> String {
    "usage: orcxide computer windows|screenshot FILE|type TEXT|key KEY|click X Y [left|middle|right]"
        .to_owned()
}

/// The desktop that this is run on.
fn desktop() -> Result<Desktop, String> {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("HYPRLAND_INSTANCE_SIGNATURE") {
        Ok(Desktop::Hyprland)
    } else if set("SWAYSOCK") {
        Ok(Desktop::Sway)
    } else if set("WAYLAND_DISPLAY") {
        Ok(Desktop::Portal)
    } else {
        Err("computer use works on Wayland desktops only".to_owned())
    }
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    if !Config::load()?.computer.enabled {
        return Err(
            "computer use is off; `enabled = true` under [computer] in the configuration allows it"
                .to_owned(),
        );
    }
    let desktop = desktop()?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if words == ["windows"] {
        let found = windows(desktop)?;
        if as_json {
            return writeln!(out, "{}", json!(found)).map_err(|error| error.to_string());
        }
        return found
            .iter()
            .try_for_each(|w| {
                let [x, y, width, height] = w.at;
                let focused = if w.focused { "\tfocused" } else { "" };
                writeln!(
                    out,
                    "{}\t{}\t{x},{y} {width}x{height}{focused}",
                    w.app, w.title
                )
            })
            .map_err(|error| error.to_string());
    }
    // The picture is written where the command is given.
    let file;
    let words = match words[..] {
        ["screenshot", name] => {
            file = here.join(name).to_string_lossy().into_owned();
            vec!["screenshot", file.as_str()]
        }
        _ => words,
    };
    if desktop == Desktop::Portal {
        return through_the_portal(&words);
    }
    plan(desktop, &words)?
        .iter()
        .try_for_each(|words| output(words).map(drop))
}

fn through_the_portal(words: &[&str]) -> Result<(), String> {
    let cosmic = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("COSMIC"));
    let inputs = match *words {
        ["screenshot", file] => return portal::screenshot(Path::new(file)),
        ["type", text] => portal::typing(text)?,
        ["key", chord] => portal::chord(chord)?,
        ["click", x, y, ref button @ ..] if button.len() <= 1 => {
            let number = |word: &str| word.parse::<u16>().map_err(|_| usage());
            let button = button.first().copied().unwrap_or("left");
            if !["left", "middle", "right"].contains(&button) {
                return Err(usage());
            }
            portal::click(number(x)?, number(y)?, button)
        }
        _ => return Err(usage()),
    };
    portal::send(&inputs, cosmic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_clicks_become_calls_of_the_compositor() {
        let plan = |desktop, words: &[&str]| plan(desktop, words);
        assert_eq!(
            plan(Desktop::Sway, &["key", "ctrl+shift+t"]),
            Ok(vec![call(&[
                "wtype", "-M", "ctrl", "-M", "shift", "-k", "t", "-m", "shift", "-m", "ctrl"
            ])])
        );
        let sway = plan(Desktop::Sway, &["click", "10", "20", "right"]).expect("click");
        assert_eq!(
            sway[0],
            call(&["swaymsg", "seat", "-", "cursor", "set", "10", "20"])
        );
        assert_eq!(sway.len(), 3);
        let hyprland = plan(Desktop::Hyprland, &["click", "10", "20"]).expect("click");
        assert_eq!(hyprland[1], call(&["wlrctl", "pointer", "click", "left"]));
        assert_eq!(
            plan(Desktop::Sway, &["type", "-x"]),
            Ok(vec![call(&["wtype", "--", "-x"])])
        );
        assert!(plan(Desktop::Sway, &["click", "a", "1"]).is_err());
        assert!(plan(Desktop::Sway, &["key", "hyper+a"]).is_err());
    }

    #[test]
    fn the_windows_are_read_from_what_the_compositors_say() {
        let tree = json!({"nodes": [{"nodes": [
            {"app_id": "foot", "name": "sh", "focused": true,
             "rect": {"x": 1, "y": 2, "width": 3, "height": 4}},
        ]}]});
        let mut found = Vec::new();
        of_sway(&tree, &mut found);
        let foot = Window {
            id: None,
            app: "foot".to_owned(),
            title: "sh".to_owned(),
            at: [1, 2, 3, 4],
            focused: true,
            pid: None,
        };
        assert_eq!(found, [foot]);
        let clients = json!([{"class": "foot", "title": "sh", "at": [1, 2], "size": [3, 4], "focusHistoryID": 0}]);
        assert_eq!(of_hyprland(&clients), found);
    }
}
