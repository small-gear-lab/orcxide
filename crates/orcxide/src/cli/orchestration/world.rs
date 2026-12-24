//! What the commands act on: the file of the state, the terminals, and who is calling. Tests give their own.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use orcxide_protocol::runtime_directory;
use serde_json::Value;

use super::super::agent::Context;
use super::super::automation::store;
use super::state::{Dispatch, Message, Seen, State};
use super::{Call, Failure, Reply};
use crate::automations::Store;
use crate::backend::Backend;
use crate::status::{FILE_VARIABLE, Status};

pub const FILE: &str = "orchestration-state.json";

/// The terminals of the daemon, as far as orchestration needs them.
pub trait Terminals {
    /// Terminals are numbered anew by every daemon; this tells one daemon from the next.
    fn daemon(&self) -> String;
    /// What the hooks of the agent in a terminal that was started by these commands said last.
    fn state(&self, id: u64) -> Option<String>;
    /// The name and folder of the agent of such a terminal.
    fn agent(&self, id: u64) -> Option<(String, String)>;
    /// Put a text into the input of a terminal and enter it.
    fn enter(&self, id: u64, text: &str) -> Result<(), String>;
}

struct Daemon;

impl Terminals for Daemon {
    fn daemon(&self) -> String {
        runtime_directory()
            .and_then(|directory| std::fs::metadata(directory.socket()).ok())
            .and_then(|socket| socket.modified().ok())
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos())
            .to_string()
    }

    fn state(&self, id: u64) -> Option<String> {
        super::super::agent::state_of(&Context::of_user().ok()?, id)
    }

    fn agent(&self, id: u64) -> Option<(String, String)> {
        super::super::agent::described(&Context::of_user().ok()?, id)
    }

    fn enter(&self, id: u64, text: &str) -> Result<(), String> {
        let words = ["send", &id.to_string(), text, "--enter"].map(str::to_owned);
        super::super::terminal::run(
            &Backend::daemon()?,
            std::path::Path::new("/"),
            &words,
            false,
            &mut Vec::new(),
        )
    }
}

/// What a command reads from the environment of the terminal it runs in.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// `term_N`.
    pub handle: Option<String>,
    pub status_file: Option<PathBuf>,
    pub bot: Option<String>,
}

pub struct World {
    pub store: Store,
    pub terminals: Box<dyn Terminals>,
    pub environment: Environment,
    /// How often a wait looks again.
    pub pause: Duration,
}

impl World {
    pub fn of_user() -> Result<Self, Failure> {
        let value = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        Ok(Self {
            store: store().map_err(Failure::runtime)?,
            terminals: Box::new(Daemon),
            environment: Environment {
                handle: value("ORCXIDE_TERMINAL_HANDLE"),
                status_file: value(FILE_VARIABLE).map(PathBuf::from),
                bot: value(crate::launch::BOT_VARIABLE),
            },
            pause: Duration::from_millis(200),
        })
    }

    pub fn read(&self) -> Result<State, Failure> {
        self.store.read(FILE).map_err(Failure::runtime)
    }

    /// Read the state, change it and write it, with the lock held. Nothing is written when `act` refuses.
    pub fn change<T>(
        &self,
        act: impl FnOnce(&mut State) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let _held = self.store.lock().map_err(Failure::runtime)?;
        let mut state = self.read()?;
        self.note_terminal(&mut state);
        let answer = act(&mut state)?;
        self.store.write(FILE, &state).map_err(Failure::runtime)?;
        Ok(answer)
    }

    /// Keep where the agent of the calling terminal says how it is, so that it can be woken.
    fn note_terminal(&self, state: &mut State) {
        let Environment {
            handle: Some(handle),
            status_file: Some(file),
            ..
        } = &self.environment
        else {
            return;
        };
        state.terminals.insert(
            handle.clone(),
            Seen {
                daemon: self.terminals.daemon(),
                status_file: file.to_string_lossy().into_owned(),
            },
        );
    }

