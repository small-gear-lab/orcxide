//! A chat of a bot that will never read for its Runs again (a Home Chat that was replaced, a side chat that was
//! deleted or closed) hands them to the bot's Home Chat.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7:
//! `src/main/bots/runs/bot-side-chat-handover.ts`, `bot-side-chat-active-runs.ts`,
//! `src/main/bots/chats/bot-chat-replacement.ts`,
//! `src/main/runtime/orchestration/db/runs/run-coordinator-handover.ts` and `active-runs.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
//!
//! The Home Chat need not run when this happens, and a Run is coordinated from a terminal: the Runs are unbound
//! and marked as waiting for that home, and the window binds them once the Home Chat has its terminal.

use std::fs;
use std::path::Path;

use orcxide_core::ChatResults;

use super::state::{Seen, State, now};
use super::world::FILE;
use crate::automations::Store;
use crate::status::session_file;

/// How many workers a notice names.
const NAMED: usize = 10;

/// The longest title of a chat or a task in a notice.
const TITLE: usize = 80;

/// Why a chat lets go of its Runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Replaced,
    Deleted,
    Closed,
}

/// The chat that lets go, as far as it is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct Left<'a> {
    /// Its conversation.
    pub session: Option<&'a str>,
    /// Where its terminal reports.
    pub status_file: Option<&'a Path>,
    pub title: Option<&'a str>,
}

/// The conversation that the agent reporting in `status_file` is in.
pub fn conversation(status_file: &str) -> Option<String> {
    let said = fs::read_to_string(session_file(Path::new(status_file))).ok()?;
    Some(said.trim().to_owned()).filter(|said| !said.is_empty())
}

/// Whether the Run `id` is coordinated by the chat `left`, on the daemon `daemon` or before it.
fn coordinated_by(state: &State, id: &str, left: Left, daemon: &str) -> bool {
    let Some(run) = state.run(id) else {
        return false;
    };
    let Some(handle) = &run.coordinator_handle else {
        return false;
    };
    // The numbers of the terminals of another daemon say nothing now.
    let seen = state
        .terminals
        .get(handle)
        .filter(|seen| run.daemon == daemon && seen.daemon == daemon);
    let same_file = seen.is_some_and(|seen| left.status_file == Some(Path::new(&seen.status_file)));
    // What the terminal says now, else what was kept: the file of a terminal can be gone.
    let session = seen
        .and_then(|seen| conversation(&seen.status_file))
        .or_else(|| run.chat.clone());
    same_file || left.session.is_some() && session.as_deref() == left.session
}

/// Whether work of the Run is still open: a worker, a Task, a gate, or unread mail.
fn is_active(state: &State, id: &str) -> bool {
    let mailbox = format!("run:{id}");
    state
        .dispatches
        .iter()
        .any(|d| d.run_id == id && d.is_active())
        || state.tasks.iter().any(|task| {
            task.run_id == id
                && matches!(
                    task.status.as_str(),
                    "pending" | "ready" | "dispatched" | "blocked"
                )
        })
        || state
            .gates
            .iter()
            .any(|gate| gate.run_id == id && gate.status == "pending")
        || state
            .messages
            .iter()
            .any(|m| m.to_handle == mailbox && m.read == 0)
}

fn clipped(title: &str) -> Option<String> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.chars().count() > TITLE {
        let kept: String = title.chars().take(TITLE - 1).collect();
        return Some(format!("{kept}…"));
    }
    Some(title).filter(|title| !title.is_empty())
}

/// What the Home Chat is told, in Orca's words.
fn notice(state: &State, moved: &[String], left: Left, why: Why) -> String {
    let chat = left
        .session
        .map_or_else(|| "chat".to_owned(), |id| format!("chat:{id}"));
    let label = left
        .title
        .and_then(clipped)
        .map_or_else(|| chat.clone(), |title| format!("\"{title}\" ({chat})"));
    let lead = match why {
        Why::Replaced => format!(
            "Your previous Home Chat ({label}) was replaced. Its active orchestration Runs were handed over here."
        ),
        Why::Deleted | Why::Closed => {
            let was = if why == Why::Deleted {
                "deleted"
            } else {
                "closed"
            };
            format!(
                "Side chat {label} was {was}. orcxide handed its custody over to Home Chat, so worker reports, item \
                 mail, and linked waits now route here."
            )
        }
    };
    let workers: Vec<String> = state
        .dispatches
        .iter()
        .filter(|d| d.is_active() && moved.contains(&d.run_id))
        .take(NAMED)
        .map(|d| {
            let title = state.task(&d.task_id).map(super::state::Task::title);
            title.as_deref().and_then(clipped).map_or_else(
                || format!("dispatch:{}", d.id),
                |title| format!("dispatch:{} (\"{title}\")", d.id),
            )
        })
        .collect();
    let runs = if workers.is_empty() {
        let noun = if moved.len() == 1 { "Run" } else { "Runs" };
        format!(
            "Handed over {} active {noun} with pending worker mail or questions.",
            moved.len()
        )
    } else {
        format!("Active workers: {}.", workers.join(", "))
    };
    format!("{lead}\n{runs}")
}

