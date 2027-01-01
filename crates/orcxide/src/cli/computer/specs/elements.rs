//! The commands of computer use that go by the elements of a window: `get-app-state`, `wait`,
//! `perform-secondary-action`, `set-value` and `--element-index`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6: `src/cli/specs/computer.ts`,
//! `src/cli/computer/computer-format.ts`, `src/cli/computer/computer-wait.ts` and
//! `native/computer-use-linux/runtime.py`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Call, Failure, Reply, SPEC, Spec, Which, Window, allowed, chosen, of_app, restore, which,
};
use crate::cli::computer::atspi::{Bus, Node};
use crate::cli::computer::tree::{self, Element, Source};
use crate::cli::computer::{Desktop, output, windows};

/// Password managers, whose windows are not read or acted on.
const BLOCKED: [&str; 6] = [
    "1password",
    "bitwarden",
    "dashlane",
    "lastpass",
    "nordpass",
    "proton pass",
];
/// The actions that a plain click stands for, the likeliest first.
const PRESSES: [&str; 6] = ["click", "press", "activate", "toggle", "open", "jump"];

macro_rules! element_spec {
    ($path:literal, $summary:literal, $usage:literal, $flags:literal, $run:ident) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: $flags,
            switches: "restore-window no-screenshot value-stdin",
            notes: &[
                "Computer use is off until `enabled = true` under [computer] in the configuration.",
                "The indexes are those of the last `computer get-app-state` of the app.",
            ],
            run: $run,
            ..SPEC
        }
    };
}

pub const SPECS: &[Spec] = &[
    element_spec!(
        "computer get-app-state",
        "Capture a compact accessibility snapshot of an app",
        "computer get-app-state --app <name|pid:N> [--window-id <id> | --window-index <n>] [--element-index <n>] [--query <text>] [--max-elements <n>] [--restore-window] [--no-screenshot] [--screenshot-format <png|jpeg>] [--screenshot-scale <n>] [--json]",
        "app window-id window-index element-index query max-elements restore-window no-screenshot screenshot-format screenshot-scale",
        get_app_state
    ),
    element_spec!(
        "computer wait",
        "Wait until an app shows text, enables a control, or opens a window",
        "computer wait --app <name|pid:N> (--text <text> | --enabled <text> | --window-title <text>) [--timeout <ms>] [--window-id <id> | --window-index <n>] [--json]",
        "app text enabled window-title timeout window-id window-index",
        wait
    ),
    element_spec!(
        "computer perform-secondary-action",
        "Perform an advertised secondary accessibility action",
        "computer perform-secondary-action --app <app> --element-index <n> --action <name> [--window-id <id> | --window-index <n>] [--restore-window] [--json]",
        "app element-index action window-id window-index restore-window",
        secondary_action
    ),
    element_spec!(
        "computer set-value",
        "Set the value of a settable app element",
        "computer set-value --app <app> --element-index <n> (--value <text> | --value-stdin) [--window-id <id> | --window-index <n>] [--restore-window] [--json]",
        "app element-index value value-stdin window-id window-index restore-window",
        set_value
    ),
];

/// The window of an application that is read.
pub(super) struct Target {
    pub app: String,
    pub pid: Option<u32>,
    /// What the compositor knows of the window; none where it names none.
    pub window: Option<(Desktop, Window)>,
    node: Node,
    index: usize,
    title: String,
}

/// What `--element-index` refers to: the listing that was told last of an app.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Told {
    window: usize,
    elements: Vec<Element>,
}

fn refused(names: &[&str]) -> Result<(), Failure> {
    let blocked = names.iter().any(|name| {
        let name = name.to_lowercase();
        BLOCKED.iter().any(|fragment| name.contains(fragment))
    });
    if blocked {
        let name = names.first().copied().unwrap_or_default();
        return Err(Failure::new(
            "app_blocked",
            format!("appBlocked(\"{name}\")"),
        ));
    }
    Ok(())
}

