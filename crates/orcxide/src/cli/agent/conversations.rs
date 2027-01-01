//! `orcxide agent list|show|read|send|wait|installed`: the agents in terminals, by the ID of their conversation.
//!
//! The commands, their flags and what they say follow Orca (<https://github.com/stablyai/orca>) at commit
//! 9e2ada721b08: `src/cli/specs/agent-conversations.ts`, `src/cli/agents/agent-conversations.ts`,
//! `src/cli/agents/agent-send-wait.ts` and `src/cli/agents/installed-agents.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use crate::cli::terminal::refusal;
use crate::reader::Reader;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use orcxide_core::{Message, Project, Roots, conversation, session_file_of};
use orcxide_protocol::{SessionInfo, runtime_directory};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::automations::Run;
use crate::backend::{Backend, Client};
use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec, set_exit_code, worktree_path};
use crate::config::Config;
use crate::launch::{Launch, launches_of};

/// What the ID of a conversation starts with, as in Orca's `orca_session_id:`.
const PREFIX: &str = "orcxide_session_id:";
/// The entries that `read` gives, and the most.
const READ: u64 = 20;
const READ_MOST: u64 = 100;
/// The characters of one entry that are given.
const ENTRY: usize = 8000;
/// How long `wait` waits, and the longest, in seconds.
const WAIT: u64 = 60;
const WAIT_MOST: u64 = 600;
const STATES: [&str; 4] = ["working", "blocked", "waiting", "done"];

