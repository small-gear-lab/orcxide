//! The dock of the workers of a chat: which are listed, what each is doing, and the user's Stop and Clear.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b:
//! `src/shared/orchestration/dock/worker-dock.ts` and `src/main/runtime/orchestration/dock/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::super::orca::older;
use super::mail::question_status;
use super::state::{Dispatch, State};
use super::workers::{KEPT_LINES, fence, keep_output, with_helpers};
use super::{Asked, lifetime, world};
use crate::automations::Store;
use crate::backend::Client;

/// A failure stays in the dock for this long.
const FAILURE_SECONDS: i64 = 4 * 60 * 60;
/// At most this many failures show at once, newest first.
const FAILURE_LIMIT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockState {
    Starting,
    Running,
    /// It asked its coordinator and waits.
    Coordinator,
    /// It waits to be allowed something.
    NeedsYou,
    Failed,
    /// Its program ended without a report.
    Unexpected,
}

impl DockState {
    pub const fn failed(self) -> bool {
        matches!(self, Self::Failed | Self::Unexpected)
    }

    const fn needs_attention(self) -> bool {
        self.failed() || matches!(self, Self::NeedsYou)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockRow {
    pub dispatch: String,
    /// Its terminal, while there is one.
    pub terminal: Option<u64>,
    pub title: String,
    pub agent: String,
    pub model: Option<String>,
    pub state: DockState,
    /// When it started, in seconds since 1970.
    pub started_at: Option<i64>,
    /// When it came to this state.
    pub changed_at: Option<i64>,
    /// Why it failed.
    pub reason: Option<String>,
    /// What it last said it is doing, and when.
    pub note: Option<(String, i64)>,
    /// What it waits to be allowed, oldest first.
    pub asked: Vec<Asked>,
}

/// A permission prompt of a worker that is closed: who answered it, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    pub id: String,
    /// When the worker asked, in seconds since 1970.
    pub at: i64,
    pub tool: String,
    /// The title of the task of the worker.
    pub task: String,
    pub detail: String,
    pub how: How,
    /// Why the coordinator answered as it did, and whether that was sent as a message of its own.
    pub reason: Option<(String, bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The user, on the card in the chat.
    You(bool),
    Coordinator(bool),
    /// In the worker's terminal, and what was answered there is not known.
    Unnamed,
    /// The agent blocked it when its countdown ran out.
    Lapsed,
    WaitsInTerminal,
    WorkerEnded,
}

fn answered(state: &State, own: &[&Dispatch]) -> Vec<Answered> {
    let mut found: Vec<Answered> = state
        .approvals
        .iter()
        .filter(|a| !a.is_open())
        .filter_map(|a| {
            let dispatch = own.iter().find(|d| d.id == a.dispatch_id)?;
            let allowed = a.decision.as_deref() == Some("allow");
            let how = match a.by.as_str() {
                "person" => How::You(allowed),
                "coordinator" => How::Coordinator(allowed),
                "auto-denied" => How::Lapsed,
                "worker-ended" => How::WorkerEnded,
                "terminal-only" if dispatch.is_active() => How::WaitsInTerminal,
                _ => How::Unnamed,
            };
            let reason = a.reason.clone().filter(|_| a.by == "coordinator");
            Some(Answered {
                id: a.id.clone(),
                at: a.asked_at?,
                tool: a.title.clone(),
                task: state
                    .task(&dispatch.task_id)
                    .map_or_default(super::state::Task::title),
                detail: a.detail.clone(),
                how,
                reason: reason.map(|reason| (reason, allowed)),
            })
        })
        .collect();
    found.sort_by_key(|record| record.at);
    found
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dock {
    pub rows: Vec<DockRow>,
    pub answered: Vec<Answered>,
    /// The other terminals that run workers on a Run this one coordinates, with how many.
    pub elsewhere: Vec<(u64, usize)>,
    /// All the workers that the terminal started: the open ones, and the last that ended.
    pub all: Vec<SessionWorker>,
}

/// How a worker stands, by its Dispatch and not by what its agent does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerState {
    Running,
    Completed,
    Failed,
    /// It ended without a report.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionWorker {
    pub dispatch: String,
    /// Its terminal, while there is one.
    pub terminal: Option<u64>,
    pub title: String,
    pub state: WorkerState,
    pub agent: String,
    /// What it last said of its progress, while it is at work.
    pub progress: Option<String>,
    /// What came of its task.
    pub result: Option<String>,
    /// When it was started and when it ended, in seconds since 1970.
    pub began: Option<i64>,
    pub ended: Option<i64>,
}

/// How many workers that ended are listed; `orcxide orchestration worker-list` has the older ones.
const ENDED_LIMIT: usize = 50;

/// The open workers, the newest first, and then those that ended, the last first.
fn all_workers(state: &State, own: &[&Dispatch]) -> Vec<SessionWorker> {
    let one = |dispatch: &&Dispatch| {
        let worker = dispatch.worker.as_ref()?;
        let how = if dispatch.is_active() {
            WorkerState::Running
        } else if worker.died || matches!(worker.state.as_str(), "stopped" | "abandoned") {
            WorkerState::Stopped
        } else if worker.state == "failed" || dispatch.status != "completed" {
            WorkerState::Failed
        } else {
            WorkerState::Completed
        };
        let task = state.task(&dispatch.task_id);
        Some(SessionWorker {
            dispatch: dispatch.id.clone(),
            terminal: number(&dispatch.assignee_handle).filter(|_| !worker.released),
            title: task.map_or_default(super::state::Task::title),
            state: how,
            agent: worker.agent.clone(),
            progress: dispatch.note.clone().filter(|_| dispatch.is_active()),
            result: task.and_then(|task| task.result.clone()),
            began: seconds_of(&dispatch.dispatched_at),
            ended: dispatch.completed_at.as_deref().and_then(seconds_of),
        })
    };
    let (mut open, mut ended): (Vec<&&Dispatch>, Vec<&&Dispatch>) =
        own.iter().partition(|d| d.is_active());
    open.sort_by(|a, b| b.dispatched_at.cmp(&a.dispatched_at));
    ended.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));
    ended.truncate(ENDED_LIMIT);
    open.into_iter().chain(ended).filter_map(one).collect()
}

