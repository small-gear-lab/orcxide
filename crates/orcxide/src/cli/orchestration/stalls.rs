//! Telling a coordinator of a worker that stopped without a report, or has gone quiet, while its Dispatch is open.
//!
//! The reasons, the waits and the wording are those of Orca (<https://github.com/stablyai/orca>) at commit
//! ff0a65441: `src/main/runtime/orchestration/workers/turn-stops/worker-turn-stop-wording.ts`,
//! `worker-model-wait-report.ts` and `terminal-worker-turn-stops.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::state::{Dispatch, Message, State, Worker};
use super::world::World;
use crate::outcome::Outcome;

/// A turn that just ended or began to wait may still report, or have its prompt answered for it.
const SETTLING: Duration = Duration::from_secs(10);
/// How long a model may say nothing, and a tool may give no output.
const MODEL_WAIT: Duration = Duration::from_mins(10);
const TOOL_WAIT: Duration = Duration::from_mins(15);
/// The last reminder of a turn that stays silent.
const FOLLOW_UP: Duration = Duration::from_hours(2);
/// How much of the end of a transcript says which tool runs.
const TAIL: u64 = 256 * 1024;
/// How many lines of its terminal go with a stop.
const LAST_LINES: u64 = 20;

/// What is to be said of a worker, once for each `key`.
pub(super) struct News {
    pub(super) dispatch: String,
    key: String,
    reason: &'static str,
    subject: &'static str,
    body: String,
}

/// What a coordinator has not been told yet of the worker of the open Dispatch `dispatch` in terminal `id`.
pub(super) fn news(
    world: &World,
    state: &State,
    dispatch: &Dispatch,
    worker: &Worker,
    id: u64,
) -> Option<News> {
    let status = Path::new(worker.status_file.as_deref()?);
    let written = modified(status)?;
    // What the terminal said before this Dispatch is of another task.
    let stamp = jiff::Timestamp::try_from(written).ok()?;
    if stamp.strftime("%Y-%m-%d %H:%M:%S").to_string() < dispatch.dispatched_at {
        return None;
    }
    let since = |then| SystemTime::now().duration_since(then).unwrap_or_default();
    let waits_for_us = || {
        let address = dispatch.address();
        state.messages.iter().any(|m| {
            // A message it has yet to read, or a question of its own that is open.
            !m.deleted
                && (m.to_handle == address && m.read == 0
                    || super::mail::question_status(state, m) == Some("pending")
                        && m.from_handle == address)
        })
    };
    let prompt_is_open = || {
        let open = |a: &super::state::Approval| a.dispatch_id == dispatch.id && a.is_open();
        state.approvals.iter().any(open)
    };
    let found = match world.terminals.state(id).as_deref() {
        Some("done") if since(written) >= SETTLING && !waits_for_us() => ended(status, dispatch),
        Some("waiting") if since(written) >= SETTLING && !waits_for_us() && !prompt_is_open() => {
            at_prompt(written, dispatch)
        }
        Some("working") if !waits_for_us() => gone_quiet(status, written, dispatch)?,
        _ => return None,
    };
    if worker.told.contains(&found.key) {
        return None;
    }
    let Found {
        key,
        reason,
        subject,
        mut body,
        with_output,
    } = found;
    if with_output
        && let Ok(screen) = world.terminals.read(id, LAST_LINES)
        && !screen.trim().is_empty()
    {
        body.push_str("\nLast output:\n");
        body.push_str(screen.trim());
    }
    body.push_str("\nFull output: orchestration worker-read --dispatch ");
    body.push_str(&dispatch.id);
    Some(News {
        dispatch: dispatch.id.clone(),
        key,
        reason,
        subject,
        body,
    })
}

/// What was found of a worker; `with_output` when the end of its terminal goes with it.
struct Found {
    key: String,
    reason: &'static str,
    subject: &'static str,
    body: String,
    with_output: bool,
}

/// The turn ended and no report came.
fn ended(status: &Path, dispatch: &Dispatch) -> Found {
    let (reason, subject, on) = match crate::outcome::read(status) {
        Some(Outcome::Failure { rate_limit: true }) => {
            ("errored", "Worker hit its usage limit", "on an error ")
        }
        Some(Outcome::Failure { .. }) => (
            "errored",
            "Worker stopped on an error without reporting",
            "on an error ",
        ),
        Some(Outcome::Cancellation) => (
            "interrupted",
            "Worker turn interrupted without reporting",
            "before it finished ",
        ),
        None => ("finished", "Worker stopped without reporting", ""),
    };
    let (task, from) = (&dispatch.task_id, &dispatch.assignee_handle);
    let at = modified(status).map_or(0, seconds_of);
    Found {
        key: format!("{reason}:{at}"),
        reason,
        subject,
        body: format!(
            "Worker {from} ended its turn {on}without sending worker_done for task {task}."
        ),
        with_output: true,
    }
}

