//! Settled Runs are forgotten after a day.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit b776a4d281:
//! `src/main/runtime/orchestration/db/maintenance/settled-run-retention.ts` and `settled-run-retirement.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::time::Duration;

use super::Failure;
use super::state::{Run, State};
use super::workers::terminal_of;
use super::world::{self, World};

/// How long a Run is kept after the last thing that happened in it.
const AGE: Duration = Duration::from_hours(24);

/// Whether nothing of `run` is unfinished, newer than `cutoff`, or still read by a terminal that is there.
fn settled(state: &State, run: &Run, cutoff: &str, live: &dyn Fn(&str, &str) -> bool) -> bool {
    // Times are written as `YYYY-MM-DD HH:MM:SS`, which sort as they pass.
    let old = |at: &str| at <= cutoff;
    let old_or_none = |at: Option<&String>| at.is_none_or(|at| old(at));
    // A Run that waits for a bot's Home Chat to take it over is not settled.
    if run.home.is_some() || !old(&run.created_at) || !old(&run.updated_at) {
        return false;
    }
    let coordinator = run.coordinator_handle.as_deref();
    if coordinator.is_some_and(|handle| live(handle, &run.daemon)) {
        return false;
    }
    let mine = |id: &str| id == run.id;
    state.tasks.iter().filter(|t| mine(&t.run_id)).all(|task| {
        matches!(task.status.as_str(), "completed" | "failed")
            && old(&task.created_at)
            && old_or_none(task.completed_at.as_ref())
    }) && state
        .dispatches
        .iter()
        .filter(|d| mine(&d.run_id))
        .all(|dispatch| {
            let kept_terminal = dispatch.worker.as_ref().is_some_and(|worker| {
                worker.own_terminal
                    && !worker.released
                    && live(&dispatch.assignee_handle, &dispatch.daemon)
            });
            !dispatch.is_active()
                && !kept_terminal
                && old(&dispatch.dispatched_at)
                && old_or_none(dispatch.completed_at.as_ref())
                && old_or_none(dispatch.noted_at.as_ref())
        })
        && state
            .messages
            .iter()
            .filter(|m| m.run_id.as_deref().is_some_and(mine))
            .all(|message| {
                let unread = message.read == 0 && !message.deleted;
                old(&message.created_at) && !(unread && live(&message.to_handle, &run.daemon))
            })
        && state.gates.iter().filter(|g| mine(&g.run_id)).all(|gate| {
            gate.status != "pending"
                && old(&gate.created_at)
                && old_or_none(gate.resolved_at.as_ref())
        })
}

/// Forget the settled Runs, with their tasks, Dispatches, mail and gates; whether there was one.
fn prune(state: &mut State, cutoff: &str, live: &dyn Fn(&str, &str) -> bool) -> bool {
    let gone: BTreeSet<String> = state
        .runs
        .iter()
        .filter(|run| settled(state, run, cutoff, live))
        .map(|run| run.id.clone())
        .collect();
    if gone.is_empty() {
        return false;
    }
    let tasks: BTreeSet<String> = state
        .tasks
        .iter()
        .filter(|t| gone.contains(&t.run_id))
        .map(|t| t.id.clone())
        .collect();
    let dispatches: BTreeSet<String> = state
        .dispatches
        .iter()
        .filter(|d| gone.contains(&d.run_id))
        .map(|d| d.id.clone())
        .collect();
    state
        .approvals
        .retain(|a| !dispatches.contains(&a.dispatch_id));
    state.bound.retain(|b| !tasks.contains(&b.task));
    state.gates.retain(|g| !gone.contains(&g.run_id));
    state
        .messages
        .retain(|m| m.run_id.as_ref().is_none_or(|id| !gone.contains(id)));
    state.dispatches.retain(|d| !gone.contains(&d.run_id));
    state.tasks.retain(|t| !gone.contains(&t.run_id));
    state.runs.retain(|r| !gone.contains(&r.id));
    true
}

