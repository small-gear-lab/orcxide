//! `dispatch`, `dispatch-show` and `brief`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/cli/orchestration/dispatches/dispatch-handlers.ts`, `db/dispatch-context/dispatch-context-store.ts` and
//! `src/shared/orchestration/workers/nested-worker-depth.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::json;

use super::preamble::preamble;
use super::state::{Dispatch, State, generated_id, now};
use super::world::World;
use super::{Call, Failure, Reply, runs, tasks};

/// Give a ready task to the terminal `to`, on behalf of `from`.
pub fn create_dispatch(
    state: &mut State,
    task_id: &str,
    to: &str,
    from: Option<&str>,
    daemon: &str,
    max_depth: u32,
) -> Result<Dispatch, Failure> {
    let task = state.task(task_id).ok_or_else(|| tasks::no_task(task_id))?;
    if task.status != "ready" {
        return Err(Failure::new(
            "task_not_startable",
            format!(
                "Task {task_id} is {}; only ready tasks can be dispatched",
                task.status
            ),
        ));
    }
    let run = task.run_id.clone();
    if let Some(busy) = state.dispatch_of(to, daemon).filter(|d| d.is_active()) {
        return Err(Failure::new(
            "terminal_busy",
            format!(
                "Terminal {to} already has an active dispatch ({} for task {})",
                busy.id, busy.task_id
            ),
        ));
    }
    let depth = from
        .and_then(|from| state.dispatch_of(from, daemon))
        .filter(|d| d.is_active())
        .map_or(0, |d| d.depth)
        + 1;
    if depth > max_depth {
        return Err(Failure::new(
            "nested_worker_depth_exceeded",
            format!(
                "Workers can nest at most {max_depth} level(s) deep, so this worker can't start another \
                 (depth {depth}). Finish this task here."
            ),
        )
        .next("Finish the task in this terminal instead of starting another worker.")
        .next("To allow deeper nesting, ask the user to raise the worker nesting limit in the settings of orcxide."));
    }
    let failures = state
        .dispatches
        .iter()
        .filter(|d| d.task_id == task_id)
        .map(|d| d.failure_count)
        .max()
        .unwrap_or(0);
    let dispatch = Dispatch {
        id: generated_id("ctx"),
        run_id: run,
        task_id: task_id.to_owned(),
        assignee_handle: to.to_owned(),
        daemon: daemon.to_owned(),
        status: "dispatched".to_owned(),
        failure_count: failures,
        depth,
        dispatched_at: now(),
        ..Dispatch::default()
    };
    state.dispatches.push(dispatch.clone());
    state.set_task(task_id, "dispatched", None);
    Ok(dispatch)
}

/// The preamble and task of a Dispatch.
pub fn brief_of(state: &State, dispatch: &Dispatch) -> String {
    let spec = state
        .task(&dispatch.task_id)
        .map_or("", |task| task.spec.as_str());
    preamble(
        &dispatch.task_id,
        &dispatch.id,
        &dispatch.assignee_handle,
        spec,
    )
}

/// Type the preamble and task into the terminal of the worker; when that fails, the attempt is given up.
fn inject(world: &World, id: &str, to: &str, text: &str) -> Result<(), Failure> {
    let typed = to
        .strip_prefix("term_")
        .and_then(|number| number.parse().ok())
        .ok_or_else(|| format!("{to} is not the handle of a terminal"))
        .and_then(|number| world.terminals.enter(number, text));
    typed.map_err(|error| {
        let given_up = world.change(|state| {
            state.fail_dispatch(id, &error);
            Ok(())
        });
        given_up.err().unwrap_or_else(|| Failure::runtime(error))
    })
}

pub fn dispatch(world: &World, call: &Call) -> Result<Reply, Failure> {
    let task = call.required("task")?;
    let to = call.required("to")?;
    let daemon = world.terminals.daemon();
    let from = world.caller(call, "from").ok();
    if call.has("dry-run") {
        let state = world.read()?;
        let spec = &state.task(task).ok_or_else(|| tasks::no_task(task))?.spec;
        let text = preamble(task, "ctx_dryrun", to, spec);
        return Ok(Reply {
            result: json!({"dryRun": true, "preamble": text}),
            text,
        });
    }
    let depth = world.settings.depth();
    let mut typed = None;
    let reply = world.mutate(call, "dispatch", |state| {
        if let Some(run) = call.optional("run")
            && state.task(task).is_some_and(|t| t.run_id != run)
        {
            return Err(Failure::argument(format!(
                "Task {task} is not in run {run}"
            )));
        }
        let dispatch = create_dispatch(state, task, to, from.as_deref(), &daemon, depth)?;
        if let Some(bot) = &world.environment.bot {
            for made in state.dispatches.iter_mut().filter(|d| d.id == dispatch.id) {
                made.bot = Some(bot.clone());
            }
        }
        let brief = brief_of(state, &dispatch);
        let mut text = format!("Dispatched {task} -> {} [{}]", dispatch.id, dispatch.status);
        let mut result = json!({"dispatch": dispatch});
        if call.has("return-preamble") {
            text = format!("{text}\n\n--- Preamble ---\n{brief}");
            result["preamble"] = brief.clone().into();
        }
        if call.has("inject") {
            typed = Some((dispatch.id, brief));
        }
        Ok(Reply { result, text })
    })?;
    if let Some((id, brief)) = typed {
        inject(world, &id, to, &brief)?;
    }
    Ok(reply)
}

pub fn show(world: &World, call: &Call) -> Result<Reply, Failure> {
    let task = call.required("task")?;
    let state = world.read()?;
    if state.task(task).is_none() {
        return Err(tasks::no_task(task));
    }
    let Some(dispatch) = state.latest_dispatch(task) else {
        return Ok(Reply {
            result: json!({"dispatch": null}),
            text: format!("Task {task} has not been dispatched."),
        });
    };
    let mut result = json!({"dispatch": dispatch});
    let mut text = format!(
        "{} task={} [{}]",
        dispatch.id, dispatch.task_id, dispatch.status
    );
    if call.has("preamble") {
        text = brief_of(&state, dispatch);
        result["preamble"] = text.clone().into();
    }
    Ok(Reply { result, text })
}

pub fn brief(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("dispatch")?;
    let state = world.read()?;
    let dispatch = state.dispatch(id).ok_or_else(|| {
        Failure::new(
            "dispatch_not_found",
            format!("Dispatch {id} was not found."),
        )
    })?;
    // The Run has to be there still, as the brief speaks for its coordinator.
    state
        .run(&dispatch.run_id)
        .ok_or_else(|| runs::no_run(&dispatch.run_id))?;
    let text = brief_of(&state, dispatch);
    Ok(Reply {
        result: json!({"dispatchId": id, "preamble": text}),
        text,
    })
}
