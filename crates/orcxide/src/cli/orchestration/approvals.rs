//! The permission prompts of workers: their coordinator is told, and answers with `approve` or `deny`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/main/runtime/orchestration/workers/approvals/`, `workers/turn-stops/worker-approval-text.ts`,
//! `src/main/runtime/rpc/methods/orchestration/access/worker-approval-access.ts` and
//! `worker/worker-approval-answer.ts`; and at commit ac959917b:
//! `src/main/runtime/terminal/wait/claude-open-dialog-hold.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::state::{Approval, Dispatch, Message, State, generated_id};
use super::world::FILE;
use super::world::World;
use super::{Call, Failure, Reply};
use crate::automations::Store;
use crate::status::{self, Status};

/// How long the agent's hook waits for the coordinator; its dialog is there for a person all the while.
pub const HELD: Duration = Duration::from_secs(120);
const DETAIL: usize = 500;
/// The lines at the end of the screen that hold the dialog.
const DIALOG_LINES: u64 = 40;
/// The prompts that are questions to a person, not leave to do something.
const OF_A_PERSON: [&str; 2] = ["AskUserQuestion", "ExitPlanMode"];

/// Claude's permission dialog says "Claude Code will automatically block this request in 1:59, ...": the seconds left.
fn left_on_dialog(screen: &str) -> Option<i64> {
    let (_, after) = screen.split_once("automatically block this request in ")?;
    let (minutes, after) = after.split_once(':')?;
    let seconds = after.get(..2)?;
    Some(minutes.parse::<i64>().ok()? * 60 + seconds.parse::<i64>().ok()?)
}

/// Keep when the dialog of this worker blocks the prompt `id` on its own.
fn note_countdown(world: &World, id: &str) -> Result<(), Failure> {
    let terminal = world.environment.handle.as_deref();
    let Some(terminal) = terminal.and_then(|h| h.strip_prefix("term_")?.parse().ok()) else {
        return Ok(());
    };
    // A screen that cannot be read says nothing.
    let screen = world
        .terminals
        .read(terminal, DIALOG_LINES)
        .unwrap_or_default();
    let Some(left) = left_on_dialog(&screen) else {
        return Ok(());
    };
    let at = jiff::Timestamp::now().as_second() + left;
    world.change(|state| {
        if let Some(approval) = state.approvals.iter_mut().find(|a| a.id == id) {
            approval.expires_at = Some(at);
        }
        Ok(())
    })
}

/// The active supervised Dispatch whose worker runs in this terminal.
fn worker_here<'a>(world: &World, state: &'a State) -> Option<&'a Dispatch> {
    let handle = world.environment.handle.as_deref()?;
    let daemon = world.terminals.daemon();
    state.dispatches.iter().rev().find(|d| {
        d.is_active() && d.worker.is_some() && d.daemon == daemon && d.assignee_handle == handle
    })
}

fn detail(input: &Value) -> String {
    let named = ["command", "file_path", "url", "pattern"]
        .iter()
        .find_map(|field| input[*field].as_str());
    let text = named.map_or_else(|| input.to_string(), str::to_owned);
    text.chars().take(DETAIL).collect()
}

fn payload(dispatch: &Dispatch, approval: &Approval) -> String {
    json!({"v": 1, "approvalId": approval.id, "state": approval.state,
        "worker": {"handle": dispatch.assignee_handle, "dispatchId": dispatch.id, "taskId": dispatch.task_id},
        "summary": {"title": approval.title, "detail": approval.detail},
        "allowedActions": ["allow", "deny"], "outcome": approval.decision.as_ref().map(|decision|
            json!({"decision": decision, "by": approval.by, "reason": approval.reason}))})
    .to_string()
}

/// What the coordinator is told, and what it can do about it.
fn asked(dispatch: &Dispatch, approval: &Approval, may_approve: bool) -> String {
    let (id, handle) = (&dispatch.id, &dispatch.assignee_handle);
    let approve = format!(
        "`orchestration approve --dispatch {id} --prompt {} --reason '<reason>'`",
        approval.id
    );
    let deny = format!(
        "`orchestration deny --dispatch {id} --prompt {} --reason '<what to do instead>'`",
        approval.id
    );
    let how = if may_approve {
        format!(
            "The user has been shown Allow/Deny in the worker's terminal too; whoever answers first wins. You can approve \
             or deny it, with a reason:\n{approve}\n{deny}\nOr leave it for the user and carry on with other work."
        )
    } else {
        format!(
            "No one has been told of this prompt but you. Tell the user that worker {handle} is waiting for permission \
             in its terminal. Don't block on it: carry on with other work. Don't message this worker until then.\n\
             If this is holding up the task, deny it with a reason so the worker continues another way: {deny}."
        )
    };
    format!("{}: {}\n{how}", approval.title, approval.detail)
}

