//! `send`, `check`, `reply`, `inbox` and `ask`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/orchestration/messages/`
//! and `src/shared/orchestration/mailbox/orchestration-check-output.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::bots;
use super::follow_up;
use super::state::{Dispatch, Message, State};
use super::world::{World, notice};
use super::{Call, Failure, Reply, text_or_file};

const TYPES: [&str; 9] = [
    "status",
    "dispatch",
    "worker_done",
    "merge_ready",
    "escalation",
    "handoff",
    "decision_gate",
    "question",
    "heartbeat",
];

/// The waits of `ask` and of `check --wait`, unless `--timeout-ms` says otherwise, and the longest of `ask`.
const ASK_WAIT: u64 = 600_000;
const ASK_LONGEST: u64 = 1_800_000;
const CHECK_WAIT: u64 = 120_000;
/// How often a waiting `check` says on stderr that it is alive.
const KEEPALIVE: Duration = Duration::from_secs(15);
/// How much of a body `inbox` shows.
const PREVIEW: usize = 200;

/// The mailbox that a caller reads: the Run it coordinates, else that of its Dispatch, else that of its terminal.
fn mailbox(state: &State, handle: &str, daemon: &str) -> String {
    state
        .bound_run(handle, daemon)
        .map(|run| format!("run:{}", run.id))
        .or_else(|| state.dispatch_of(handle, daemon).map(Dispatch::address))
        .unwrap_or_else(|| handle.to_owned())
}

/// The mailboxes of `@all`, `@idle`, `@<agent>` or `@worktree:<id>`: live Dispatches of the sender's Run.
fn group(world: &World, state: &State, name: &str, sender: &str) -> Result<Vec<String>, Failure> {
    let daemon = world.terminals.daemon();
    let run = state
        .bound_run(sender, &daemon)
        .map(|run| run.id.clone())
        .or_else(|| state.dispatch_of(sender, &daemon).map(|d| d.run_id.clone()))
        .ok_or_else(|| {
            Failure::argument("A sender in no Run must use run:<id> or dispatch:<id>.")
        })?;
    let found: Vec<String> = state
        .dispatches
        .iter()
        .filter(|d| d.run_id == run && d.is_active() && d.assignee_handle != sender)
        .filter(|d| match name {
            "@all" => true,
            "@idle" => d
                .assignee_handle
                .strip_prefix("term_")
                .and_then(|id| id.parse().ok())
                .is_some_and(|id| world.terminals.state(id).as_deref() == Some("done")),
            _ => d
                .assignee_handle
                .strip_prefix("term_")
                .and_then(|id| id.parse().ok())
                .is_some_and(|id| {
                    let wanted = &name[1..];
                    world.terminals.agent(id).is_some_and(|(agent, directory)| {
                        wanted.strip_prefix("worktree:").map_or_else(
                            || agent.to_lowercase().starts_with(wanted),
                            |path| {
                                directory.trim_end_matches('/') == path.trim_start_matches("path:")
                            },
                        )
                    })
                }),
        })
        .map(Dispatch::address)
        .collect();
    if found.is_empty() {
        return Err(Failure::new(
            "recipient_not_found",
            format!("No live Dispatch of your Run is in {name}."),
        ));
    }
    Ok(found)
}

/// The addresses that `--to` names.
fn recipients(
    world: &World,
    state: &State,
    to: &str,
    sender: &str,
) -> Result<Vec<String>, Failure> {
    if to.starts_with('@') {
        return group(world, state, to, sender);
    }
    let unknown = || {
        Failure::new(
            "recipient_not_found",
            format!("There is no recipient {to}."),
        )
    };
    let found = match to.split_once(':') {
        Some(("run", id)) => state.run(id).is_some(),
        Some(("dispatch", id)) => state.dispatch(id).is_some(),
        _ => to
            .strip_prefix("term_")
            .is_some_and(|n| n.parse::<u64>().is_ok()),
    };
    found.then(|| vec![to.to_owned()]).ok_or_else(unknown)
}

