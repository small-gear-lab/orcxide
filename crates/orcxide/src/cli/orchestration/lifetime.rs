//! When a supervised worker is closed by itself, and keeping it open.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b:
//! `src/main/runtime/orchestration/db/worker-terminal/worker-terminal-user-keep.ts` and
//! `src/main/runtime/orchestration/terminal-authority/release/worker-auto-release-activity.ts`; and, at commit
//! f1b33602821c, `src/main/runtime/orchestration/db/worker-terminal/worker-bound-terminals.ts` and
//! `src/main/runtime/orchestration/workers/lifecycle/worker-created-terminal-owner.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use super::state::{Bound, Dispatch, RELEASE_AFTER, Role, State, Worker};
use super::world::FILE;
use crate::automations::Store;

/// What is to become of a worker whose terminal was opened for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifetime {
    /// The user chose Keep open.
    Kept,
    /// It closes by itself: at this second since 1970, or, `None`, that long after it has finished and rests.
    Closes(Option<i64>),
    /// It was opened for the worker in the terminal `worker`, or by it, and closes with it.
    Bound { worker: u64, closes: Option<i64> },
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

/// Why a terminal that was bound to a worker stays open when the worker is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outlives {
    /// Its setup failed: it stays to show why, until a retry starts.
    Failed,
    /// Its setup still runs: closing it would cut an install off partway.
    Running,
}

/// Why `bound` stays open when its worker is closed; `alive` says whether its terminal is there.
pub fn outlives(bound: &Bound, alive: bool) -> Option<Outlives> {
    if bound.role != Role::Setup {
        return None;
    }
    let marker = bound.marker.as_deref()?;
    std::fs::read_to_string(marker).map_or_else(
        |_| alive.then_some(Outlives::Running),
        |status| (status.trim() != "0").then_some(Outlives::Failed),
    )
}

/// The terminals that are closed together with the worker in the terminal `worker`.
pub fn closing(state: &State, daemon: &str, worker: u64, alive: impl Fn(u64) -> bool) -> Vec<u64> {
    let bound = state.bound.iter();
    bound
        .filter(|b| b.daemon == daemon && b.worker == worker)
        .filter(|b| alive(b.terminal) && outlives(b, true).is_none())
        .map(|b| b.terminal)
        .collect()
}

/// The worker in the terminal `worker` was closed: forget what was bound to it, and give the terminals to close. A
/// failed setup stays bound; one that still runs is left as an ordinary terminal.
pub fn unbind(
    state: &mut State,
    daemon: &str,
    worker: u64,
    alive: impl Fn(u64) -> bool,
) -> Vec<u64> {
    let closes = closing(state, daemon, worker, &alive);
    state.bound.retain(|b| {
        b.daemon != daemon
            || b.worker != worker
            || outlives(b, alive(b.terminal)) == Some(Outlives::Failed)
    });
    closes
}

/// The task `task` was started again: forget the failed setups of its attempts before, and give their terminals.
pub fn retried_setups(state: &mut State, daemon: &str, task: &str) -> Vec<u64> {
    let failed = |b: &Bound| {
        b.daemon == daemon && b.task == task && outlives(b, false) == Some(Outlives::Failed)
    };
    let closes = state.bound.iter().filter(|&b| failed(b));
    let closes = closes.map(|b| b.terminal).collect();
    state.bound.retain(|b| !failed(b));
    closes
}

/// Bind `bound` in place of what its terminal was bound to before. Those of a daemon that is gone are dropped.
pub fn bind(state: &mut State, bound: Bound) {
    state
        .bound
        .retain(|b| b.daemon == bound.daemon && b.terminal != bound.terminal);
    state.bound.push(bound);
}

/// The terminal `terminal` was made by a command that ran in the terminal `caller`: where that is a worker's, it
/// closes with the worker.
pub fn bind_created(store: &Store, daemon: &str, caller: u64, terminal: u64) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(FILE)?;
    let found = owners(&state, daemon).filter(|&(of, _)| of == caller);
    let Some(task) = found.map(|(_, d)| d.task_id.clone()).last() else {
        return Ok(());
    };
    let bound = Bound {
        terminal,
        daemon: daemon.to_owned(),
        worker: caller,
        task,
        role: Role::Created,
        marker: None,
    };
    bind(&mut state, bound);
    store.write(FILE, &state)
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
    let mut found: Vec<(u64, Lifetime)> = owners(&state, daemon)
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
        .collect();
    // A terminal that is bound to a worker counts down with it; a setup that runs or failed does not.
    let bound: Vec<(u64, Lifetime)> = state
        .bound
        .iter()
        .filter(|b| b.daemon == daemon && outlives(b, true).is_none())
        .filter_map(|b| {
            let closes = found.iter().find_map(|&(of, lifetime)| match lifetime {
                Lifetime::Closes(at) if of == b.worker => Some(at),
                _ => None,
            })?;
            let worker = b.worker;
            Some((b.terminal, Lifetime::Bound { worker, closes }))
        })
        .collect();
    found.extend(bound);
    found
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
    // Keep open on a bound terminal leaves its worker: it stays as an ordinary one.
    if keep && found.is_empty() {
        state
            .bound
            .retain(|b| b.daemon != daemon || b.terminal != terminal);
    }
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
