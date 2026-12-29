//! The further commands of `orcxide browser`: those that ask a page for something once and keep nothing.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b: `src/cli/specs/browser-advanced.ts`,
//! `src/cli/specs/browser-mouse.ts`, `src/cli/browser/browser-interact.ts`, `src/cli/browser/browser-cookie.ts`
//! and `src/cli/browser/browser-storage.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::{
    Call, Failure, Reply, SPEC, Spec, arrived, browser, confirmed, failed, finder, leaving, middle,
    mouse, on, reply, wanted,
};
use crate::browser::Session;

const COORDINATES: &str =
    "Coordinates are viewport CSS pixels, matching getBoundingClientRect() and screenshots.";

macro_rules! page_spec {
    ($path:literal, $summary:literal, $usage:literal, $flags:literal, $run:expr) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: $flags,
            run: $run,
            ..SPEC
        }
    };
}

macro_rules! cleared_spec {
    ($path:literal, $summary:literal, $usage:literal, $store:literal) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: "page force worktree",
            switches: "force",
            run: |call| storage_clear(call, $store),
            ..SPEC
        }
    };
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "browser forward",
        summary: "Navigate forward in browser history",
        usage: "browser forward [--force] [--page <id>] [--worktree <selector>] [--json]",
        flags: "page force worktree",
        switches: "force",
        notes: &["A page with text typed into its fields is left only with --force."],
        run: forward,
        ..SPEC
    },
    page_spec!(
        "browser dblclick",
        "Double-click element by ref or CSS/XPath selector",
        "browser dblclick (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        "element selector page worktree",
        dblclick
    ),
    page_spec!(
        "browser scrollintoview",
        "Scroll element into view",
        "browser scrollintoview (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        "element selector page worktree",
        scroll_into_view
    ),
    page_spec!(
        "browser get",
        "Get element property (text, html, value, url, title, count, box)",
        "browser get --what <property> [--element <ref|selector> | --selector <css|xpath>] [--page <id>] [--worktree <selector>] [--json]",
        "what element selector page worktree",
        get
    ),
    page_spec!(
        "browser is",
        "Check element state (visible, enabled, checked)",
        "browser is --what <state> (--element <ref|selector> | --selector <css|xpath>) [--page <id>] [--worktree <selector>] [--json]",
        "what element selector page worktree",
        is
    ),
    page_spec!(
        "browser inserttext",
        "Insert text without key events",
        "browser inserttext --text <text> [--page <id>] [--worktree <selector>] [--json]",
        "text page worktree",
        insert_text
    ),
    page_spec!(
        "browser find",
        "Find element by semantic locator and perform action",
        "browser find --locator role|text|label|placeholder|alt|title|testid --value <text> --action click|fill|check|hover|focus [--text <text>] [--page <id>] [--worktree <selector>] [--json]",
        "locator value action text page worktree",
        find
    ),
    page_spec!(
        "browser highlight",
        "Highlight an element by selector",
        "browser highlight --selector <ref> [--page <id>] [--worktree <selector>] [--json]",
        "selector page worktree",
        highlight
    ),
    Spec {
        path: "browser mouse click",
        summary: "Click at viewport coordinates",
        usage: "browser mouse click --x <n> --y <n> [--button <left|right|middle>] [--page <id>] [--worktree <selector>] [--json]",
        flags: "x y button page worktree",
        notes: &[COORDINATES],
        run: mouse_click,
        ..SPEC
    },
    Spec {
        path: "browser mouse move",
        summary: "Move the mouse to viewport coordinates",
        usage: "browser mouse move --x <n> --y <n> [--page <id>] [--worktree <selector>] [--json]",
        flags: "x y page worktree",
        notes: &[COORDINATES],
        run: mouse_move,
        ..SPEC
    },
    page_spec!(
        "browser mouse down",
        "Press a mouse button",
        "browser mouse down [--x <n> --y <n>] [--button <left|right|middle|back|forward>] [--page <id>] [--worktree <selector>] [--json]",
        "x y button page worktree",
        |call| mouse_button(call, "mousePressed", "pressed")
    ),
    page_spec!(
        "browser mouse up",
        "Release a mouse button",
        "browser mouse up [--x <n> --y <n>] [--button <left|right|middle|back|forward>] [--page <id>] [--worktree <selector>] [--json]",
        "x y button page worktree",
        |call| mouse_button(call, "mouseReleased", "released")
    ),
    page_spec!(
        "browser mouse wheel",
        "Scroll with the mouse wheel",
        "browser mouse wheel --dy <n> [--dx <n>] [--page <id>] [--worktree <selector>] [--json]",
        "dx dy page worktree",
        mouse_wheel
    ),
    page_spec!(
        "browser cookie get",
        "Get cookies for the active tab (optionally filter by URL)",
        "browser cookie get [--url <url>] [--page <id>] [--worktree <selector>] [--json]",
        "url page worktree",
        cookie_get
    ),
    Spec {
        path: "browser cookie set",
        summary: "Set a cookie",
        usage: "browser cookie set --name <n> --value <v> [--domain <d>] [--path <p>] [--secure] [--httpOnly] [--sameSite <s>] [--expires <epoch>] [--page <id>] [--worktree <selector>] [--json]",
        flags: "name value domain path secure httpOnly sameSite expires page worktree",
        switches: "secure httpOnly",
        run: cookie_set,
        ..SPEC
    },
    Spec {
        path: "browser cookie delete",
        summary: "Delete a cookie by name",
        usage: "browser cookie delete --name <n> [--domain <d>] [--url <u>] --force [--page <id>] [--worktree <selector>] [--json]",
        flags: "name domain url force page worktree",
        switches: "force",
        run: cookie_delete,
        ..SPEC
    },
    page_spec!(
        "browser storage local get",
        "Get a localStorage value by key",
        "browser storage local get --key <key> [--page <id>] [--worktree <selector>] [--json]",
        "key page worktree",
        |call| storage_get(call, "localStorage")
    ),
    page_spec!(
        "browser storage local set",
        "Set a localStorage value",
        "browser storage local set --key <key> --value <value> [--page <id>] [--worktree <selector>] [--json]",
        "key value page worktree",
        |call| storage_set(call, "localStorage")
    ),
    cleared_spec!(
        "browser storage local clear",
        "Clear all localStorage",
        "browser storage local clear --force [--page <id>] [--worktree <selector>] [--json]",
        "localStorage"
    ),
    page_spec!(
        "browser storage session get",
        "Get a sessionStorage value by key",
        "browser storage session get --key <key> [--page <id>] [--worktree <selector>] [--json]",
        "key page worktree",
        |call| storage_get(call, "sessionStorage")
    ),
    page_spec!(
        "browser storage session set",
        "Set a sessionStorage value",
        "browser storage session set --key <key> --value <value> [--page <id>] [--worktree <selector>] [--json]",
        "key value page worktree",
        |call| storage_set(call, "sessionStorage")
    ),
    cleared_spec!(
        "browser storage session clear",
        "Clear all sessionStorage",
        "browser storage session clear --force [--page <id>] [--worktree <selector>] [--json]",
        "sessionStorage"
    ),
];