/// The application on the bus that `--app` or the process of its window names.
fn application(bus: &Bus, app: &str, pid: Option<u32>) -> Result<(Node, Option<u32>), Failure> {
    let wanted: Option<u32> = app
        .strip_prefix("pid:")
        .and_then(|pid| pid.parse().ok())
        .or(pid);
    let applications = bus.applications().map_err(Failure::runtime)?;
    let by_process = wanted.and_then(|wanted| {
        applications
            .iter()
            .find(|node| bus.process(node) == Some(wanted))
    });
    let found = by_process.or_else(|| {
        applications
            .iter()
            .find(|node| bus.name(node).eq_ignore_ascii_case(app))
    });
    let node = found.cloned().ok_or_else(|| {
        Failure::new(
            "app_not_found",
            format!("No application {app} tells what its windows hold."),
        )
        .next("Run `orcxide computer list-apps`.")
    })?;
    let pid = bus.process(&node).or(wanted);
    Ok((node, pid))
}

/// The window of the application: the one the compositor means, or that of `--window-index`.
fn target(
    bus: &Bus,
    app: &str,
    which: Which,
    window: Option<(Desktop, Window)>,
) -> Result<Target, Failure> {
    let (application, pid) = application(bus, app, window.as_ref().and_then(|(_, w)| w.pid))?;
    let tops: Vec<Node> = bus
        .children(&application)
        .into_iter()
        .filter(|node| ["frame", "window", "dialog", "alert"].contains(&bus.role(node).as_str()))
        .collect();
    let titles: Vec<String> = tops.iter().map(|node| bus.name(node)).collect();
    let meant = window
        .as_ref()
        .and_then(|(_, window)| titles.iter().position(|title| *title == window.title));
    let index = match which {
        Which::Index(index) if window.is_none() => index,
        _ => meant.unwrap_or(0),
    };
    let node = tops.get(index).cloned().ok_or_else(|| {
        Failure::new("window_not_found", format!("No such window of {app}."))
            .next("Run `orcxide computer list-windows --app <app>`.")
    })?;
    let title = titles.get(index).cloned().unwrap_or_default();
    let name = bus.name(&application);
    refused(&[&name, &title, app])?;
    Ok(Target {
        app: if name.is_empty() {
            app.to_owned()
        } else {
            name
        },
        pid,
        window,
        node,
        index,
        title,
    })
}

/// [`target`] on this desktop.
fn here(call: &Call, bus: &Bus) -> Result<Target, Failure> {
    let app = call.required("app")?;
    let which = which(call)?;
    let desktop = allowed()?;
    // Not every desktop tells its windows: the bus does all the same.
    let listed = windows(desktop).unwrap_or_default();
    let window = if of_app(listed.clone(), app).is_empty() {
        None
    } else {
        let mut window = chosen(listed, app, which)?;
        if !window.focused && call.has("restore-window") {
            restore(desktop, &window)?;
            window = chosen(windows(desktop).map_err(Failure::runtime)?, app, which)?;
        }
        Some((desktop, window))
    };
    target(bus, app, which, window)
}

/// Where what was told is kept, which only the user can read.
fn told_file(target: &Target) -> Result<PathBuf, Failure> {
    let directory = orcxide_protocol::runtime_directory()
        .ok_or_else(|| Failure::runtime("there is no directory for the file"))?
        .path()
        .join("computer");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(Failure::runtime)?;
    let name = target.pid.map_or_else(
        || {
            target
                .app
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect()
        },
        |pid| pid.to_string(),
    );
    Ok(directory.join(format!("{name}.json")))
}

fn keep(file: &Path, told: &Told) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(told).map_err(Failure::runtime)?;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut open| std::io::Write::write_all(&mut open, &bytes))
        .map_err(Failure::runtime)
}

fn stale(index: usize) -> Failure {
    Failure::new(
        "element_stale",
        format!(
            "stale element: element {index} is gone; run get-app-state again and use a fresh element index"
        ),
    )
}

