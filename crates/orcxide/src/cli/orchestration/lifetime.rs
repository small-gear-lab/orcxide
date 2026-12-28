//! When a supervised worker is closed by itself, and keeping it open.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b:
//! `src/main/runtime/orchestration/db/worker-terminal/worker-terminal-user-keep.ts` and
//! `src/main/runtime/orchestration/terminal-authority/release/worker-auto-release-activity.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use super::state::{Dispatch, RELEASE_AFTER, State, Worker};
use super::world::FILE;
use crate::automations::Store;

/// What is to become of a worker whose terminal was opened for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifetime {
    /// The user chose Keep open.
    Kept,
    /// It closes by itself: at this second since 1970, or, `None`, that long after it has finished and rests.
    Closes(Option<i64>),
}

/// The Dispatches of the daemon `daemon` that opened a terminal that may still be there.
fn owners<'a>(state: &'a State, daemon: &'a str) -> impl Iterator<Item = (u64, &'a Dispatch)> {
    let here = state.dispatches.iter().filter(move |d| d.daemon == daemon);
    here.filter_map(|d| {
        let worker = d.worker.as_ref()?;
        let terminal = d.assignee_handle.strip_prefix("term_")?.parse().ok()?;
        (worker.own_terminal && !worker.released).then_some((terminal, d))
    })
}

/// Whether another Dispatch works in the terminal of `dispatch`, as a follow-up does.
pub fn followed_up(state: &State, dispatch: &Dispatch) -> bool {
    state.dispatches.iter().any(|other| {
        other.id != dispatch.id
            && other.is_active()
            && other.daemon == dispatch.daemon
            && other.assignee_handle == dispatch.assignee_handle
    })
}

/// The workers of the daemon `daemon` that are closed by themselves or were kept open, by their terminals. None is
/// closed by itself while the setting is off.
pub fn lifetimes(store: &Store, daemon: &str) -> Vec<(u64, Lifetime)> {
    let Ok(state) = store.read::<State>(FILE) else {
        return Vec::new();
    };
    owners(&state, daemon)
        .filter_map(|(terminal, d)| {
            let worker = d.worker.as_ref()?;
            let lifetime = if worker.user_kept {
                Lifetime::Kept
            } else if worker.keep_open {
                return None;
            } else if d.is_active() || followed_up(&state, d) || worker.held {
                Lifetime::Closes(None)
            } else {
                Lifetime::Closes(Some(worker.release_at?))
            };
            Some((terminal, lifetime))
        })
        .collect()
}

/// A finished worker's countdown runs only while its agent rests: a turn suspends it, the next rest restarts it.
/// Whether that changed anything.
pub const fn observe(worker: &mut Worker, in_turn: bool, now: i64) -> bool {
    if in_turn && worker.release_at.is_some() {
        worker.release_at = None;
        worker.held = true;
    } else if !in_turn && worker.held {
        worker.release_at = Some(now + RELEASE_AFTER);
        worker.held = false;
    } else {
        return false;
    }
    true
}

/// Keep the worker in terminal `terminal` open, or, with `keep` false, let it close by itself again: a finished one
/// gets a fresh countdown, held while its agent works.
pub fn keep(
    store: &Store,
    daemon: &str,
    terminal: u64,
    keep: bool,
    in_turn: bool,
) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(FILE)?;
    let found: Vec<(String, bool)> = owners(&state, daemon)
        .filter(|&(of, _)| of == terminal)
        .map(|(_, d)| (d.id.clone(), d.is_active()))
        .collect();
    for dispatch in &mut state.dispatches {
        let Some(&(_, active)) = found.iter().find(|(id, _)| *id == dispatch.id) else {
            continue;
        };
        let Some(worker) = &mut dispatch.worker else {
            continue;
        };
        if keep {
            worker.keep_open = true;
            worker.user_kept = true;
            worker.held = false;
            worker.release_at = None;
        } else if worker.user_kept {
            worker.keep_open = false;
            worker.user_kept = false;
            if !active {
                worker.held = in_turn;
                worker.release_at =
                    (!in_turn).then(|| jiff::Timestamp::now().as_second() + RELEASE_AFTER);
            }
        }
    }
    store.write(FILE, &state)
}
