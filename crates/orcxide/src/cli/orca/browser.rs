//! `orcxide browser ...`: the commands of Orca, on the Chromium of orcxide.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/browser-basic.ts`,
//! `src/cli/browser/browser-format.ts` and the texts of `src/cli/browser/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod advanced;
pub mod capture;
pub mod cookie_import;
pub mod environment;
mod snapshot;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::io::IsTerminal as _;

use super::{Call, Failure, Reply, SPEC, Spec, confirmed, worktree};
use crate::browser::address::address;
use crate::browser::kagi;
use crate::browser::memory;
use crate::browser::owner;
use crate::browser::tabs;
use crate::browser::view;
use crate::browser::{
    ANNOTATE, Key, SNAPSHOT, Session, UNANNOTATE, profile_directory, profile_roots, session,
};
use crate::config::{BrowserConfig, Config};
use crate::groups::Side;
use crate::requests::Asked;

macro_rules! element_command {
    ($path:literal, $summary:literal, $usage:expr, $run:expr) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: "element selector page worktree",
            run: $run,
            ..SPEC
        }
    };
}

pub(super) mod extension;
pub(super) mod profile;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "browser snapshot",
        summary: "Capture an accessibility snapshot of the active browser tab",
        usage: "browser snapshot [--interactive] [--compact] [--depth <n>] [--selector <css>] [--urls] [--delta | --full] [--page <id>] [--worktree <selector>] [--json]",
        flags: "interactive compact depth selector urls delta full page worktree",
        switches: "interactive compact urls delta full",
        notes: &[
            "What can be pressed or filled is numbered; [3] is --element @e3.",
            "Each page keeps one --delta baseline: a navigation, a large change or different flags return the whole listing again and replace it. --compact changes nothing: nothing empty is listed.",
        ],
        run: snapshot::snapshot,
        ..SPEC
    },
    Spec {
        path: "browser screenshot",
        summary: "Save a viewport screenshot of the active browser tab and print its path",
        usage: "browser screenshot [--format <png|jpeg>] [--if-changed] [--annotate] [--page <id>] [--worktree <selector>] [--json]",
        flags: "format if-changed annotate page worktree",
        switches: "if-changed annotate",
        notes: &[
            "--annotate labels interactive elements; label [N] is ref @eN.",
            "--if-changed saves nothing when the page looks the same as last time.",
        ],
        run: |call| picture(call, false),
        ..SPEC
    },
    Spec {
        path: "browser full-screenshot",
        summary: "Save a full-page screenshot (beyond viewport) and print its path",
        usage: "browser full-screenshot [--format <png|jpeg>] [--page <id>] [--worktree <selector>] [--json]",
        flags: "format page worktree",
        run: |call| picture(call, true),
        ..SPEC
    },
    Spec {
        path: "browser pdf",
        summary: "Save the active browser tab as a PDF and print its path",
        usage: "browser pdf [--page <id>] [--worktree <selector>] [--json]",
        flags: "page worktree",
        run: pdf,
        ..SPEC
    },
    element_command!(
        "browser click",
        "Click a browser element by ref or CSS/XPath selector",
        "browser click (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        click
    ),
    element_command!(
        "browser check",
        "Check a checkbox/radio by ref or CSS/XPath selector",
        "browser check (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        |call| check(call, true)
    ),
    element_command!(
        "browser uncheck",
        "Uncheck a checkbox/radio by ref or CSS/XPath selector",
        "browser uncheck (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        |call| check(call, false)
    ),
    element_command!(
        "browser focus",
        "Focus a browser element by ref or CSS/XPath selector",
        "browser focus (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        |call| simple(call, "e.focus()", "focused", "Focused")
    ),
    Spec {
        path: "browser clear",
        summary: "Clear an input element by ref or CSS/XPath selector",
        usage: "browser clear (--element <ref|selector> | --selector <css|xpath>) [--force] [--page <id>] [--worktree <selector>] [--json]",
        flags: "element selector page force worktree",
        switches: "force",
        notes: &["A field that holds something is cleared only with --force."],
        run: clear,
        ..SPEC
    },
    element_command!(
        "browser select-all",
        "Select all text in an input by ref or CSS/XPath selector",
        "browser select-all (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        |call| simple(call, "e.focus(); e.select()", "selected", "Selected all in")
    ),
    element_command!(
        "browser hover",
        "Hover over a browser element by ref or CSS/XPath selector",
        "browser hover (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        hover
    ),
    Spec {
        path: "browser fill",
        summary: "Clear and fill a browser input by ref or CSS/XPath selector",
        usage: "browser fill (--element <ref|selector> | --selector <css|xpath>) (--value <text> | --value-stdin) [--force] [--page <id>] [--worktree <selector>] [--json]",
        flags: "element selector value value-stdin page force worktree",
        switches: "value-stdin force",
        notes: &[
            "--value-stdin drops one trailing newline and rejects empty input.",
            "Text that the field already holds is replaced only with --force.",
        ],
        run: fill,
        ..SPEC
    },
    Spec {
        path: "browser select",
        summary: "Select a dropdown option by ref or CSS/XPath selector",
        usage: "browser select (--element <ref|selector> | --selector <css|xpath>) --value <value> [--page <id>] [--worktree <selector>] [--json]",
        flags: "element selector value page worktree",
        run: select,
        ..SPEC
    },
    Spec {
        path: "browser type",
        summary: "Type text at the current browser focus",
        usage: "browser type --input <text> [--page <id>] [--worktree <selector>] [--json]",
        flags: "input page worktree",
        run: type_text,
        ..SPEC
    },
    Spec {
        path: "browser keypress",
        summary: "Press a key (Enter, Tab, Escape, ArrowDown, etc.)",
        usage: "browser keypress --key <name> [--page <id>] [--worktree <selector>] [--json]",
        flags: "key page worktree",
        run: keypress,
        ..SPEC
    },
    Spec {
        path: "browser scroll",
        summary: "Scroll the browser viewport",
        usage: "browser scroll --direction <up|down> [--amount <pixels>] [--page <id>] [--worktree <selector>] [--json]",
        flags: "direction amount page worktree",
        run: scroll,
        ..SPEC
    },
    Spec {
        path: "browser drag",
        summary: "Drag from one element to another",
        usage: "browser drag --from <ref|selector> --to <ref|selector> [--page <id>] [--worktree <selector>] [--json]",
        flags: "from to page worktree",
        run: drag,
        ..SPEC
    },
    Spec {
        path: "browser upload",
        summary: "Upload files to a file input",
        usage: "browser upload (--element <ref|selector> | --selector <css|xpath>) --files <path,...> [--page <id>] [--worktree <selector>] [--json]",
        flags: "element selector files page worktree",
        run: upload,
        ..SPEC
    },
    Spec {
        path: "browser goto",
        summary: "Navigate the active browser tab to a URL",
        usage: "browser goto --url <url> [--force] [--page <id>] [--worktree <selector>] [--json]",
        flags: "url page force worktree",
        switches: "force",
        notes: &["A page with text typed into its fields is left only with --force."],
        run: goto,
        ..SPEC
    },
    Spec {
        path: "browser back",
        summary: "Navigate back in browser history",
        usage: "browser back [--force] [--page <id>] [--worktree <selector>] [--json]",
        flags: "page force worktree",
        switches: "force",
        notes: &["A page with text typed into its fields is left only with --force."],
        run: back,
        ..SPEC
    },
    Spec {
        path: "browser reload",
        summary: "Reload the active browser tab",
        usage: "browser reload [--force] [--page <id>] [--worktree <selector>] [--json]",
        flags: "page force worktree",
        switches: "force",
        notes: &["A page with text typed into its fields is left only with --force."],
        run: reload,
        ..SPEC
    },
    Spec {
        path: "browser eval",
        summary: "Evaluate JavaScript in the browser page context",
        usage: "browser eval --expression <js> [--page <id>] [--worktree <selector>] [--json]",
        flags: "expression page worktree",
        run: eval,
        ..SPEC
    },
    Spec {
        path: "browser wait",
        summary: "Wait for element, text, URL, load state, JS condition, or timeout",
        usage: "browser wait [--selector <sel>] [--timeout <ms>] [--text <text>] [--url <pattern>] [--load <state>] [--fn <js>] [--state <hidden|visible>] [--page <id>] [--worktree <selector>] [--json]",
        flags: "selector timeout text url load fn state page worktree",
        run: wait,
        ..SPEC
    },
    Spec {
        path: "browser tab list",
        flags: "worktree show-profile",
        switches: "show-profile",
        summary: "List open browser tabs",
        usage: "browser tab list [--worktree <selector>] [--show-profile] [--json]",
        run: tab_list,
        ..SPEC
    },
    Spec {
        path: "browser tab show",
        summary: "Show one browser tab by page id",
        usage: "browser tab show --page <id> [--worktree <selector>] [--json]",
        flags: "page worktree",
        run: |call| {
            call.required("page")?;
            tab_show(call)
        },
        ..SPEC
    },
    Spec {
        path: "browser tab annotations",
        summary: "Show the notes the user left on a browser tab and hasn't sent yet",
        usage: "browser tab annotations [--page <id>] [--worktree <selector>] [--json]",
        flags: "page worktree",
        run: tab_annotations,
        ..SPEC
    },
    Spec {
        path: "browser tab current",
        summary: "Show the current browser tab",
        usage: "browser tab current [--worktree <selector>] [--json]",
        flags: "worktree",
        run: tab_show,
        ..SPEC
    },
    Spec {
        path: "browser tab switch",
        summary: "Switch the active browser tab",
        usage: "browser tab switch (--index <n> | --page <id>) [--focus] [--worktree <selector>] [--json]",
        flags: "index page focus worktree",
        switches: "focus",
        run: tab_switch,
        ..SPEC
    },
    Spec {
        path: "browser tab create",
        summary: "Create a new browser tab in the current worktree",
        usage: "browser tab create [--url <url>] [--worktree <selector>] [--profile <id>] [--split <right|left|down|up>] [--focus] [--headless] [--json]",
        flags: "url worktree split focus profile headless",
        switches: "focus headless",
        notes: &[
            "The tab opens behind the visible one; --focus shows it in its worktree without switching worktrees. --split puts the browser in a pane beside the terminal that ran the command; without an open window the tab opens plain.",
        ],
        run: tab_create,
        ..SPEC
    },
    Spec {
        path: "browser tab close",
        summary: "Close a browser tab",
        usage: "browser tab close [--index <n>] [--page <id>] --force [--worktree <selector>] [--json]",
        flags: "index page force worktree",
        switches: "force",
        notes: &[
            "The page, its history and what was typed in it are lost, so it is refused without --force.",
        ],
        run: tab_close,
        ..SPEC
    },
];

