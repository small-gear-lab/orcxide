//! `browser viewport`, `geolocation` and `set ...`: how a page is shown and what it is told, for as long as they are
//! set, through the holder of the tab. `dialog`, `download` and `clipboard` beside them are asked once.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6: `src/cli/specs/browser-advanced.ts`,
//! `src/cli/browser/browser-env.ts` and `src/cli/browser/browser-interact.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orcxide_core::SecretTools;
use serde_json::{Value, json};

use super::{
    Call, Failure, Reply, SPEC, Spec, browser, capture, failed, finder, on, places, reply, wanted,
};
use crate::browser::Session;
use crate::browser::hold::{Files, Held, Viewport, secret_of};
use crate::browser::viewport::{self, PRESETS};

/// How long a download is waited for.
const DOWNLOAD: Duration = Duration::from_mins(2);

macro_rules! env_spec {
    ($path:literal, $summary:literal, $usage:literal, $flags:literal, $switches:literal, $run:expr) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: $flags,
            switches: $switches,
            run: $run,
            ..SPEC
        }
    };
}

pub const SPECS: &[Spec] = &[
    env_spec!(
        "browser viewport",
        "Set browser viewport size; it holds across loads and pane resizes until --reset",
        "browser viewport (--width <n> --height <n> [--scale <n>] [--mobile] | --reset) [--page <id>] [--worktree <selector>] [--json]",
        "width height scale mobile reset page worktree",
        "mobile reset",
        viewport_command
    ),
    env_spec!(
        "browser geolocation",
        "Override browser geolocation",
        "browser geolocation --latitude <lat> --longitude <lon> [--accuracy <n>] [--page <id>] [--worktree <selector>] [--json]",
        "latitude longitude accuracy page worktree",
        "",
        geolocation
    ),
    env_spec!(
        "browser set device",
        "Emulate a device",
        "browser set device --name <device> [--page <id>] [--worktree <selector>] [--json]",
        "name page worktree",
        "",
        device
    ),
    env_spec!(
        "browser set offline",
        "Toggle offline mode",
        "browser set offline [--state <on|off>] [--page <id>] [--worktree <selector>] [--json]",
        "state page worktree",
        "",
        offline
    ),
    env_spec!(
        "browser set headers",
        "Set extra HTTP headers",
        "browser set headers --headers <json> [--page <id>] [--worktree <selector>] [--json]",
        "headers page worktree",
        "",
        headers
    ),
    env_spec!(
        "browser set credentials",
        "Set HTTP auth credentials",
        "browser set credentials --user <user> --pass <pass> [--page <id>] [--worktree <selector>] [--json]",
        "user pass page worktree",
        "",
        credentials
    ),
    env_spec!(
        "browser set media",
        "Set color scheme and reduced motion preferences (omitted ones reset to no preference)",
        "browser set media [--color-scheme <dark|light|no-preference>] [--reduced-motion <reduce|no-preference>] [--page <id>] [--worktree <selector>] [--json]",
        "color-scheme reduced-motion page worktree",
        "",
        media
    ),
    env_spec!(
        "browser dialog accept",
        "Accept a browser dialog",
        "browser dialog accept [--text <text>] [--page <id>] [--worktree <selector>] [--json]",
        "text page worktree",
        "",
        |call| answer_dialog(call, true)
    ),
    env_spec!(
        "browser dialog dismiss",
        "Dismiss a browser dialog",
        "browser dialog dismiss [--page <id>] [--worktree <selector>] [--json]",
        "page worktree",
        "",
        |call| answer_dialog(call, false)
    ),
    env_spec!(
        "browser download",
        "Download a file by clicking a selector",
        "browser download --selector <ref> --path <path> [--force] [--page <id>] [--worktree <selector>] [--json]",
        "selector path force page worktree",
        "force",
        download
    ),
    env_spec!(
        "browser clipboard read",
        "Read clipboard contents",
        "browser clipboard read [--page <id>] [--worktree <selector>] [--json]",
        "page worktree",
        "",
        clipboard_read
    ),
    env_spec!(
        "browser clipboard write",
        "Write text to clipboard",
        "browser clipboard write --text <text> [--page <id>] [--worktree <selector>] [--json]",
        "text page worktree",
        "",
        clipboard_write
    ),
];

