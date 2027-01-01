// Ported from Orca (https://github.com/stablyai/orca), commit b776a4d281:
//   src/main/runtime/rpc/methods/orchestration/worker/start/readiness/ (the wait, its deadline and what is answered)
//   src/main/runtime/orchestration/workers/turn-stops/worker-turn-stop-wording.ts (a start that waits or fails)
//   src/shared/orchestration/orchestration-timing-budgets.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Waiting for the agent of a new worker to take its task: `worker-start` waits up to `--timeout-ms`, and the daemon
//! goes on waiting after that.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::state::{Dispatch, Message, State};
use super::world::World;
use crate::blocked_screen::{self, Blocked};

/// How long `worker-start` waits for the agent unless `--timeout-ms` says otherwise, in milliseconds.
pub(super) const TIMEOUT: u64 = 60_000;
/// How long after its launch an agent may take to become ready before its start fails, in seconds.
pub(super) const DEADLINE: i64 = 10 * 60;
/// For how long the screen of an agent that reports nothing stays as it is before it counts as ready.
const SETTLED: Duration = Duration::from_secs(3);
/// How many lines of its screen go with what is said of a start.
const SCREEN: u64 = 15;
/// The stage of a start that waits for its agent.
pub(super) const STAGE: &str = "awaiting_agent";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seen {
    Ready,
    /// Not yet; with the dialog that only a person answers.
    Waiting(Option<Blocked>),
    /// Its program ended.
    Ended,
}

/// What the agent of `agent` in terminal `id` is found to be. `still` says that its screen has been as it is for a
/// while, which is all that tells of an agent that reports nothing.
pub(super) fn look(world: &World, id: u64, agent: &str, still: bool) -> Seen {
    if world.terminals.exited(id) || !world.terminals.alive(id) {
        return Seen::Ended;
    }
    match world.terminals.state(id).as_deref() {
        Some("failed") => return Seen::Ended,
        Some("running") => {}
        // Its hooks say that it took the task, or there is nothing to wait on.
        _ => return Seen::Ready,
    }
    let screen = world.terminals.read(id, SCREEN * 3).unwrap_or_default();
    if let Some(blocked) = blocked_screen::of(&screen) {
        return Seen::Waiting(Some(blocked));
    }
    if still && !screen.trim().is_empty() && !world.terminals.reports(agent) {
        Seen::Ready
    } else {
        Seen::Waiting(None)
    }
}

/// Wait up to `timeout` for the agent, and no longer once a person has to answer it.
pub(super) fn wait(world: &World, id: u64, agent: &str, timeout: Duration) -> Seen {
    let started = Instant::now();
    let (mut screen, mut since) = (String::new(), Instant::now());
    loop {
        let now = world.terminals.read(id, SCREEN * 3).unwrap_or_default();
        if now != screen {
            (screen, since) = (now, Instant::now());
        }
        let seen = look(world, id, agent, since.elapsed() >= SETTLED);
        if seen != Seen::Waiting(None) || started.elapsed() >= timeout {
            return seen;
        }
        thread::sleep(world.pause.min(timeout));
    }
}

pub(super) fn screen(world: &World, id: u64) -> Option<String> {
    let screen = world.terminals.read(id, SCREEN).ok()?;
    let screen = screen.trim_end();
    (!screen.is_empty()).then(|| screen.to_owned())
}

fn time(at: i64) -> String {
    jiff::Timestamp::from_second(at).map_or_else(|_| String::new(), |at| at.to_string())
}

/// What `worker-start` answers when its agent is not ready yet.
#[allow(clippy::option_if_let_else)] // Two messages read better side by side.
pub(super) fn pending(
    world: &World,
    dispatch: &Dispatch,
    terminal: u64,
    ready_by: i64,
    blocked: Option<Blocked>,
) -> (Value, String) {
    let (handle, id, task) = (&dispatch.assignee_handle, &dispatch.id, &dispatch.task_id);
    let by = time(ready_by);
    let next = match blocked {
        Some(blocked) => format!(
            "Worker {handle} (Dispatch {id}) is live, but its agent is waiting on a screen only a person can answer \
             ({}); you'll get a separate message with that screen. The agent takes the task once it is answered, and \
             the start fails if it isn't ready by {by}. Carry on with other work or end your turn; a new start would \
             stop at the same screen.",
            blocked.id()
        ),
        None => format!(
            "Worker {handle} (Dispatch {id}) is live, but its agent isn't ready yet. The agent takes the task once it \
             is, and you're told when it reports; if it isn't ready by {by}, the start fails and you're told then. \
             Carry on with other work or end your turn; starting this task again would run it twice. If you think \
             this launch has hung, because its screen (`orcxide terminal read --terminal {handle} --screen`) shows \
             something a fresh start would fix, stop it with `orcxide orchestration worker-stop --dispatch {id}` and \
             retry it with `orcxide orchestration worker-start --task {task} --retry-of {id}`."
        ),
    };
    let mut result = json!({
        "runId": dispatch.run_id,
        "taskId": task,
        "dispatchId": id,
        "state": "starting",
        "stage": STAGE,
        "readyBy": by,
        "nextCommands": [
            format!("orcxide orchestration worker-show --dispatch {id} --json"),
            format!("orcxide terminal read --terminal {handle} --screen"),
            format!("orcxide orchestration worker-stop --dispatch {id} --json"),
        ],
        "next": next,
    });
    if let Some(blocked) = blocked {
        result["blockedReason"] = json!(blocked.id());
    }
    if let Some(screen) = screen(world, terminal) {
        result["screen"] = json!(screen);
    }
    (result, next)
}