fn failed(error: String) -> Failure {
    Failure::new("browser_error", error)
}

/// Refused where "Agent browser use" is off, in Orca's words.
fn agents_may_drive(config: &BrowserConfig) -> Result<(), String> {
    if config.agent_use.unwrap_or(true) {
        Ok(())
    } else {
        Err("Agent Browser Use is turned off in Settings > Browser.".to_owned())
    }
}

/// The profile of the browser that a command given in `here` speaks to: that of the tab `page`, when one is named, or
/// else that of the tab its workspace showed last. With the browser program of the settings.
pub fn places_of(
    here: Option<&str>,
    page: Option<&str>,
) -> Result<(PathBuf, Option<String>), String> {
    let config = Config::load()?.browser;
    agents_may_drive(&config)?;
    let program = config.program.as_deref();
    let root = profile_roots(program)?.0;
    // Each profile has a browser of its own, and the tabs of a workspace may be of several.
    let front = here
        .and_then(|workspace| tabs::front_profile(&root, workspace))
        .filter(|profile| root.join(profile).is_dir());
    let name = front.as_deref().or(config.profile.as_deref());
    let mut profile = profile_directory(name, program)?;
    if let Some(page) = page
        && !has_page(&profile, page)
        && let Some(other) = others(&profile)
            .into_iter()
            .find(|other| has_page(other, page))
    {
        profile = other;
    }
    owner::held_by_command_line(&profile)?;
    crate::browser::mark_driven(&profile);
    Ok((profile, config.program))
}

/// Whether the tab `page` is one of the workspace that `here` is in.
pub fn own_tab(here: &Path, page: &str) -> Result<bool, String> {
    let workspace = workspace_key(here)?;
    let (profile, _) = places_of(Some(&workspace), Some(page))?;
    let Ok(mut session) = Session::connect(&profile) else {
        return Ok(false);
    };
    session.in_workspace(workspace);
    Ok(session.own_pages()?.iter().any(|tab| tab.id == page))
}

fn has_page(profile: &Path, page: &str) -> bool {
    let pages = Session::connect(profile).and_then(|session| {
        let mut session = session;
        session.pages()
    });
    pages.is_ok_and(|pages| pages.iter().any(|tab| tab.id == page))
}

/// The other profiles beside `profile` whose browser runs. Those of SSH hosts, which are further down, are the
/// window's.
fn others(profile: &Path) -> Vec<PathBuf> {
    let Some(root) = profile.parent() else {
        return Vec::new();
    };
    let mut found = memory::running(root);
    found.retain(|other| other != profile && other.parent() == Some(root));
    found
}

fn places(call: &Call) -> Result<(PathBuf, Option<String>), Failure> {
    places_of(workspace(call)?.as_deref(), call.optional("page")).map_err(failed)
}

/// The workspace whose tabs are spoken to: that of `--worktree`, or else the one the command is given in. None for
/// `--worktree all`.
fn workspace(call: &Call) -> Result<Option<String>, Failure> {
    let directory = match call.optional("worktree") {
        Some("all") => return Ok(None),
        Some(selector) => Some(worktree::path_of_user(call.here, selector)?),
        None => return workspace_key(call.here).map(Some).map_err(failed),
    };
    Ok(Some(tabs::key(directory.as_deref())))
}

