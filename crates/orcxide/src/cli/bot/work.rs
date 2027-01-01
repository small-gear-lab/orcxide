// `bot work list` and its lines follow Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/cli/bots/bot-work.ts
//   src/shared/bots/work/bot-work-list.ts
//   src/shared/orchestration/progress-note-age.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide bot work list`: the work a bot started, one line each, and the workspaces under it.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{Bot, Bots};
use serde_json::json;

use crate::automations::Store;
use crate::cli::orchestration::{BotWork, bot_work};

const USAGE: &str = "bot work list [--bot <name>]";

pub fn from_here(
    bots: &Bots,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let named = match *words {
        ["list"] => None,
        ["list", "--bot", name] => Some(name),
        _ => return Err(USAGE.to_owned()),
    };
    let bot = match named {
        Some(name) => bots.find(name).map_err(|error| error.to_string())?,
        None => super::item::Caller::here(bots, here)
            .bot
            .ok_or("Name the bot with --bot, or run this from the bot\u{2019}s chat.")?,
    };
    let daemon = crate::cli::agent::Context::of_user()
        .ok()
        .map(|context| context.daemon().to_string());
    let store = crate::cli::automation::store()?;
    list(bots, &store, daemon.as_deref(), &bot, as_json, out)
}

/// How long ago, as Orca's CLI says it.
fn age(since: i64, now: i64) -> String {
    let minutes = ((now - since).max(0) + 30) / 60;
    let hours = (minutes + 30) / 60;
    match () {
        () if minutes < 60 => format!("{minutes}m"),
        () if hours < 48 => format!("{hours}h"),
        () => format!("{}d", (hours + 12) / 24),
    }
}

/// The note with when it was written, so that an old one does not read as what is done now.
fn noted(note: &str, at: Option<i64>, now: i64) -> String {
    let Some(at) = at.and_then(|at| Timestamp::from_second(at).ok()) else {
        return format!("{note} (earlier note)");
    };
    let then = at.to_zoned_datetime(TimeZone::system());
    let today =
        Timestamp::from_second(now).map(|now| now.to_zoned_datetime(TimeZone::system()).date());
    let clock = if today.is_ok_and(|today| today == then.date()) {
        then.strftime("%H:%M")
    } else {
        then.strftime("%b %-d %H:%M")
    };
    let seconds = now - at.as_second();
    let ago = if seconds < 60 {
        "just now".to_owned()
    } else {
        format!("{} ago", age(at.as_second(), now))
    };
    format!("{note} (note from {clock}, {ago})")
}

fn line(work: &BotWork, now: i64) -> String {
    let agent = work.agent.as_ref();
    let who = agent.map_or_else(
        || work.title.clone(),
        |agent| format!("{} ({agent})", work.title),
    );
    let mut parts = vec![who, work.state.to_owned()];
    if let Some(note) = &work.progress_note {
        parts.push(noted(note, work.noted_at, now));
    }
    parts.extend(work.workspace.clone());
    parts.extend(work.started_at.map(|at| age(at, now)));
    parts.push(format!("dispatch:{}", work.dispatch_id));
    parts.join(" \u{b7} ")
}

fn list(
    bots: &Bots,
    store: &Store,
    daemon: Option<&str>,
    bot: &Bot,
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let work = bot_work(store, daemon, &bot.folder);
    // The workspaces of its workers, and those the owner handed to it.
    let handed = bots.handed();
    let released = handed.released()?;
    let mut workspaces: BTreeSet<PathBuf> = work
        .iter()
        .filter_map(|work| work.workspace.as_ref().map(PathBuf::from))
        .collect();
    workspaces.extend(
        handed
            .read()?
            .into_iter()
            .filter(|(_, folder)| *folder == bot.folder)
            .map(|(workspace, _)| workspace),
    );
    workspaces.retain(|workspace| workspace.is_dir() && !released.contains(workspace));
    let failed = |error: std::io::Error| error.to_string();
    if as_json {
        let answer = json!({"botName": bot.name, "items": work, "workspaces": workspaces});
        return writeln!(out, "{answer}").map_err(failed);
    }
    if work.is_empty() {
        writeln!(out, "No work started by this bot.").map_err(failed)?;
    }
    let now = Timestamp::now().as_second();
    for work in &work {
        writeln!(out, "{}", line(work, now)).map_err(failed)?;
    }
    if !workspaces.is_empty() {
        writeln!(out, "\nWorkspaces under you:").map_err(failed)?;
        for workspace in workspaces {
            let name = workspace.file_name().unwrap_or(workspace.as_os_str());
            let name = name.to_string_lossy();
            writeln!(out, "{name} \u{b7} --worktree path:{}", workspace.display())
                .map_err(failed)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_of_a_bot_is_listed_with_how_far_it_is() {
        let root = std::env::temp_dir().join(format!("orcxide-work-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (automations, workspace) = (root.join("automations"), root.join("handed"));
        std::fs::create_dir_all(&automations).expect("directory");
        std::fs::create_dir_all(&workspace).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let settings = orcxide_core::BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            secret_grants: Vec::new(),
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            items_stale: None,
        };
        let bot = bots.create("Scout", settings).expect("made");
        let store = Store::new(automations);
        let dispatch = |id: &str, status: &str, by: &str| {
            json!({"id": id, "task_id": "task_1", "daemon": "1", "status": status, "bot": by,
                   "note": "running checks", "noted_at": "2020-01-02 03:04:05"})
        };
        let state = json!({"dispatches": [
            dispatch("ctx_1", "completed", &bot.folder),
            dispatch("ctx_2", "dispatched", &bot.folder),
            dispatch("ctx_3", "dispatched", "another"),
        ]});
        store
            .write("orchestration-state.json", &state)
            .expect("kept");
        bots.handed().give(&workspace, &bot.folder).expect("handed");
        let said = |daemon| {
            let mut out = Vec::new();
            list(&bots, &store, daemon, &bot, false, &mut out).expect("listed");
            String::from_utf8(out).expect("text")
        };
        let running = said(Some("1"));
        let lines: Vec<&str> = running.lines().collect();
        assert!(
            lines[0].contains("working \u{b7} running checks (note from Jan 2")
                && lines[0].ends_with("dispatch:ctx_2"),
            "{running}"
        );
        assert!(lines[1].contains("finished") && !lines[1].contains("running checks"));
        assert!(!running.contains("ctx_3") && running.contains("Workspaces under you:\nhanded "));
        assert!(said(Some("2")).contains("out of contact"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