fn forward(call: &Call) -> Result<Reply, Failure> {
    let mut session = browser(call)?;
    leaving(call, &mut session)?;
    session.go(1).map_err(failed)?;
    arrived(&mut session, "Navigated forward to")
}

fn dblclick(call: &Call) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    let mut session = browser(call)?;
    let at = middle(&mut session, target)?;
    mouse(&mut session, "mouseMoved", at, 0)?;
    for count in [1, 2] {
        for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
            dispatch(&mut session, kind, at, "left", buttons, count)?;
        }
    }
    session.settle().map_err(failed)?;
    Ok(reply(
        json!({ "doubleClicked": target }),
        format!("Double-clicked {target}"),
    ))
}

fn scroll_into_view(call: &Call) -> Result<Reply, Failure> {
    let target = wanted(call)?;
    on(&mut browser(call)?, target, "return true;")?;
    Ok(reply(
        json!({ "scrolledIntoView": target }),
        format!("Scrolled {target} into view"),
    ))
}

/// Run `body` on the element `target` without moving the page to it.
fn read(session: &mut Session, target: &str, body: &str) -> Result<Value, Failure> {
    let script = format!(
        "(() => {{ const e = {}; if (!e) return null; {body} }})()",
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

fn get(call: &Call) -> Result<Reply, Failure> {
    let what = call.required("what")?;
    let target = call
        .optional("element")
        .or_else(|| call.optional("selector"));
    let body = match what {
        "text" => "return e.innerText ?? e.textContent ?? '';",
        "html" => "return e.innerHTML;",
        "value" => "return e.value ?? '';",
        "box" => {
            "const r = e.getBoundingClientRect(); return {x: r.x, y: r.y, width: r.width, height: r.height};"
        }
        "url" | "title" | "count" => "",
        _ => {
            return Err(Failure::argument(
                "--what must be text, html, value, url, title, count, or box.",
            ));
        }
    };
    let mut session = browser(call)?;
    let value = match (what, target) {
        ("url", _) => session.evaluate("location.href").map_err(failed)?,
        ("title", _) => session.evaluate("document.title").map_err(failed)?,
        ("count", Some(target)) => session.evaluate(&counted(target)).map_err(failed)?,
        ("count", None) => return Err(Failure::argument("Missing required --selector")),
        (_, Some(target)) => read(&mut session, target, body)?,
        (_, None) => read(&mut session, "body", body)?,
    };
    let text = value
        .as_str()
        .map_or_else(|| format!("{value:#}"), str::to_owned);
    Ok(reply(value, text))
}

/// The script that counts what `target` names.
fn counted(target: &str) -> String {
    let quoted = json!(target);
    if target.starts_with('/') || target.starts_with("(/") {
        format!("document.evaluate({quoted}, document, null, 7, null).snapshotLength")
    } else {
        format!("document.querySelectorAll({quoted}).length")
    }
}

fn is(call: &Call) -> Result<Reply, Failure> {
    let what = call.required("what")?;
    let target = wanted(call)?;
    let body = match what {
        "visible" => {
            "return e.getClientRects().length > 0 && getComputedStyle(e).visibility !== 'hidden';"
        }
        "enabled" => "return !e.matches(':disabled');",
        "checked" => "return e.checked === true || e.getAttribute('aria-checked') === 'true';",
        _ => {
            return Err(Failure::argument(
                "--what must be visible, enabled, or checked.",
            ));
        }
    };
    let state = read(&mut browser(call)?, target, body)?;
    Ok(reply(json!({ what: state }), state.to_string()))
}

fn insert_text(call: &Call) -> Result<Reply, Failure> {
    let text = call.required("text")?;
    browser(call)?.insert(text).map_err(failed)?;
    Ok(reply(json!({ "inserted": true }), "Text inserted"))
}

/// The script that marks the first element that `locator` and `value` name, and says whether there is one.
fn located(locator: &str, value: &str) -> Result<String, Failure> {
    let value = json!(value.to_lowercase());
    let has = |of: &str| format!("({of} ?? '').toLowerCase().includes({value})");
    let found = match locator {
        "role" => format!(
            "all.find(e => (e.getAttribute('role') || ({{A: 'link', BUTTON: 'button', SELECT: 'combobox', \
             TEXTAREA: 'textbox', H1: 'heading', H2: 'heading', H3: 'heading', IMG: 'img'}})[e.tagName] || \
             (e.tagName === 'INPUT' ? ({{checkbox: 'checkbox', radio: 'radio', button: 'button', \
             submit: 'button'}})[e.type] || 'textbox' : '')) === {value})"
        ),
        // The innermost element that has the text.
        "text" => format!(
            "all.find(e => {} && ![...e.children].some(c => {}))",
            has("e.innerText"),
            has("c.innerText")
        ),
        "label" => format!(
            "all.find(e => {} || [...(e.labels ?? [])].some(l => {}))",
            has("e.getAttribute('aria-label')"),
            has("l.innerText")
        ),
        "placeholder" => format!("all.find(e => {})", has("e.getAttribute('placeholder')")),
        "alt" => format!("all.find(e => {})", has("e.getAttribute('alt')")),
        "title" => format!("all.find(e => {})", has("e.getAttribute('title')")),
        "testid" => format!(
            "all.find(e => (e.getAttribute('data-testid') ?? '').toLowerCase() === {value})"
        ),
        _ => {
            return Err(Failure::argument(
                "--locator must be role, text, label, placeholder, alt, title, or testid.",
            ));
        }
    };
    Ok(format!(
        "(() => {{ document.querySelector('[data-orcxide-found]')?.removeAttribute('data-orcxide-found'); \
         const all = [...document.body.querySelectorAll('*')]; const e = {found}; if (!e) return false; \
         e.setAttribute('data-orcxide-found', ''); return true; }})()"
    ))
}

fn find(call: &Call) -> Result<Reply, Failure> {
    let (locator, value) = (call.required("locator")?, call.required("value")?);
    let action = call.required("action")?;
    if !["click", "fill", "check", "hover", "focus"].contains(&action) {
        return Err(Failure::argument(
            "--action must be click, fill, check, hover, or focus.",
        ));
    }
    let script = located(locator, value)?;
    let text = if action == "fill" {
        Some(call.required("text")?)
    } else {
        None
    };
    let mut session = browser(call)?;
    if session.evaluate(&script).map_err(failed)? != true {
        return Err(Failure::new(
            "element_not_found",
            format!("No element has the {locator} {value}."),
        ));
    }
    let target = "[data-orcxide-found]";
    match action {
        "click" | "hover" => {
            let at = middle(&mut session, target)?;
            mouse(&mut session, "mouseMoved", at, 0)?;
            if action == "click" {
                mouse(&mut session, "mousePressed", at, 1)?;
                mouse(&mut session, "mouseReleased", at, 0)?;
            }
        }
        "check" => {
            on(
                &mut session,
                target,
                "if (!e.checked) e.click(); return true;",
            )?;
        }
        "focus" => {
            on(&mut session, target, "e.focus(); return true;")?;
        }
        _ => {
            // As `fill` of an element does, over an empty field only.
            let empty = on(
                &mut session,
                target,
                "if ((e.value ?? e.textContent ?? '') !== '') return false; e.focus(); return true;",
            )?;
            if empty != true {
                return Err(Failure::new(
                    "confirmation_required",
                    "Nothing was done. The field already holds text.",
                )
                .next("Run `orcxide browser fill --force` to replace it."));
            }
            session.insert(text.unwrap_or_default()).map_err(failed)?;
        }
    }
    session.settle().map_err(failed)?;
    Ok(reply(
        json!({ "found": value, "action": action }),
        format!("Did {action} on the {locator} {value}"),
    ))
}

fn highlight(call: &Call) -> Result<Reply, Failure> {
    let selector = call.required("selector")?;
    on(
        &mut browser(call)?,
        selector,
        "const was = e.style.outline; e.style.outline = '3px solid magenta'; \
         setTimeout(() => { e.style.outline = was; }, 3000); return true;",
    )?;
    Ok(reply(
        json!({ "highlighted": selector }),
        format!("Highlighted {selector}"),
    ))
}

fn number(call: &Call, flag: &str) -> Result<Option<f64>, Failure> {
    call.optional(flag)
        .map(|value| {
            value
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| Failure::argument(format!("--{flag} must be a number")))
        })
        .transpose()
}

fn required_number(call: &Call, flag: &str) -> Result<f64, Failure> {
    number(call, flag)?.ok_or_else(|| Failure::argument(format!("Missing required --{flag}")))
}

/// `--button`, and the bit it has among the buttons that are held.
fn button<'a>(call: &'a Call) -> Result<(&'a str, u8), Failure> {
    match call.optional("button").unwrap_or("left") {
        name @ "left" => Ok((name, 1)),
        name @ "right" => Ok((name, 2)),
        name @ "middle" => Ok((name, 4)),
        name @ "back" => Ok((name, 8)),
        name @ "forward" => Ok((name, 16)),
        _ => Err(Failure::argument(
            "--button must be left, right, middle, back, or forward.",
        )),
    }
}