/// What the tabs of the workspace that `here` is in are kept as.
pub fn workspace_key(here: &Path) -> Result<String, String> {
    let here = here.canonicalize().map_err(|error| error.to_string())?;
    let projects = crate::cli::repositories()?.list();
    let worktrees = projects.iter().flat_map(|project| &project.worktrees);
    let found = worktrees
        .filter(|worktree| here.starts_with(&worktree.path))
        .max_by_key(|worktree| worktree.path.as_os_str().len());
    Ok(tabs::key(found.map(|worktree| worktree.path.as_path())))
}

/// `session` speaking of the tabs of the workspace of the command.
fn in_workspace(call: &Call, mut session: Session) -> Result<Session, Failure> {
    session.for_agent();
    if let Some(workspace) = workspace(call)? {
        session.in_workspace(workspace);
    }
    Ok(session)
}

/// The running browser, on the tab of `--page` or else the one that is shown.
fn browser(call: &Call) -> Result<Session, Failure> {
    let (profile, _) = places(call)?;
    let session = Session::connect(&profile).map_err(|error| {
        failed(error).next("Run `orcxide browser goto --url <url>` to start the browser.")
    })?;
    let mut session = in_workspace(call, session)?;
    match call.optional("page") {
        Some(page) => session.show(page),
        None => session.attach(),
    }
    .map_err(failed)?;
    view::apply(&mut session, &profile).map_err(failed)?;
    Ok(session)
}

fn reply(result: Value, text: impl Into<String>) -> Reply {
    Reply {
        result,
        text: text.into(),
    }
}

/// What `--element` or `--selector` names.
fn wanted<'a>(call: &'a Call) -> Result<&'a str, Failure> {
    call.optional("element")
        .or_else(|| call.optional("selector"))
        .ok_or_else(|| Failure::argument("Missing required --element or --selector"))
}

/// The script that finds the element: a ref of the snapshot (`@e3`), an `XPath` or a CSS selector.
fn finder(target: &str) -> String {
    let reference = target
        .strip_prefix("@e")
        .or_else(|| target.strip_prefix('e'))
        .unwrap_or(target)
        .trim_matches(['@', '[', ']']);
    if let Ok(number) = reference.parse::<u32>() {
        return format!("document.querySelector('[data-orcxide-ref=\"{number}\"]')");
    }
    let quoted = json!(target);
    if target.starts_with('/') || target.starts_with("(/") {
        format!("document.evaluate({quoted}, document, null, 9, null).singleNodeValue")
    } else {
        format!("document.querySelector({quoted})")
    }
}

/// Run `body`, which returns a value that is not null, on the element `target`.
fn on(session: &mut Session, target: &str, body: &str) -> Result<Value, Failure> {
    let script = format!(
        "(() => {{ const e = {}; if (!e) return null; e.scrollIntoView({{block: 'center'}}); {body} }})()",
        finder(target)
    );
    let value = session.evaluate(&script).map_err(failed)?;
    if value.is_null() {
        return Err(
            Failure::new("element_not_found", format!("No element matches {target}."))
                .next("Run `orcxide browser snapshot` again."),
        );
    }
    Ok(value)
}

/// The middle of an element, in the viewport.
fn middle(session: &mut Session, target: &str) -> Result<(f64, f64), Failure> {
    let at = on(
        session,
        target,
        "const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2];",
    )?;
    Ok((
        at[0].as_f64().unwrap_or_default(),
        at[1].as_f64().unwrap_or_default(),
    ))
}

fn mouse(
    session: &mut Session,
    kind: &str,
    (x, y): (f64, f64),
    buttons: u8,
) -> Result<(), Failure> {
    let button = if kind == "mouseMoved" && buttons == 0 {
        "none"
    } else {
        "left"
    };
    // A release leaves the note of the press, which the window may not have read yet.
    if kind == "mousePressed" || (kind == "mouseMoved" && buttons == 0) {
        session.point_at((x, y), kind == "mousePressed");
    }
    session
        .call(
            "Input.dispatchMouseEvent",
            &json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons,
                "clickCount": 1}),
        )
        .map(drop)
        .map_err(failed)
}

fn click(call: &Call) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let mut session = browser(call)?;
    let at = middle(&mut session, target)?;
    mouse(&mut session, "mouseMoved", at, 0)?;
    mouse(&mut session, "mousePressed", at, 1)?;
    mouse(&mut session, "mouseReleased", at, 0)?;
    session.settle().map_err(failed)?;
    Ok(reply(
        json!({ "clicked": target }),
        format!("Clicked {target}"),
    ))
}

fn hover(call: &Call) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let mut session = browser(call)?;
    let at = middle(&mut session, target)?;
    mouse(&mut session, "mouseMoved", at, 0)?;
    Ok(reply(
        json!({ "hovered": target }),
        format!("Hovered {target}"),
    ))
}

fn drag(call: &Call) -> Result<Reply, Failure> {
    let (from, to) = (call.required("from")?, call.required("to")?);
    let mut session = browser(call)?;
    let start = middle(&mut session, from)?;
    let end = middle(&mut session, to)?;
    mouse(&mut session, "mouseMoved", start, 0)?;
    mouse(&mut session, "mousePressed", start, 1)?;
    mouse(&mut session, "mouseMoved", end, 1)?;
    mouse(&mut session, "mouseReleased", end, 0)?;
    session.settle().map_err(failed)?;
    Ok(reply(
        json!({"dragged": {"from": from, "to": to}}),
        format!("Dragged {from} → {to}"),
    ))
}

fn simple(call: &Call, script: &str, key: &str, said: &str) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let mut session = browser(call)?;
    on(&mut session, target, &format!("{script}; return true;"))?;
    Ok(reply(json!({ key: target }), format!("{said} {target}")))
}

fn check(call: &Call, checked: bool) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let mut session = browser(call)?;
    let script = format!("if (e.checked !== {checked}) e.click(); return e.checked === true;");
    let now = on(&mut session, target, &script)?;
    session.settle().map_err(failed)?;
    let said = if now == true { "Checked" } else { "Unchecked" };
    Ok(reply(json!({ "checked": now }), format!("{said} {target}")))
}

/// Refuse to type `new` over what the field numbered `number` holds, unless `--force` is given.
pub fn keep_numbered(
    call: &Call,
    session: &mut Session,
    number: u32,
    new: &str,
) -> Result<(), Failure> {
    let target = format!("@e{number}");
    let held = on(session, &target, HELD)?;
    keep_field(call, &target, &held, new)
}

/// Refuse to close the browser, unless `--force` is given: every tab goes with it.
pub fn keep_browser(call: &Call, session: &mut Session) -> Result<(), Failure> {
    let lost: Vec<String> = session
        .pages()
        .map_err(failed)?
        .iter()
        .map(|tab| format!("\"{}\" at {}", tab.title, tab.url))
        .collect();
    confirmed(
        call,
        &format!(
            "every tab, with its history and what was typed in it: {}",
            lost.join(", ")
        ),
    )
}