    /// A change that `--retry-request` can repeat: the second time, what was answered is answered again.
    pub fn mutate(
        &self,
        call: &Call,
        command: &str,
        act: impl FnOnce(&mut State) -> Result<Reply, Failure>,
    ) -> Result<Reply, Failure> {
        let request = call.optional("retry-request").map(str::to_owned);
        self.change(|state| {
            if let Some(request) = &request
                && let Some((was, result, text)) = state.receipts.get(request)
            {
                if was != command {
                    return Err(Failure::new(
                        "request_mismatch",
                        format!("Request {request} was one of orchestration {was}."),
                    ));
                }
                let mut result = result.clone();
                if let Value::Object(fields) = &mut result {
                    fields.insert("replayed".to_owned(), Value::Bool(true));
                }
                return Ok(Reply {
                    result,
                    text: text.clone(),
                });
            }
            let reply = act(state)?;
            if let Some(request) = request {
                let receipt = (command.to_owned(), reply.result.clone(), reply.text.clone());
                state.receipts.insert(request, receipt);
            }
            Ok(reply)
        })
    }

    /// The handle of `--from` or `--terminal`, else that of the terminal the command runs in.
    pub fn caller(&self, call: &Call, flag: &str) -> Result<String, Failure> {
        call.optional(flag)
            .map(str::to_owned)
            .or_else(|| self.environment.handle.clone())
            .ok_or_else(|| {
                Failure::new(
                    "no_active_terminal",
                    "This is not a terminal of orcxide, so it is not known who calls.",
                )
                .next(format!("Pass --{flag} term_N."))
            })
    }

    /// Tell every recipient that is idle of the mail it has not been told of.
    pub fn wake(&self) -> Result<(), Failure> {
        if !self
            .read()?
            .messages
            .iter()
            .any(|m| !m.woken && m.read == 0)
        {
            return Ok(());
        }
        let daemon = self.terminals.daemon();
        let due = self.change(|state| Ok(due(state, &daemon, &*self.terminals)))?;
        for (id, count) in due {
            let text = format!(
                "You have {count} new orchestration message(s). Run: \"$ORCXIDE_CLI\" orchestration check \
                 --terminal term_{id}"
            );
            self.terminals.enter(id, &text).map_err(Failure::runtime)?;
        }
        Ok(())
    }
}

/// Whether the agent in the terminal has ended its turn: by what was seen of it, else by what these commands know.
fn idle(state: &State, handle: &str, id: u64, daemon: &str, terminals: &dyn Terminals) -> bool {
    state
        .terminals
        .get(handle)
        .filter(|seen| seen.daemon == daemon)
        .map_or_else(
            || terminals.state(id).as_deref() == Some("done"),
            |seen| Status::read(seen.status_file.as_ref()) == Some(Status::Done),
        )
}

/// The terminals to wake, with the number of their messages; those are marked as told.
fn due(state: &mut State, daemon: &str, terminals: &dyn Terminals) -> Vec<(u64, usize)> {
    let coordinators = state
        .runs
        .iter()
        .filter(|run| run.daemon == daemon)
        .filter_map(|run| run.coordinator_handle.as_ref());
    let workers = state
        .dispatches
        .iter()
        .filter(|d| d.daemon == daemon)
        .map(|d| &d.assignee_handle);
    let seen = state
        .terminals
        .iter()
        .filter(|(_, seen)| seen.daemon == daemon)
        .map(|(handle, _)| handle);
    let handles: BTreeSet<String> = coordinators.chain(workers).chain(seen).cloned().collect();
    let mut found = Vec::new();
    for handle in handles {
        let Some(id) = handle
            .strip_prefix("term_")
            .and_then(|number| number.parse().ok())
        else {
            continue;
        };
        let mut mailboxes = vec![handle.clone()];
        mailboxes.extend(
            state
                .bound_run(&handle, daemon)
                .map(|run| format!("run:{}", run.id)),
        );
        mailboxes.extend(state.dispatch_of(&handle, daemon).map(Dispatch::address));
        let unread = |message: &Message| {
            !message.woken && message.read == 0 && mailboxes.contains(&message.to_handle)
        };
        if !state.messages.iter().any(unread) || !idle(state, &handle, id, daemon, terminals) {
            continue;
        }
        let mut count = 0;
        for message in state.messages.iter_mut().filter(|m| unread(m)) {
            message.woken = true;
            count += 1;
        }
        found.push((id, count));
    }
    found
}
