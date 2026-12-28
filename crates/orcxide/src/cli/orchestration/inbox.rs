//! The mail of the agent of one terminal, as its chat shows it.

use super::dock::seconds_of;
use super::state::State;
use super::world;
use crate::automations::Store;

/// One message to the agent of a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub id: String,
    /// The title of the task of the worker that sent it, when a worker did.
    pub worker: Option<String>,
    pub subject: String,
    pub body: String,
    /// Seconds since 1970.
    pub at: i64,
    /// The agent has not been told of it, nor has it read it.
    pub waiting: bool,
}

/// The messages to the agent in `terminal`, oldest first.
pub fn inbox(store: &Store, daemon: &str, terminal: u64) -> Vec<Mail> {
    let Ok(state) = store.read::<State>(world::FILE) else {
        return Vec::new();
    };
    let handle = format!("term_{terminal}");
    let mut mailboxes = vec![handle.clone()];
    mailboxes.extend(
        state
            .bound_runs(&handle, daemon)
            .map(|run| format!("run:{}", run.id)),
    );
    mailboxes.extend(
        state
            .dispatch_of(&handle, daemon)
            .map(super::state::Dispatch::address),
    );
    state
        .messages
        .iter()
        // What the user took out is not what a notice is about.
        .filter(|m| !m.deleted && m.kind != "heartbeat" && mailboxes.contains(&m.to_handle))
        .map(|message| {
            let worker = state
                .dispatches
                .iter()
                .rfind(|d| {
                    d.worker.is_some()
                        && (d.address() == message.from_handle
                            || d.daemon == daemon && d.assignee_handle == message.from_handle)
                })
                .and_then(|d| state.tasks.iter().find(|t| t.id == d.task_id))
                .map(super::state::Task::title);
            Mail {
                id: message.id.clone(),
                worker,
                subject: message.subject.clone(),
                body: message.body.clone(),
                at: seconds_of(&message.created_at).unwrap_or(0),
                waiting: !message.woken && message.read == 0,
            }
        })
        .collect()
}

/// Note that the agent was told of these messages, or that they are not to reach it.
pub fn settle(store: &Store, ids: &[String], deleted: bool) -> Result<(), String> {
    let _held = store.lock()?;
    let mut state: State = store.read(world::FILE)?;
    for message in state.messages.iter_mut().filter(|m| ids.contains(&m.id)) {
        message.woken = true;
        if deleted {
            message.read = 1;
            message.deleted = true;
        }
    }
    store.write(world::FILE, &state)
}

/// Say the message `id` in the words of `text`, its first line the subject. `false` when the agent was told of it or
/// read it meanwhile: then nothing is changed.
pub fn rewrite(store: &Store, id: &str, text: &str) -> Result<bool, String> {
    let _held = store.lock()?;
    let mut state: State = store.read(world::FILE)?;
    let waiting = |m: &&mut super::state::Message| m.id == id && !m.woken && m.read == 0;
    let Some(message) = state.messages.iter_mut().find(waiting) else {
        return Ok(false);
    };
    let text = text.trim();
    let (subject, body) = text.split_once('\n').unwrap_or((text, ""));
    subject.trim().clone_into(&mut message.subject);
    body.trim().clone_into(&mut message.body);
    store.write(world::FILE, &state)?;
    Ok(true)
}

/// The terminal that gave the worker in `terminal` its task.
pub fn coordinator_of(store: &Store, daemon: &str, terminal: u64) -> Option<u64> {
    let state = store.read::<State>(world::FILE).ok()?;
    let dispatch = state.dispatch_of(&format!("term_{terminal}"), daemon)?;
    dispatch
        .creator
        .as_deref()?
        .strip_prefix("term_")?
        .parse()
        .ok()
}

/// What is typed to the agent in `terminal` about `count` messages.
pub fn mail_notice(count: usize, terminal: u64) -> String {
    world::notice(count, terminal)
}

/// What `text`, as the agent was given it, holds after what orcxide tells every worker.
pub fn typed_task(text: &str) -> Option<&str> {
    // Some agents are given it behind a line of their own.
    let start = text
        .find("You are working inside orcxide, a multi-agent IDE.")
        .filter(|&at| at < 512)?;
    let (_, task) = text.get(start..)?.split_once("\n=== TASK ===\n")?;
    Some(task)
}

/// A message to a bot, as it was typed to it.
pub struct Typed<'a> {
    pub from: &'a str,
    pub subject: String,
    /// The words, and the files that came with them.
    pub body: String,
}

pub fn typed_message(text: &str) -> Option<Typed<'_>> {
    let rest = text.strip_prefix("Message from ")?;
    let (from, rest) = rest.split_once(": ")?;
    let (said, _) = rest.rsplit_once(" [orcxide: ")?;
    let mut words = serde_json::Deserializer::from_str(said).into_iter::<String>();
    let subject = words.next()?.ok()?;
    let after = said.get(words.byte_offset()..)?.trim_start();
    let mut words = serde_json::Deserializer::from_str(after).into_iter::<String>();
    let body = words.next().and_then(Result::ok).unwrap_or_default();
    let files = after.get(words.byte_offset()..).unwrap_or_default().trim();
    Some(Typed {
        from,
        subject,
        body: [body.as_str(), files].join("\n\n").trim().to_owned(),
    })
}

/// How many messages the notice that orcxide types says there are.
pub fn noticed(text: &str) -> Option<usize> {
    let rest = text.strip_prefix("You have ")?;
    let (count, rest) = rest.split_once(" new orchestration message(s). Run: ")?;
    rest.contains("orchestration check")
        .then(|| count.parse().ok())
        .flatten()
}