/// What a field holds, and whether it is a password.
const HELD: &str = "return ['value' in e ? String(e.value) : '', e.type === 'password'];";

/// Refuse to put `new` over what a field holds, unless `--force` is given. A password is not told.
fn keep_field(call: &Call, target: &str, held: &Value, new: &str) -> Result<(), Failure> {
    let old = held[0].as_str().unwrap_or_default();
    if old.is_empty() || old == new {
        return Ok(());
    }
    let lost = if held[1] == true {
        format!(
            "the password of {} characters in {target}",
            old.chars().count()
        )
    } else {
        format!("the text \"{old}\" in {target}")
    };
    confirmed(call, &lost)
}

/// The names of the fields where something was typed that loading another page would lose.
const TYPED: &str = "[...document.querySelectorAll('input, textarea')]\
    .filter(e => !['hidden', 'checkbox', 'radio', 'submit', 'button', 'file'].includes(e.type) \
        && e.value !== e.defaultValue)\
    .map(e => e.name || e.id || e.type)";

fn keep_typed(call: &Call, typed: &Value) -> Result<(), Failure> {
    let names: Vec<&str> = typed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    let lost = format!("what was typed on this page into {}", names.join(", "));
    confirmed(call, &lost)
}

pub fn leaving(call: &Call, session: &mut Session) -> Result<(), Failure> {
    keep_typed(call, &session.evaluate(TYPED).map_err(failed)?)
}

fn clear(call: &Call) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let held = on(&mut browser(call)?, target, HELD)?;
    keep_field(call, target, &held, "")?;
    simple(
        call,
        "e.value = ''; e.dispatchEvent(new Event('input', {bubbles: true})); \
         e.dispatchEvent(new Event('change', {bubbles: true}))",
        "cleared",
        "Cleared",
    )
}

fn fill(call: &Call) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let value = &filled_with(call, std::io::stdin().is_terminal(), std::io::stdin())?;
    let mut session = browser(call)?;
    let held = on(&mut session, target, HELD)?;
    keep_field(call, target, &held, value)?;
    on(
        &mut session,
        target,
        "e.focus(); if (e.select) e.select(); if ('value' in e) e.value = ''; return true;",
    )?;
    session.insert(value).map_err(failed)?;
    on(
        &mut session,
        target,
        "e.dispatchEvent(new Event('change', {bubbles: true})); return true;",
    )?;
    Ok(reply(
        json!({ "filled": target }),
        format!("Filled {target}"),
    ))
}

/// The text of `--value`, or of the standard input with `--value-stdin`, which keeps a secret out of the arguments.
fn filled_with(call: &Call, terminal: bool, input: impl std::io::Read) -> Result<String, Failure> {
    if !call.has("value-stdin") {
        return call
            .allowing_empty("value")
            .map(str::to_owned)
            .ok_or_else(|| Failure::argument("Missing required --value"));
    }
    if call.has("value") {
        return Err(Failure::argument(
            "Use either --value or --value-stdin, not both",
        ));
    }
    if terminal {
        return Err(Failure::argument(
            "stdin payload requested but stdin is a TTY",
        ));
    }
    let mut said =
        std::io::read_to_string(input).map_err(|error| Failure::argument(error.to_string()))?;
    // Secret readers (`pass`, `op read`, `echo`) end with a newline that breaks number and date inputs.
    if said.ends_with('\n') {
        said.pop();
        if said.ends_with('\r') {
            said.pop();
        }
    }
    // An empty pipe usually means that the reader of the secret failed: the field is not cleared for it.
    if said.is_empty() {
        return Err(Failure::argument("Missing value from stdin"));
    }
    Ok(said)
}

fn select(call: &Call) -> Result<Reply, Failure> {
    let (target, value) = (wanted(call)?, call.required("value")?);
    let mut session = browser(call)?;
    let script = format!(
        "const v = {}; if (![...(e.options || [])].some(o => o.value === v)) return false; e.value = v; \
         e.dispatchEvent(new Event('input', {{bubbles: true}})); \
         e.dispatchEvent(new Event('change', {{bubbles: true}})); return true;",
        json!(value)
    );
    if on(&mut session, target, &script)? != true {
        return Err(failed(format!("There is no option {value} in {target}.")));
    }
    Ok(reply(
        json!({ "selected": value }),
        format!("Selected {value}"),
    ))
}