fn dispatch(
    session: &mut Session,
    kind: &str,
    (x, y): (f64, f64),
    button: &str,
    buttons: u8,
    count: u8,
) -> Result<(), Failure> {
    session
        .call(
            "Input.dispatchMouseEvent",
            &json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons,
                "clickCount": count}),
        )
        .map(drop)
        .map_err(failed)
}

fn mouse_click(call: &Call) -> Result<Reply, Failure> {
    let at = (required_number(call, "x")?, required_number(call, "y")?);
    let (name, bit) = button(call)?;
    let mut session = browser(call)?;
    dispatch(&mut session, "mouseMoved", at, "none", 0, 0)?;
    dispatch(&mut session, "mousePressed", at, name, bit, 1)?;
    dispatch(&mut session, "mouseReleased", at, name, 0, 1)?;
    session.settle().map_err(failed)?;
    let (x, y) = at;
    Ok(reply(
        json!({ "x": x, "y": y, "button": name }),
        format!("Mouse {name} clicked at {x},{y}"),
    ))
}

fn mouse_move(call: &Call) -> Result<Reply, Failure> {
    let (x, y) = (required_number(call, "x")?, required_number(call, "y")?);
    dispatch(&mut browser(call)?, "mouseMoved", (x, y), "none", 0, 0)?;
    keep_position((x, y));
    Ok(reply(
        json!({ "x": x, "y": y }),
        format!("Mouse moved to {x},{y}"),
    ))
}