/// The node of the element `--element-index` names, as long as it is still the same.
fn element(
    call: &Call,
    bus: &Bus,
    target: &Target,
    file: &Path,
) -> Result<(Node, Element), Failure> {
    let index: usize = call
        .required("element-index")?
        .parse()
        .map_err(|_| Failure::argument("--element-index must be a whole number"))?;
    let told: Told = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let element = told
        .elements
        .into_iter()
        .find(|element| element.index == index)
        .filter(|_| told.window == target.index)
        .ok_or_else(|| stale(index))?;
    let node = element
        .path
        .iter()
        .try_fold(target.node.clone(), |node, &at| {
            bus.children(&node).into_iter().nth(at)
        });
    let node = node
        .filter(|node| bus.role(node) == element.role && bus.name(node) == element.name)
        .ok_or_else(|| stale(index))?;
    Ok((node, element))
}

/// A picture of the window, where it can be taken without showing what is over it.
fn picture(
    call: &Call,
    target: &Target,
    file: &Path,
) -> Result<Result<PathBuf, &'static str>, Failure> {
    if call.has("no-screenshot") {
        return Ok(Err("skipped"));
    }
    let Some((desktop, window)) = &target.window else {
        return Ok(Err(
            "unavailable: this desktop does not say where the window is",
        ));
    };
    if *desktop == Desktop::Portal || !window.focused {
        return Ok(Err(
            "unavailable: only a window that has the focus is pictured",
        ));
    }
    let format = match call.optional("screenshot-format").unwrap_or("png") {
        "png" => "png",
        "jpeg" => "jpeg",
        _ => return Err(Failure::argument("--screenshot-format must be png or jpeg")),
    };
    let scale = call.optional("screenshot-scale").unwrap_or("1");
    if !scale
        .parse::<f64>()
        .is_ok_and(|scale| scale > 0. && scale <= 4.)
    {
        return Err(Failure::argument(
            "--screenshot-scale must be a positive number",
        ));
    }
    let [left, top, width, height] = window.at;
    let into = file.with_extension(format);
    let region = format!("{left},{top} {width}x{height}");
    let shot = into.display().to_string();
    let taken = output(&crate::cli::computer::call(&[
        "grim", "-t", format, "-s", scale, "-g", &region, "--", &shot,
    ]));
    Ok(taken
        .map(|_| into)
        .map_err(|_| "unavailable: grim did not take it"))
}

/// The listing of the window, kept for the commands that name its elements.
fn listed(call: &Call, bus: &Bus, target: &Target) -> Result<(tree::Listing, PathBuf), Failure> {
    let file = told_file(target)?;
    let (root, path) = if call.has("element-index") {
        let (node, element) = element(call, bus, target, &file)?;
        (node, element.path)
    } else {
        (target.node.clone(), Vec::new())
    };
    let listing = tree::list(bus, &root, &path);
    keep(
        &file,
        &Told {
            window: target.index,
            elements: listing.elements.clone(),
        },
    )?;
    Ok((listing, file))
}

/// The reply of Orca to `get-app-state`.
fn state(
    call: &Call,
    target: &Target,
    listing: &tree::Listing,
    query: Option<&str>,
    shot: Result<&Path, &str>,
) -> Result<Reply, Failure> {
    let most = call
        .positive("max-elements")?
        .and_then(|most| usize::try_from(most).ok());
    let text = listing.text(query, most);
    let focused = listing.elements.iter().find(|element| element.focused);
    let place = target.window.as_ref().map(|(_, window)| window.at);
    let sized = place.map_or_else(String::new, |[x, y, width, height]| {
        format!(" ({width}x{height} @ {x},{y})")
    });
    let truncation = if listing.truncated {
        format!(
            "Truncated: yes (max nodes {}, max depth {}); read cut-off children with --element-index <their parent's index>",
            tree::MOST,
            tree::DEEPEST
        )
    } else {
        "Truncated: no".to_owned()
    };
    let pictured = match shot {
        Ok(file) => format!("Screenshot: {}", file.display()),
        Err(why) => format!("Screenshot: {why}"),
    };
    let pid = target
        .pid
        .map_or_else(|| "unknown".to_owned(), |pid| pid.to_string());
    let header = format!(
        "{} (pid {pid})\n  Window: index:{} \"{}\"{sized}\n  Visible elements: {}  Focused: {}  Coordinates: window\n  \
         {truncation}\n  {pictured}",
        target.app,
        target.index,
        target.title,
        listing.elements.len(),
        focused.map_or_else(
            || "none".to_owned(),
            |element| format!("#{}", element.index)
        ),
    );
    let disabled: Vec<usize> = listing
        .elements
        .iter()
        .filter(|element| element.disabled)
        .map(|element| element.index)
        .collect();
    let snapshot: Value = json!({
        "app": {"name": target.app, "pid": target.pid},
        "window": {"index": target.index, "title": target.title},
        "elementCount": listing.elements.len(),
        "focusedElementId": focused.map(|element| element.index),
        "disabledElementIndexes": disabled,
        "truncation": {"truncated": listing.truncated, "maxNodes": tree::MOST, "maxDepth": tree::DEEPEST},
        "coordinateSpace": "window",
        "treeText": text,
    });
    Ok(Reply {
        result: json!({"snapshot": snapshot, "screenshot": shot.ok().map(|file| json!({"path": file}))}),
        text: format!("{header}\n\n{text}"),
    })
}