/// Forget what was settled more than a day before `now`.
pub fn sweep(world: &World, now: jiff::Timestamp) -> Result<(), Failure> {
    let cutoff = now.checked_sub(AGE).map_or_else(
        |_| String::new(),
        |at| at.strftime("%Y-%m-%d %H:%M:%S").to_string(),
    );
    let daemon = world.terminals.daemon();
    let live = |handle: &str, of: &str| {
        of == daemon && terminal_of(handle).is_some_and(|id| world.terminals.alive(id))
    };
    let _held = world.store.lock().map_err(Failure::runtime)?;
    let mut state = world.read()?;
    if prune(&mut state, &cutoff, &live) {
        world
            .store
            .write(world::FILE, &state)
            .map_err(Failure::runtime)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::state::{Dispatch, Gate, Message, Task, Worker};
    use super::*;

    const OLD: &str = "2026-01-01 00:00:00";
    const CUTOFF: &str = "2026-06-01 00:00:00";
    const NEW: &str = "2026-07-01 00:00:00";

    /// A finished Run `id` with a task, a Dispatch whose worker is in terminal `term_<id>`, mail and a gate.
    fn add(state: &mut State, id: &str) {
        let id = id.to_owned();
        state.runs.push(Run {
            id: id.clone(),
            coordinator_handle: Some(format!("coordinator_{id}")),
            created_at: OLD.to_owned(),
            updated_at: OLD.to_owned(),
            ..Run::default()
        });
        state.tasks.push(Task {
            id: format!("task_{id}"),
            run_id: id.clone(),
            status: "completed".to_owned(),
            created_at: OLD.to_owned(),
            ..Task::default()
        });
        state.dispatches.push(Dispatch {
            id: format!("ctx_{id}"),
            run_id: id.clone(),
            task_id: format!("task_{id}"),
            assignee_handle: format!("term_{id}"),
            status: "completed".to_owned(),
            dispatched_at: OLD.to_owned(),
            worker: Some(Worker {
                own_terminal: true,
                ..Worker::default()
            }),
            ..Dispatch::default()
        });
        state.messages.push(Message {
            id: format!("msg_{id}"),
            run_id: Some(id.clone()),
            to_handle: format!("reader_{id}"),
            created_at: OLD.to_owned(),
            ..Message::default()
        });
        state.gates.push(Gate {
            id: format!("gate_{id}"),
            run_id: id,
            status: "resolved".to_owned(),
            created_at: OLD.to_owned(),
            ..Gate::default()
        });
    }

    #[test]
    fn a_settled_run_is_forgotten_after_a_day_unless_something_of_it_is_there() {
        let mut state = State::default();
        let kept = [
            "coordinator",
            "task",
            "fresh",
            "dispatch",
            "worker",
            "mail",
            "gate",
            "home",
        ];
        add(&mut state, "settled");
        for id in kept {
            add(&mut state, id);
        }
        let at = |id: &str| kept.iter().position(|k| *k == id).expect("kept") + 1;
        "ready".clone_into(&mut state.tasks[at("task")].status);
        NEW.clone_into(&mut state.messages[at("fresh")].created_at);
        "dispatched".clone_into(&mut state.dispatches[at("dispatch")].status);
        "pending".clone_into(&mut state.gates[at("gate")].status);
        state.runs[at("home")].home = Some("scout".to_owned());
        let live = |handle: &str, _: &str| {
            matches!(
                handle,
                "coordinator_coordinator" | "term_worker" | "reader_mail"
            )
        };

        assert!(prune(&mut state, CUTOFF, &live));
        let runs: Vec<&str> = state.runs.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(runs, kept);
        let counts = [
            state.tasks.len(),
            state.dispatches.len(),
            state.messages.len(),
            state.gates.len(),
        ];
        assert_eq!(counts, [kept.len(); 4]);
        assert!(!prune(&mut state, CUTOFF, &live));
    }
}