/// `--payload`, with what `--task-id` and the other flags add to it.
fn payload(call: &Call) -> Result<Option<String>, Failure> {
    let mut payload = match call.optional("payload") {
        None => Map::new(),
        Some(text) => serde_json::from_str(text)
            .map_err(|_| Failure::argument("--payload must be a JSON object"))?,
    };
    let texts = [
        ("task-id", "taskId"),
        ("dispatch-id", "dispatchId"),
        ("outcome", "outcome"),
        ("report-path", "reportPath"),
        ("phase", "phase"),
    ];
    for (flag, key) in texts {
        if let Some(value) = call.optional(flag) {
            payload.insert(key.to_owned(), value.into());
        }
    }
    if let Some(files) = call.optional("files-modified") {
        let files: Vec<&str> = files
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .collect();
        payload.insert("filesModified".to_owned(), files.into());
    }
    Ok((!payload.is_empty()).then(|| Value::Object(payload).to_string()))
}

fn field(payload: Option<&str>, key: &str) -> Option<String> {
    let payload: Value = serde_json::from_str(payload?).ok()?;
    payload[key].as_str().map(str::to_owned)
}

/// What a `worker_done` does to its Dispatch and task. Only the assignee of the active Dispatch settles it.
fn report(state: &mut State, message: &Message, sender: &str, daemon: &str) -> Result<(), Failure> {
    let payload = message.payload.as_deref();
    let outcome = field(payload, "outcome")
        .filter(|outcome| ["succeeded", "failed"].contains(&outcome.as_str()))
        .ok_or_else(|| {
            Failure::argument("worker_done requires --outcome succeeded or --outcome failed.")
        })?;
    if message.body.trim().is_empty() {
        return Err(Failure::argument(
            "worker_done requires a non-blank --body.",
        ));
    }
    let id = field(payload, "dispatchId")
        .ok_or_else(|| Failure::argument("worker_done requires --task-id and --dispatch-id."))?;
    let dispatch = state.dispatch(&id).ok_or_else(|| {
        Failure::new(
            "dispatch_not_found",
            format!("Dispatch {id} was not found."),
        )
    })?;
    if dispatch.assignee_handle != sender || dispatch.daemon != daemon {
        return Err(Failure::new(
            "consumer_fenced",
            format!("{sender} is not the assignee of Dispatch {id}."),
        ));
    }
    let task = dispatch.task_id.clone();
    if field(payload, "taskId").is_some_and(|named| named != task) {
        return Err(Failure::argument(format!(
            "Dispatch {id} is not of the task of --task-id."
        )));
    }
    // Mail sent after finishing leaves the finished task unchanged.
    if dispatch.is_active() {
        let status = if outcome == "succeeded" {
            "completed"
        } else {
            "failed"
        };
        state.set_task(&task, status, Some(&message.body));
    }
    Ok(())
}

/// The message that the flags of `send` describe, without its recipient.
fn composed(call: &Call, from_handle: &str) -> Result<Message, Failure> {
    let kind = call.optional("type").unwrap_or("status");
    if !TYPES.contains(&kind) {
        return Err(Failure::argument(format!(
            "Invalid --type. Valid values: {}.",
            TYPES.join(", ")
        )));
    }
    let priority = call.optional("priority").unwrap_or("normal");
    if !["normal", "high", "urgent"].contains(&priority) {
        return Err(Failure::argument(
            "Invalid --priority. Valid values: normal, high, urgent.",
        ));
    }
    if kind != "worker_done" && call.has("outcome") {
        return Err(Failure::argument(
            "--outcome is only valid with --type worker_done.",
        ));
    }
    Ok(Message {
        from_handle: from_handle.to_owned(),
        subject: call.required("subject")?.to_owned(),
        body: text_or_file(call, "body")?.unwrap_or_default(),
        kind: kind.to_owned(),
        priority: priority.to_owned(),
        thread_id: call.optional("thread-id").map(str::to_owned),
        payload: payload(call)?,
        ..Message::default()
    })
}