fn bus() -> Result<Bus, Failure> {
    // Nothing of the desktop is read before computer use is allowed.
    allowed()?;
    Bus::reach().map_err(Failure::runtime)
}

fn get_app_state(call: &Call) -> Result<Reply, Failure> {
    let bus = bus()?;
    let target = here(call, &bus)?;
    let (listing, file) = listed(call, &bus, &target)?;
    let shot = picture(call, &target, &file)?;
    state(
        call,
        &target,
        &listing,
        call.optional("query"),
        shot.as_deref().map_err(|why| *why),
    )
}

#[derive(Debug, Clone, Copy)]
enum Awaited<'a> {
    Text(&'a str),
    Enabled(&'a str),
    Title(&'a str),
}

impl Awaited<'_> {
    const fn words(self) -> &'static str {
        match self {
            Self::Text(_) => "--text",
            Self::Enabled(_) => "--enabled",
            Self::Title(_) => "--window-title",
        }
    }
}

fn awaited<'a>(call: &'a Call) -> Result<Awaited<'a>, Failure> {
    let given = [
        call.optional("text").map(Awaited::Text),
        call.optional("enabled").map(Awaited::Enabled),
        call.optional("window-title").map(Awaited::Title),
    ];
    let mut given = given.into_iter().flatten();
    match (given.next(), given.next()) {
        (Some(one), None) => Ok(one),
        _ => Err(Failure::argument(
            "Pass one of --text, --enabled or --window-title",
        )),
    }
}