fn number(handle: &str) -> Option<u64> {
    handle.strip_prefix("term_")?.parse().ok()
}

/// A time as the state writes it, in seconds since 1970.
pub(super) fn seconds_of(written: &str) -> Option<i64> {
    let written = format!("{}Z", written.replacen(' ', "T", 1));
    written
        .parse::<jiff::Timestamp>()
        .ok()
        .map(jiff::Timestamp::as_second)
}

/// The Dispatches that `terminal` started, those of its own workers among them.
fn below<'a>(state: &'a State, daemon: &str, terminal: u64) -> Vec<&'a Dispatch> {
    let mut seen = BTreeSet::from([format!("term_{terminal}")]);
    let mut waiting = vec![format!("term_{terminal}")];
    let mut found = Vec::new();
    while let Some(parent) = waiting.pop() {
        for dispatch in &state.dispatches {
            if dispatch.daemon == daemon
                && dispatch.worker.is_some()
                && dispatch.creator.as_deref() == Some(parent.as_str())
            {
                found.push(dispatch);
                if seen.insert(dispatch.assignee_handle.clone()) {
                    waiting.push(dispatch.assignee_handle.clone());
                }
            }
        }
    }
    found
}

fn row(state: &State, dispatch: &Dispatch, now: i64) -> Option<DockRow> {
    let worker = dispatch.worker.as_ref()?;
    let asked: Vec<Asked> = state
        .approvals
        .iter()
        .filter(|a| a.dispatch_id == dispatch.id && a.is_open())
        .map(|a| Asked {
            id: a.id.clone(),
            title: a.title.clone(),
            detail: a.detail.clone(),
            expires_at: a.expires_at,
        })
        .collect();
    let question = state
        .messages
        .iter()
        .rev()
        .find(|m| {
            m.from_handle == dispatch.address() && question_status(state, m) == Some("pending")
        })
        .and_then(|m| seconds_of(&m.created_at));
    let started_at = seconds_of(&dispatch.dispatched_at);
    let completed_at = dispatch.completed_at.as_deref().and_then(seconds_of);
    let (dock_state, changed_at) = if dispatch.is_active() {
        match (worker.state.as_str(), question) {
            _ if !asked.is_empty() => (DockState::NeedsYou, started_at),
            ("starting", _) => (DockState::Starting, started_at),
            (_, Some(asked_at)) => (DockState::Coordinator, Some(asked_at)),
            _ => (DockState::Running, started_at),
        }
    } else {
        let recent = completed_at.is_some_and(|at| now - at < FAILURE_SECONDS);
        if worker.state != "failed" || worker.cleared || !recent {
            return None;
        }
        let ended = if worker.died {
            DockState::Unexpected
        } else {
            DockState::Failed
        };
        (ended, completed_at)
    };
    let note = dispatch
        .note
        .clone()
        .filter(|note| dispatch.is_active() && !note.trim().is_empty())
        .zip(dispatch.noted_at.as_deref().and_then(seconds_of));
    Some(DockRow {
        dispatch: dispatch.id.clone(),
        terminal: number(&dispatch.assignee_handle).filter(|_| !worker.released),
        title: state
            .task(&dispatch.task_id)
            .map_or_default(super::state::Task::title),
        agent: worker.agent.clone(),
        model: worker.model.clone(),
        state: dock_state,
        started_at,
        changed_at,
        // What an ending that says nothing is stored as is no reason.
        reason: dispatch
            .last_failure
            .clone()
            .filter(|why| dock_state.failed() && !worker.died && why != "failed"),
        note,
        asked,
    })
}