fn tell(call: &Call, change: impl FnOnce(&mut Held)) -> Result<(), Failure> {
    capture::tell(call, change).map(drop)
}

fn number(call: &Call, flag: &str) -> Result<Option<f64>, Failure> {
    call.allowing_empty(flag)
        .map(|said| {
            said.parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| Failure::argument(format!("Invalid number for --{flag}")))
        })
        .transpose()
}

fn viewport_command(call: &Call) -> Result<Reply, Failure> {
    if call.has("reset") {
        if ["width", "height", "scale", "mobile"]
            .iter()
            .any(|flag| call.has(flag))
        {
            return Err(Failure::argument(
                "--reset takes no --width, --height, --scale or --mobile",
            ));
        }
        tell(call, |held| held.viewport = None)?;
        return Ok(reply(json!({"reset": true}), "Viewport reset"));
    }
    let size = |flag: &str| {
        call.positive(flag)?
            .and_then(|size| u32::try_from(size).ok())
            .filter(|size| *size <= 10_000)
            .ok_or_else(|| Failure::argument(format!("--{flag} must be from 1 to 10000")))
    };
    let (width, height) = (size("width")?, size("height")?);
    let scale = number(call, "scale")?.unwrap_or(1.);
    if !(scale > 0. && scale <= 10.) {
        return Err(Failure::argument("--scale must be a positive number"));
    }
    let mobile = call.has("mobile");
    tell(call, |held| {
        held.viewport = Some(Viewport {
            width,
            height,
            scale,
            mobile,
        });
    })?;
    let phone = if mobile { " (mobile)" } else { "" };
    Ok(reply(
        json!({"width": width, "height": height, "deviceScaleFactor": scale, "mobile": mobile}),
        format!("Viewport set to {width}×{height}{phone}"),
    ))
}

fn device(call: &Call) -> Result<Reply, Failure> {
    let name = call.required("name")?;
    let wanted = name.to_lowercase().replace(' ', "-");
    let preset = viewport::preset(&wanted).ok_or_else(|| {
        let known: Vec<&str> = PRESETS.iter().map(|preset| preset.id).collect();
        Failure::argument(format!(
            "There is no such device; there are {}",
            known.join(", ")
        ))
    })?;
    tell(call, |held| {
        held.viewport = Some(Viewport {
            width: preset.width,
            height: preset.height,
            scale: f64::from(preset.scale),
            mobile: preset.mobile,
        });
    })?;
    Ok(reply(
        json!({ "device": name }),
        format!("Device emulation set to {name}"),
    ))
}

fn geolocation(call: &Call) -> Result<Reply, Failure> {
    let required = |flag: &str, most: f64| {
        number(call, flag)?
            .filter(|degrees| degrees.abs() <= most)
            .ok_or_else(|| Failure::argument(format!("--{flag} must be from -{most} to {most}")))
    };
    let (latitude, longitude) = (required("latitude", 90.)?, required("longitude", 180.)?);
    let accuracy = number(call, "accuracy")?.unwrap_or(1.);
    if accuracy <= 0. {
        return Err(Failure::argument("--accuracy must be a positive number"));
    }
    tell(call, |held| {
        held.geolocation = Some((latitude, longitude, accuracy));
    })?;
    Ok(reply(
        json!({"latitude": latitude, "longitude": longitude, "accuracy": accuracy}),
        format!("Geolocation set to {latitude}, {longitude}"),
    ))
}

fn offline(call: &Call) -> Result<Reply, Failure> {
    let wanted = match call.optional("state") {
        Some("on") => Some(true),
        Some("off") => Some(false),
        Some(_) => return Err(Failure::argument("--state must be on or off")),
        None => None,
    };
    let mut now = false;
    tell(call, |held| {
        held.offline = wanted.unwrap_or(!held.offline);
        now = held.offline;
    })?;
    let state = if now { "on" } else { "off" };
    Ok(reply(
        json!({ "offline": now }),
        format!("Offline mode {state}"),
    ))
}