pub fn send(world: &World, call: &Call) -> Result<Reply, Failure> {
    if let Some(name) = call
        .optional("to")
        .and_then(|to| to.strip_prefix(bots::PREFIX))
    {
        let kept = crate::launch::bots_of_user()
            .ok_or_else(|| Failure::new("not_sent", "There is no directory of bots."))?;
        let environment = &world.environment;
        let sender = bots::Sender {
            bot: environment.bot.as_deref(),
            handle: environment.handle.as_deref(),
            status_file: environment.status_file.as_deref(),
        };
        return bots::send(&kept, &sender, name, call, crate::cli::bot::orca::chat_ids);
    }
    let delivery = delivery(call)?;
    if call.optional("chat") == Some("new") {
        return Err(Failure::argument(bots::NEW_CHAT_REFUSAL));
    }
    for (flag, kind) in [("chat", "chats"), ("item", "items"), ("file", "items")] {
        // A finished worker takes new work for an item.
        let to_worker = call
            .optional("to")
            .is_some_and(|to| to.starts_with("dispatch:"));
        if call.has(flag) && !(flag == "item" && to_worker) {
            return Err(Failure::argument(format!(
                "--{flag} names one of a bot's {kind}, so send it with --to bot:<name>."
            )));
        }
    }
    let sender = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    let mut message = composed(call, &sender)?;
    // A finished worker takes the message as its next task, and one that was followed up passes it on.
    let named = call
        .optional("to")
        .and_then(|to| to.strip_prefix("dispatch:"));
    let passed = match named {
        Some(id) if delivery == Delivery::Queue => {
            match follow_up::route(world, call, id, &sender)? {
                follow_up::Target::Started(reply) => {
                    world.wake()?;
                    return Ok(reply);
                }
                follow_up::Target::Deliver(to) => Some(format!("dispatch:{to}")),
            }
        }
        _ => None,
    };
    let reply = world.mutate(call, "send", |state| {
        let coordinates = state.bound_run(&sender, &daemon).map(|run| run.id.clone());
        let dispatch = state.dispatch_of(&sender, &daemon).cloned();
        // A worker is known to others by its Dispatch, a coordinator by its Run.
        let own_run = dispatch.as_ref().map(|d| format!("run:{}", d.run_id));
        message.from_handle = mailbox(state, &sender, &daemon);
        message.run_id = call
            .optional("run")
            .map(str::to_owned)
            .or_else(|| dispatch.as_ref().map(|d| d.run_id.clone()))
            .or(coordinates);
        let to = passed
            .clone()
            .or_else(|| call.optional("to").map(str::to_owned))
            .or_else(|| own_run.clone());
        if message.kind == "worker_done" {
            if to.as_deref().is_some_and(|to| to.starts_with('@')) {
                return Err(Failure::argument(
                    "worker_done messages belong to one exact Dispatch and cannot target a group address.",
                ));
            }
            report(state, &message, &sender, &daemon)?;
        }
        let Some(to) = to else {
            return Err(Failure::argument("Missing required --to"));
        };
        // An unthreaded status to one's own coordinator is recorded passively.
        message.woken = message.kind == "heartbeat"
            || (message.kind == "status"
                && message.thread_id.is_none()
                && own_run.as_deref() == Some(to.as_str()));
        if delivery == Delivery::Immediate {
            idle_dispatch(world, state, &to, &daemon)?;
        }
        let mut sent = Vec::new();
        for to_handle in recipients(world, state, &to, &sender)? {
            sent.push(state.post(Message {
                to_handle,
                ..message.clone()
            }));
        }
        let ids: Vec<&str> = sent.iter().map(|m| m.id.as_str()).collect();
        Ok(Reply {
            text: format!("Sent {}", ids.join(", ")),
            result: json!({"message": sent.first(), "messageIds": ids}),
        })
    })?;
    let mut reply = reply;
    if delivery == Delivery::Interrupt {
        let status = interrupt(world, &reply)?;
        reply.result["interrupt"] = json!(status);
        reply.text = format!("{}\ninterrupt: {status}", reply.text);
    }
    world.wake()?;
    Ok(reply)
}

/// When a message is to reach its recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivery {
    /// Once its turn has ended.
    Queue,
    /// Now, or not at all.
    Immediate,
    /// Now: the turn of a worker is stopped for it.
    Interrupt,
}

/// What `--delivery` and `--interrupt` ask for, or why the two or the message do not allow it.
fn delivery(call: &Call) -> Result<Delivery, Failure> {
    let asked = call.optional("delivery");
    let immediate = match asked {
        None | Some("queue") => false,
        Some("immediate") => true,
        Some(other) => {
            return Err(Failure::argument(format!(
                "Invalid --delivery value \"{other}\". Expected \"queue\" or \"immediate\"."
            )));
        }
    };
    if !immediate {
        return Ok(if call.has("interrupt") {
            Delivery::Interrupt
        } else {
            Delivery::Queue
        });
    }
    if call.has("interrupt") {
        return Err(Failure::argument(
            "--delivery immediate cannot be combined with --interrupt.",
        ));
    }
    if let Some(kind @ ("worker_done" | "heartbeat")) = call.optional("type") {
        return Err(Failure::argument(format!(
            "--delivery immediate cannot be used with --type {kind}."
        )));
    }
    if !call
        .optional("to")
        .is_some_and(|to| to.starts_with("dispatch:"))
    {
        return Err(Failure::argument(
            "--delivery immediate requires --to dispatch:<id>.",
        ));
    }
    Ok(Delivery::Immediate)
}