/// Unbind every Run that `left` coordinates; those with open work then wait for the Home Chat of `home`. What that
/// chat is to be told, when any waits now.
fn let_go(
    state: &mut State,
    daemon: &str,
    left: Left,
    why: Why,
    home: &str,
) -> (bool, Option<String>) {
    let bound: Vec<String> = state
        .runs
        .iter()
        .filter(|run| coordinated_by(state, &run.id, left, daemon))
        .map(|run| run.id.clone())
        .collect();
    let moved: Vec<String> = bound
        .iter()
        .filter(|id| is_active(state, id))
        .cloned()
        .collect();
    for id in &bound {
        let Some(run) = state.runs.iter_mut().find(|run| run.id == *id) else {
            continue;
        };
        let old = run.coordinator_handle.take();
        run.chat = None;
        run.updated_at = now();
        if !moved.contains(id) {
            continue;
        }
        run.home = Some(home.to_owned());
        let mailbox = format!("run:{id}");
        // A question that was read and not answered is asked again of the chat that takes over.
        let asked: Vec<String> = state
            .messages
            .iter()
            .filter(|m| why == Why::Replaced && m.to_handle == mailbox && m.read != 0)
            .filter(|m| super::mail::question_status(state, m) == Some("pending"))
            .map(|m| m.id.clone())
            .collect();
        for message in &mut state.messages {
            // Unread mail to the coordinator's terminal goes with the Run.
            if message.read == 0
                && message.run_id.as_ref() == Some(id)
                && old.as_ref() == Some(&message.to_handle)
            {
                message.to_handle.clone_from(&mailbox);
            }
            if asked.contains(&message.id) {
                message.read = 0;
            }
            // Whoever reads the Run now has not been told of it.
            if message.to_handle == mailbox && message.read == 0 {
                message.woken = false;
            }
        }
    }
    let said = (!moved.is_empty()).then(|| notice(state, &moved, left, why));
    (!bound.is_empty(), said)
}

/// The chat `left` of the bot whose home is `home` will not read for its Runs again: hand them to its Home Chat,
/// and leave that chat the notice to be typed there. Whether any was handed over.
pub fn hand_over_chat(
    store: &Store,
    daemon: &str,
    home: &Path,
    left: Left,
    why: Why,
) -> Result<bool, String> {
    let said = {
        let _held = store.lock()?;
        let mut state: State = store.read(FILE)?;
        let (changed, said) = let_go(&mut state, daemon, left, why, &home.to_string_lossy());
        if changed {
            store.write(FILE, &state)?;
        }
        said
    };
    let Some(said) = said else {
        return Ok(false);
    };
    let key = format!("handover:{}", left.session.unwrap_or_default());
    ChatResults::new(home)
        .owe(&key, &said)
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// The homes whose Home Chat has Runs to take.
pub fn waiting_homes(store: &Store) -> Vec<String> {
    let state: State = store.read(FILE).unwrap_or_default();
    let mut homes: Vec<String> = state.runs.into_iter().filter_map(|run| run.home).collect();
    homes.sort_unstable();
    homes.dedup();
    homes
}

/// The Home Chat of `home` is in the terminal `handle`, which reports in `status_file`: it coordinates what waits
/// for it, beside the Runs it has. It is noted as a terminal that can be woken.
pub fn take(
    store: &Store,
    daemon: &str,
    home: &str,
    handle: &str,
    status_file: &Path,
) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(FILE)?;
    let status_file = status_file.to_string_lossy().into_owned();
    let chat = conversation(&status_file);
    for run in &mut state.runs {
        if run.home.as_deref() == Some(home) {
            run.home = None;
            run.coordinator_handle = Some(handle.to_owned());
            daemon.clone_into(&mut run.daemon);
            run.chat.clone_from(&chat);
            run.updated_at = now();
        }
    }
    state.terminals.insert(
        handle.to_owned(),
        Seen {
            daemon: daemon.to_owned(),
            status_file,
        },
    );
    store.write(FILE, &state)
}

/// Let what waits for a home that is no longer a bot's stay without a coordinator; `run-use` binds it again.
pub fn drop_waiting(store: &Store, home: &str) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(FILE)?;
    for run in &mut state.runs {
        if run.home.as_deref() == Some(home) {
            run.home = None;
        }
    }
    store.write(FILE, &state)
}