/// What the dock of the chat in `terminal` lists.
pub fn dock(store: &Store, daemon: &str, terminal: u64) -> Dock {
    let Ok(state) = store.read::<State>(world::FILE) else {
        return Dock::default();
    };
    let now = jiff::Timestamp::now().as_second();
    let own = below(&state, daemon, terminal);
    let mut rows: Vec<DockRow> = own.iter().filter_map(|d| row(&state, d, now)).collect();
    rows.sort_by(|a, b| {
        (b.state.needs_attention(), b.changed_at, &a.dispatch).cmp(&(
            a.state.needs_attention(),
            a.changed_at,
            &b.dispatch,
        ))
    });
    let mut failures = 0;
    rows.retain(|row| {
        failures += usize::from(row.state.failed());
        !row.state.failed() || failures <= FAILURE_LIMIT
    });
    let handle = format!("term_{terminal}");
    let coordinated: BTreeSet<&str> = state
        .bound_runs(&handle, daemon)
        .map(|run| run.id.as_str())
        .collect();
    let mut elsewhere = BTreeMap::new();
    for dispatch in &state.dispatches {
        if dispatch.daemon == daemon
            && dispatch.is_active()
            && dispatch.worker.is_some()
            && coordinated.contains(dispatch.run_id.as_str())
            && !own.iter().any(|d| d.id == dispatch.id)
            && let Some(creator) = dispatch.creator.as_deref().and_then(number)
            && creator != terminal
        {
            *elsewhere.entry(creator).or_default() += 1;
        }
    }
    Dock {
        rows,
        answered: answered(&state, &own),
        all: all_workers(&state, &own),
        elsewhere: elsewhere.into_iter().collect(),
    }
}

/// The terminals that the user's Stop of the Dispatch `id` closes, each with the Dispatch it works on: its own, and
/// those of its helpers that are not kept open. Nothing when it has already settled.
pub fn stop_plan(store: &Store, daemon: &str, id: &str) -> Option<Vec<(String, u64)>> {
    let state = store.read::<State>(world::FILE).ok()?;
    state.dispatch(id).filter(|d| d.is_active())?;
    Some(
        with_helpers(&state, id)
            .iter()
            .filter(|d| d.daemon == daemon)
            .filter_map(|d| {
                let worker = d.worker.as_ref()?;
                let closes = worker.own_terminal && !worker.released;
                let spared = d.id != id && (worker.keep_open || worker.user_kept);
                (closes && !spared)
                    .then(|| number(&d.assignee_handle))
                    .flatten()
                    .map(|terminal| (d.id.clone(), terminal))
            })
            .collect(),
    )
}

/// The terminals that close together with those of `plan`; `alive` says which are there.
pub fn bound_plan(
    store: &Store,
    daemon: &str,
    plan: &[(String, u64)],
    alive: impl Fn(u64) -> bool,
) -> Vec<u64> {
    let Ok(state) = store.read::<State>(world::FILE) else {
        return Vec::new();
    };
    plan.iter()
        .flat_map(|&(_, terminal)| lifetime::closing(&state, daemon, terminal, &alive))
        .collect()
}

/// The user's Stop of the Dispatch `id`: the terminals of `stop_plan` are closed, keeping what they showed. The
/// user may stop what was kept open.
pub fn stop_worker(store: &Store, client: &Client, id: &str) -> Result<(), String> {
    let Some(plan) = stop_plan(store, &client.since, id) else {
        return Ok(());
    };
    let there = client.sessions().map_err(|error| error.to_string())?;
    let mut closed = Vec::new();
    let mut problem = None;
    let mut workers = Vec::new();
    for (dispatch, terminal) in plan {
        if !there.contains(&terminal) {
            closed.push((dispatch, None));
            continue;
        }
        let shown = older::terminal_lines(client, terminal).ok().map(|lines| {
            let skip = lines
                .len()
                .saturating_sub(usize::try_from(KEPT_LINES).unwrap_or(usize::MAX));
            lines[skip..].join("\n")
        });
        match older::close_terminal(client, Path::new("/"), true, terminal) {
            Ok(_) => {
                workers.push(terminal);
                closed.push((dispatch, shown));
            }
            Err(error) => {
                problem = Some(error);
                break;
            }
        }
    }
    if let Some(problem) = problem {
        return Err(problem);
    }
    let _held = store.lock()?;
    let mut state: State = store.read(world::FILE)?;
    for helper in with_helpers(&state, id) {
        let gone = closed.iter().any(|(dispatch, _)| *dispatch == helper.id);
        fence(&mut state, &helper.id, "stopped", gone);
    }
    keep_output(&mut state, closed);
    let alive = |id| there.contains(&id);
    let bound: Vec<u64> = workers
        .into_iter()
        .flat_map(|worker| lifetime::unbind(&mut state, &client.since, worker, alive))
        .collect();
    store.write(world::FILE, &state)?;
    for terminal in bound {
        older::close_terminal(client, Path::new("/"), true, terminal)?;
    }
    Ok(())
}

/// Take the failures of these Dispatches out of the dock.
pub fn clear_failed(store: &Store, dispatches: &[String]) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(world::FILE)?;
    for dispatch in &mut state.dispatches {
        if dispatches.contains(&dispatch.id)
            && let Some(worker) = &mut dispatch.worker
        {
            worker.cleared = true;
        }
    }
    store.write(world::FILE, &state)
}
