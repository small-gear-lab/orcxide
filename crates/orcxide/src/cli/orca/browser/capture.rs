//! `browser capture`, `console`, `network` and `intercept`: a holder stays with the tab while they are on.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6: `src/cli/specs/browser-advanced.ts`
//! and `src/cli/browser/browser-capture.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::VecDeque;
use std::fmt::Write as _;

use serde_json::{Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, browser, failed, kagi, places, reply, saved};
use crate::browser::hold::{self, Files, Held};

macro_rules! capture_spec {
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

pub const SPECS: &[Spec] = &[
    capture_spec!(
        "browser capture start",
        "Start capturing console and network events",
        "browser capture start [--page <id>] [--worktree <selector>] [--json]",
        "page worktree",
        capture_start
    ),
    capture_spec!(
        "browser capture stop",
        "Stop capturing console and network events",
        "browser capture stop [--page <id>] [--worktree <selector>] [--json]",
        "page worktree",
        capture_stop
    ),
    capture_spec!(
        "browser console",
        "Show captured console log entries",
        "browser console [--limit <n>] [--page <id>] [--worktree <selector>] [--json]",
        "limit page worktree",
        console
    ),
    capture_spec!(
        "browser network",
        "Show captured network requests",
        "browser network [--limit <n>] [--page <id>] [--worktree <selector>] [--json]",
        "limit page worktree",
        network
    ),
    capture_spec!(
        "browser intercept enable",
        "Enable request interception (pause matching requests)",
        "browser intercept enable [--patterns <glob,...>] [--page <id>] [--worktree <selector>] [--json]",
        "patterns page worktree",
        intercept_enable
    ),
    capture_spec!(
        "browser intercept disable",
        "Disable request interception",
        "browser intercept disable [--page <id>] [--worktree <selector>] [--json]",
        "page worktree",
        intercept_disable
    ),
    capture_spec!(
        "browser intercept list",
        "List paused (intercepted) requests",
        "browser intercept list [--page <id>] [--worktree <selector>] [--json]",
        "page worktree",
        intercept_list
    ),
];

/// The files of the holder of the tab that is spoken to, and what starts one.
fn holder(call: &Call) -> Result<(Files, impl Fn() -> Result<(), String>), Failure> {
    let (profile, _) = places(call)?;
    let tab = browser(call)?.shown();
    let files = Files::of(&profile, &tab).map_err(failed)?;
    Ok((files, move || hold::start(&profile, &tab)))
}

pub(super) fn tell(call: &Call, change: impl FnOnce(&mut Held)) -> Result<Files, Failure> {
    let (files, start) = holder(call)?;
    files.tell(change, start).map_err(failed)?;
    Ok(files)
}

fn capture_start(call: &Call) -> Result<Reply, Failure> {
    let (files, start) = holder(call)?;
    if files.running().map_err(failed)? && files.held().capture {
        return Ok(reply(
            json!({"started": true}),
            "Capture is on already (console + network)",
        ));
    }
    files
        .tell(|held| held.capture = true, start)
        .map_err(failed)?;
    Ok(reply(
        json!({"started": true}),
        "Capture started (console + network)",
    ))
}

/// Stop, and keep the requests in a file as a HAR, as Orca does.
fn capture_stop(call: &Call) -> Result<Reply, Failure> {
    let files = tell(call, |held| held.capture = false)?;
    let requests = files.heard().network;
    let count = requests.len();
    let entries: Vec<Value> = requests
        .into_iter()
        .map(|entry| {
            let sent = jiff::Timestamp::from_millisecond(milliseconds(entry.timestamp))
                .map_or_default(|at| at.to_string());
            json!({
                "startedDateTime": sent,
                "request": { "method": entry.method, "url": entry.url },
                "response": {
                    "status": entry.status.unwrap_or_default(),
                    "content": { "mimeType": entry.mime_type, "size": entry.size.unwrap_or_default() },
                },
            })
        })
        .collect();
    let har = json!({ "log": { "version": "1.2", "creator": { "name": "orcxide", "version": env!("CARGO_PKG_VERSION") },
        "entries": entries } });
    let file = saved(
        &Value::String(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            har.to_string(),
        )),
        "har",
    )?;
    Ok(reply(
        json!({"path": file.display().to_string(), "requestCount": count}),
        format!("Capture stopped: {count} requests in {}", file.display()),
    ))
}