/// Refuse a Dispatch whose worker cannot take a message now.
fn idle_dispatch(world: &World, state: &State, to: &str, daemon: &str) -> Result<(), Failure> {
    let id = to.strip_prefix("dispatch:").unwrap_or(to);
    let dispatch = state.dispatch(id).ok_or_else(|| {
        Failure::new(
            "dispatch_not_found",
            format!("Dispatch {id} was not found."),
        )
    })?;
    let refused = |why: &str| {
        Err(Failure::new(
            "recipient_busy",
            format!("Nothing was sent: the worker of Dispatch {id} {why}."),
        )
        .next("Send it without --delivery immediate to have it queued."))
    };
    if !dispatch.is_active() || dispatch.daemon != daemon {
        return refused("has settled");
    }
    let terminal = dispatch.assignee_handle.strip_prefix("term_");
    match terminal.and_then(|n| n.parse().ok()) {
        Some(terminal) if world.terminals.state(terminal).as_deref() == Some("done") => Ok(()),
        _ => refused("is busy"),
    }
}

/// Stop the turn of the worker that was just written to, and type the notice of its mail; what became of that.
fn interrupt(world: &World, sent: &Reply) -> Result<&'static str, Failure> {
    const UNAVAILABLE: &str = "not available for this agent (delivered as normal mail)";
    let state = world.read()?;
    let daemon = world.terminals.daemon();
    let to = sent.result["message"]["to_handle"]
        .as_str()
        .unwrap_or_default();
    let terminal = to.strip_prefix("dispatch:").map_or(Some(to), |id| {
        state
            .dispatch(id)
            .filter(|d| d.is_active() && d.daemon == daemon)
            .map(|d| d.assignee_handle.as_str())
    });
    let terminal = terminal.and_then(|t| t.strip_prefix("term_")?.parse().ok());
    // Escape at a permission prompt would deny it: only a turn that runs is stopped.
    let Some(terminal) =
        terminal.filter(|&t| world.terminals.state(t).as_deref() == Some("working"))
    else {
        return Ok(UNAVAILABLE);
    };
    if world.terminals.interrupt(terminal).is_err() {
        return Ok(UNAVAILABLE);
    }
    std::thread::sleep(world.pause);
    let id = sent.result["message"]["id"].as_str().unwrap_or_default();
    let notice = notice(1, terminal);
    if world.terminals.enter(terminal, &notice).is_err() {
        return Ok("stop requested");
    }
    world.change(|state| {
        for message in state.messages.iter_mut().filter(|m| m.id == id) {
            message.woken = true;
        }
        Ok(())
    })?;
    Ok("stopped current turn")
}

/// A message as the agent acts on it.
fn view(message: &Message, recipient: bool) -> Value {
    let mut view = json!({
        "id": message.id,
        "type": message.kind,
        "from": message.from_handle.strip_prefix("dispatch:").unwrap_or(&message.from_handle),
    });
    if recipient {
        view["to"] = message.to_handle.clone().into();
        view["handled"] = (message.read == 1).into();
    }
    if !(message.kind == "question" && message.subject == "Question") {
        view["subject"] = message.subject.clone().into();
    }
    if !message.body.is_empty() {
        view["body"] = message.body.clone().into();
    }
    if message.priority != "normal" {
        view["priority"] = message.priority.clone().into();
    }
    if let Some(payload) = &message.payload {
        view["payload"] = serde_json::from_str(payload).unwrap_or_else(|_| payload.clone().into());
    }
    view
}

/// Without what would steer the terminal it is shown in.
fn indented(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n')
        .collect();
    kept.lines().flat_map(|line| ["\n  ", line]).collect()
}

