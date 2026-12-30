// A worker keeps its Dispatch over a restart, as in Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/main/runtime/orchestration/workers/restart-resume/terminal-worker-restart-resume.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Workers and coordinators whose terminals a restart took, and whose agents go on in new ones.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::state::State;
use super::world::FILE;
use crate::automations::Store;

/// How long after the daemon started a worker of the one before may still be brought back, in seconds.
const HELD: u128 = 120;

/// A terminal whose agent goes on in another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub from: u64,
    pub to: u64,
    /// The file it reported in, and the one the new terminal reports in.
    pub status: (PathBuf, PathBuf),
}

/// Whether a worker of another daemon is left alone for now: the daemon `daemon` started just before `now`, in
/// nanoseconds since 1970, and the window may still bring the worker back.
pub(super) fn held(daemon: &str, now: u128) -> bool {
    daemon
        .parse::<u128>()
        .is_ok_and(|since| now.saturating_sub(since) < HELD * 1_000_000_000)
}

/// Point the Dispatches and runs of the terminals `moved` at where their agents go on, under the daemon `daemon`.
fn rebind(state: &mut State, daemon: &str, moved: &[Moved]) -> bool {
    // The daemons that are known to be the one before, by the workers that are found again.
    let mut before: BTreeSet<String> = BTreeSet::new();
    for dispatch in &mut state.dispatches {
        if !dispatch.is_active() || dispatch.daemon == daemon {
            continue;
        }
        let Some(worker) = &mut dispatch.worker else {
            continue;
        };
        let file = worker.status_file.as_deref().map(PathBuf::from);
        let Some(one) = moved.iter().find(|m| file.as_ref() == Some(&m.status.0)) else {
            continue;
        };
        if dispatch.assignee_handle != format!("term_{}", one.from) {
            continue;
        }
        before.insert(dispatch.daemon.clone());
        worker.status_file = Some(one.status.1.to_string_lossy().into_owned());
        dispatch.assignee_handle = format!("term_{}", one.to);
        daemon.clone_into(&mut dispatch.daemon);
    }
    let again = |handle: Option<&str>| {
        let one = moved
            .iter()
            .find(|m| handle == Some(&format!("term_{}", m.from)))?;
        Some(format!("term_{}", one.to))
    };
    // Terminals are numbered anew by every daemon, so only what is of the one before is taken.
    for run in &mut state.runs {
        if before.contains(&run.daemon)
            && let Some(to) = again(run.coordinator_handle.as_deref())
        {
            run.coordinator_handle = Some(to);
            daemon.clone_into(&mut run.daemon);
        }
    }
    for dispatch in &mut state.dispatches {
        let coordinated = before.contains(&dispatch.daemon) || dispatch.daemon == daemon;
        if coordinated
            && dispatch.is_active()
            && let Some(to) = again(dispatch.creator.as_deref())
        {
            dispatch.creator = Some(to);
        }
    }
    !before.is_empty()
}

/// Take up the workers and runs of the terminals that were brought back.
///
/// # Errors
///
/// When the state cannot be read or written.
pub fn follow_restart(store: &Store, daemon: &str, moved: &[Moved]) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(FILE)?;
    if rebind(&mut state, daemon, moved) {
        store.write(FILE, &state)?;
    }
    Ok(())
}
