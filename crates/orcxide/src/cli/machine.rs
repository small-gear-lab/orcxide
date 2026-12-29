//! `orcxide host ...` and `orcxide window ...`: this machine, the SSH hosts and the window that is open.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 482c3f763: `src/cli/specs/environment.ts`,
//! `src/cli/specs/window.ts`, `src/cli/hosts/host-format.ts` and `src/cli/windows/window-commands.ts`; `tab move`
//! and the keys of windows at commit ac959917b: `src/cli/windows/tab-window-move-command.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::os::unix::net::UnixStream;
use std::path::Path;

use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec};
use crate::config::Config;
use crate::requests::{Asked, TabTarget};

pub const SPECS: &[Spec] = &[
    Spec {
        path: "host name",
        summary: "Show or set the name of this computer",
        usage: "host name [--name <name>] [--json]",
        flags: "name",
        notes: &[
            "With --name, sets the name. Use an empty value to return to the detected computer name.",
            "Without --name, prints the name and platform.",
        ],
        examples: &["orcxide host name", "orcxide host name --name build-server"],
        run: host_name,
        ..SPEC
    },
    Spec {
        path: "agent hooks prepare-codex",
        summary: "Prepare a WSL pane's Codex home before a shell launch",
        usage: "agent hooks prepare-codex",
        // Only a shell of WSL has something to prepare; elsewhere Orca does nothing as well.
        run: |_| {
            Ok(Reply {
                result: Value::Null,
                text: String::new(),
            })
        },
        ..SPEC
    },
    Spec {
        path: "host list",
        summary: "List the machines orcxide can target, and how to name each one",
        usage: "host list [--json]",
        notes: &[
            "This machine and the SSH hosts of the configuration. Whether a host is connected is known to the window only.",
        ],
        run: |_| {
            let config = Config::load().map_err(Failure::runtime)?;
            let mut targets: Vec<String> = config.ssh_hosts.into_iter().map(|h| h.label).collect();
            targets.extend(config.remotes.into_iter().map(|remote| remote.host));
            Ok(hosts(&computer(), targets))
        },
        ..SPEC
    },
    Spec {
        path: "window list",
        summary: "List open orcxide windows",
        usage: "window list [--json]",
        notes: &[
            "Lists the main window and any popped-out project, bot, workspace or tab windows, along with focus metadata.",
        ],
        examples: &["orcxide window list", "orcxide window list --json"],
        run: |_| windows(crate::requests::socket().as_deref()),
        ..SPEC
    },
    Spec {
        path: "window focus",
        summary: "Focus an orcxide window",
        usage: "window focus <window> [--json]",
        flags: "window",
        positional: &["window"],
        notes: &[
            "Accepts \"main\", a window key (or unique prefix), or a unique window title from `orcxide window list`.",
        ],
        examples: &[
            "orcxide window focus main",
            "orcxide window focus acme-api",
            "orcxide window focus <key>",
        ],
        run: |call| focus(crate::requests::socket().as_deref(), call),
        ..SPEC
    },
    Spec {
        path: "tab move",
        summary: "Move a workspace tab to a window of its own, another window of its workspace, or back",
        usage: "tab move --tab <id> (--new-window | --window <window> | --back) [--focus] [--json]",
        flags: "tab new-window window back focus",
        switches: "new-window back focus",
        notes: &[
            "Moves a workspace tab (terminal, editor, chat), not a browser page. --tab takes the id from the tab menu's Copy Tab ID.",
            "--window accepts a window key, a unique key prefix or a unique title from `orcxide window list`; it must be the main window or one that has the tab's workspace. --back returns the tab to the main window.",
            "The tab moves without raising any window; --focus brings its new window forward.",
        ],
        examples: &[
            "orcxide tab move --tab <id> --new-window",
            "orcxide tab move --tab <id> --window <key>",
            "orcxide tab move --tab <id> --back",
        ],
        run: |call| tab_move(crate::requests::socket().as_deref(), call),
        ..SPEC
    },
];

