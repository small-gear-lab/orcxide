//! What the commands act on: the file of the state, the terminals, and who is calling. Tests give their own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orcxide_core::{Bots, Items};
use orcxide_protocol::runtime_directory;
use serde_json::Value;

use super::super::agent::Context;
use super::super::automation::{store, workspace, workspace::Prepared};
use super::super::orca::older;
use super::handover;
use super::state::{Dispatch, Message, Seen, State};
use super::{Call, Failure, Reply};
use crate::automations::Store;
use crate::backend::Backend;
use crate::config::{Config, OrchestrationConfig};
use crate::requests::Asked;
use crate::status::{Status, own_file};

pub const FILE: &str = "orchestration-state.json";

/// The terminals of the daemon, as far as orchestration needs them.
pub trait Terminals {
    /// Terminals are numbered anew by every daemon; this tells one daemon from the next.
    fn daemon(&self) -> String;
    /// What the hooks of the agent in a terminal that was started by these commands said last.
    fn state(&self, id: u64) -> Option<String>;
    /// The name and folder of the agent of such a terminal.
    fn agent(&self, id: u64) -> Option<(String, String)>;
    /// Whether `agent` reports what it does, so that a silent one has not taken its task.
    fn reports(&self, agent: &str) -> bool;
    /// Open a terminal with an agent that is given a prompt.
    fn start(&self, launching: &Launching) -> Result<u64, String>;
    /// Whether the terminal is there.
    fn alive(&self, id: u64) -> bool;
    /// Whether the program of its agent has ended.
    fn exited(&self, id: u64) -> bool;
    /// The last lines of a terminal.
    fn read(&self, id: u64, limit: u64) -> Result<String, String>;
    /// Close a terminal, which stops what runs in it.
    fn close(&self, id: u64) -> Result<(), String>;
    /// Put a text into the input of a terminal and enter it.
    fn enter(&self, id: u64, text: &str) -> Result<(), String>;
    /// Stop the turn of the agent in a terminal, as Escape does.
    fn interrupt(&self, id: u64) -> Result<(), String>;
    /// The file in which the agent of such a terminal reports.
    fn status_file(&self, id: u64) -> Option<String>;
    /// Run the setup of a new worktree in a terminal and open its default tabs.
    fn prepare(&self, directory: &Path, wanted: Option<bool>) -> Result<Prepared, String>;
    /// Give a terminal of a worktree a tab in the open window; without one it has none.
    fn show(&self, id: u64, directory: &Path);
}

/// The agent that `worker-start` opens.
pub struct Launching {
    pub agent: String,
    pub directory: PathBuf,
    /// What is added to its command line.
    pub arguments: Vec<String>,
    pub prompt: String,
}

struct Daemon;

impl Terminals for Daemon {
    fn daemon(&self) -> String {
        runtime_directory().map_or_else(
            || "0".to_owned(),
            |directory| crate::backend::daemon_since(&directory),
        )
    }

    fn state(&self, id: u64) -> Option<String> {
        super::super::agent::state_of(&Context::of_user().ok()?, id)
    }

    fn agent(&self, id: u64) -> Option<(String, String)> {
        super::super::agent::described(&Context::of_user().ok()?, id)
    }

    fn reports(&self, agent: &str) -> bool {
        matches!(agent, "claude" | "codex") || crate::agent_hooks::speaks(agent)
    }

    fn start(&self, launching: &Launching) -> Result<u64, String> {
        let mut words = vec![launching.agent.as_str()];
        if !launching.arguments.is_empty() {
            words.push("--");
            words.extend(launching.arguments.iter().map(String::as_str));
        }
        let mut out = Vec::new();
        let prompt = launching.prompt.clone();
        let context = Context::of_user()?;
        super::super::agent::start_in(
            &context,
            &launching.directory,
            &words,
            |launch| {
                launch.prompt = Some(prompt);
                // Where agents open as chats, so does a worker. A model or an effort is only said on the command
                // line of the agent's own interface.
                if launching.arguments.is_empty() {
                    crate::acp::into_chat(launch, &context.agents, &context.program);
                }
                Ok(())
            },
            &mut out,
        )?;
        String::from_utf8_lossy(&out)
            .trim()
            .parse()
            .map_err(|_| "the terminal has no number".to_owned())
    }

    fn alive(&self, id: u64) -> bool {
        Backend::daemon().is_ok_and(|client| client.sessions().is_ok_and(|all| all.contains(&id)))
    }

    fn exited(&self, id: u64) -> bool {
        Context::of_user().is_ok_and(|context| super::super::agent::has_exited(&context, id))
    }

    fn read(&self, id: u64, limit: u64) -> Result<String, String> {
        let lines = older::terminal_lines(&Backend::daemon()?, id)?;
        let skip = lines
            .len()
            .saturating_sub(usize::try_from(limit).unwrap_or(usize::MAX));
        Ok(lines[skip..].join("\n"))
    }