/// Keep what the holder of the tab reads in the keyring, where it alone is written.
fn keep(call: &Call, kind: &str, value: &str) -> Result<(), Failure> {
    let tab = browser(call)?.shown();
    SecretTools::default()
        .store_entry("orcxide browser", &secret_of(&tab, kind), value)
        .map_err(failed)
}

/// A number that a change has of its own, for the holder to see that it is another.
fn stamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_micros()).unwrap_or_default()
        })
}

fn headers_of(said: &str) -> Result<Value, Failure> {
    let headers: Value = serde_json::from_str(said)
        .map_err(|_| Failure::argument("--headers must be a JSON object"))?;
    let texts = headers
        .as_object()
        .is_some_and(|headers| headers.values().all(Value::is_string));
    if !texts {
        return Err(Failure::argument(
            "--headers must be a JSON object of texts",
        ));
    }
    Ok(headers)
}

fn headers(call: &Call) -> Result<Reply, Failure> {
    let headers = headers_of(call.required("headers")?)?;
    let none = headers.as_object().is_some_and(serde_json::Map::is_empty);
    if !none {
        keep(call, "headers", &headers.to_string())?;
    }
    let change = (!none).then(stamp);
    tell(call, |held| held.headers = change)?;
    Ok(reply(json!({"set": true}), "Extra HTTP headers set"))
}

fn credentials(call: &Call) -> Result<Reply, Failure> {
    let user = call.required("user")?.to_owned();
    // HTTP basic authentication permits an empty password.
    let password = call
        .allowing_empty("pass")
        .ok_or_else(|| Failure::argument("Missing required --pass"))?;
    keep(call, "password", password)?;
    let change = (user.clone(), stamp());
    tell(call, |held| held.credentials = Some(change))?;
    Ok(reply(
        json!({ "user": user }),
        format!("HTTP auth credentials set for {user}"),
    ))
}

fn media(call: &Call) -> Result<Reply, Failure> {
    let of = |flag: &str, values: [&str; 2]| match call.optional(flag) {
        None | Some("no-preference") => Ok(String::new()),
        Some(said) if values.contains(&said) => Ok(said.to_owned()),
        Some(_) => Err(Failure::argument(format!(
            "--{flag} must be {} or no-preference",
            values.join(", ")
        ))),
    };
    let scheme = of("color-scheme", ["dark", "light"])?;
    let motion = of("reduced-motion", ["reduce", "reduce"])?;
    let none = scheme.is_empty() && motion.is_empty();
    let wanted = (!none).then_some((scheme, motion));
    tell(call, |held| held.media = wanted)?;
    Ok(reply(json!({"set": true}), "Media preferences set"))
}

/// The files of the holder of the tab, found without asking the page anything: an open dialog keeps it from
/// answering.
fn behind_the_dialog(call: &Call) -> Result<Files, Failure> {
    let (profile, _) = places(call)?;
    let session = super::in_workspace(call, Session::connect(&profile).map_err(failed)?)?;
    let tab = call
        .optional("page")
        .map_or_else(|| session.front(), str::to_owned);
    Files::of(&profile, &tab).map_err(failed)
}

fn answer_dialog(call: &Call, accept: bool) -> Result<Reply, Failure> {
    let files = behind_the_dialog(call)?;
    if !files.running().map_err(failed)? || files.heard().dialog.is_none() {
        return Err(Failure::new(
            "browser_no_dialog",
            "No dialog that can be answered is open. The browser lets only one who was there when it opened answer \
             it: run `orcxide browser capture start` before what opens it.",
        ));
    }
    let text = call.allowing_empty("text").map(str::to_owned);
    let answer = (stamp(), accept, text);
    files
        .tell(|held| held.answer = Some(answer), || Ok(()))
        .map_err(failed)?;
    let said = if accept {
        "Dialog accepted"
    } else {
        "Dialog dismissed"
    };
    Ok(reply(json!({ "accepted": accept }), said))
}