fn tell(state: &mut State, dispatch: &Dispatch, subject: &str, body: String, approval: &Approval) {
    state.post(Message {
        run_id: Some(dispatch.run_id.clone()),
        from_handle: dispatch.address(),
        to_handle: format!("run:{}", dispatch.run_id),
        subject: subject.to_owned(),
        body,
        kind: "escalation".to_owned(),
        priority: "high".to_owned(),
        payload: Some(payload(dispatch, approval)),
        ..Message::default()
    });
}

/// Close a prompt that the coordinator did not answer, and tell it how.
fn close(world: &World, id: &str, by: &str, said: &str) -> Result<(), Failure> {
    world.change(|state| {
        let Some(at) = state
            .approvals
            .iter()
            .position(|a| a.id == id && a.is_open())
        else {
            return Ok(());
        };
        "closed".clone_into(&mut state.approvals[at].state);
        // Once its countdown has run out, the agent has blocked it itself.
        let now = jiff::Timestamp::now().as_second();
        let lapsed = state.approvals[at]
            .expires_at
            .is_some_and(|expires| now + 1 >= expires);
        let by = if lapsed && by != "worker-ended" {
            "auto-denied"
        } else {
            by
        };
        by.clone_into(&mut state.approvals[at].by);
        let approval = state.approvals[at].clone();
        if let Some(dispatch) = state.dispatch(&approval.dispatch_id).cloned() {
            let body = format!(
                "Closed {said}: approval {id} of worker {} ({}).",
                dispatch.assignee_handle, approval.title
            );
            tell(
                state,
                &dispatch,
                "Worker permission prompt closed",
                body,
                &approval,
            );
        }
        Ok(())
    })
}

/// What Claude Code takes from its `PermissionRequest` hook.
fn decision(approval: &Approval) -> Option<String> {
    let decision = match approval.decision.as_deref()? {
        "allow" => json!({"behavior": "allow"}),
        _ => json!({"behavior": "deny", "message": approval.reason}),
    };
    Some(
        json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
            .to_string(),
    )
}

/// Run by the hook of a worker that asks for permission: tell the coordinator, and wait for its answer. Nothing comes
/// back when a person answered first, or nobody did in time.
pub fn hold(world: &World, input: &str, held: Duration) -> Result<Option<String>, Failure> {
    let asked_for: Value = serde_json::from_str(input).unwrap_or_default();
    let tool = asked_for["tool_name"].as_str().unwrap_or_default();
    if tool.is_empty() || OF_A_PERSON.contains(&tool) {
        return Ok(None);
    }
    if worker_here(world, &world.read()?).is_none() {
        return Ok(None);
    }
    let file = world.environment.status_file.as_deref();
    if let Some(file) = file {
        status::report(file, &["waiting".to_owned()]).map_err(Failure::runtime)?;
    }
    let may_approve = world.settings.coordinator_approvals;
    let made = world.change(|state| {
        let Some(dispatch) = worker_here(world, state).cloned() else {
            return Ok(None);
        };
        let approval = Approval {
            id: generated_id("apr"),
            dispatch_id: dispatch.id.clone(),
            title: tool.to_owned(),
            detail: detail(&asked_for["tool_input"]),
            state: "open".to_owned(),
            asked_at: Some(jiff::Timestamp::now().as_second()),
            ..Approval::default()
        };
        state.approvals.push(approval.clone());
        let body = asked(&dispatch, &approval, may_approve);
        tell(
            state,
            &dispatch,
            "Worker is waiting for permission",
            body,
            &approval,
        );
        Ok(Some(approval.id))
    })?;
    let Some(id) = made else {
        return Ok(None);
    };
    let started = Instant::now();
    loop {
        let state = world.read()?;
        let Some(approval) = state.approvals.iter().find(|a| a.id == id) else {
            return Ok(None);
        };
        if !approval.is_open() {
            return Ok(decision(approval));
        }
        if !state
            .dispatch(&approval.dispatch_id)
            .is_some_and(Dispatch::is_active)
        {
            close(world, &id, "worker-ended", "because its worker ended")?;
            return Ok(None);
        }
        if approval.expires_at.is_none() {
            note_countdown(world, &id)?;
        }
        // What a later hook or a refusal in the dialog says.
        if file.is_some_and(|file| {
            Status::read(file) != Some(Status::Waiting) || status::refused(file)
        }) {
            close(world, &id, "worker-terminal", "in the worker's terminal")?;
            return Ok(None);
        }
        if started.elapsed() >= held {
            let said = "for orcxide; a person must answer it in the worker's terminal";
            close(world, &id, "terminal-only", said)?;
            return Ok(None);
        }
        std::thread::sleep(world.pause);
    }
}