/// The turn stands at a prompt that the coordinator was not told of as an approval.
fn at_prompt(written: SystemTime, dispatch: &Dispatch) -> Found {
    let (task, from) = (&dispatch.task_id, &dispatch.assignee_handle);
    Found {
        key: format!("needs-input:{}", seconds_of(written)),
        reason: "needs-input",
        subject: "Worker is waiting on a prompt",
        body: format!(
            "Worker {from} is stopped at a prompt that needs a person (approval or a question) while running task \
             {task}."
        ),
        with_output: true,
    }
}

/// The turn runs and nothing new comes of it; `None` while that is not long yet.
fn gone_quiet(status: &Path, written: SystemTime, dispatch: &Dispatch) -> Option<Found> {
    let transcript = fs::read_to_string(status.with_extension("transcript"))
        .ok()
        .map(|path| Path::new(path.trim()).to_owned());
    let last = transcript
        .as_deref()
        .and_then(modified)
        .map_or(written, |t| t.max(written));
    let quiet = SystemTime::now().duration_since(last).unwrap_or_default();
    let stretch = seconds_of(last);
    let minutes = quiet.as_secs() / 60;
    let (task, from) = (&dispatch.task_id, &dispatch.assignee_handle);
    let found = |name: &str, reason, subject, body| Found {
        key: format!("{name}:{stretch}"),
        reason,
        subject,
        body,
        with_output: false,
    };
    if quiet >= FOLLOW_UP {
        let body = format!(
            "Worker {from} has shown no new activity for 2 hours. Check its latest output and decide whether to \
             intervene. The worker is still running. This is the last reminder for this turn."
        );
        let subject = "Worker has shown no new activity for 2 hours";
        return Some(found("followup", "waiting-followup", subject, body));
    }
    if let Some(tool) = transcript.as_deref().and_then(running_tool) {
        let body = format!(
            "Worker {from} has shown no tool output from {tool} on task {task} for {minutes} min. It is still \
             running; nothing was stopped."
        );
        let subject = "Worker tool has gone quiet";
        return (quiet >= TOOL_WAIT).then(|| found("tool", "tool-quiet", subject, body));
    }
    let body = format!(
        "Worker {from} has made no progress on task {task} for {minutes} min. It may be waiting on a slow reply, \
         stuck on a tool, or the machine may be busy. It is still running; nothing was stopped."
    );
    let subject = "Worker has made no progress";
    (quiet >= MODEL_WAIT).then(|| found("model", "waiting", subject, body))
}

/// Mail `news` to the run of its Dispatch, which stays open, unless that was settled or told meanwhile.
pub(super) fn tell(state: &mut State, news: &News) {
    let Some(dispatch) = state
        .dispatches
        .iter_mut()
        .find(|d| d.id == news.dispatch && d.is_active())
    else {
        return;
    };
    let Some(worker) = &mut dispatch.worker else {
        return;
    };
    if worker.told.contains(&news.key) {
        return;
    }
    worker.told.push(news.key.clone());
    let dispatch = dispatch.clone();
    let payload =
        json!({"taskId": dispatch.task_id, "dispatchId": dispatch.id, "stopReason": news.reason});
    state.post(Message {
        run_id: Some(dispatch.run_id.clone()),
        from_handle: dispatch.address(),
        to_handle: format!("run:{}", dispatch.run_id),
        subject: news.subject.to_owned(),
        body: news.body.clone(),
        kind: "escalation".to_owned(),
        priority: "high".to_owned(),
        payload: Some(payload.to_string()),
        ..Message::default()
    });
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn seconds_of(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// The tool that the transcript of Claude Code at `path` shows as called and not answered.
fn running_tool(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let mut open: Vec<(String, String)> = Vec::new();
    for line in String::from_utf8_lossy(&bytes).lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let content = record["message"]["content"].as_array();
        for block in content.into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    let text = |name: &str| block[name].as_str().unwrap_or_default().to_owned();
                    open.push((text("id"), text("name")));
                }
                Some("tool_result") => {
                    open.retain(|(id, _)| Some(id.as_str()) != block["tool_use_id"].as_str());
                }
                _ => {}
            }
        }
    }
    open.pop().map(|(_, name)| name)
}
