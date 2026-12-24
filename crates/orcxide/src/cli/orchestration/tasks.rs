//! `task-create`, `task-list` and `task-update`, and the decision gates.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/cli/orchestration/tasks/`, `src/cli/orchestration/gates/gate-handlers.ts`, `db/tasks/task-store.ts` and
//! `db/decision-gates/decision-gate-store.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::state::{Dispatch, Gate, State, TASK_STATUSES, Task, generated_id, now};
use super::world::World;
use super::{Call, Failure, Reply, runs, text_or_file};

/// How long a progress note may be.
const NOTE_LIMIT: usize = 500;

pub fn no_task(id: &str) -> Failure {
    Failure::new("task_not_found", format!("Task not found: {id}"))
}

fn strings(call: &Call, flag: &str) -> Result<Vec<String>, Failure> {
    call.optional(flag).map_or_else(
        || Ok(Vec::new()),
        |value| {
            serde_json::from_str(value)
                .map_err(|_| Failure::argument(format!("--{flag} must be a JSON array of strings")))
        },
    )
}

/// The task that `--spec` and its friends ask for, in the Run.
pub fn create_task(state: &mut State, call: &Call, run: &str) -> Result<Task, Failure> {
    let spec =
        text_or_file(call, "spec")?.ok_or_else(|| Failure::argument("Missing required --spec"))?;
    let deps = strings(call, "deps")?;
    let parent = call.optional("parent").map(str::to_owned);
    for (kind, id) in deps
        .iter()
        .map(|id| ("Dependency", id))
        .chain(parent.iter().map(|id| ("Parent", id)))
    {
        if state.task(id).is_none_or(|task| task.run_id != run) {
            return Err(Failure::argument(format!(
                "{kind} task {id} must belong to run {run}"
            )));
        }
    }
    let status = if state.unmet_dependencies(&deps) {
        "pending"
    } else {
        "ready"
    };
    let task = Task {
        id: generated_id("task"),
        run_id: run.to_owned(),
        parent_id: parent,
        given_title: call.optional("task-title").map(str::to_owned),
        display_name: call.optional("display-name").map(str::to_owned),
        spec,
        status: status.to_owned(),
        deps,
        created_at: now(),
        ..Task::default()
    };
    state.tasks.push(task.clone());
    Ok(task)
}

pub fn create(world: &World, call: &Call) -> Result<Reply, Failure> {
    world.mutate(call, "task-create", |state| {
        let run = runs::chosen(world, state, call)?;
        let task = create_task(state, call, &run)?;
        Ok(Reply {
            text: format!("Created {} [{}]", task.id, task.status),
            result: json!({"task": task}),
        })
    })
}

fn status_flag<'a>(call: &'a Call) -> Result<Option<&'a str>, Failure> {
    let status = call.optional("status");
    if status.is_some_and(|status| !TASK_STATUSES.contains(&status)) {
        return Err(Failure::argument(format!(
            "Invalid --status. Valid values: {}.",
            TASK_STATUSES.join(", ")
        )));
    }
    Ok(status)
}

pub fn list(world: &World, call: &Call) -> Result<Reply, Failure> {
    let wanted = if call.has("ready") {
        Some("ready")
    } else {
        status_flag(call)?
    };
    let state = world.read()?;
    let run = runs::chosen(world, &state, call).ok();
    if run.is_none() && call.has("run") {
        return Err(runs::no_run(call.optional("run").unwrap_or_default()));
    }
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for task in &state.tasks {
        if run.as_deref().is_some_and(|run| run != task.run_id)
            || wanted.is_some_and(|wanted| wanted != task.status)
        {
            continue;
        }
        let mut row = json!(task);
        if let Some(dispatch) = state.latest_dispatch(&task.id).filter(|d| d.is_active()) {
            row["dispatch_id"] = Value::from(dispatch.id.clone());
            row["assignee_handle"] = Value::from(dispatch.assignee_handle.clone());
        }
        if call.has("brief") {
            let spec = task.spec.split_whitespace().collect::<Vec<_>>().join(" ");
            row["spec_truncated"] = Value::from(spec.chars().count() > 160);
            row["spec"] = Value::from(spec.chars().take(160).collect::<String>());
        }
        rows.push(row);
        lines.push(format!("{}  [{}]  {}", task.id, task.status, task.title()));
    }
    let text = if lines.is_empty() {
        "No tasks.".to_owned()
    } else {
        lines.join("\n")
    };
    Ok(Reply {
        result: json!({"count": rows.len(), "tasks": rows, "runId": run}),
        text,
    })
}

/// A worker's passive progress on its active Dispatch.
fn note(world: &World, call: &Call, note: &str) -> Result<Reply, Failure> {
    if call.has("id") || call.has("status") {
        return Err(Failure::argument(
            "--note records progress on your active Dispatch: omit --id and --status.",
        ));
    }
    if note.chars().count() > NOTE_LIMIT {
        return Err(Failure::argument(format!(
            "--note must be at most {NOTE_LIMIT} characters"
        )));
    }
    let handle = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    world.mutate(call, "task-update", |state| {
        let dispatch = state
            .dispatch_of(&handle, &daemon)
            .filter(|d| d.is_active())
            .map(|d| d.id.clone())
            .ok_or_else(|| {
                Failure::new(
                    "dispatch_inactive",
                    format!("{handle} has no active Dispatch."),
                )
            })?;
        let at = now();
        let mut task = String::new();
        for found in state.dispatches.iter_mut().filter(|d| d.id == dispatch) {
            found.note = Some(note.to_owned());
            found.noted_at = Some(at.clone());
            task.clone_from(&found.task_id);
        }
        let status = state.task(&task).map_or_default(|t| t.status.clone());
        Ok(Reply {
            text: format!("Noted on {task}."),
            result: json!({"task": {"id": task, "status": status}, "dispatchId": dispatch,
                "progressNote": note, "progressUpdatedAt": at}),
        })
    })
}