fn written(view: &Value) -> String {
    let text = |key: &str| view[key].as_str().unwrap_or_default();
    let mut lines = format!("{} {} from {}", text("id"), text("type"), text("from"));
    if view.get("to").is_some() {
        lines = format!("{lines} to {}", text("to"));
    }
    if ["urgent", "high"].contains(&text("priority")) {
        lines = format!("{lines} [{}]", text("priority").to_uppercase());
    }
    if view["handled"] == false {
        lines.push_str(" [unhandled]");
    }
    lines.push_str(&indented(text("subject")));
    lines.push_str(&indented(text("body")));
    if let Some(payload) = view.get("payload") {
        lines.push_str(&indented(&format!("payload: {payload}")));
    }
    lines
}

/// Which messages `check` returns, and whether they are then handled.
fn taken(state: &mut State, call: &Call, mailboxes: &[String]) -> Vec<Message> {
    let consuming = !call.has("peek") && !call.has("all");
    let types: Vec<&str> = call
        .optional("types")
        .map_or_default(|types| types.split(',').map(str::trim).collect());
    let mut found = Vec::new();
    for message in &mut state.messages {
        if !mailboxes.contains(&message.to_handle)
            || (!call.has("all") && message.read == 1)
            // A batch that is consumed is never filtered by type.
            || (!consuming && !types.is_empty() && !types.contains(&message.kind.as_str()))
        {
            continue;
        }
        found.push(message.clone());
        if consuming {
            message.read = 1;
            message.woken = true;
        }
    }
    if call.has("all") {
        found.drain(..found.len().saturating_sub(50));
    }
    found
}

/// The mailboxes that `check` reads.
fn checked(world: &World, state: &State, call: &Call) -> Result<Vec<String>, Failure> {
    if let Some(run) = call.optional("run") {
        return Ok(vec![format!("run:{run}")]);
    }
    if let Some(dispatch) = call.optional("dispatch") {
        return Ok(vec![format!("dispatch:{dispatch}")]);
    }
    let handle = world.caller(call, "terminal")?;
    let daemon = world.terminals.daemon();
    let mut found: Vec<String> = state
        .bound_runs(&handle, &daemon)
        .map(|run| format!("run:{}", run.id))
        .collect();
    if found.is_empty() {
        let own = mailbox(state, &handle, &daemon);
        found.extend((own != handle).then_some(own));
    }
    found.push(handle);
    Ok(found)
}

/// Whether a message that would end `check --wait` has come.
fn arrived(state: &State, call: &Call, mailboxes: &[String]) -> bool {
    let types = call.optional("types");
    state.messages.iter().any(|message| {
        message.read == 0
            && mailboxes.contains(&message.to_handle)
            && types.is_none_or(|types| types.split(',').any(|t| t.trim() == message.kind))
    })
}

fn timeout(call: &Call, default: u64) -> Result<Duration, Failure> {
    Ok(Duration::from_millis(
        call.positive("timeout-ms")?.unwrap_or(default),
    ))
}