    fn close(&self, id: u64) -> Result<(), String> {
        older::close_terminal(&Backend::daemon()?, Path::new("/"), true, id).map(drop)
    }

    fn enter(&self, id: u64, text: &str) -> Result<(), String> {
        super::super::agent::give(&Context::of_user()?, id, text)
    }

    fn interrupt(&self, id: u64) -> Result<(), String> {
        super::super::agent::interrupt(&Context::of_user()?, id)
    }

    fn prepare(&self, directory: &Path, wanted: Option<bool>) -> Result<Prepared, String> {
        let repositories = super::super::repositories()?;
        let context = Context::of_user()?;
        let records = context.directory.path().join("agents");
        std::fs::create_dir_all(&records).map_err(|error| error.to_string())?;
        let marker = records.join(format!("setup-{}", jiff::Timestamp::now().as_nanosecond()));
        workspace::prepare(&repositories, &context.client, directory, wanted, &marker)
    }

    fn show(&self, id: u64, directory: &Path) {
        if let Some(socket) = crate::requests::socket() {
            // Without a window it has no tab.
            let _ = crate::requests::tell(
                &socket,
                &Asked::Tab {
                    session: id,
                    workspace: Some(directory.to_owned()),
                    title: None,
                    focus: false,
                },
            );
        }
    }

    fn status_file(&self, id: u64) -> Option<String> {
        let file = super::super::agent::status_file(&Context::of_user().ok()?, id)?;
        Some(file.to_string_lossy().into_owned())
    }
}

/// What a command reads from the environment of the terminal it runs in.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// `term_N`.
    pub handle: Option<String>,
    pub status_file: Option<PathBuf>,
    pub bot: Option<String>,
    /// The items of the bots, which a worker can be linked to.
    pub items: Option<Items>,
    /// The bots, for what a bot is to tell its owner besides.
    pub bots: Option<Bots>,
}

pub struct World {
    pub store: Store,
    pub terminals: Box<dyn Terminals>,
    pub environment: Environment,
    pub settings: OrchestrationConfig,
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
                status_file: own_file().map(PathBuf::from),
                bot: value(crate::launch::BOT_VARIABLE),
                items: crate::launch::bots_of_user().map(|bots| bots.items()),
                bots: crate::launch::bots_of_user(),
            },
            settings: Config::load().map_or_default(|c| c.orchestration),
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
        let daemon = self.terminals.daemon();
        let status_file = file.to_string_lossy().into_owned();
        // Which conversation coordinates is kept, as it outlives the terminal.
        if let Some(chat) = handover::conversation(&status_file) {
            let runs = state.runs.iter_mut().filter(|run| {
                run.coordinator_handle.as_deref() == Some(handle) && run.daemon == daemon
            });
            for run in runs {
                run.chat = Some(chat.clone());
            }
        }
        state.terminals.insert(
            handle.clone(),
            Seen {
                daemon,
                status_file,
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
        let mut refused = Vec::new();
        for (id, count, told) in due {
            let text = notice(count, id);
            // One that does not take it is not told, and the others are.
            if self.terminals.enter(id, &text).is_err() {
                refused.extend(told);
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        self.change(|state| {
            for message in &mut state.messages {
                if refused.contains(&message.id) {
                    message.woken = false;
                }
            }
            Ok(())
        })
    }
}

/// What is typed to an agent that has mail.
pub(super) fn notice(count: usize, terminal: u64) -> String {
    format!(
        "You have {count} new orchestration message(s). Run: \"$ORCXIDE_CLI\" orchestration check --terminal \
         term_{terminal}"
    )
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
fn due(
    state: &mut State,
    daemon: &str,
    terminals: &dyn Terminals,
) -> Vec<(u64, usize, Vec<String>)> {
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
    // Also an agent that never ran an orchestration command, which only what it is addressed tells of.
    let addressed = state
        .messages
        .iter()
        .filter(|m| !m.woken && m.read == 0 && m.to_handle.starts_with("term_"))
        .map(|m| &m.to_handle);
    let handles: BTreeSet<String> = coordinators
        .chain(workers)
        .chain(seen)
        .chain(addressed)
        .cloned()
        .collect();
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
                .bound_runs(&handle, daemon)
                .map(|run| format!("run:{}", run.id)),
        );
        mailboxes.extend(state.dispatch_of(&handle, daemon).map(Dispatch::address));
        let unread = |message: &Message| {
            !message.woken && message.read == 0 && mailboxes.contains(&message.to_handle)
        };
        if !state.messages.iter().any(unread) || !idle(state, &handle, id, daemon, terminals) {
            continue;
        }
        let mut told = Vec::new();
        for message in state.messages.iter_mut().filter(|m| unread(m)) {
            message.woken = true;
            told.push(message.id.clone());
        }
        found.push((id, told.len(), told));
    }
    found
}