pub fn update(world: &World, call: &Call) -> Result<Reply, Failure> {
    if let Some(text) = match call.optional("note-file") {
        Some(_) => text_or_file(call, "note")?,
        None => call.optional("note").map(str::to_owned),
    } {
        return note(world, call, &text);
    }
    let id = call.required("id")?;
    let status =
        status_flag(call)?.ok_or_else(|| Failure::argument("Missing required --status"))?;
    let reply = world.mutate(call, "task-update", |state| {
        let task = state.task(id).ok_or_else(|| no_task(id))?;
        if call.optional("run").is_some_and(|run| run != task.run_id) {
            return Err(no_task(id));
        }
        let active = state.latest_dispatch(id).is_some_and(Dispatch::is_active);
        if status == "dispatched" && !active {
            return Err(Failure::argument(format!(
                "Task {id} has no active Dispatch; use orchestration dispatch or worker-start."
            )));
        }
        state.set_task(id, status, call.optional("result"));
        let task = state.task(id).cloned().unwrap_or_default();
        Ok(Reply {
            text: format!("{} [{}]", task.id, task.status),
            result: json!({"task": task}),
        })
    })?;
    Ok(reply)
}

pub fn gate_create(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("task")?;
    let question = call.required("question")?;
    let options = strings(call, "options")?;
    world.mutate(call, "gate-create", |state| {
        let run = state.task(id).ok_or_else(|| no_task(id))?.run_id.clone();
        if let Some(active) = state
            .latest_dispatch(id)
            .filter(|d| d.is_active() && d.worker.is_some())
        {
            return Err(Failure::new(
                "task_not_startable",
                format!(
                    "Task {id} cannot open a gate while supervised Dispatch {} is active; stop or settle its worker first.",
                    active.id
                ),
            ));
        }
        let gate = Gate {
            id: generated_id("gate"),
            run_id: run,
            task_id: id.to_owned(),
            question: question.to_owned(),
            options,
            status: "pending".to_owned(),
            created_at: now(),
            ..Gate::default()
        };
        state.set_task(id, "blocked", None);
        state.gates.push(gate.clone());
        Ok(Reply {
            text: format!("Created {} blocking {id}", gate.id),
            result: json!({"gate": gate}),
        })
    })
}

pub fn gate_resolve(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("id")?;
    let resolution = call.required("resolution")?;
    world.mutate(call, "gate-resolve", |state| {
        let gate = state
            .gates
            .iter_mut()
            .find(|gate| gate.id == id)
            .ok_or_else(|| Failure::new("gate_not_found", format!("Gate {id} was not found.")))?;
        if gate.status == "pending" {
            "resolved".clone_into(&mut gate.status);
            gate.resolution = Some(resolution.to_owned());
            gate.resolved_at = Some(now());
        } else if gate.resolution.as_deref() != Some(resolution) {
            return Err(Failure::new(
                "answer_conflict",
                format!(
                    "Gate {id} is already {} with resolution: {}",
                    gate.status,
                    gate.resolution.as_deref().unwrap_or_default()
                ),
            ));
        }
        let gate = gate.clone();
        let task = &gate.task_id;
        let open = state
            .gates
            .iter()
            .any(|g| &g.task_id == task && g.status == "pending");
        if !open
            && let Some(deps) = state
                .task(task)
                .filter(|t| t.status == "blocked")
                .map(|t| t.deps.clone())
        {
            let next = if state.unmet_dependencies(&deps) {
                "pending"
            } else {
                "ready"
            };
            state.set_task(task, next, None);
        }
        Ok(Reply {
            text: format!("Resolved {id}"),
            result: json!({"gate": gate}),
        })
    })
}

pub fn gate_list(world: &World, call: &Call) -> Result<Reply, Failure> {
    let state = world.read()?;
    let run = runs::chosen(world, &state, call).ok();
    if run.is_none() && call.has("run") {
        return Err(runs::no_run(call.optional("run").unwrap_or_default()));
    }
    let gates: Vec<&Gate> = state
        .gates
        .iter()
        .filter(|g| run.as_deref().is_none_or(|run| run == g.run_id))
        .filter(|g| call.optional("task").is_none_or(|task| task == g.task_id))
        .filter(|g| {
            call.optional("status")
                .is_none_or(|status| status == g.status)
        })
        .collect();
    let text = if gates.is_empty() {
        "No gates.".to_owned()
    } else {
        gates
            .iter()
            .map(|g| format!("{}  [{}]  {}  {}", g.id, g.status, g.task_id, g.question))
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(Reply {
        result: json!({"count": gates.len(), "gates": gates}),
        text,
    })
}