pub fn check(world: &World, call: &Call) -> Result<Reply, Failure> {
    if ["unread", "peek", "all"]
        .into_iter()
        .filter(|f| call.has(f))
        .count()
        > 1
    {
        return Err(Failure::argument(
            "Choose at most one message read mode: --unread, --peek, or --all.",
        ));
    }
    if call.has("run") && call.has("dispatch") {
        return Err(Failure::argument("Choose either --dispatch or --run."));
    }
    let deadline = Instant::now() + timeout(call, CHECK_WAIT)?;
    let mut alive = Instant::now();
    let mut timed_out = false;
    let mailboxes = loop {
        let state = world.read()?;
        let mailboxes = checked(world, &state, call)?;
        if !call.has("wait") || arrived(&state, call, &mailboxes) {
            break mailboxes;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break mailboxes;
        }
        if alive.elapsed() >= KEEPALIVE {
            eprintln!("{{\"_keepalive\":true}}");
            alive = Instant::now();
        }
        thread::sleep(world.pause);
    };
    let messages = if timed_out {
        Vec::new()
    } else {
        world.change(|state| Ok(taken(state, call, &mailboxes)))?
    };
    let views: Vec<Value> = messages.iter().map(|m| view(m, false)).collect();
    let mut text = if views.is_empty() {
        "No messages.".to_owned()
    } else {
        views
            .iter()
            .zip(&messages)
            .map(|(view, message)| {
                let mut shown = written(view);
                if message.kind == "question" {
                    shown = format!(
                        "{shown}\nReply: orcxide orchestration reply --id {} --body '...'",
                        message.id
                    );
                }
                shown
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let mut result = json!({"count": views.len(), "messages": views});
    if timed_out {
        result["timedOut"] = true.into();
        "No messages: the wait timed out.".clone_into(&mut text);
    }
    Ok(Reply { result, text })
}

pub fn reply(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("id")?;
    let body =
        text_or_file(call, "body")?.ok_or_else(|| Failure::argument("Missing required --body"))?;
    let sender = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    let reply = world.mutate(call, "reply", |state| {
        let to = state
            .messages
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or_else(|| {
                Failure::new("message_not_found", format!("Message {id} was not found."))
            })?;
        // What is answered has been seen.
        to.read = 1;
        let to = to.clone();
        let from_handle = match call.optional("run") {
            Some(run) => {
                if !state.bound_runs(&sender, &daemon).any(|r| r.id == run) {
                    return Err(Failure::new(
                        "run_not_bound",
                        format!("Run {run} is not coordinated from this terminal."),
                    )
                    .next(format!(
                        "Run `orcxide orchestration run-use --id {run}` first."
                    )));
                }
                format!("run:{run}")
            }
            None => mailbox(state, &sender, &daemon),
        };
        let sent = state.post(Message {
            run_id: call.optional("run").map(str::to_owned).or(to.run_id),
            from_handle,
            to_handle: to.from_handle,
            subject: format!("Re: {}", to.subject),
            body,
            kind: "status".to_owned(),
            thread_id: Some(to.thread_id.unwrap_or(to.id)),
            ..Message::default()
        });
        Ok(Reply {
            text: format!("Replied {}", sent.id),
            result: json!({"message": sent}),
        })
    })?;
    world.wake()?;
    Ok(reply)
}

pub fn inbox(world: &World, call: &Call) -> Result<Reply, Failure> {
    let limit = usize::try_from(call.positive("limit")?.unwrap_or(20)).unwrap_or(usize::MAX);
    let state = world.read()?;
    let run = call.optional("run");
    let pending = call.has("pending-questions");
    let mut found: Vec<&Message> = state
        .messages
        .iter()
        .filter(|m| run.is_none_or(|run| m.run_id.as_deref() == Some(run)))
        .filter(|m| call.optional("terminal").is_none_or(|to| to == m.to_handle))
        .filter(|m| !pending || question_status(&state, m) == Some("pending"))
        .rev()
        .take(limit)
        .collect();
    found.reverse();
    let views: Vec<Value> = found
        .iter()
        .map(|message| {
            let status = question_status(&state, message);
            if call.has("full") {
                let mut full = json!(message);
                if let Some(status) = status {
                    full["questionStatus"] = status.into();
                }
                return full;
            }
            let mut view = view(message, true);
            if let Some(status) = status {
                view["questionStatus"] = status.into();
            }
            if message.body.chars().count() > PREVIEW {
                let start: String = message.body.chars().take(PREVIEW).collect();
                view["body"] = format!("{start}… (truncated; --full)").into();
            }
            view
        })
        .collect();
    let text = if found.is_empty() {
        "No messages.".to_owned()
    } else {
        found
            .iter()
            .zip(&views)
            .map(|(message, shown)| {
                if call.has("full") {
                    written(&view(message, true))
                } else {
                    written(shown)
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    Ok(Reply {
        result: json!({"count": views.len(), "messages": views}),
        text,
    })
}

/// The question that `--question` asks, sent to the coordinator.
fn question(world: &World, call: &Call, text: &str, sender: &str) -> Result<String, Failure> {
    let daemon = world.terminals.daemon();
    let options: Vec<&str> = call.optional("options").map_or_default(|o| {
        o.split(',')
            .map(str::trim)
            .filter(|o| !o.is_empty())
            .collect()
    });
    let asked = world.mutate(call, "ask", |state| {
        let dispatch = state.dispatch_of(sender, &daemon).cloned();
        let to = call
            .optional("to")
            .map(str::to_owned)
            .or_else(|| call.optional("run").map(|run| format!("run:{run}")))
            .or_else(|| dispatch.as_ref().map(|d| format!("run:{}", d.run_id)))
            .ok_or_else(|| Failure::argument("Missing required --to"))?;
        let to = recipients(world, state, &to, sender)?.swap_remove(0);
        let from_handle = dispatch
            .as_ref()
            .map_or_else(|| mailbox(state, sender, &daemon), Dispatch::address);
        let sent = state.post(Message {
            run_id: dispatch.map(|d| d.run_id),
            from_handle,
            to_handle: to,
            subject: "Question".to_owned(),
            body: text.to_owned(),
            kind: "question".to_owned(),
            payload: Some(json!({"question": text, "options": options}).to_string()),
            ..Message::default()
        });
        Ok(Reply {
            result: json!({"messageId": sent.id}),
            text: String::new(),
        })
    })?;
    world.wake()?;
    Ok(asked.result["messageId"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// What became of the question of a worker: still to be answered, answered, or closed because its worker is done
/// with. Nothing for other messages.
pub(super) fn question_status(state: &State, message: &Message) -> Option<&'static str> {
    let asker = message.from_handle.strip_prefix("dispatch:")?;
    if message.kind != "question" {
        return None;
    }
    let answered = state
        .messages
        .iter()
        .any(|m| m.thread_id.as_deref() == Some(&message.id) && m.kind == "status");
    Some(if answered {
        "answered"
    } else if state.dispatch(asker).is_some_and(Dispatch::is_active) {
        "pending"
    } else {
        "closed"
    })
}

/// The answer to the question, taken out of the mail of whoever asked.
fn answer(world: &World, id: &str) -> Result<Option<String>, Failure> {
    let answered = |state: &State| {
        state
            .messages
            .iter()
            .any(|m| m.thread_id.as_deref() == Some(id) && m.kind == "status")
    };
    if !answered(&world.read()?) {
        return Ok(None);
    }
    world.change(|state| {
        let asker = state
            .messages
            .iter()
            .find(|m| m.id == id)
            .map_or_default(|m| m.from_handle.clone());
        Ok(state
            .messages
            .iter_mut()
            .find(|m| m.thread_id.as_deref() == Some(id) && m.to_handle == asker)
            .map(|m| {
                m.read = 1;
                m.woken = true;
                m.body.clone()
            }))
    })
}

/// Ask the coordinator. From a worker a new question returns at once; `--wait` and `--resume` block until the
/// answer is there.
pub fn ask(world: &World, call: &Call) -> Result<Reply, Failure> {
    let longest = call.positive("timeout-ms")?.unwrap_or(ASK_WAIT);
    if longest > ASK_LONGEST {
        return Err(Failure::argument(format!(
            "--timeout-ms must be at most {ASK_LONGEST} (30 minutes) per wait. For longer waits, resume the same question after a timeout."
        )));
    }
    let sender = world.caller(call, "from")?;
    let (asked, resumed) = (call.optional("question"), call.optional("resume"));
    let id = match (asked, resumed) {
        (Some(text), None) => question(world, call, text, &sender)?,
        (None, Some(_)) if call.has("options") => {
            return Err(Failure::argument(
                "--options is only valid when creating a new question.",
            ));
        }
        (None, Some(id)) => {
            if !world
                .read()?
                .messages
                .iter()
                .any(|m| m.id == id && m.kind == "question")
            {
                return Err(Failure::new(
                    "message_not_found",
                    format!("Question {id} was not found."),
                ));
            }
            id.to_owned()
        }
        _ => {
            return Err(Failure::argument(
                "Choose exactly one of --question or --resume.",
            ));
        }
    };
    if resumed.is_none() && !call.has("wait") {
        return Ok(Reply {
            result: json!({"messageId": id, "pending": true}),
            text: format!("Question {id} sent."),
        });
    }
    let deadline = Instant::now() + Duration::from_millis(longest);
    loop {
        if let Some(answer) = answer(world, &id)? {
            return Ok(Reply {
                result: json!({"messageId": id, "answer": answer}),
                text: answer,
            });
        }
        if Instant::now() >= deadline {
            let resume = format!(
                "orcxide orchestration ask --from {sender} --resume {id} --timeout-ms {longest}"
            );
            return Err(Failure::new(
                "ask_timeout",
                format!(
                    "ask timeout after {longest}ms; question {id} is still pending. Resume waiting; do not ask again: {resume}"
                ),
            ));
        }
        thread::sleep(world.pause);
    }
}