pub const SPECS: &[Spec] = &[
    Spec {
        path: "agent list",
        summary: "List the agents in terminals, with their session IDs",
        usage: "agent list [--worktree <selector>] [--state <state>] [--json]",
        flags: "worktree state",
        notes: &[
            "A terminal agent shows no ID until it first reports to orcxide.",
            "--state keeps agents in one state: working, blocked, waiting or done. blocked and waiting both mean the agent needs a person.",
            "To see which agent CLIs are installed and can be launched, use `orcxide agent installed`.",
            "Agents on other hosts are not listed here.",
        ],
        examples: &[
            "orcxide agent list --json",
            "orcxide agent list --worktree active --state working",
        ],
        run: |call| {
            let world = World::of_user()?;
            list(&world, call)
        },
        ..SPEC
    },
    Spec {
        path: "agent show",
        summary: "Show where an agent is, by its session ID",
        usage: "agent show <id> [--json]",
        flags: "id",
        positional: &["id"],
        notes: &["<id> is the `orcxide_session_id:` ID from `orcxide agent list`."],
        run: |call| show(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "agent read",
        summary: "Read what an agent said, by its session ID",
        usage: "agent read <id> [--limit <n>] [--json]",
        flags: "id limit",
        positional: &["id"],
        notes: &[
            "Reads the agent's own transcript, not the terminal screen. The agent need not be running, and reading never starts it.",
            "--limit is the number of newest entries (default 20, at most 100).",
        ],
        run: |call| read(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "agent send",
        summary: "Send a message to an agent, by its session ID",
        usage: "agent send <id> <text> [--now] [--retry-request <id>] [--json]",
        flags: "id text now retry-request",
        switches: "now",
        positional: &["id", "text"],
        notes: &[
            "The message is typed into the agent's terminal. One to a busy agent is held and typed when its turn has ended, behind those already held. Use --now to steer the running turn, or to send a separate recovery message ahead of the held ones.",
            "An agent that waits for a person to answer is refused: what is typed would answer the question.",
            "\"Accepted\" means the terminal took the message, not that the agent read or answered it. Follow it with `orcxide agent wait <request-id>`.",
            "If the reply is lost, rerun the exact command with `--retry-request <request-id>`: it only replays the earlier send and never sends twice.",
        ],
        run: |call| {
            let world = World::of_user()?;
            let client = client()?;
            send(&world, call, |session, text| {
                type_in(&client, session, text)
            })
        },
        ..SPEC
    },
    Spec {
        path: "agent wait",
        summary: "Wait for the turn that took an `agent send` message to end",
        usage: "agent wait <request-id> [--timeout <seconds>] [--json]",
        flags: "request-id timeout",
        positional: &["request-id"],
        notes: &[
            "done: the turn that took the message ended. timed_out: still queued or running when --timeout ran out (default 60, at most 600). unproven: orcxide can't tell which turn handled it. fenced: the conversation was replaced.",
            "Exits 0 only for done; 2 for timed_out; 1 otherwise. Read the reply with `orcxide agent read <id>`.",
        ],
        run: |call| {
            let (reply, code) = wait(&World::of_user, call, Duration::from_millis(200))?;
            set_exit_code(code);
            Ok(reply)
        },
        ..SPEC
    },
    Spec {
        path: "agent installed",
        summary: "List the agent CLIs that can be started",
        usage: "agent installed [--worktree <selector>] [--json]",
        flags: "worktree",
        notes: &["The agents of this machine are those of every workspace on it."],
        run: installed,
        ..SPEC
    },
];

/// What the commands look at; tests give their own.
pub struct World {
    pub terminals: Vec<SessionInfo>,
    pub projects: Vec<Project>,
    /// Where the transcripts of the agents are, those of the accounts too.
    pub roots: Vec<Roots>,
    /// Where what was sent is noted.
    pub sends: PathBuf,
}

impl World {
    fn of_user() -> Result<Self, Failure> {
        let runtime =
            runtime_directory().ok_or_else(|| Failure::runtime("there is no runtime directory"))?;
        let accounts = Config::load().map_err(Failure::runtime)?.agents.accounts;
        let accounts = accounts
            .into_iter()
            .map(|account| crate::account_kinds::roots(&account.agent, &account.directory));
        Ok(Self {
            terminals: client()?.terminals().map_err(Failure::runtime)?,
            projects: crate::cli::repositories().map_err(Failure::runtime)?.list(),
            roots: Roots::of_user().into_iter().chain(accounts).collect(),
            sends: runtime.path().join("sends"),
        })
    }

    /// The agents in the terminals, in their order.
    fn agents(&self) -> Vec<Place> {
        let mut found: Vec<Place> = self
            .terminals
            .iter()
            .filter_map(|terminal| self.place(terminal))
            .collect();
        found.sort_by_key(|place| place.terminal);
        found
    }

    fn place(&self, terminal: &SessionInfo) -> Option<Place> {
        let status = terminal.status.as_ref()?;
        let kept = |extension: &str| {
            let text = fs::read_to_string(status.with_extension(extension)).ok()?;
            Some(text.trim().to_owned()).filter(|text| !text.is_empty())
        };
        // A shell has a status file too, and nothing in it.
        let agent = kept("agent")?;
        let words = fs::read_to_string(status).unwrap_or_default();
        let state = match words.split_whitespace().next() {
            Some("working") => "working",
            Some("waiting") => "waiting",
            Some("blocked") => "blocked",
            Some("done" | "exited") => "done",
            _ => "unknown",
        };
        let directory = terminal.working_directory.as_deref();
        let workspace = directory.and_then(|directory| {
            self.projects
                .iter()
                .flat_map(|project| project.worktrees.iter().map(move |w| (project, w)))
                .filter(|(_, worktree)| directory.starts_with(&worktree.path))
                .max_by_key(|(_, worktree)| worktree.path.as_os_str().len())
        });
        let workspace_name = workspace.map_or_else(
            || directory.map_or_else(|| "?".to_owned(), |d| d.display().to_string()),
            |(_, worktree)| {
                worktree.branch.clone().unwrap_or_else(|| {
                    worktree
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
            },
        );
        Some(Place {
            terminal: terminal.session,
            session: kept("session"),
            state,
            repo: workspace.map(|(project, _)| project.repository.name.clone()),
            workspace: workspace_name,
            path: workspace.map(|(_, worktree)| worktree.path.clone()),
            title: terminal.title.clone().filter(|title| !title.is_empty()),
            transcript: kept("transcript").map(PathBuf::from),
            status: status.clone(),
            agent,
        })
    }

    /// The transcript of a conversation and the agent it is of, whether or not it is open.
    fn transcript(&self, id: &str) -> Option<(String, PathBuf)> {
        let open = self
            .agents()
            .into_iter()
            .find(|place| place.session.as_deref() == Some(id));
        if let Some(place) = &open
            && let Some(file) = place.transcript.clone().filter(|file| file.is_file())
        {
            return Some((place.agent.clone(), file));
        }
        let agents = open.map_or_else(
            || vec!["claude".to_owned(), "codex".to_owned()],
            |place| vec![place.agent],
        );
        agents.into_iter().find_map(|agent| {
            let file = self
                .roots
                .iter()
                .find_map(|roots| session_file_of(roots, &agent, id))?;
            Some((agent, file))
        })
    }
}

/// One terminal with an agent in it.
struct Place {
    terminal: u64,
    agent: String,
    session: Option<String>,
    state: &'static str,
    repo: Option<String>,
    workspace: String,
    path: Option<PathBuf>,
    title: Option<String>,
    transcript: Option<PathBuf>,
    status: PathBuf,
}

impl Place {
    fn said(&self) -> Option<Vec<Message>> {
        let file = self.transcript.as_ref().filter(|file| file.is_file())?;
        Some(conversation(&self.agent, file))
    }

    fn last_reply(&self) -> Option<String> {
        let said = self.said()?;
        let last = said.iter().rev().find(|m| !m.from_user && !m.tool)?;
        let line = last.text.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(line.chars().take(200).collect())
    }

    fn record(&self) -> Value {
        json!({
            "orcxideSessionId": self.session,
            "agent": self.agent,
            "kind": "terminal",
            "state": self.state,
            "repo": self.repo,
            "workspace": self.workspace,
            "worktreePath": self.path,
            "title": self.title,
            "terminal": format!("term_{}", self.terminal),
            "lastAssistantMessage": self.last_reply(),
        })
    }

    fn row(&self) -> String {
        let repo = self
            .repo
            .as_ref()
            .map_or_else(String::new, |repo| format!("{repo} › "));
        let id = self.session.as_ref().map_or_else(
            || "none yet (orcxide names a terminal agent after its first report)".to_owned(),
            |id| format!("{PREFIX}{id}"),
        );
        let mut row = format!(
            "{repo}{} · {} terminal · {}\n  id: {id}\n  terminal: term_{}",
            self.workspace, self.agent, self.state, self.terminal
        );
        if let Some(title) = &self.title {
            let _ = write!(row, "\n  title: {title}");
        }
        if let Some(reply) = self.last_reply() {
            let _ = write!(row, "\n  last reply: {reply}");
        }
        row
    }
}

fn client() -> Result<Client, Failure> {
    Backend::daemon().map_err(Failure::runtime)
}

fn type_in(client: &Client, session: u64, text: &str) -> Result<(), String> {
    let config = Config::load()?;
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let reader = Reader::new(&config.agents, &program.to_string_lossy(), None);
    crate::cli::terminal::enter_for_agent(client, &reader, session, text)
}

/// The ID alone, with or without what it starts with.
fn bare(id: &str) -> &str {
    id.strip_prefix(PREFIX).unwrap_or(id)
}

fn list(world: &World, call: &Call) -> Result<Reply, Failure> {
    let state = call.optional("state");
    if state.is_some_and(|state| !STATES.contains(&state)) {
        return Err(Failure::argument(format!(
            "--state must be one of: {}.",
            STATES.join(", ")
        )));
    }
    let worktree = match call.optional("worktree") {
        Some(selector) => Some(worktree_path(call.here, selector)?),
        None => None,
    };
    let agents: Vec<Place> = world
        .agents()
        .into_iter()
        .filter(|place| state.is_none_or(|state| state == place.state))
        .filter(|place| worktree.is_none() || place.path == worktree)
        .collect();
    let text = if agents.is_empty() {
        "No open agents.".to_owned()
    } else {
        agents
            .iter()
            .map(Place::row)
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    Ok(Reply {
        result: json!({"agents": agents.iter().map(Place::record).collect::<Vec<_>>()}),
        text,
    })
}

fn unknown(id: &str) -> Failure {
    Failure::new(
        "agent_not_found",
        format!("No agent has the ID {PREFIX}{id}."),
    )
    .next("Run `orcxide agent list`.")
}

fn show(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = bare(call.required("id")?);
    let places: Vec<Place> = world
        .agents()
        .into_iter()
        .filter(|place| place.session.as_deref() == Some(id))
        .collect();
    if places.is_empty() && world.transcript(id).is_none() {
        return Err(unknown(id));
    }
    let text = if places.is_empty() {
        format!("Agent {PREFIX}{id} (terminal) isn't open in any workspace right now.")
    } else {
        places
            .iter()
            .map(Place::row)
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    Ok(Reply {
        result: json!({"orcxideSessionId": id, "kind": "terminal",
            "places": places.iter().map(Place::record).collect::<Vec<_>>()}),
        text,
    })
}

fn read(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = bare(call.required("id")?);
    let limit = call.positive("limit")?.unwrap_or(READ);
    if limit > READ_MOST {
        return Err(Failure::argument(format!(
            "--limit can be at most {READ_MOST}."
        )));
    }
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let (agent, file) = world.transcript(id).ok_or_else(|| unknown(id))?;
    let said = conversation(&agent, &file);
    let mut limited = said.len() > limit;
    let entries: Vec<Value> = said[said.len().saturating_sub(limit)..]
        .iter()
        .map(|message| {
            let kind = if message.tool { "tool" } else { "message" };
            let role = if message.from_user {
                "user"
            } else {
                "assistant"
            };
            let shortened = message.text.chars().count() > ENTRY;
            limited |= shortened;
            let text: String = message.text.chars().take(ENTRY).collect();
            json!({"kind": kind, "role": role, "text": text, "shortened": shortened})
        })
        .collect();
    let state = world
        .agents()
        .into_iter()
        .find(|place| place.session.as_deref() == Some(id))
        .map(|place| place.state)
        .filter(|state| *state != "unknown");
    let mut lines: Vec<String> = state.map(|s| format!("state: {s}")).into_iter().collect();
    for entry in &entries {
        let text = entry["text"].as_str().unwrap_or_default();
        lines.push(match (entry["kind"].as_str(), entry["role"].as_str()) {
            (Some("tool"), _) => format!("[tool {text}]"),
            (_, role) => format!("{}: {text}", role.unwrap_or_default()),
        });
        if entry["shortened"] == true {
            lines.push("[shortened to fit; open it in orcxide to see it whole]".to_owned());
        }
    }
    if limited {
        lines.push(
            "[Some conversation content was omitted or shortened; open it in orcxide to see more.]"
                .to_owned(),
        );
    } else if entries.is_empty() {
        lines.push("Nothing new.".to_owned());
    }
    Ok(Reply {
        result: json!({"orcxideSessionId": id, "state": state, "entries": entries,
            "limited": limited}),
        text: lines.join("\n"),
    })
}

/// What was sent, as `wait` and a retry need it.
#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    request: String,
    session: String,
    terminal: u64,
    /// The status file of the terminal, which tells one daemon's terminal from another's.
    status: PathBuf,
    text: String,
    /// How often the user had said it already.
    before: usize,
    /// Whether a turn ran when it was sent.
    busy: bool,
    /// Whether it was held for the turn to end, and whether it still is.
    #[serde(default)]
    queued: bool,
    #[serde(default)]
    held: bool,
}

fn said_by_user(said: &[Message], text: &str) -> usize {
    said.iter()
        .filter(|m| m.from_user && !m.tool && m.text.trim() == text.trim())
        .count()
}

fn receipt_file(world: &World, request: &str) -> Result<PathBuf, Failure> {
    let plain = !request.is_empty()
        && request
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !plain {
        return Err(Failure::argument(format!("{request:?} is no request ID.")));
    }
    Ok(world.sends.join(request))
}

fn kept(world: &World, request: &str) -> Result<Option<Receipt>, Failure> {
    match fs::read_to_string(receipt_file(world, request)?) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(Failure::runtime),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::runtime(error)),
    }
}

/// The receipt holds what was said: only the user reads it.
fn keep(world: &World, receipt: &Receipt) -> Result<(), Failure> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&world.sends)
        .map_err(Failure::runtime)?;
    let text = serde_json::to_string(receipt).map_err(Failure::runtime)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(receipt_file(world, &receipt.request)?)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(Failure::runtime)
}

fn accepted(receipt: &Receipt) -> Reply {
    let (id, request) = (&receipt.session, &receipt.request);
    let where_it_went = if receipt.queued {
        "queued behind its current turn"
    } else {
        "handed to the agent"
    };
    Reply {
        result: json!({"status": "accepted", "receipt": {"requestId": request,
            "orcxideSessionId": id,
            "delivery": if receipt.queued { "admitted_queued" } else { "admitted" }}}),
        text: format!(
            "Accepted by {PREFIX}{id} ({where_it_went}). That doesn't mean the agent has read it yet.\n\
             request ID: {request}\nWait for its turn: orcxide agent wait {request}"
        ),
    }
}

fn send(
    world: &World,
    call: &Call,
    type_in: impl FnOnce(u64, &str) -> Result<(), String>,
) -> Result<Reply, Failure> {
    let id = bare(call.required("id")?);
    let text = call.required("text")?;
    if let Some(request) = call.optional("retry-request") {
        let receipt = kept(world, request)?.ok_or_else(|| {
            Failure::new(
                "request_not_found",
                format!("There is no receipt for {request}. Nothing was sent."),
            )
        })?;
        if receipt.session != id || receipt.text != text {
            return Err(Failure::argument(
                "That request sent something else. Nothing was sent.",
            ));
        }
        return Ok(accepted(&receipt));
    }
    let place = world
        .agents()
        .into_iter()
        .find(|place| place.session.as_deref() == Some(id))
        .ok_or_else(|| {
            Failure::new(
                "agent_not_open",
                format!("No terminal has the agent {PREFIX}{id}. Nothing was sent."),
            )
            .next("Run `orcxide agent list`.")
        })?;
    if ["waiting", "blocked"].contains(&place.state) {
        return Err(Failure::new(
            "agent_needs_person",
            "The agent waits for a person to answer: what is typed would answer it. Nothing was sent.",
        ));
    }
    let exited = fs::read_to_string(&place.status).is_ok_and(|s| s.starts_with("exited"));
    if exited {
        return Err(Failure::new(
            "agent_not_open",
            "The agent has ended; what is typed would go to the shell. Nothing was sent.",
        ));
    }
    // Behind the turn that runs, and behind what is held already.
    let held = !call.has("now")
        && (place.state == "working"
            || receipts(world)
                .iter()
                .any(|other| other.held && other.is_for(&place)));
    let receipt = Receipt {
        request: format!("req-{}", Run::id()),
        session: id.to_owned(),
        terminal: place.terminal,
        status: place.status.clone(),
        text: text.to_owned(),
        before: place.said().map_or(0, |said| said_by_user(&said, text)),
        busy: place.state == "working",
        queued: held,
        held,
    };
    keep(world, &receipt)?;
    if held {
        return Ok(accepted(&receipt));
    }
    if let Err(why) = type_in(place.terminal, text) {
        // Nothing was typed: there is nothing for a retry to find.
        return Err(if why == refusal(place.terminal) {
            drop(fs::remove_file(receipt_file(world, &receipt.request)?));
            Failure::new("agent_not_open", why)
        } else {
            Failure::runtime(format!(
                "{why}. The message may have been accepted: rerun with --retry-request {}",
                receipt.request
            ))
        });
    }
    Ok(accepted(&receipt))
}

impl Receipt {
    /// Whether it was sent into the terminal of `place`, which still has that conversation.
    fn is_for(&self, place: &Place) -> bool {
        self.terminal == place.terminal
            && self.status == place.status
            && place.session.as_deref() == Some(self.session.as_str())
    }
}

/// The receipts that are kept, the oldest first.
fn receipts(world: &World) -> Vec<Receipt> {
    let mut found = read_receipts(&world.sends);
    found.sort_by(|a, b| a.request.cmp(&b.request));
    found
}

fn read_receipts(sends: &Path) -> Vec<Receipt> {
    let files = fs::read_dir(sends).into_iter().flatten().flatten();
    // One that is being written is read the next time.
    files
        .filter_map(|file| serde_json::from_str(&fs::read_to_string(file.path()).ok()?).ok())
        .collect()
}

fn rewrite(world: &World, receipt: &Receipt) -> Result<(), String> {
    let file = receipt_file(world, &receipt.request).map_err(|failure| failure.message)?;
    let text = serde_json::to_string(receipt).map_err(|error| error.to_string())?;
    fs::write(file, text).map_err(|error| error.to_string())
}

/// How long the agent has to say that it took a held message before the next one is typed all the same.
const TAKEN: Duration = Duration::from_secs(60);

/// Type into each agent whose turn has ended the oldest of the messages held for it.
fn deliver(world: &World, mut type_in: impl FnMut(u64, &str) -> Result<(), String>) {
    let all = receipts(world);
    for place in world.agents() {
        let exited = fs::read_to_string(&place.status).is_ok_and(|s| s.starts_with("exited"));
        if place.state != "done" || exited {
            continue;
        }
        let mut here = all.iter().filter(|receipt| receipt.is_for(&place));
        let on_its_way = here.clone().any(|receipt| {
            let just_typed = receipt.queued
                && !receipt.held
                && receipt_file(world, &receipt.request)
                    .ok()
                    .and_then(|file| fs::metadata(file).ok()?.modified().ok()?.elapsed().ok())
                    .is_some_and(|age| age < TAKEN);
            just_typed && !since(world, receipt, &place.status)
        });
        if on_its_way {
            continue;
        }
        let Some(next) = here.find(|receipt| receipt.held) else {
            continue;
        };
        let mut next = next.clone();
        next.held = false;
        next.busy = false;
        next.before = place
            .said()
            .map_or(0, |said| said_by_user(&said, &next.text));
        // Noted before it is typed: it is not typed twice.
        if let Err(why) = rewrite(world, &next) {
            eprintln!("orcxide: agent send: {why}");
            continue;
        }
        if let Err(why) = type_in(next.terminal, &next.text) {
            eprintln!("orcxide: agent send: {why}");
            if why == refusal(next.terminal) {
                next.held = true;
                if let Err(why) = rewrite(world, &next) {
                    eprintln!("orcxide: agent send: {why}");
                }
            }
        }
    }
}

/// What a thread of the daemon does now and then.
pub fn deliver_held() {
    let Some(runtime) = runtime_directory() else {
        return;
    };
    // The terminals and projects are looked at only when something waits.
    if !read_receipts(&runtime.path().join("sends"))
        .iter()
        .any(|receipt| receipt.held)
    {
        return;
    }
    let sent = World::of_user().and_then(|world| {
        let client = client()?;
        deliver(&world, |session, text| type_in(&client, session, text));
        Ok(())
    });
    if let Err(failure) = sent {
        eprintln!("orcxide: agent send: {}", failure.message);
    }
}

/// Where the message of a receipt is: nothing while its turn may still come or run.
fn outcome(world: &World, receipt: &Receipt) -> Option<(&'static str, &'static str)> {
    let place = world
        .agents()
        .into_iter()
        .find(|p| p.terminal == receipt.terminal && p.status == receipt.status);
    let Some(place) = place else {
        return Some(("unproven", "its terminal is gone"));
    };
    if place.session.as_deref() != Some(receipt.session.as_str()) {
        return Some(("fenced", "the conversation was replaced"));
    }
    if receipt.held {
        return None;
    }
    let Some(said) = place.said() else {
        // Without a transcript a turn that ran already cannot be told from the one of the message.
        return if receipt.busy {
            Some(("unproven", "the agent gives no transcript and was busy"))
        } else {
            (place.state == "done" && since(world, receipt, &place.status))
                .then_some(("done", "success"))
        };
    };
    if said_by_user(&said, &receipt.text) <= receipt.before {
        return None;
    }
    (place.state == "done").then_some(("done", "success"))
}

/// Whether the status was written after the message was sent.
fn since(world: &World, receipt: &Receipt, status: &Path) -> bool {
    let written = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    receipt_file(world, &receipt.request)
        .ok()
        .and_then(|sent| written(&sent))
        .zip(written(status))
        .is_some_and(|(sent, status)| status > sent)
}

/// The reply and the code to exit with.
fn wait(
    world: &impl Fn() -> Result<World, Failure>,
    call: &Call,
    every: Duration,
) -> Result<(Reply, u8), Failure> {
    let request = call.required("request-id")?;
    let seconds = match call.allowing_empty("timeout") {
        Some("0") => 0,
        _ => call.positive("timeout")?.unwrap_or(WAIT),
    };
    if seconds > WAIT_MOST {
        return Err(Failure::argument(format!(
            "--timeout can be at most {WAIT_MOST} seconds."
        )));
    }
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut now = world()?;
    let Some(receipt) = kept(&now, request)? else {
        return Ok((
            Reply {
                result: json!({"status": "unproven", "reason": "receipt_unavailable",
                    "requestId": request}),
                text: format!(
                    "unproven (receipt_unavailable): orcxide found no `agent send` receipt for {request}. \
                     Pass the request ID printed by `orcxide agent send` (not an agent's session ID)."
                ),
            },
            1,
        ));
    };
    let read = format!("`orcxide agent read {PREFIX}{}`", receipt.session);
    let (status, reason) = loop {
        if let Some(found) = outcome(&now, &receipt) {
            break found;
        }
        if Instant::now() >= deadline {
            break ("timed_out", "");
        }
        thread::sleep(every);
        now = world()?;
    };
    let (text, code) = match status {
        "done" => (
            format!(
                "done: the turn that took the message ended (success). Read the reply with {read}."
            ),
            0,
        ),
        "timed_out" => (
            "timed_out: the message is still queued or its turn is still running. Run the same wait \
             again to keep waiting."
                .to_owned(),
            2,
        ),
        "fenced" => (
            format!("fenced ({reason}): orcxide can't follow that turn."),
            1,
        ),
        _ => (
            format!(
                "unproven ({reason}): orcxide can't tell whether the message's turn ended. Check with {read}."
            ),
            1,
        ),
    };
    let result = json!({"status": status, "reason": reason, "requestId": request,
        "orcxideSessionId": receipt.session});
    Ok((Reply { result, text }, code))
}

fn installed(call: &Call) -> Result<Reply, Failure> {
    if let Some(selector) = call.optional("worktree") {
        worktree_path(call.here, selector)?;
    }
    let config = Config::load().map_err(Failure::runtime)?;
    let search = std::env::var_os("PATH").unwrap_or_default();
    let launches = launches_of(&config.agents, &search);
    Ok(installed_of(&launches, &config.agents.default))
}

/// What `installed` says of the agents that can be started.
pub fn installed_of(launches: &[Launch], default: &str) -> Reply {
    let agents: Vec<(String, String, bool)> = launches
        .iter()
        .map(|launch| {
            let id = launch.key.clone().unwrap_or_else(|| launch.name.clone());
            let default = id == default;
            (id, launch.name.clone(), default)
        })
        .collect();
    named(&agents)
}

fn named(agents: &[(String, String, bool)]) -> Reply {
    let text = if agents.is_empty() {
        "No enabled agent CLIs found on this host.".to_owned()
    } else {
        agents
            .iter()
            .map(|(id, name, default)| {
                let default = if *default { " (default)" } else { "" };
                format!("{id:<20} {name}{default}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Reply {
        result: json!({"agents": agents
            .iter()
            .map(|(id, name, default)| json!({"id": id, "name": name, "default": default}))
            .collect::<Vec<_>>()}),
        text,
    }
}

#[cfg(test)]
mod tests;