/// The name of this computer: the one that was chosen for it, else the one it has.
fn computer() -> String {
    let chosen = if cfg!(test) {
        String::new()
    } else {
        Config::load().map_or_default(|config| config.machine_name)
    };
    named(&chosen)
}

fn named(chosen: &str) -> String {
    let chosen = chosen.trim();
    if !chosen.is_empty() {
        return chosen.to_owned();
    }
    let said = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let said = said.trim();
    let name = if said.is_empty() { "unknown" } else { said };
    name.to_owned()
}

fn host_name(call: &Call) -> Result<Reply, Failure> {
    let file = Config::user_file().ok_or_else(|| Failure::runtime("there is no home directory"))?;
    match call.allowing_empty("name") {
        None if call.has("name") => Err(Failure::argument("Missing value for --name")),
        None => Ok(name(&computer())),
        Some(chosen) => {
            write_name(&file, chosen.trim())?;
            Ok(name(&named(chosen)))
        }
    }
}

/// Keep the chosen name in the file, or take it out; the rest of the file, comments too, stays.
fn write_name(file: &Path, chosen: &str) -> Result<(), Failure> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Failure::runtime(error)),
    };
    let mut document: toml_edit::DocumentMut = text.parse().map_err(Failure::runtime)?;
    if chosen.is_empty() {
        document.remove("machine_name");
    } else {
        document.insert("machine_name", toml_edit::value(chosen));
    }
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory).map_err(Failure::runtime)?;
    }
    std::fs::write(file, document.to_string()).map_err(Failure::runtime)
}

fn name(computer: &str) -> Reply {
    Reply {
        result: json!({"machineName": computer, "platform": std::env::consts::OS}),
        text: format!("{computer} ({})", std::env::consts::OS),
    }
}

fn hosts(computer: &str, mut targets: Vec<String>) -> Reply {
    targets.sort();
    targets.dedup();
    let platform = std::env::consts::OS;
    let mut text = format!(
        "{:<11} this machine ({computer})  {platform}    ->  local",
        "local"
    );
    let mut records: Vec<Value> = vec![json!({"kind": "local", "name": "this machine",
        "id": "local", "selector": "local", "platform": platform, "machineName": computer})];
    for target in targets {
        let selector = format!("ssh:{target}");
        let _ = write!(
            text,
            "\n{:<11} {target}  platform unknown  connection unknown  ->  {selector}",
            "ssh target"
        );
        records.push(json!({"kind": "ssh", "name": target, "id": selector,
            "selector": selector}));
    }
    Reply {
        result: json!({"hosts": records}),
        text,
    }
}

fn answered(socket: &Path, asked: impl FnOnce(String) -> Asked) -> Result<Value, Failure> {
    crate::requests::request(socket, asked)
        .map_err(Failure::runtime)?
        .ok_or_else(|| Failure::runtime("the window did not answer"))
}

/// Why the window did not move the tab, in Orca's words.
fn not_moved(error: &Value, tab: &str) -> Failure {
    match text_of(error, "code") {
        "tab_not_found" => Failure::new(
            "tab_not_found",
            format!("Tab not found: {tab}. Copy its id from the tab's menu (Copy Tab ID)."),
        ),
        "invalid_target" => Failure::new(
            "invalid_target",
            "That window does not show this tab's workspace. Pick one from `orcxide window list`.",
        ),
        "item_not_found" => Failure::new("item_not_found", "That tab is no longer open."),
        _ => Failure::new("target_failed", text_of(error, "message")),
    }
}

/// The windows that are open, as the main one says; none when there is no window.
fn open_windows(socket: Option<&Path>) -> Result<Vec<Value>, Failure> {
    let Some(socket) = socket.filter(|socket| UnixStream::connect(socket).is_ok()) else {
        return Ok(Vec::new());
    };
    let said = answered(socket, |reply| Asked::Windows { reply })?;
    Ok(said["windows"].as_array().cloned().unwrap_or_default())
}

fn text_of<'a>(window: &'a Value, field: &str) -> &'a str {
    window[field].as_str().unwrap_or_default()
}