/// Where the mouse was put last, for a button that is pressed without a place. It is the page's to lose.
fn keep_position(at: (f64, f64)) {
    let _ = std::fs::write(position_file(), format!("{} {}", at.0, at.1));
}

fn position_file() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
        .join("orcxide-browser-mouse")
}

fn last_position() -> (f64, f64) {
    std::fs::read_to_string(position_file())
        .ok()
        .and_then(|text| {
            let (x, y) = text.split_once(' ')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        })
        .unwrap_or_default()
}

fn mouse_button(call: &Call, kind: &str, verb: &str) -> Result<Reply, Failure> {
    let place = match (number(call, "x")?, number(call, "y")?) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err(Failure::argument("Pass --x and --y together.")),
    };
    let (name, bit) = button(call)?;
    let mut session = browser(call)?;
    if let Some(at) = place {
        dispatch(&mut session, "mouseMoved", at, "none", 0, 0)?;
        keep_position(at);
    }
    let held = if kind == "mousePressed" { bit } else { 0 };
    dispatch(
        &mut session,
        kind,
        place.unwrap_or_else(last_position),
        name,
        held,
        1,
    )?;
    let at = place.map_or_else(String::new, |(x, y)| format!(" at {x},{y}"));
    Ok(reply(
        json!({ "button": name }),
        format!("Mouse button {name} {verb}{at}"),
    ))
}