fn milliseconds(timestamp: f64) -> i64 {
    format!("{timestamp:.0}").parse().unwrap_or_default()
}

/// The last `limit` of `entries`, and whether any were left out.
fn last<T>(entries: VecDeque<T>, limit: Option<u64>, dropped: bool) -> (Vec<T>, bool) {
    let limit = limit.and_then(|limit| usize::try_from(limit).ok());
    let over = entries.len().saturating_sub(limit.unwrap_or(usize::MAX));
    (
        entries.into_iter().skip(over).collect(),
        dropped || over > 0,
    )
}

fn console(call: &Call) -> Result<Reply, Failure> {
    let limit = call.positive("limit")?;
    let heard = holder(call)?.0.heard();
    let (entries, truncated) = last(heard.console, limit, heard.console_dropped);
    let mut text = String::new();
    for entry in &entries {
        let _ = writeln!(text, "[{}] {}", entry.level, entry.text);
    }
    if entries.is_empty() {
        "No console entries".clone_into(&mut text);
    }
    Ok(reply(
        json!({"entries": entries, "truncated": truncated}),
        kagi::redacted_snapshot(text.trim_end()),
    ))
}

fn network(call: &Call) -> Result<Reply, Failure> {
    let limit = call.positive("limit")?;
    let heard = holder(call)?.0.heard();
    let (entries, truncated) = last(heard.network, limit, heard.network_dropped);
    let mut text = String::new();
    for entry in &entries {
        let status = entry
            .status
            .map_or_else(|| "-".to_owned(), |status| status.to_string());
        let kind = entry
            .mime_type
            .as_ref()
            .map_or_else(String::new, |kind| format!(" ({kind})"));
        let _ = writeln!(text, "{status} {} {}{kind}", entry.method, entry.url);
    }
    if entries.is_empty() {
        "No network entries".clone_into(&mut text);
    }
    Ok(reply(
        json!({"entries": entries, "truncated": truncated}),
        kagi::redacted_snapshot(text.trim_end()),
    ))
}

fn intercept_enable(call: &Call) -> Result<Reply, Failure> {
    let patterns: Vec<String> = call
        .optional("patterns")
        .unwrap_or("*")
        .split(',')
        .map(|pattern| pattern.trim().to_owned())
        .filter(|pattern| !pattern.is_empty())
        .collect();
    if patterns.is_empty() {
        return Err(Failure::argument("--patterns names no pattern"));
    }
    let wanted = patterns.clone();
    tell(call, |held| held.intercept = Some(wanted))?;
    let said = patterns.join(", ");
    Ok(reply(
        json!({"enabled": true, "patterns": patterns}),
        format!("Interception enabled for: {said}"),
    ))
}

fn intercept_disable(call: &Call) -> Result<Reply, Failure> {
    tell(call, |held| held.intercept = None)?;
    Ok(reply(json!({"disabled": true}), "Interception disabled"))
}

fn intercept_list(call: &Call) -> Result<Reply, Failure> {
    let (files, _) = holder(call)?;
    let running = files.running().map_err(failed)?;
    let requests = if running {
        files.heard().paused
    } else {
        Vec::new()
    };
    let mut text = String::new();
    for request in &requests {
        let _ = writeln!(
            text,
            "[{}] {} {} ({})",
            request.id, request.method, request.url, request.resource_type
        );
    }
    if requests.is_empty() {
        "No paused requests".clone_into(&mut text);
    }
    Ok(reply(
        json!({ "requests": requests }),
        kagi::redacted_snapshot(text.trim_end()),
    ))
}