fn windows(socket: Option<&Path>) -> Result<Reply, Failure> {
    let found = open_windows(socket)?;
    Ok(Reply {
        text: window_lines(&found),
        result: json!({"windows": found}),
    })
}

fn window_lines(windows: &[Value]) -> String {
    if windows.is_empty() {
        return "No open windows.".to_owned();
    }
    let width = windows.iter().map(|w| text_of(w, "windowKey").len()).max();
    let width = width.unwrap_or_default();
    let lines: Vec<String> = windows
        .iter()
        .map(|window| {
            let mark = if window["focused"] == true { "*" } else { " " };
            format!(
                "{mark} {:<width$}  {:<9}  {}",
                text_of(window, "windowKey"),
                text_of(window, "kind"),
                text_of(window, "title"),
            )
        })
        .collect();
    lines.join("\n")
}

/// The key and the title of the window that `selector` names: a key, the start of one, or a title.
fn selected(windows: &[Value], selector: &str) -> Result<(String, String), Failure> {
    let selector = selector.trim();
    if selector.eq_ignore_ascii_case("main") {
        return Ok(("main".to_owned(), "Main Window".to_owned()));
    }
    let of = |window: &Value| {
        let key = text_of(window, "windowKey").to_owned();
        (key, text_of(window, "title").to_owned())
    };
    let exact = windows.iter().find(|w| text_of(w, "windowKey") == selector);
    if let Some(window) = exact {
        return Ok(of(window));
    }
    let lowered = selector.to_lowercase();
    let by_prefix: Vec<&Value> = windows
        .iter()
        .filter(|w| text_of(w, "windowKey").starts_with(selector))
        .collect();
    let by_title: Vec<&Value> = windows
        .iter()
        .filter(|w| text_of(w, "title").to_lowercase() == lowered)
        .collect();
    match (by_prefix.as_slice(), by_title.as_slice()) {
        ([window], _) | ([], [window]) => Ok(of(window)),
        ([], []) => Err(Failure::new(
            "window_not_found",
            format!("Window not found: {selector}. Run `orcxide window list` to see open windows."),
        )),
        ([], several) => Err(Failure::argument(format!(
            "Ambiguous window title \"{selector}\": matched {} windows. Use the window key from `orcxide window list`.",
            several.len()
        ))),
        (several, _) => Err(Failure::argument(format!(
            "Ambiguous window key prefix \"{selector}\": matched {} windows.",
            several.len()
        ))),
    }
}

/// Come to the window of a key; whether there was one to come to.
fn raise(socket: &Path, key: &str) -> Result<bool, Failure> {
    let window = key.to_owned();
    let said = answered(socket, |reply| Asked::FocusWindow { window, reply })?;
    Ok(said["focused"] == true)
}

fn focus(socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let wanted = call.required("window")?;
    let (key, title) = selected(&open_windows(socket)?, wanted)?;
    let focused = socket.is_some_and(|socket| raise(socket, &key).unwrap_or_default());
    if !focused {
        return Err(Failure::new(
            "window_not_found",
            format!("Could not focus window \"{title}\" ({key})."),
        ));
    }
    Ok(Reply {
        text: format!("Focused window: {title} ({key})"),
        result: json!({"focused": true, "windowKey": key, "title": title}),
    })
}

/// The id of a tab, as it is or as Copy Tab ID puts it on the clipboard.
fn copied_tab(value: &str) -> &str {
    value
        .lines()
        .find_map(|line| line.trim().strip_prefix("orcxideTabId:"))
        .unwrap_or(value)
        .trim()
}