fn download(call: &Call) -> Result<Reply, Failure> {
    let element = wanted(call)?;
    let path = Path::new(call.required("path")?);
    if !path.is_absolute() {
        return Err(Failure::argument(format!(
            "--path must be an absolute path: {}",
            path.display()
        )));
    }
    if path.exists() && !call.has("force") {
        return Err(Failure::argument(format!(
            "{} is there and would be written over; pass --force",
            path.display()
        )));
    }
    let directory = path.parent().unwrap_or_else(|| Path::new("/"));
    fs::create_dir_all(directory)
        .map_err(|error| Failure::runtime(format!("{}: {error}", directory.display())))?;
    let mut page = browser(call)?;
    let found = finder(element);
    let (profile, _) = places(call)?;
    // The file comes into a directory of its own first, under a name the browser chooses.
    let staging = directory.join(format!(".orcxide-download-{}", stamp()));
    fs::create_dir(&staging)
        .map_err(|error| Failure::runtime(format!("{}: {error}", staging.display())))?;
    let came = fetched(&mut page, &found, &profile, &staging);
    let kept = came.and_then(|file| {
        fs::rename(&file, path)
            .map_err(|error| Failure::runtime(format!("{}: {error}", path.display())))
    });
    // What is left of a download that failed is of no use.
    let _ = fs::remove_dir_all(&staging);
    kept?;
    Ok(reply(
        json!({"path": path.display().to_string()}),
        format!("Downloaded to {}", path.display()),
    ))
}

/// Press what `found` finds, and wait for the file it gives into `staging`.
fn fetched(
    page: &mut Session,
    found: &str,
    profile: &Path,
    staging: &Path,
) -> Result<PathBuf, Failure> {
    let mut downloads = Session::connect(profile).map_err(failed)?;
    downloads
        .call(
            "Browser.setDownloadBehavior",
            &json!({"behavior": "allowAndName", "downloadPath": staging, "eventsEnabled": true}),
        )
        .map_err(failed)?;
    on(page, found, "element.click();")?;
    let until = Instant::now() + DOWNLOAD;
    let came = downloads.download(until).map_err(failed);
    let reset = downloads.call(
        "Browser.setDownloadBehavior",
        &json!({"behavior": "default"}),
    );
    let file = staging.join(came?);
    reset.map_err(failed)?;
    Ok(file)
}

fn clipboard(call: &Call, script: &str) -> Result<Value, Failure> {
    let mut page = browser(call)?;
    let granted = json!({ "permissions": ["clipboardReadWrite", "clipboardSanitizedWrite"] });
    page.of_browser("Browser.grantPermissions", &granted)
        .map_err(failed)?;
    // The clipboard is that of the page that has the focus.
    page.call(
        "Emulation.setFocusEmulationEnabled",
        &json!({ "enabled": true }),
    )
    .map_err(failed)?;
    let answer = page
        .call(
            "Runtime.evaluate",
            &json!({ "expression": script, "returnByValue": true, "awaitPromise": true, "userGesture": true }),
        )
        .map_err(failed)?;
    if let Some(thrown) = answer["exceptionDetails"]["exception"]["description"].as_str() {
        return Err(failed(thrown.to_owned()));
    }
    Ok(answer["result"]["value"].clone())
}

fn clipboard_read(call: &Call) -> Result<Reply, Failure> {
    let read = clipboard(call, "navigator.clipboard.readText()")?;
    let text = read.as_str().unwrap_or_default().to_owned();
    Ok(reply(json!({ "text": text }), text))
}

fn clipboard_write(call: &Call) -> Result<Reply, Failure> {
    let text = call.required("text")?;
    clipboard(
        call,
        &format!("navigator.clipboard.writeText({})", json!(text)),
    )?;
    Ok(reply(json!({"written": true}), "Clipboard updated"))
}