/// Ask `holds` every so often until it gives something, or the time is up. What is not there yet is waited for.
fn polled<T>(
    timeout: Duration,
    what: &str,
    mut holds: impl FnMut() -> Result<Option<T>, Failure>,
) -> Result<T, Failure> {
    let until = Instant::now() + timeout;
    loop {
        let late = Instant::now() >= until;
        match holds() {
            Ok(Some(found)) => return Ok(found),
            Err(error) if late || !["app_not_found", "window_not_found"].contains(&error.code) => {
                return Err(error);
            }
            Ok(None) if late => {
                return Err(Failure::new(
                    "wait_timeout",
                    format!(
                        "Timed out after {} ms waiting for {what}.",
                        timeout.as_millis()
                    ),
                ));
            }
            Ok(None) | Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn wait(call: &Call) -> Result<Reply, Failure> {
    let awaited = awaited(call)?;
    let timeout = call.positive("timeout")?.unwrap_or(10_000);
    if timeout > 120_000 {
        return Err(Failure::argument("--timeout is at most 120000"));
    }
    let timeout = Duration::from_millis(timeout);
    let app = call.required("app")?;
    if let Awaited::Title(title) = awaited {
        let desktop = allowed()?;
        let wanted = title.to_lowercase();
        let found = polled(timeout, &format!("{} \"{title}\"", awaited.words()), || {
            let listed = of_app(windows(desktop).map_err(Failure::runtime)?, app);
            let titles: Vec<String> = listed
                .into_iter()
                .map(|window| window.title)
                .filter(|title| title.to_lowercase().contains(&wanted))
                .collect();
            Ok((!titles.is_empty()).then_some(titles))
        })?;
        return Ok(Reply {
            text: found.join("\n"),
            result: json!({ "windows": found }),
        });
    }
    let bus = bus()?;
    let (Awaited::Text(text) | Awaited::Enabled(text) | Awaited::Title(text)) = awaited;
    let (target, listing) = polled(timeout, &format!("{} \"{text}\"", awaited.words()), || {
        let target = here(call, &bus)?;
        let (listing, _) = listed(call, &bus, &target)?;
        let holds = if matches!(awaited, Awaited::Enabled(_)) {
            tree::enabled(&listing.elements, text)
        } else {
            !tree::matching(&listing.elements, text).is_empty()
        };
        Ok(holds.then_some((target, listing)))
    })?;
    state(call, &target, &listing, Some(text), Err("skipped"))
}

/// What was done through accessibility.
fn done(target: &str, what: &str) -> Reply {
    Reply {
        result: json!({"app": {"name": target}, "action": {"path": "accessibility", "actionName": what}}),
        text: format!(
            "Done through accessibility: {what}. Read the state again before assuming it worked."
        ),
    }
}

fn secondary_action(call: &Call) -> Result<Reply, Failure> {
    let wanted = call.required("action")?.to_lowercase();
    let bus = bus()?;
    let target = here(call, &bus)?;
    let file = told_file(&target)?;
    let (node, _) = element(call, &bus, &target, &file)?;
    let names = bus.actions(&node);
    let at = names
        .iter()
        .position(|name| {
            name.replace('_', " ").to_lowercase() == wanted || name.to_lowercase() == wanted
        })
        .ok_or_else(|| Failure::argument(format!("{wanted} is not a valid secondary action")))?;
    bus.act(&node, at).map_err(Failure::runtime)?;
    Ok(done(&target.app, &wanted))
}

fn set_value(call: &Call) -> Result<Reply, Failure> {
    let value = match (call.allowing_empty("value"), call.has("value-stdin")) {
        (Some(value), false) => value.to_owned(),
        (None, true) => std::io::read_to_string(std::io::stdin()).map_err(Failure::runtime)?,
        _ => return Err(Failure::argument("Pass --value or --value-stdin")),
    };
    let bus = bus()?;
    let target = here(call, &bus)?;
    let file = told_file(&target)?;
    let (node, _) = element(call, &bus, &target, &file)?;
    bus.set(&node, &value).map_err(Failure::runtime)?;
    Ok(done(&target.app, "setValue"))
}

/// The element of `--element-index` for the commands of the pointer and the keys: press it through accessibility,
/// where that is the same, and else say where its middle is in the window.
pub(super) fn pressed(call: &Call, plain: bool) -> Result<Result<Reply, (i64, i64)>, Failure> {
    let bus = bus()?;
    let target = here(call, &bus)?;
    let file = told_file(&target)?;
    let (node, _) = element(call, &bus, &target, &file)?;
    if plain {
        let names: Vec<String> = bus
            .actions(&node)
            .iter()
            .map(|name| name.to_lowercase())
            .collect();
        let at = PRESSES
            .iter()
            .find_map(|press| names.iter().position(|name| name == press));
        if let Some(at) = at {
            bus.act(&node, at).map_err(Failure::runtime)?;
            return Ok(Ok(done(&target.app, &names[at])));
        }
    }
    let (left, top, width, height) = bus.extents(&node).ok_or_else(|| {
        Failure::new(
            "element_without_place",
            "The element says of no place it is shown at.",
        )
    })?;
    Ok(Err((
        i64::from(left) + i64::from(width) / 2,
        i64::from(top) + i64::from(height) / 2,
    )))
}

/// Give the element of `--element-index` the focus, for what is typed to reach it.
pub(super) fn focus(call: &Call) -> Result<(), Failure> {
    let bus = bus()?;
    let target = here(call, &bus)?;
    let file = told_file(&target)?;
    let (node, _) = element(call, &bus, &target, &file)?;
    bus.grab_focus(&node).map_err(Failure::runtime)
}