fn tab_move(socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let tab = copied_tab(call.required("tab")?).to_owned();
    let window = call.optional("window");
    let targets = [call.has("new-window"), window.is_some(), call.has("back")];
    if targets.into_iter().filter(|&given| given).count() != 1 {
        return Err(Failure::argument(
            "Pass exactly one of --new-window, --window <window> or --back.",
        ));
    }
    let closed = || Failure::runtime(crate::i18n::tr("no window is open").to_owned());
    let socket = socket.ok_or_else(closed)?;
    let to = match window {
        Some(selector) => TabTarget::Window(selected(&open_windows(Some(socket))?, selector)?.0),
        None if call.has("back") => TabTarget::Back,
        None => TabTarget::NewWindow,
    };
    let focus = call.has("focus");
    let id = tab.clone();
    let said = answered(socket, |reply| Asked::MoveTab {
        tab: id,
        to,
        focus,
        reply,
    })?;
    if !said["error"].is_null() {
        return Err(not_moved(&said["error"], &tab));
    }
    let key = text_of(&said, "windowKey").to_owned();
    if focus {
        raise(socket, &key)?;
    }
    Ok(Reply {
        text: format!("Moved tab {tab} to window {key}"),
        result: json!({"tabId": tab, "windowKey": key}),
    })
}

#[cfg(test)]
mod tests {
    use super::super::orca::test_call;
    use super::*;

    #[test]
    fn the_hosts_and_the_windows_are_told() {
        let said = hosts("desk", vec!["b".to_owned(), "a".to_owned(), "a".to_owned()]);
        assert_eq!(said.text.lines().count(), 3, "{}", said.text);
        assert!(said.text.ends_with("->  ssh:b"), "{}", said.text);
        assert!(name("desk").text.starts_with("desk ("));
        assert_eq!(named(" build-server "), "build-server");
        let file = std::env::temp_dir().join(format!("orcxide-name-{}.toml", std::process::id()));
        std::fs::write(&file, "# mine\nautosave = true\n").expect("write");
        write_name(&file, "build-server").expect("set");
        let text = std::fs::read_to_string(&file).expect("read");
        assert_eq!(
            Config::parse(&text).map(|c| c.machine_name),
            Ok("build-server".to_owned())
        );
        write_name(&file, "").expect("cleared");
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "# mine\nautosave = true\n"
        );
        let _ = std::fs::remove_file(&file);

        let found = [
            json!({"windowKey": "main", "kind": "main", "title": "Main Window", "focused": true}),
            json!({"windowKey": "window-1", "kind": "workspace", "title": "login", "focused": false}),
            json!({"windowKey": "window-2", "kind": "workspace", "title": "login", "focused": false}),
        ];
        assert_eq!(
            window_lines(&found[..2]),
            "* main      main       Main Window\n  window-1  workspace  login"
        );
        assert_eq!(window_lines(&[]), "No open windows.");
        assert_eq!(selected(&found, "MAIN").map(|w| w.0), Ok("main".to_owned()));
        assert_eq!(
            selected(&found[..2], "Login").map(|w| w.0),
            Ok("window-1".to_owned())
        );
        assert!(selected(&found, "login").is_err());
        assert!(selected(&found, "window-").is_err());
        assert!(selected(&found, "other").is_err());
        assert_eq!(copied_tab("orcxideTabId: 2.7\ntabKind: terminal"), "2.7");

        let root = std::env::temp_dir().join(format!("orcxide-window-{}", std::process::id()));
        let socket = root.join("window.sock");
        assert_eq!(
            windows(Some(&socket)).map(|r| r.text),
            Ok("No open windows.".to_owned())
        );
        let listener = crate::requests::listen(&socket).expect("listen");
        let window = std::thread::spawn(move || {
            loop {
                for asked in crate::requests::take(&listener) {
                    if let Asked::MoveTab { tab, reply, .. } = asked {
                        assert_eq!(tab, "7");
                        let said = json!({"windowKey": "window-1"});
                        crate::requests::answer(&listener, &reply, &said);
                        return;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let call = test_call("tab move", &root, &["--tab", "7", "--new-window"]);
        let moved = tab_move(Some(&socket), &call).map(|r| r.text);
        assert_eq!(moved, Ok("Moved tab 7 to window window-1".to_owned()));
        window.join().expect("asked");
        let both = test_call("tab move", &root, &["--tab", "7", "--new-window", "--back"]);
        assert!(tab_move(Some(&socket), &both).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