fn mouse_wheel(call: &Call) -> Result<Reply, Failure> {
    let dy = required_number(call, "dy")?;
    let dx = number(call, "dx")?;
    let (x, y) = last_position();
    browser(call)?
        .call(
            "Input.dispatchMouseEvent",
            &json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx.unwrap_or_default(),
                "deltaY": dy}),
        )
        .map_err(failed)?;
    let across = dx.map_or_else(String::new, |dx| format!(" dx={dx}"));
    Ok(reply(
        json!({ "dy": dy, "dx": dx }),
        format!("Mouse wheel scrolled dy={dy}{across}"),
    ))
}

fn page_url(session: &mut Session) -> Result<String, Failure> {
    let url = session.evaluate("location.href").map_err(failed)?;
    Ok(url.as_str().unwrap_or_default().to_owned())
}

fn cookies(session: &mut Session, url: &str) -> Result<Vec<Value>, Failure> {
    let answer = session
        .call("Network.getCookies", &json!({ "urls": [url] }))
        .map_err(failed)?;
    Ok(answer["cookies"].as_array().cloned().unwrap_or_default())
}

fn cookie_get(call: &Call) -> Result<Reply, Failure> {
    let mut session = browser(call)?;
    let url = match call.optional("url") {
        Some(url) => url.to_owned(),
        None => page_url(&mut session)?,
    };
    let found = cookies(&mut session, &url)?;
    let lines: Vec<String> = found
        .iter()
        .map(|cookie| {
            let part = |name: &str| cookie[name].as_str().unwrap_or_default();
            format!("{}={} ({})", part("name"), part("value"), part("domain"))
        })
        .collect();
    let text = if lines.is_empty() {
        "No cookies".to_owned()
    } else {
        lines.join("\n")
    };
    Ok(reply(json!({ "cookies": found }), text))
}