/// `approve` and `deny`. The command line is never a person: a person answers in the worker's terminal.
pub fn answer(world: &World, call: &Call, allow: bool) -> Result<Reply, Failure> {
    let (dispatch_id, id) = (call.required("dispatch")?, call.required("prompt")?);
    if allow && !world.settings.coordinator_approvals {
        return Err(Failure::new(
            "approval_requires_person",
            format!(
                "Only a person can allow {id}, in the worker's terminal. You can deny it with a reason, or leave it \
                 for the person."
            ),
        ));
    }
    let reason = call
        .optional("reason")
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .ok_or_else(|| {
            Failure::argument("Missing --reason: tell the worker what to do instead.")
        })?;
    let from = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    let command = if allow { "approve" } else { "deny" };
    world.mutate(call, command, |state| {
        let dispatch = state
            .dispatch(dispatch_id)
            .filter(|d| d.is_active() && d.daemon == daemon)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    "dispatch_inactive",
                    format!(
                        "Dispatch {dispatch_id} is not running, so it has no prompt to answer."
                    ),
                )
            })?;
        // A worker never answers its own prompt, whatever `--from` says.
        let own = [Some(from.as_str()), world.environment.handle.as_deref()]
            .contains(&Some(dispatch.assignee_handle.as_str()));
        let coordinates = dispatch.creator.as_deref() == Some(from.as_str())
            || state
                .bound_runs(&from, &daemon)
                .any(|run| run.id == dispatch.run_id);
        if own || !coordinates {
            return Err(Failure::new(
                "approval_refused",
                format!("Only the coordinator of its Run can answer {id}."),
            ));
        }
        let approval = state
            .approvals
            .iter_mut()
            .find(|a| a.id == id && a.dispatch_id == dispatch.id && a.is_open())
            .ok_or_else(|| {
                Failure::new(
                    "approval_not_open",
                    format!("Approval {id} is no longer open."),
                )
            })?;
        "closed".clone_into(&mut approval.state);
        "coordinator".clone_into(&mut approval.by);
        approval.decision = Some(if allow { "allow" } else { "deny" }.to_owned());
        approval.reason = Some(reason.to_owned());
        let title = approval.title.clone();
        // A deny carries the reason to the agent; an allow cannot, so it is mailed.
        let mailed = allow.then(|| {
            state
                .post(Message {
                    run_id: Some(dispatch.run_id.clone()),
                    from_handle: format!("run:{}", dispatch.run_id),
                    to_handle: dispatch.address(),
                    subject: format!("Why {title} was allowed"),
                    body: reason.to_owned(),
                    kind: "status".to_owned(),
                    ..Message::default()
                })
                .id
        });
        let (done, option) = if allow {
            ("allowed", "Allow")
        } else {
            ("denied", "Deny")
        };
        let told = mailed.as_ref().map_or_else(
            || "sent to the worker".to_owned(),
            |message| format!("queued for the worker as message {message}"),
        );
        Ok(Reply {
            result: json!({"approvalId": id, "dispatchId": dispatch.id, "decision": command,
                "option": option, "reasonMessageId": mailed}),
            text: format!("approvalId: {id}\n{done}: {option}\nreason: {told}"),
        })
    })
}

/// Answer a prompt as the person who reads the chat of the coordinator, which needs no setting: the hook of the
/// worker takes the answer as it takes that of a coordinator.
pub fn by_person(store: &Store, id: &str, allow: bool) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(FILE)?;
    let approval = state
        .approvals
        .iter_mut()
        .find(|a| a.id == id && a.is_open())
        .ok_or_else(|| "The prompt is no longer open.".to_owned())?;
    "closed".clone_into(&mut approval.state);
    "person".clone_into(&mut approval.by);
    approval.decision = Some(if allow { "allow" } else { "deny" }.to_owned());
    approval.reason = (!allow).then(|| "The user denied this.".to_owned());
    let approval = approval.clone();
    if let Some(dispatch) = state.dispatch(&approval.dispatch_id).cloned() {
        let body = format!(
            "Closed by the user in your chat: approval {id} of worker {} ({}) was {}.",
            dispatch.assignee_handle,
            approval.title,
            if allow { "allowed" } else { "denied" }
        );
        tell(
            &mut state,
            &dispatch,
            "Worker permission prompt closed",
            body,
            &approval,
        );
    }
    store.write(FILE, &state)
}