fn upload(call: &Call) -> Result<Reply, Failure> {
    let (target, files) = (wanted(call)?, call.required("files")?);
    let files = files
        .split(',')
        .map(|file| {
            call.here
                .join(file)
                .canonicalize()
                .map_err(|error| Failure::argument(format!("{file}: {error}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut session = browser(call)?;
    let found = session
        .call("Runtime.evaluate", &json!({ "expression": finder(target) }))
        .map_err(failed)?;
    let object = found["result"]["objectId"].as_str().ok_or_else(|| {
        Failure::new("element_not_found", format!("No element matches {target}."))
    })?;
    session
        .call(
            "DOM.setFileInputFiles",
            &json!({"files": files, "objectId": object}),
        )
        .map_err(failed)?;
    Ok(reply(
        json!({ "uploaded": files.len() }),
        format!("Uploaded {} file(s) to {target}", files.len()),
    ))
}

fn type_text(call: &Call) -> Result<Reply, Failure> {
    let input = call.required("input")?;
    browser(call)?.insert(input).map_err(failed)?;
    Ok(reply(json!({ "typed": true }), "Typed input"))
}

/// A key by its name, after any of `Control+`, `Alt+`, `Meta+` and `Shift+`.
fn named_key(name: &str) -> Result<Key, Failure> {
    let mut parts: Vec<&str> = name.split('+').collect();
    let last = parts.pop().filter(|last| !last.is_empty()).unwrap_or("+");
    let mut modifiers = 0;
    for part in parts.iter().filter(|part| !part.is_empty()) {
        modifiers |= match part.to_ascii_lowercase().as_str() {
            "alt" => 1,
            "control" | "ctrl" => 2,
            "meta" => 4,
            "shift" => 8,
            _ => return Err(Failure::argument(format!("Unknown modifier: {part}"))),
        };
    }
    let special = [
        ("Enter", 13, Some("\r")),
        ("Tab", 9, Some("\t")),
        ("Escape", 27, None),
        ("Backspace", 8, None),
        ("Delete", 46, None),
        ("ArrowLeft", 37, None),
        ("ArrowUp", 38, None),
        ("ArrowRight", 39, None),
        ("ArrowDown", 40, None),
        ("Home", 36, None),
        ("End", 35, None),
        ("PageUp", 33, None),
        ("PageDown", 34, None),
        ("Space", 32, Some(" ")),
    ];
    let (name, code, text) = if let Some(&(name, code, text)) =
        special.iter().find(|key| key.0.eq_ignore_ascii_case(last))
    {
        let name = if name == "Space" { " " } else { name };
        (name.to_owned(), code, text.map(str::to_owned))
    } else {
        let mut characters = last.chars();
        let (Some(character), None) = (characters.next(), characters.next()) else {
            return Err(Failure::argument(format!("Unknown key: {last}")));
        };
        let code = if character.is_ascii_alphanumeric() {
            u32::from(character.to_ascii_uppercase())
        } else {
            0
        };
        (last.to_owned(), code, Some(last.to_owned()))
    };
    // A chord types nothing.
    let text = text.filter(|_| modifiers == 0 || modifiers == 8);
    Ok(Key {
        name,
        code,
        text,
        modifiers,
    })
}

fn keypress(call: &Call) -> Result<Reply, Failure> {
    let name = call.required("key")?;
    let key = named_key(name)?;
    let mut session = browser(call)?;
    session.key(&key).map_err(failed)?;
    session.settle().map_err(failed)?;
    Ok(reply(json!({ "pressed": name }), format!("Pressed {name}")))
}

fn scroll(call: &Call) -> Result<Reply, Failure> {
    let direction = call.required("direction")?;
    let sign = match direction {
        "up" => "-",
        "down" => "",
        _ => return Err(Failure::argument("--direction must be up or down")),
    };
    let amount = call.positive("amount")?.map_or_else(
        || "innerHeight * 0.8".to_owned(),
        |amount| amount.to_string(),
    );
    browser(call)?
        .evaluate(&format!("scrollBy(0, {sign}({amount}))"))
        .map_err(failed)?;
    Ok(reply(
        json!({ "scrolled": direction }),
        format!("Scrolled {direction}"),
    ))
}

/// The title and the address of the page.
fn title_and_url(session: &mut Session) -> Result<(String, String), Failure> {
    let said = session
        .evaluate("[document.title, location.href]")
        .map_err(failed)?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let url = kagi::redacted(&text(&said[1])).into_owned();
    Ok((text(&said[0]), url))
}

fn arrived(session: &mut Session, said: &str) -> Result<Reply, Failure> {
    let (title, url) = title_and_url(session)?;
    Ok(reply(
        json!({"url": url, "title": title}),
        format!("{said} {url} — {title}"),
    ))
}

fn goto(call: &Call) -> Result<Reply, Failure> {
    let url = call.required("url")?;
    let (profile, program) = places(call)?;
    let session = session(&profile, program.as_deref()).map_err(failed)?;
    let mut session = in_workspace(call, session)?;
    session.attach().map_err(failed)?;
    if let Some(page) = call.optional("page") {
        session.show(page).map_err(failed)?;
    }
    leaving(call, &mut session)?;
    session.navigate(&address(url)).map_err(failed)?;
    arrived(&mut session, "Navigated to")
}

fn back(call: &Call) -> Result<Reply, Failure> {
    let mut session = browser(call)?;
    leaving(call, &mut session)?;
    session.go(-1).map_err(failed)?;
    arrived(&mut session, "Back to")
}

fn reload(call: &Call) -> Result<Reply, Failure> {
    let mut session = browser(call)?;
    leaving(call, &mut session)?;
    session.call("Page.reload", &json!({})).map_err(failed)?;
    session.settle().map_err(failed)?;
    arrived(&mut session, "Reloaded")
}

fn eval(call: &Call) -> Result<Reply, Failure> {
    let expression = call.required("expression")?;
    let value = browser(call)?.evaluate(expression).map_err(failed)?;
    let text = value
        .as_str()
        .map_or_else(|| format!("{value:#}"), str::to_owned);
    Ok(reply(json!({ "result": value }), text))
}

/// What `wait` asks the page, as scripts that are true once it may go on.
fn conditions(call: &Call) -> Result<Vec<String>, Failure> {
    let mut all = Vec::new();
    let hidden = match call.optional("state") {
        None | Some("visible") => false,
        Some("hidden") => true,
        Some(_) => return Err(Failure::argument("--state must be hidden or visible")),
    };
    if let Some(selector) = call.optional("selector") {
        let shown = format!(
            "(() => {{ const e = {}; return !!e && e.getClientRects().length > 0; }})()",
            finder(selector)
        );
        all.push(if hidden { format!("!{shown}") } else { shown });
    }
    if let Some(text) = call.optional("text") {
        all.push(format!("document.body.innerText.includes({})", json!(text)));
    }
    if let Some(url) = call.optional("url") {
        all.push(format!(
            "location.href.includes({})",
            json!(url.trim_matches('*'))
        ));
    }
    match call.optional("load") {
        None => {}
        Some("load" | "networkidle") => all.push("document.readyState === 'complete'".to_owned()),
        Some("domcontentloaded") => all.push("document.readyState !== 'loading'".to_owned()),
        Some(_) => {
            return Err(Failure::argument(
                "--load must be load, domcontentloaded or networkidle",
            ));
        }
    }
    if let Some(script) = call.optional("fn") {
        all.push(format!("!!({script})"));
    }
    Ok(all)
}

fn wait(call: &Call) -> Result<Reply, Failure> {
    let conditions = conditions(call)?;
    let timeout = call.positive("timeout")?;
    let limit = Duration::from_millis(timeout.unwrap_or(30_000));
    if conditions.is_empty() {
        if timeout.is_none() {
            return Err(Failure::argument("Pass what to wait for, or --timeout."));
        }
        thread::sleep(limit);
        return Ok(reply(json!({ "waited": true }), "Waited"));
    }
    let mut session = browser(call)?;
    let script = conditions.join(" && ");
    let deadline = Instant::now() + limit;
    loop {
        match session.evaluate(&script) {
            Ok(value) if value == true => return Ok(reply(json!({ "waited": true }), "Waited")),
            // While one document gives way to another there is none to ask.
            Err(error) if !error.starts_with("Runtime.evaluate:") => return Err(failed(error)),
            _ => {}
        }
        if Instant::now() > deadline {
            return Err(Failure::new("timeout", "Timed out waiting for the page."));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Where what is captured is kept, which only the user can read.
fn screenshots() -> Result<PathBuf, Failure> {
    std::env::var_os("ORCXIDE_BROWSER_SCREENSHOT_TMPDIR")
        .map(PathBuf::from)
        .or_else(|| orcxide_protocol::runtime_directory().map(|at| at.path().join("screenshots")))
        .ok_or_else(|| failed("there is no directory for the file".to_owned()))
}

/// Keep what was captured where only the user can read it, and say where.
fn saved(data: &Value, extension: &str) -> Result<PathBuf, Failure> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_str().unwrap_or_default())
        .map_err(|error| failed(error.to_string()))?;
    let directory = screenshots()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let file = directory.join(format!("{stamp}.{extension}"));
    fs::create_dir_all(&directory)
        .and_then(|()| fs::write(&file, bytes))
        .map_err(|error| Failure::runtime(format!("{}: {error}", file.display())))?;
    Ok(file)
}

fn picture(call: &Call, whole: bool) -> Result<Reply, Failure> {
    let format = call.optional("format").unwrap_or("png");
    let extension = match format {
        "png" => "png",
        "jpeg" => "jpg",
        _ => return Err(Failure::argument("--format must be png or jpeg")),
    };
    let mut session = browser(call)?;
    let annotations = if call.has("annotate") {
        session.evaluate(SNAPSHOT).map_err(failed)?;
        let found = session
            .evaluate(&format!("{ANNOTATE}({whole})"))
            .map_err(failed)?;
        Some(found)
    } else {
        None
    };
    let taken = session.call(
        "Page.captureScreenshot",
        &json!({"format": format, "captureBeyondViewport": whole}),
    );
    // What was drawn on the page goes again, however the capture went.
    if annotations.is_some() {
        session.evaluate(UNANNOTATE).map_err(failed)?;
    }
    let taken = taken.map_err(failed)?;
    let if_changed = call.has("if-changed");
    if if_changed {
        let page = session.shown();
        let shot = taken["data"].as_str().unwrap_or_default();
        if !changed(&screenshots()?, &format!("{page} {whole} {format}"), shot)? {
            return Ok(reply(
                json!({"format": format, "changed": false}),
                "Screenshot unchanged since the last --if-changed capture; nothing saved",
            ));
        }
    }
    let file = saved(&taken["data"], extension)?;
    let mut said = format!("Screenshot saved to {} ({format})", file.display());
    let mut result = json!({"path": file, "format": format});
    if if_changed {
        result["changed"] = json!(true);
    }
    if let Some(annotations) = annotations {
        let annotations = redacted(annotations);
        for line in legend(&annotations) {
            said.push('\n');
            said.push_str(&line);
        }
        result["annotations"] = annotations;
    }
    Ok(reply(result, said))
}

/// The names in what was labelled, without what an address in one of them gives away.
fn redacted(mut annotations: Value) -> Value {
    for one in annotations.as_array_mut().into_iter().flatten() {
        let name = kagi::redacted_snapshot(text_of(one, "name"));
        one["name"] = json!(name);
    }
    annotations
}

fn legend(annotations: &Value) -> Vec<String> {
    let each = annotations.as_array().into_iter().flatten();
    each.map(|one| {
        let name = text_of(one, "name");
        let name = if name.is_empty() {
            String::new()
        } else {
            format!(" \"{name}\"")
        };
        format!(
            "[{}] @{} {}{name}",
            one["number"],
            text_of(one, "ref"),
            text_of(one, "role")
        )
    })
    .collect()
}

fn digest(said: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(said.as_bytes()))
}

/// Whether `shot` differs from the one kept for `what` in `directory`, keeping it in its place.
fn changed(directory: &Path, what: &str, shot: &str) -> Result<bool, Failure> {
    let file = directory.join("seen").join(digest(what));
    let new = digest(shot);
    if fs::read_to_string(&file).is_ok_and(|old| old == new) {
        return Ok(false);
    }
    fs::create_dir_all(directory.join("seen"))
        .and_then(|()| fs::write(&file, new))
        .map_err(|error| Failure::runtime(format!("{}: {error}", file.display())))?;
    Ok(true)
}

fn pdf(call: &Call) -> Result<Reply, Failure> {
    let printed = browser(call)?
        .call("Page.printToPDF", &json!({}))
        .map_err(failed)?;
    let file = saved(&printed["data"], "pdf")?;
    Ok(reply(
        json!({ "path": file }),
        format!("PDF saved to {}", file.display()),
    ))
}

/// The tabs of the workspace of the command, each with its number; with `all`, those of every workspace.
fn tabs_of(session: &mut Session, all: bool) -> Result<Vec<Value>, Failure> {
    let shown = session.front();
    let pages = if all {
        session.pages()
    } else {
        session.own_pages()
    };
    let pages = pages.map_err(failed)?;
    Ok(pages
        .into_iter()
        .enumerate()
        .map(|(index, page)| {
            json!({"index": index, "browserPageId": page.id, "title": page.title, "url": page.url,
                "active": page.id == shown, "openerBrowserPageId": page.opener})
        })
        .collect())
}

fn text_of<'a>(tab: &'a Value, name: &str) -> &'a str {
    tab[name].as_str().unwrap_or_default()
}

/// Keep that the workspace of the command shows a tab of `profile`.
fn keep_front(call: &Call, profile: &Path) -> Result<(), Failure> {
    if let (Some(workspace), Some(root), Some(name)) =
        (workspace(call)?, profile.parent(), profile.file_name())
    {
        tabs::keep_front_profile(root, &workspace, &name.to_string_lossy());
    }
    Ok(())
}

/// The tabs of the workspace of the command in the browsers of every profile, that of the tab it shows first, each with
/// the profile it is of. All tabs for `--worktree all`, or with `all`.
fn every_tab(call: &Call, all: bool) -> Result<Vec<(PathBuf, Value)>, Failure> {
    let workspace = workspace(call)?;
    let (front, _) = places_of(workspace.as_deref(), None).map_err(failed)?;
    let mut found = Vec::new();
    let profiles = std::iter::once(front.clone()).chain(others(&front));
    for profile in profiles {
        // No browser has no tabs.
        let Ok(session) = Session::connect(&profile) else {
            continue;
        };
        let mut session = in_workspace(call, session)?;
        let tabs = if profile == front || all || workspace.is_none() {
            tabs_of(&mut session, all)?
        } else {
            // A tab of no workspace in a browser that is not looked at is not one to offer.
            let owners = tabs::Tabs::read(&profile);
            let mut tabs = tabs_of(&mut session, false)?;
            tabs.retain(|tab| owners.owner(text_of(tab, "browserPageId")) == workspace.as_deref());
            tabs
        };
        let name = profile.file_name().unwrap_or_default().to_string_lossy();
        for mut tab in tabs {
            tab["index"] = json!(found.len());
            tab["profileId"] = json!(name);
            if profile != front {
                tab["active"] = json!(false);
            }
            found.push((profile.clone(), tab));
        }
    }
    Ok(found)
}

fn tab_list(call: &Call) -> Result<Reply, Failure> {
    let mut tabs: Vec<Value> = every_tab(call, false)?
        .into_iter()
        .map(|(_, tab)| tab)
        .collect();
    let labelled = call.has("show-profile");
    if labelled {
        for tab in &mut tabs {
            if let Some(label) = profile::label_of(text_of(tab, "profileId")) {
                tab["profileLabel"] = json!(label);
            }
        }
    }
    let mut text = String::new();
    for tab in &tabs {
        let marker = if tab["active"] == true { "* " } else { "  " };
        let _ = writeln!(
            text,
            "{marker}[{}] {}  {} — {}",
            tab["index"],
            text_of(tab, "browserPageId"),
            text_of(tab, "title"),
            text_of(tab, "url")
        );
        if labelled {
            text.pop();
            let label = tab["profileLabel"]
                .as_str()
                .or_else(|| tab["profileId"].as_str());
            let _ = writeln!(text, "  [{}]", label.unwrap_or("Unknown"));
        }
    }
    let text = if tabs.is_empty() {
        "No browser tabs open.".to_owned()
    } else {
        text.trim_end().to_owned()
    };
    Ok(reply(json!({ "tabs": tabs }), text))
}

/// The tab that `--page` or `--index` names, or else the one that is shown, with the profile it is of.
fn chosen(call: &Call) -> Result<(PathBuf, Value), Failure> {
    let index = call
        .allowing_empty("index")
        .map(|index| {
            index
                .parse::<u64>()
                .map_err(|_| Failure::argument("Invalid number for --index"))
        })
        .transpose()?;
    let page = call.optional("page");
    // A page that is named is found wherever it is.
    every_tab(call, page.is_some())?
        .into_iter()
        .find(|(_, tab)| match (page, index) {
            (Some(page), _) => tab["browserPageId"] == page,
            (None, Some(index)) => tab["index"] == index,
            (None, None) => tab["active"] == true,
        })
        .ok_or_else(|| {
            Failure::new("browser_tab_not_found", "There is no such browser tab.")
                .next("Run `orcxide browser tab list`.")
        })
}

/// The browser of `profile`, without a tab chosen anew: what `--page` names is looked at, not switched to.
fn running(call: &Call, profile: &Path) -> Result<Session, Failure> {
    owner::held_by_command_line(profile).map_err(failed)?;
    in_workspace(call, Session::connect(profile).map_err(failed)?)
}

fn tab_show(call: &Call) -> Result<Reply, Failure> {
    let (_, tab) = chosen(call)?;
    let text = format!(
        "page: {}\ntitle: {}\nurl: {}\nactive: {}",
        text_of(&tab, "browserPageId"),
        text_of(&tab, "title"),
        text_of(&tab, "url"),
        tab["active"]
    );
    Ok(reply(json!({ "tab": tab }), text))
}

fn tab_annotations(call: &Call) -> Result<Reply, Failure> {
    let (_, tab) = chosen(call)?;
    annotations(
        crate::requests::socket().as_deref(),
        text_of(&tab, "browserPageId"),
    )
}

/// The notes of the tab `page`, which the window holds.
fn annotations(socket: Option<&Path>, page: &str) -> Result<Reply, Failure> {
    let asked = |socket| {
        crate::requests::request(socket, |reply| Asked::Notes {
            page: page.to_owned(),
            reply,
        })
        .ok()
        .flatten()
    };
    let said = socket.and_then(asked).ok_or_else(|| {
        Failure::new(
            "window_not_open",
            "The notes are kept by the window of orcxide, and none answered.",
        )
    })?;
    let text = match said["markdown"].as_str() {
        Some(markdown) if !markdown.is_empty() => markdown.to_owned(),
        _ => format!("No unsent notes on tab {page}"),
    };
    let result = json!({
        "annotations": said["annotations"],
        "tab": {"browserPageId": page},
    });
    Ok(reply(result, text))
}

fn tab_switch(call: &Call) -> Result<Reply, Failure> {
    if call.has("index") == call.has("page") {
        return Err(Failure::argument("Pass --index or --page."));
    }
    let (profile, tab) = chosen(call)?;
    let mut session = running(call, &profile)?;
    let id = text_of(&tab, "browserPageId");
    session.show(id).map_err(failed)?;
    keep_front(call, &profile)?;
    if call.has("focus") {
        tell_window(call, None)?;
    }
    Ok(reply(
        json!({"switched": tab["index"], "browserPageId": id}),
        format!("Switched to tab {} ({id})", tab["index"]),
    ))
}

/// The side of `--split`.
fn split_side(call: &Call) -> Result<Option<Side>, Failure> {
    if !call.has("split") {
        return Ok(None);
    }
    match call.allowing_empty("split") {
        Some("right") => Ok(Some(Side::Right)),
        Some("left") => Ok(Some(Side::Left)),
        Some("down") => Ok(Some(Side::Down)),
        Some("up") => Ok(Some(Side::Up)),
        _ => Err(Failure::argument(
            "--split must be right, left, down, or up",
        )),
    }
}

/// The directory of the workspace whose tabs the command speaks of; none for the terminals of no project.
fn workspace_directory(call: &Call) -> Result<Option<PathBuf>, Failure> {
    let here = match call.optional("worktree") {
        Some("all") | None => call.here.to_path_buf(),
        Some(selector) => return worktree::path_of_user(call.here, selector).map(Some),
    };
    let here = here.canonicalize().map_err(Failure::runtime)?;
    let projects = crate::cli::repositories().map_err(Failure::runtime)?.list();
    let worktrees = projects.into_iter().flat_map(|project| project.worktrees);
    Ok(worktrees
        .filter(|worktree| here.starts_with(&worktree.path))
        .max_by_key(|worktree| worktree.path.as_os_str().len())
        .map(|worktree| worktree.path))
}

fn tab_create(call: &Call) -> Result<Reply, Failure> {
    let split = split_side(call)?;
    let focus = call.has("focus");
    // A new tab is of the usual profile, wherever the one that is shown is. `--headless` changes nothing here, as in
    // Orca where there is a window on the desktop.
    let (profile, program) = if call.has("profile") {
        profile::directory_of(call.required("profile")?)?
    } else {
        places_of(None, None).map_err(failed)?
    };
    let started = Session::connect(&profile).is_err();
    let session = session(&profile, program.as_deref()).map_err(failed)?;
    let mut session = in_workspace(call, session)?;
    let before = session.front();
    new_tab(&mut session, started)?;
    if let Some(url) = call.optional("url") {
        session.navigate(url).map_err(failed)?;
    }
    let id = session.shown();
    if focus || split.is_some() {
        keep_front(call, &profile)?;
        tell_window(call, split)?;
    } else if session
        .pages()
        .map_err(failed)?
        .iter()
        .any(|page| page.id == before)
    {
        // It opens behind the one that was in front.
        session.show(&before).map_err(failed)?;
    }
    Ok(reply(
        json!({ "browserPageId": id }),
        format!("Created browser tab {id}"),
    ))
}

/// Show a tab of the workspace that holds nothing yet: the one that a browser which was just `started` comes with, or
/// the one that a workspace without a tab is given, and else another one.
fn new_tab(session: &mut Session, started: bool) -> Result<(), Failure> {
    if started || session.own_pages().map_err(failed)?.is_empty() {
        session.attach().map_err(failed)
    } else {
        session.open_page().map_err(failed)
    }
}

/// Have the window show the browser of the workspace, beside the terminal that ran the command with `split`. Without
/// a window there is nothing to show it in, and the tab opens plain.
fn tell_window(call: &Call, split: Option<Side>) -> Result<(), Failure> {
    let workspace = workspace_directory(call)?;
    let beside = std::env::var("ORCXIDE_TERMINAL_HANDLE")
        .ok()
        .and_then(|handle| handle.strip_prefix("term_")?.parse().ok());
    if let Some(socket) = crate::requests::socket() {
        let asked = Asked::Browser {
            workspace,
            beside,
            split,
        };
        let _ = crate::requests::tell(&socket, &asked);
    }
    Ok(())
}

fn keep_tab(call: &Call, tab: &Value) -> Result<(), Failure> {
    let lost = format!(
        "the tab \"{}\" at {}, with its history and what was typed in it",
        text_of(tab, "title"),
        text_of(tab, "url")
    );
    confirmed(call, &lost)
}

fn tab_close(call: &Call) -> Result<Reply, Failure> {
    let (profile, tab) = chosen(call)?;
    let mut session = running(call, &profile)?;
    keep_tab(call, &tab)?;
    session
        .close_page(text_of(&tab, "browserPageId"), None)
        .map_err(failed)?;
    Ok(reply(
        json!({ "closed": true }),
        format!(
            "Closed tab {}: {} — {}",
            tab["index"],
            text_of(&tab, "title"),
            text_of(&tab, "url")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_of_a_tab_are_asked_of_the_window() {
        let root = std::env::temp_dir().join(format!("orcxide-notes-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let socket = root.join("window.sock");
        assert!(annotations(Some(&socket), "P1").is_err());
        let listener = crate::requests::listen(&socket).expect("listen");
        let window = std::thread::spawn(move || {
            let mut left = vec![
                json!({"annotations": [], "markdown": ""}),
                json!({"annotations": [{"comment": "red"}], "markdown": "## Notes"}),
            ];
            while let Some(said) = left.pop() {
                'asked: loop {
                    for asked in crate::requests::take(&listener) {
                        if let Asked::Notes { page, reply } = asked {
                            assert_eq!(page, "P1");
                            crate::requests::answer(&listener, &reply, &said);
                            break 'asked;
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        });
        let told = annotations(Some(&socket), "P1").expect("told");
        assert_eq!(told.text, "## Notes");
        assert_eq!(told.result["annotations"][0]["comment"], "red");
        let none = annotations(Some(&socket), "P1").expect("told");
        assert_eq!(none.text, "No unsent notes on tab P1");
        window.join().expect("asked");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refs_selectors_and_keys_are_read() {
        for reference in ["@e3", "e3", "3", "[3]"] {
            assert_eq!(finder(reference), finder("@e3"), "{reference}");
        }
        assert!(finder("@e3").contains("data-orcxide-ref=\"3\""));
        assert_eq!(finder("em"), "document.querySelector(\"em\")");
        assert!(finder("//a[1]").starts_with("document.evaluate(\"//a[1]\""));
        let chord = named_key("Control+a").expect("chord");
        assert_eq!((chord.code, chord.modifiers, chord.text), (65, 2, None));
        let enter = named_key("enter").expect("enter");
        assert_eq!((enter.name.as_str(), enter.code), ("Enter", 13));
        assert!(named_key("Hyper+a").is_err() && named_key("Nope").is_err());
    }

    #[test]
    fn text_tabs_and_typed_pages_are_kept_without_force() {
        let here = std::path::Path::new("/");
        let plain = super::super::test_call("browser fill", here, &[]);
        let forced = super::super::test_call("browser fill", here, &["--force"]);
        let said = |done: Result<(), Failure>| done.map_err(|failure| failure.message);
        let held = json!(["draft", false]);
        let refused = said(keep_field(&plain, "@e1", &held, "new")).expect_err("kept");
        assert!(refused.contains("the text \"draft\" in @e1"), "{refused}");
        assert_eq!(said(keep_field(&forced, "@e1", &held, "new")), Ok(()));
        assert_eq!(said(keep_field(&plain, "@e1", &held, "draft")), Ok(()));
        assert_eq!(
            said(keep_field(&plain, "@e1", &json!(["", false]), "a")),
            Ok(())
        );
        let secret =
            said(keep_field(&plain, "@e2", &json!(["hunter2", true]), "")).expect_err("kept");
        assert!(secret.contains("password of 7 characters") && !secret.contains("hunter2"));

        let tab = json!({"title": "Docs", "url": "https://example.com/"});
        let refused = said(keep_tab(&plain, &tab)).expect_err("kept");
        assert!(
            refused.contains("\"Docs\" at https://example.com/"),
            "{refused}"
        );
        assert_eq!(said(keep_tab(&forced, &tab)), Ok(()));

        let refused = said(keep_typed(&plain, &json!(["comment"]))).expect_err("kept");
        assert!(refused.contains("into comment"), "{refused}");
        assert_eq!(said(keep_typed(&forced, &json!(["comment"]))), Ok(()));
        assert_eq!(said(keep_typed(&plain, &json!([]))), Ok(()));
    }

    #[test]
    fn a_value_from_stdin_loses_one_newline_and_is_never_empty() {
        fn read(words: &[&str], said: &str) -> Result<String, String> {
            let call = super::super::test_call("browser fill", std::path::Path::new("/"), words);
            filled_with(&call, false, said.as_bytes()).map_err(|failure| failure.message)
        }
        assert_eq!(read(&["--value-stdin"], "a b\n\n"), Ok("a b\n".to_owned()));
        assert_eq!(read(&["--value-stdin"], "pin\r\n"), Ok("pin".to_owned()));
        assert_eq!(read(&["--value", "x"], "not read"), Ok("x".to_owned()));
        let empty = read(&["--value-stdin"], "\n").expect_err("refused");
        assert_eq!(empty, "Missing value from stdin");
        let both = read(&["--value-stdin", "--value", "x"], "y").expect_err("refused");
        assert!(both.contains("not both"), "{both}");
    }

    #[test]
    fn a_picture_is_new_only_when_it_differs_and_labels_are_listed() {
        let directory = std::env::temp_dir().join(format!("orcxide-seen-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let say = |what, shot| changed(&directory, what, shot).map_err(|failure| failure.message);
        assert_eq!(say("page false png", "one"), Ok(true));
        assert_eq!(say("page false png", "one"), Ok(false));
        assert_eq!(say("other false png", "one"), Ok(true));
        assert_eq!(say("page false png", "two"), Ok(true));
        let labelled = json!([
            {"number": 1, "ref": "e1", "role": "link", "name": "Docs"},
            {"number": 2, "ref": "e2", "role": "textbox", "name": ""},
        ]);
        assert_eq!(
            legend(&labelled),
            ["[1] @e1 link \"Docs\"", "[2] @e2 textbox"]
        );

        let here = std::path::Path::new("/");
        let side = |words| {
            split_side(&super::super::test_call("browser tab create", here, words))
                .map_err(|failure| failure.message)
        };
        assert_eq!(side(&["--split", "up"]), Ok(Some(Side::Up)));
        assert_eq!(side(&[]), Ok(None));
        assert_eq!(
            side(&["--split", "over"]),
            Err("--split must be right, left, down, or up".to_owned())
        );
    }
}

#[cfg(test)]
mod agent_use_tests {
    use super::{BrowserConfig, agents_may_drive};

    #[test]
    fn the_browser_is_refused_only_when_it_is_turned_off() {
        let mut config = BrowserConfig::default();
        assert!(agents_may_drive(&config).is_ok());
        config.agent_use = Some(false);
        assert!(agents_may_drive(&config).is_err());
    }
}
