//! A message to a worker that finished becomes its next task, on that same worker: in its terminal while its agent
//! runs, in its saved conversation once that is closed, or with a fresh agent that is told what was done before.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/main/runtime/rpc/methods/orchestration/messaging/worker-follow-up.ts`, `worker-follow-up-item.ts`,
//! `send-dispatch-target.ts`, `worker/follow-up/worker-follow-up-choice.ts`, `worker-earlier-work.ts` and
//! `src/main/runtime/orchestration/db/dispatch-context/worker-follow-up-plan.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::Path;

use orcxide_core::resume_arguments;
use serde_json::json;

use super::state::{Dispatch, State};
use super::workers::{self, FollowUp};
use super::world::World;
use super::{Call, Failure, Reply, text_or_file};
use crate::status::session_file;

/// The messages that can give a finished worker its next task.
const TYPES: [&str; 3] = ["status", "dispatch", "handoff"];
const EARLIER: usize = 2_000;

/// Where a message to a Dispatch goes.
pub enum Target {
    /// To this Dispatch, as mail.
    Deliver(String),
    /// It was given to the worker as its next task.
    Started(Reply),
}

/// The last of the follow-ups that began with `dispatch`.
fn latest<'a>(state: &'a State, dispatch: &'a Dispatch) -> &'a Dispatch {
    let mut at = dispatch;
    // Each step goes to a later one, so this ends.
    for _ in 0..state.dispatches.len() {
        let next = state
            .dispatches
            .iter()
            .rev()
            .find(|d| d.follow_up_of.as_deref() == Some(at.id.as_str()));
        match next {
            Some(next) => at = next,
            None => break,
        }
    }
    at
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(EARLIER) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// The earlier task and report, for a fresh agent that cannot reopen the conversation.
fn earlier_work(state: &State, latest: &Dispatch) -> String {
    let mut lines =
        vec!["Earlier work on this worker (its conversation could not be reopened):".to_owned()];
    if let Some(task) = state.task(&latest.task_id) {
        lines.push(format!("Earlier task: {}", clip(&task.spec)));
        if let Some(report) = &task.result {
            let outcome = if task.status == "completed" {
                "succeeded"
            } else {
                "failed"
            };
            lines.push(format!("Its report ({outcome}): {}", clip(report)));
        }
    }
    lines.join("\n")
}

/// Refuse `--item` for a worker that has worked for another one.
fn same_item(world: &World, state: &State, latest: &Dispatch, item: &str) -> Result<(), Failure> {
    let Some(items) = &world.environment.items else {
        return Ok(());
    };
    let number: Option<u64> = item.trim().parse().ok();
    let list = items.list().map_err(Failure::runtime)?;
    let mut at = Some(latest);
    while let Some(dispatch) = at {
        if list
            .iter()
            .any(|other| Some(other.number) != number && other.links.contains(&dispatch.id))
        {
            return Err(Failure::argument(format!(
                "This worker has worked for another item, so it can't take work for item {}. Start a new worker \
                 for it, without --terminal: `orcxide orchestration worker-start --item {}`. Nothing was sent.",
                item.trim(),
                item.trim()
            )));
        }
        at = dispatch
            .follow_up_of
            .as_deref()
            .and_then(|id| state.dispatch(id));
    }
    Ok(())
}

/// What `send --to dispatch:<id>` does with a message to a Dispatch.
#[allow(clippy::too_many_lines)]
pub fn route(world: &World, call: &Call, id: &str, sender: &str) -> Result<Target, Failure> {
    let kind = call.optional("type").unwrap_or("status");
    let item = call.optional("item");
    let item_refused = |running: bool| {
        let steer = if running {
            " Omit --item to message this running worker now."
        } else {
            ""
        };
        Failure::argument(format!(
            "--item gives a finished worker on this computer a follow-up for that item, and this one can't take one \
             now: it is still working, runs on another computer, or another send just gave it work. Wait for its \
             report, or start a new one without --terminal, with `orchestration worker-start --item <n>`.{steer} \
             Nothing was sent."
        ))
    };
    let state = world.read()?;
    let deliver = |to: &str| match item {
        None => Ok(Target::Deliver(to.to_owned())),
        Some(_) => Err(item_refused(true)),
    };
    let Some(addressed) = state.dispatch(id) else {
        return deliver(id);
    };
    if addressed.is_active() {
        return deliver(id);
    }
    let latest = latest(&state, addressed);
    let Some(worker) = latest.worker.as_ref() else {
        return deliver(&latest.id);
    };
    if latest.is_active() || !TYPES.contains(&kind) {
        return deliver(&latest.id);
    }
    if call.has("file") {
        return Err(Failure::argument(
            "--file goes with --to bot:<name> --item <n>. A worker's new work names its files in --body. Nothing \
             was sent.",
        ));
    }
    if let Some(item) = item {
        same_item(world, &state, latest, item)?;
    }
    if !Path::new(&worker.directory).is_dir() {
        return Err(Failure::new(
            "worker_workspace_gone",
            format!(
                "The workspace Dispatch {}'s worker ran in was removed; start a new worker with worker-start. No \
                 effects were applied.",
                latest.id
            ),
        ));
    }
    let subject = call.required("subject")?;
    let body = text_or_file(call, "body")?.unwrap_or_default();
    let mut spec = if body.is_empty() {
        subject.to_owned()
    } else {
        body
    };
    // Its agent still runs in its terminal.
    let open = workers::terminal_of(&latest.assignee_handle).filter(|&terminal| {
        !worker.released
            && latest.daemon == world.terminals.daemon()
            && world.terminals.alive(terminal)
            && !world.terminals.exited(terminal)
    });
    let session = worker
        .status_file
        .as_deref()
        .and_then(|file| fs::read_to_string(session_file(Path::new(file))).ok())
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && !resume_arguments(&worker.agent, id).is_empty());
    let (delivery, terminal) = match (open, &session) {
        (Some(_), _) => ("follow_up", Some(latest.assignee_handle.clone())),
        (None, Some(_)) => ("reopened", None),
        (None, None) => {
            if worker.agent.is_empty() {
                return Err(Failure::new(
                    "worker_not_restartable",
                    "That worker can't be started again; start a new one with worker-start.",
                ));
            }
            spec = format!("{spec}\n\n{}", earlier_work(&state, latest));
            ("started_fresh", None)
        }
    };
    let mut words = vec![
        format!("--run={}", latest.run_id),
        format!("--from={sender}"),
        format!("--spec={spec}"),
        format!("--task-title={subject}"),
    ];
    if let Some(handle) = terminal {
        words.push(format!("--terminal={handle}"));
    } else {
        words.push(format!("--agent={}", worker.agent));
        if let Some(model) = &worker.model {
            words.push(format!("--model={model}"));
        }
    }
    for flag in ["item", "retry-request"] {
        if let Some(value) = call.optional(flag) {
            words.push(format!("--{flag}={value}"));
        }
    }
    let follow = FollowUp {
        of: latest.id.clone(),
        resume: (delivery == "reopened").then_some(session).flatten(),
    };
    let directory = worker.directory.clone();
    let started = super::called("orchestration worker-start", Path::new(&directory), &words)?;
    let mut reply = workers::start_following(world, &started, Some(&follow))?;
    reply.result["delivery"] = json!(delivery);
    reply.result["followUpOf"] = json!(follow.of);
    reply.text = format!("Follow-up of {} ({delivery})\n{}", follow.of, reply.text);
    Ok(Target::Started(reply))
}
