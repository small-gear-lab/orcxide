//! `run-create`, `run-use`, `run-current`, `run-list`, `run-show` and `reset`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/orchestration/runs/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;

use serde_json::json;

use super::state::{Run, State, generated_id, now};
use super::world::World;
use super::{Call, Failure, Reply, confirmed, handover};

pub fn no_run(id: &str) -> Failure {
    Failure::new("run_not_found", format!("Run {id} was not found."))
}

/// The Run of `--run`, else the one that the caller coordinates.
pub fn chosen(world: &World, state: &State, call: &Call) -> Result<String, Failure> {
    if let Some(id) = call.optional("run") {
        return state
            .run(id)
            .map(|run| run.id.clone())
            .ok_or_else(|| no_run(id));
    }
    let handle = world.caller(call, "from")?;
    state
        .bound_run(&handle, &world.terminals.daemon())
        .map(|run| run.id.clone())
        .ok_or_else(|| {
            Failure::new(
                "run_required",
                format!("{handle} coordinates no Run."),
            )
            .next("Run `orcxide orchestration run-create --objective <text>`, or pass --run <run_id>.")
        })
}

/// Make `handle` the coordinator of the Run, and of no other.
pub fn bind(state: &mut State, id: &str, handle: &str, daemon: &str) {
    let chat = state
        .terminals
        .get(handle)
        .filter(|seen| seen.daemon == daemon)
        .and_then(|seen| handover::conversation(&seen.status_file));
    for run in &mut state.runs {
        if run.id == id {
            run.coordinator_handle = Some(handle.to_owned());
            daemon.clone_into(&mut run.daemon);
            run.chat.clone_from(&chat);
            run.home = None;
            run.updated_at = now();
        } else if run.coordinator_handle.as_deref() == Some(handle) {
            run.coordinator_handle = None;
        }
    }
}

pub fn create_run(state: &mut State, objective: &str, handle: &str, daemon: &str) -> Run {
    let id = generated_id("run");
    state.runs.push(Run {
        id: id.clone(),
        objective: objective.to_owned(),
        created_at: now(),
        ..Run::default()
    });
    bind(state, &id, handle, daemon);
    state.run(&id).cloned().unwrap_or_default()
}

fn told(run: &Run) -> String {
    format!(
        "{}  {}\ncoordinator: {}",
        run.id,
        run.objective,
        run.coordinator_handle.as_deref().unwrap_or("none")
    )
}

fn reply(run: &Run) -> Reply {
    Reply {
        result: json!({"run": run}),
        text: told(run),
    }
}

pub fn create(world: &World, call: &Call) -> Result<Reply, Failure> {
    let objective = call.required("objective")?;
    let handle = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    world.mutate(call, "run-create", |state| {
        Ok(reply(&create_run(state, objective, &handle, &daemon)))
    })
}

pub fn resume(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("id")?;
    let handle = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    world.mutate(call, "run-use", |state| {
        if state.run(id).is_none() {
            return Err(no_run(id));
        }
        if let Some(dispatch) = state.dispatch_of(&handle, &daemon)
            && dispatch.is_active()
            && dispatch.run_id == id
        {
            return Err(Failure::new(
                "consumer_fenced",
                "A worker cannot bind its own Run.",
            ));
        }
        bind(state, id, &handle, &daemon);
        state.run(id).map(reply).ok_or_else(|| no_run(id))
    })
}

pub fn current(world: &World, call: &Call) -> Result<Reply, Failure> {
    let handle = world.caller(call, "from")?;
    let state = world.read()?;
    Ok(state
        .bound_run(&handle, &world.terminals.daemon())
        .map_or_else(
            || Reply {
                result: json!({"run": null}),
                text: "No Run is bound to this coordinator.".to_owned(),
            },
            reply,
        ))
}

/// The newest first, a page at a time; the cursor is the id that ended the page before.
pub fn list(world: &World, call: &Call) -> Result<Reply, Failure> {
    let limit = call.positive("limit")?.map_or(20, |n| n.min(100));
    let limit = usize::try_from(limit).unwrap_or(100);
    let state = world.read()?;
    let mut runs = state.runs.iter().rev().peekable();
    if let Some(cursor) = call.optional("cursor") {
        if state.run(cursor).is_none() {
            return Err(Failure::argument("Invalid --cursor"));
        }
        while runs.next_if(|run| run.id != cursor).is_some() {}
        runs.next();
    }
    let page: Vec<&Run> = runs.by_ref().take(limit).collect();
    let next = runs
        .peek()
        .and_then(|_| page.last())
        .map(|run| run.id.clone());
    let mut text = if page.is_empty() {
        "No Runs.".to_owned()
    } else {
        page.iter()
            .map(|run| format!("{}  {}", run.id, run.objective))
            .collect::<Vec<_>>()
            .join("\n")
    };
    if let Some(next) = &next {
        let _ = write!(text, "\nMore: --cursor {next}");
    }
    Ok(Reply {
        result: json!({"runs": page, "nextCursor": next}),
        text,
    })
}

pub fn show(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("id")?;
    let state = world.read()?;
    state.run(id).map(reply).ok_or_else(|| no_run(id))
}

/// Delete one scope of the state. Orca does so at once; orcxide asks for `--force`, saying what would be lost.
pub fn reset(world: &World, call: &Call) -> Result<Reply, Failure> {
    let scopes: Vec<&str> = ["all", "tasks", "messages"]
        .into_iter()
        .filter(|scope| call.has(scope))
        .collect();
    let [scope] = scopes[..] else {
        return Err(Failure::argument(
            "Choose exactly one reset scope: --all, --tasks, or --messages.",
        ));
    };
    world.mutate(call, "reset", |state| {
        let tasks = (
            state.tasks.len(),
            state.dispatches.iter().filter(|d| d.is_active()).count(),
            state.gates.len(),
        );
        let mut lost = Vec::new();
        if scope != "messages" && (tasks.0 > 0 || tasks.2 > 0) {
            lost.push(format!(
                "{} task(s) with their results and dispatches ({} still active, whose workers could not report) \
                 and {} decision gate(s)",
                tasks.0, tasks.1, tasks.2
            ));
        }
        if scope != "tasks" && !state.messages.is_empty() {
            let unread = state.messages.iter().filter(|m| m.read == 0).count();
            lost.push(format!("{} message(s), {unread} unread", state.messages.len()));
        }
        if scope == "all" && !state.runs.is_empty() {
            lost.push(format!("{} Run(s)", state.runs.len()));
        }
        if !lost.is_empty() {
            confirmed(call, &lost.join("; "))?;
        }
        if scope != "messages" {
            state.tasks.clear();
            state.dispatches.clear();
            state.gates.clear();
            state.approvals.clear();
            state.bound.clear();
        }
        if scope != "tasks" {
            state.messages.clear();
        }
        if scope == "all" {
            state.runs.clear();
            state.receipts.clear();
        }
        Ok(Reply {
            result: json!({"reset": scope}),
            text: format!("Reset {scope}."),
        })
    })
}

/// Whether a request of `--retry-request` took effect.
pub fn request_show(world: &World, call: &Call) -> Result<Reply, Failure> {
    let request = call.required("request")?;
    let state = world.read()?;
    Ok(state.receipts.get(request).map_or_else(
        || Reply {
            result: json!({"request": request, "state": "absent"}),
            text: format!("{request}: absent"),
        },
        |(command, result, _)| Reply {
            result: json!({"request": request, "state": "completed", "method": command, "result": result}),
            text: format!("{request}: completed (orchestration {command})"),
        },
    ))
}