fn post(state: &mut State, dispatch: &Dispatch, reason: &str, subject: &str, body: String) {
    let payload =
        json!({"taskId": dispatch.task_id, "dispatchId": dispatch.id, "stopReason": reason});
    state.post(Message {
        run_id: Some(dispatch.run_id.clone()),
        from_handle: dispatch.address(),
        to_handle: format!("run:{}", dispatch.run_id),
        subject: subject.to_owned(),
        body,
        kind: "escalation".to_owned(),
        priority: "high".to_owned(),
        payload: Some(payload.to_string()),
        ..Message::default()
    });
}

fn with_screen(body: &mut String, screen: Option<&str>) {
    if let Some(screen) = screen {
        body.push_str("\nWorker's screen:\n");
        body.push_str(screen);
    }
}

/// Tell the coordinator, once for each Dispatch, that a person is needed before its worker can start.
pub(super) fn tell_blocked(state: &mut State, id: &str, blocked: Blocked, screen: Option<&str>) {
    let found = state
        .dispatches
        .iter_mut()
        .find(|d| d.id == id && d.is_active());
    let Some(dispatch) = found else {
        return;
    };
    let Some(worker) = &mut dispatch.worker else {
        return;
    };
    let key = "start-blocked".to_owned();
    let Some(ready_by) = worker.ready_by.filter(|_| !worker.told.contains(&key)) else {
        return;
    };
    worker.told.push(key);
    let dispatch = dispatch.clone();
    let mut body = format!(
        "Worker {} needs a person before it can start task {}: its agent is showing {}.\n\
         Tell the user what it shows and ask them to answer it in that terminal; a new start would stop at the same \
         screen. The agent is waited for, and you're told when it reports. If it isn't ready by {}, the start fails \
         and you're told then. Meanwhile, carry on with other work or end your turn.\n\
         If the user doesn't want to, stop it with `orcxide orchestration worker-stop --dispatch {}`.",
        dispatch.assignee_handle,
        dispatch.task_id,
        blocked.screen(),
        time(ready_by),
        dispatch.id
    );
    with_screen(&mut body, screen);
    post(
        state,
        &dispatch,
        "start-blocked",
        "Worker needs a person before it can start",
        body,
    );
}

/// The agent was never ready: the start ends here, and its terminal stays for a look.
pub(super) fn fail(state: &mut State, id: &str, cause: &str, screen: Option<&str>) {
    let waiting = |d: &Dispatch| {
        d.id == id && d.is_active() && d.worker.as_ref().is_some_and(|w| w.state == "starting")
    };
    let Some(dispatch) = state.dispatches.iter().find(|&d| waiting(d)).cloned() else {
        return;
    };
    state.fail_dispatch(id, cause);
    for found in state.dispatches.iter_mut().filter(|d| d.id == id) {
        if let Some(worker) = &mut found.worker {
            "failed".clone_into(&mut worker.state);
            worker.ready_by = None;
        }
    }
    let task = &dispatch.task_id;
    let mut body = format!(
        "Worker {} never became ready for task {task}. {cause}\n\
         Its Dispatch is closed as failed. If you already started this work again, do not start it again. A retry \
         (`orcxide orchestration worker-start --task {task} --retry-of {id}`, with the same placement and agent) starts \
         a new agent, which helps when this one launch hung. If its screen below shows a sign-in, trust or other \
         prompt, or this machine is overloaded, the retry stops at the same place, so tell the user instead.\n\
         Its terminal is left open so you can look; close it with `orcxide orchestration worker-release --dispatch {id}`.",
        dispatch.assignee_handle
    );
    with_screen(&mut body, screen);
    post(
        state,
        &dispatch,
        "never-ready",
        "Worker never became ready",
        body,
    );
}