fn cookie_set(call: &Call) -> Result<Reply, Failure> {
    let name = call.required("name")?;
    let value = call
        .allowing_empty("value")
        .ok_or_else(|| Failure::argument("Missing required --value"))?;
    let mut cookie = json!({"name": name, "value": value});
    for (flag, field) in [
        ("domain", "domain"),
        ("path", "path"),
        ("sameSite", "sameSite"),
    ] {
        if let Some(given) = call.optional(flag) {
            cookie[field] = json!(given);
        }
    }
    for flag in ["secure", "httpOnly"] {
        if call.has(flag) {
            cookie[flag] = json!(true);
        }
    }
    if call.has("expires") {
        let expires = required_number(call, "expires")?;
        if expires < 0.0 {
            return Err(Failure::argument("Invalid --expires value"));
        }
        cookie["expires"] = json!(expires);
    }
    let mut session = browser(call)?;
    if cookie.get("domain").is_none() {
        cookie["url"] = json!(page_url(&mut session)?);
    }
    let answer = session.call("Network.setCookie", &cookie).map_err(failed)?;
    if answer["success"] != true {
        return Err(Failure::new(
            "browser_error",
            format!("Failed to set cookie \"{name}\""),
        ));
    }
    Ok(reply(
        json!({ "set": true }),
        format!("Cookie \"{name}\" set"),
    ))
}

fn cookie_delete(call: &Call) -> Result<Reply, Failure> {
    let name = call.required("name")?;
    confirmed(call, &format!("the cookie {name}"))?;
    let mut session = browser(call)?;
    let domain = call.optional("domain");
    let url = match call.optional("url") {
        Some(url) => url.to_owned(),
        None => page_url(&mut session)?,
    };
    let there = cookies(&mut session, &url)?.iter().any(|cookie| {
        cookie["name"] == name && domain.is_none_or(|domain| cookie["domain"] == domain)
    });
    // A domain may name a cookie that the page is not sent.
    if !there && domain.is_none() {
        return Err(Failure::new(
            "cookie_not_found",
            format!("No cookie \"{name}\" found"),
        ));
    }
    let mut wanted = json!({"name": name});
    match domain {
        Some(domain) => wanted["domain"] = json!(domain),
        None => wanted["url"] = json!(url),
    }
    session
        .call("Network.deleteCookies", &wanted)
        .map_err(failed)?;
    Ok(reply(
        json!({ "deleted": true }),
        format!("Cookie \"{name}\" deleted"),
    ))
}

fn storage_get(call: &Call, store: &str) -> Result<Reply, Failure> {
    let key = json!(call.required("key")?);
    let value = browser(call)?
        .evaluate(&format!("{store}.getItem({key})"))
        .map_err(failed)?;
    let text = format!("{value:#}");
    Ok(reply(value, text))
}

fn storage_set(call: &Call, store: &str) -> Result<Reply, Failure> {
    let key = call.required("key")?;
    let value = call
        .allowing_empty("value")
        .ok_or_else(|| Failure::argument("Missing required --value"))?;
    browser(call)?
        .evaluate(&format!(
            "{store}.setItem({}, {})",
            json!(key),
            json!(value)
        ))
        .map_err(failed)?;
    Ok(reply(
        json!({ "set": key }),
        format!("{store}[\"{key}\"] set"),
    ))
}

fn storage_clear(call: &Call, store: &str) -> Result<Reply, Failure> {
    confirmed(call, &format!("all of the page's {store}"))?;
    browser(call)?
        .evaluate(&format!("{store}.clear()"))
        .map_err(failed)?;
    Ok(reply(
        json!({ "cleared": true }),
        format!("{store} cleared"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locators_and_counts_are_quoted() {
        let script = located("testid", "a'); alert(1); ('").expect("script");
        assert!(script.contains(r#"=== "a'); alert(1); ('""#));
        assert!(located("css", "a").is_err());
        assert_eq!(counted("a b"), r#"document.querySelectorAll("a b").length"#);
    }
}
