//! `worker-start` to `worker-list`: agents that orcxide starts for a task, and ends.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/cli/specs/orchestration-worker-specs.ts`, `src/cli/orchestration/workers/`,
//! `db/worker-terminal/worker-terminal-auto-release.ts` and `db/worker-dispatch/`; and, at commit f1b33602821c,
//! `src/main/runtime/rpc/methods/orchestration/worker/start/worker-keep-open-default.ts`.
//! What `worker-read` says of a transcript follows, at commit b776a4d281,
//! `src/main/runtime/rpc/methods/orchestration/worker/output/worker-output.ts` and
//! `src/shared/native-chat/transcript/worker-transcript-text.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use orcxide_core::{AGENTS, ItemChange, ItemStatus, Roots, add_resume_arguments, session_file_of};
use orcxide_protocol::runtime_directory;
use serde_json::{Value, json};

use crate::automations::Store;
use crate::backend::Repositories;

use super::super::automation::{store, workspace::Prepared};
use super::lifetime;
use super::preamble::preamble;
use super::readiness::{self, Seen};
use super::restarted;
use super::state::{Bound, Dispatch, Message, Role, State, Worker};
use super::world::{Launching, World};
use super::{Call, Failure, Reply, confirmed, dispatch, runs, stalls, tasks};

/// What the worker is called in its own brief: every terminal of orcxide has its handle there.
const OWN_HANDLE: &str = "\"$ORCXIDE_TERMINAL_HANDLE\"";
/// How much of the output of a released worker is kept.
pub(super) const KEPT_LINES: u64 = 2000;

const TERMINAL_STATES: [&str; 6] = [
    "active",
    "reclaimable",
    "retained",
    "release_pending",
    "release_unknown",
    "released",
];

pub fn seconds() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn no_dispatch(id: &str) -> Failure {
    Failure::new(
        "dispatch_not_found",
        format!("Dispatch {id} was not found."),
    )
}

fn found<'a>(state: &'a State, id: &str) -> Result<&'a Dispatch, Failure> {
    state.dispatch(id).ok_or_else(|| no_dispatch(id))
}

pub(super) fn terminal_of(handle: &str) -> Option<u64> {
    handle.strip_prefix("term_").and_then(|n| n.parse().ok())
}

/// The terminal that the worker's start opened and that is still there.
fn own_terminal(world: &World, dispatch: &Dispatch) -> Option<u64> {
    let worker = dispatch.worker.as_ref()?;
    if !worker.own_terminal || worker.released || dispatch.daemon != world.terminals.daemon() {
        return None;
    }
    terminal_of(&dispatch.assignee_handle).filter(|&id| world.terminals.alive(id))
}

fn user_kept(dispatch: &Dispatch) -> bool {
    dispatch.worker.as_ref().is_some_and(|w| w.user_kept)
}

/// How the terminal of a worker is accounted for.
fn terminal_state(dispatch: &Dispatch) -> &'static str {
    match &dispatch.worker {
        None => "retained",
        Some(worker) if worker.released => "released",
        Some(_) if dispatch.is_active() => "active",
        Some(worker) if worker.keep_open || !worker.own_terminal => "retained",
        Some(_) => "reclaimable",
    }
}

fn shown(dispatch: &Dispatch) -> Value {
    let worker = dispatch.worker.as_ref();
    json!({
        "dispatchId": dispatch.id,
        "taskId": dispatch.task_id,
        "runId": dispatch.run_id,
        "status": dispatch.status,
        "state": worker.map_or("unsupervised", |w| w.state.as_str()),
        "terminal": dispatch.assignee_handle,
        "terminalState": terminal_state(dispatch),
        "agent": worker.map(|w| &w.agent),
        "worktree": worker.map(|w| &w.directory),
        "keepOpen": worker.is_some_and(|w| w.keep_open),
        "autoReleaseAt": worker
            .and_then(|w| w.release_at)
            .and_then(|at| jiff::Timestamp::from_second(at).ok())
            .map(|at| at.to_string()),
        "lastFailure": dispatch.last_failure,
    })
}

fn line(dispatch: &Dispatch) -> String {
    let worker = dispatch.worker.as_ref();
    format!(
        "{}  {}  [{}]  {}  terminal {}",
        dispatch.id,
        dispatch.task_id,
        worker.map_or("unsupervised", |w| w.state.as_str()),
        dispatch.assignee_handle,
        terminal_state(dispatch)
    )
}

fn worker_reply(dispatch: &Dispatch) -> Reply {
    Reply {
        result: json!({"worker": shown(dispatch)}),
        text: line(dispatch),
    }
}

/// A worktree that was made for the worker.
struct NewWorktree {
    /// Whether its setup is to run; `None` leaves it to the project.
    setup: Option<bool>,
}

/// The folder where the worker is to work, and whether a worktree was made for it.
fn placed(call: &Call) -> Result<(PathBuf, Option<NewWorktree>), Failure> {
    let wanted = call.optional("worktree").unwrap_or("current");
    let creating = ["new-child", "new-top-level"].contains(&wanted);
    let only_new = [
        "name",
        "repo",
        "base-branch",
        "display-name",
        "comment",
        "setup",
    ];
    if !creating && let Some(flag) = only_new.into_iter().find(|flag| call.has(flag)) {
        return Err(Failure::argument(format!(
            "--{flag} is only for --worktree new-child or new-top-level."
        )));
    }
    match wanted {
        "current" => Ok((call.here.to_path_buf(), None)),
        _ if creating => {
            let setup = setup_wanted(call)?;
            Ok((created(call)?, Some(NewWorktree { setup })))
        }
        selector => super::super::orca::worktree_path(call.here, selector).map(|path| (path, None)),
    }
}

/// Wait until the setup has ended or its terminal is gone, and say why it failed.
fn await_setup(world: &World, terminal: u64, marker: &Path) -> Option<String> {
    loop {
        if let Ok(status) = std::fs::read_to_string(marker) {
            return (status.trim() != "0").then(|| format!("setup failed: exited with {status}"));
        }
        if !world.terminals.alive(terminal) || world.terminals.exited(terminal) {
            return Some("setup failed: its terminal was closed before it ended".to_owned());
        }
        std::thread::sleep(world.pause);
    }
}

/// The setup and the default tabs of a worktree that was made for a worker. The agent is held back until the setup
/// has ended where the project wants that.
fn prepared(world: &World, directory: &Path, setup: Option<bool>) -> (Prepared, Vec<String>) {
    let prepared = match world.terminals.prepare(directory, setup) {
        Ok(prepared) => prepared,
        Err(error) => return (Prepared::default(), vec![format!("setup failed: {error}")]),
    };
    let mut notes: Vec<String> = prepared.warning.clone().into_iter().collect();
    if prepared.waits
        && let (Some(terminal), Some(marker)) = (prepared.setup, &prepared.marker)
    {
        notes.extend(await_setup(world, terminal, marker));
    }
    (prepared, notes)
}

/// `terminal create` and `terminal split`: what the agent of a worker makes closes with it, unless it is to stay.
/// Binding is best effort: a terminal that could not be bound still opens, as it always has.
pub(in crate::cli) fn bind_caller(terminal: u64) {
    let caller = std::env::var("ORCXIDE_TERMINAL_HANDLE").ok();
    let Some(caller) = caller.as_deref().and_then(terminal_of) else {
        return;
    };
    let bound = store().and_then(|store| {
        let daemon = runtime_directory()
            .map(|directory| crate::backend::daemon_since(&directory))
            .ok_or("there is no runtime directory")?;
        bind_made(&store, &daemon, caller, terminal)
    });
    if let Err(error) = bound {
        eprintln!("orcxide: the terminal was not bound to its worker: {error}");
    }
}

/// [`lifetime::bind_created`].
pub(super) fn bind_made(
    store: &Store,
    daemon: &str,
    caller: u64,
    terminal: u64,
) -> Result<(), String> {
    lifetime::bind_created(store, daemon, caller, terminal)
}

/// The setup and the default tabs that a start opened close with its worker.
fn bind_tabs(state: &mut State, daemon: &str, claimed: &Dispatch, worker: u64, made: &Prepared) {
    let marker = made
        .marker
        .as_ref()
        .map(|m| m.to_string_lossy().into_owned());
    let setup = made.setup.map(|id| (id, Role::Setup, marker));
    let tabs = made.tabs.iter();
    let tabs = tabs.map(|&(_, id)| (id, Role::ConfiguredTab, None));
    for (terminal, role, marker) in setup.into_iter().chain(tabs) {
        let bound = Bound {
            terminal,
            daemon: daemon.to_owned(),
            worker,
            task: claimed.task_id.clone(),
            role,
            marker,
        };
        lifetime::bind(state, bound);
    }
}

/// Give the terminals that were made for a worker their tabs.
fn show_made(world: &World, directory: &Path, agent: Option<u64>, prepared: &Prepared) {
    let tabs = prepared.tabs.iter().map(|&(_, id)| id);
    for id in agent.into_iter().chain(prepared.setup).chain(tabs) {
        world.terminals.show(id, directory);
    }
}

/// What `--setup` asks for: run it, skip it, or what the project does.
pub(in crate::cli) fn setup_wanted(call: &Call) -> Result<Option<bool>, Failure> {
    match call.optional("setup") {
        None | Some("inherit") => Ok(None),
        Some("run") => Ok(Some(true)),
        Some("skip") => Ok(Some(false)),
        Some(_) => Err(Failure::argument("--setup is run, skip or inherit.")),
    }
}

/// What `worktree create` starts in a new worktree: its setup in a terminal and its default tabs, each with a tab in
/// the open window. Where an agent is to follow and the project has it wait, the setup is waited for. Gives the
/// terminal of the setup and what is to be said.
pub(in crate::cli) fn set_up_new(
    repositories: &Repositories,
    directory: &Path,
    wanted: Option<bool>,
    agent_follows: bool,
) -> Result<(Option<u64>, Vec<String>), Failure> {
    let listed = repositories
        .list()
        .into_iter()
        .find(|p| p.worktrees.iter().any(|w| w.path == directory));
    let Some(repository) = listed.map(|p| p.repository.path) else {
        return Ok((None, Vec::new()));
    };
    let hooks = repositories
        .hooks(repository, directory.to_owned())
        .map_err(Failure::runtime)?;
    // Nothing to start: no daemon is asked for.
    if hooks.setup.is_none() && hooks.tabs.is_empty() {
        return Ok((None, Vec::new()));
    }
    let world = World::of_user()?;
    let prepared = match world.terminals.prepare(directory, wanted) {
        Ok(prepared) => prepared,
        Err(error) => return Ok((None, vec![format!("setup failed: {error}")])),
    };
    show_made(&world, directory, None, &prepared);
    let mut notes: Vec<String> = prepared.warning.clone().into_iter().collect();
    if agent_follows
        && prepared.waits
        && let (Some(terminal), Some(marker)) = (prepared.setup, &prepared.marker)
    {
        notes.extend(await_setup(&world, terminal, marker));
    }
    Ok((prepared.setup, notes))
}

/// The item that `--item` names, which only the chat of a bot can.
fn wanted_item(world: &World, call: &Call) -> Result<Option<u64>, Failure> {
    let Some(number) = call.positive("item")? else {
        return Ok(None);
    };
    if world.environment.bot.is_none() {
        return Err(Failure::argument("--item is for the chat of a bot."));
    }
    let items = world.environment.items.as_ref();
    let list = items
        .ok_or_else(|| Failure::runtime("HOME is not set"))?
        .list()
        .map_err(Failure::runtime)?;
    if list.iter().any(|item| item.number == number) {
        Ok(Some(number))
    } else {
        Err(Failure::argument(format!("There is no item {number}.")))
    }
}

/// Link the worker to the item. An own item moves to In progress, unless it still asks the owner something.
fn link_item(world: &World, number: u64, dispatch: &str) -> Result<(), String> {
    let (Some(items), Some(bot)) = (&world.environment.items, &world.environment.bot) else {
        return Ok(());
    };
    let list = items.list().map_err(|error| error.to_string())?;
    let Some(item) = list.into_iter().find(|item| item.number == number) else {
        return Err(format!("There is no item {number}."));
    };
    let moves = &item.bot == bot && item.status.open() && item.asked().next().is_none();
    let change = ItemChange {
        status: moves.then_some(ItemStatus::InProgress),
        links: vec![dispatch.to_owned()],
        ..ItemChange::default()
    };
    items.set(&item.bot, number, change, None, seconds())
}

/// Make a worktree for the worker, as `worktree create` does.
fn created(call: &Call) -> Result<PathBuf, Failure> {
    let name = call
        .optional("name")
        .map_or_else(|| format!("worker-{}", seconds()), str::to_owned);
    let mut words = vec!["worktree", "create", "--name", &name, "--json"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    // A child is nested under the worktree this is run in, as `worktree create` infers.
    if call.optional("worktree") == Some("new-top-level") {
        words.push("--no-parent".to_owned());
    }
    for flag in ["repo", "base-branch", "comment"] {
        if let Some(value) = call.optional(flag) {
            words.push(format!("--{flag}={value}"));
        }
    }
    let mut out = Vec::new();
    let done = crate::cli::run(&words, call.here, &mut out);
    let answer: Value = serde_json::from_slice(&out).unwrap_or_default();
    if let Err(error) = done {
        return Err(refused(&answer, error));
    }
    answer["result"]["worktree"]["path"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| Failure::runtime("The new worktree has no path."))
}

/// Why `worktree create` refused, out of what it told as JSON.
fn refused(answer: &Value, error: String) -> Failure {
    let told = &answer["error"];
    let message = told["message"].as_str().map_or(error, str::to_owned);
    let code = if told["code"] == "invalid_argument" {
        "invalid_argument"
    } else {
        "runtime_error"
    };
    let steps = told["data"]["nextSteps"].as_array();
    steps
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .fold(Failure::new(code, message), Failure::next)
}

/// What `worker-start` was asked, once it is checked.
struct Start {
    agent: Option<String>,
    terminal: Option<String>,
    arguments: Vec<String>,
    /// How long the agent is waited for.
    timeout: Duration,
}

fn checked(call: &Call) -> Result<Start, Failure> {
    let task_flags = ["task", "spec", "spec-file"];
    if task_flags.into_iter().filter(|flag| call.has(flag)).count() != 1 {
        return Err(Failure::argument(
            "Pass exactly one of --task, --spec or --spec-file.",
        ));
    }
    let agent = call.optional("agent").map(str::to_owned);
    let terminal = call.optional("terminal").map(str::to_owned);
    if agent.is_some() == terminal.is_some() && !call.has("retry-of") {
        return Err(Failure::argument(
            "Pass --agent <agent> or --terminal <handle>.",
        ));
    }
    if call.has("effort") && !call.has("model") {
        return Err(Failure::argument("--effort requires --model."));
    }
    if terminal.is_some() && call.has("model") {
        return Err(Failure::argument(
            "--model cannot be combined with --terminal.",
        ));
    }
    if call.has("retry-of") && !call.has("task") {
        return Err(Failure::argument(
            "--retry-of needs --task naming the failed Task.",
        ));
    }
    let mut arguments = Vec::new();
    if let Some(model) = call.optional("model") {
        arguments.extend(model_arguments(
            agent.as_deref().unwrap_or_default(),
            model,
            call.optional("effort"),
        )?);
    }
    let timeout = call.positive("timeout-ms")?.unwrap_or(readiness::TIMEOUT);
    Ok(Start {
        agent,
        terminal,
        arguments,
        timeout: Duration::from_millis(timeout),
    })
}

/// How the model and effort are given to the agent on its command line, for the agents whose model Orca chooses.
// The flags follow `agent-session-option-catalog-*.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
pub fn model_arguments(
    agent: &str,
    model: &str,
    effort: Option<&str>,
) -> Result<Vec<String>, Failure> {
    let flag = match agent {
        "claude" | "antigravity" => Some("--effort"),
        "copilot" | "grok" | "muse" => Some("--reasoning-effort"),
        "omp" => Some("--thinking"),
        // Codex takes it as a setting; these others have no flag for it.
        "codex" | "cursor" | "opencode" => None,
        _ => {
            return Err(Failure::argument(
                "--model is supported for claude, codex, antigravity, copilot, cursor, grok, muse, omp and opencode; other agents launch with the model of their own config.",
            ));
        }
    };
    let mut model = model;
    // Antigravity runs its default model for a model that names another level than `--effort`.
    if agent == "antigravity"
        && let Some(effort) = effort
        && let Some((family, level)) = model.rsplit_once('-')
        && ["low", "medium", "high"].contains(&level)
        && level != effort
    {
        model = family;
    }
    let mut arguments = vec!["--model".to_owned(), model.to_owned()];
    match (flag, effort) {
        (_, None) => {}
        (Some(flag), Some(effort)) => arguments.extend([flag.to_owned(), effort.to_owned()]),
        (None, Some(effort)) if agent == "codex" => arguments.extend([
            "-c".to_owned(),
            format!("model_reasoning_effort=\"{effort}\""),
        ]),
        (None, Some(_)) => {
            return Err(Failure::argument(
                "--effort is not supported for this agent; leave it out.",
            ));
        }
    }
    Ok(arguments)
}

/// The Run of the coordinator; with `--spec` and none bound, a new one.
fn run_for(world: &World, state: &mut State, call: &Call, from: &str) -> Result<String, Failure> {
    match runs::chosen(world, state, call) {
        Err(failure) if failure.code == "run_required" && !call.has("task") => {
            let title = call
                .optional("task-title")
                .or_else(|| call.optional("spec"))
                .unwrap_or("Worker");
            let objective: String = title.chars().take(80).collect();
            let daemon = world.terminals.daemon();
            Ok(runs::create_run(state, &objective, from, &daemon).id)
        }
        chosen => chosen,
    }
}

/// Open the retried task again, and say what the start takes over from the attempt before.
fn retried(state: &mut State, call: &Call, task: &str) -> Result<Option<Worker>, Failure> {
    let Some(before) = call.optional("retry-of") else {
        return Ok(None);
    };
    let before = found(state, before)?;
    if before.task_id != task || before.is_active() || before.status == "completed" {
        return Err(Failure::argument(format!(
            "--retry-of needs the failed Dispatch of Task {task}."
        )));
    }
    let worker = before.worker.clone();
    if before.status == "circuit_broken" {
        return Err(Failure::new(
            "task_not_startable",
            format!("Task {task} has failed too often; make a new Task."),
        ));
    }
    state.set_task(task, "ready", None);
    Ok(worker)
}

/// What `--agent` calls the agent that is shown as `name`.
fn agent_id(name: &str) -> String {
    let known = AGENTS.iter().find(|agent| agent.name == name);
    known.map_or(name, |agent| agent.id).to_owned()
}

/// Whether the chat of a bot is at the head of who starts from the terminal `from`.
fn started_for_bot(state: &State, from: &str, daemon: &str, bot: Option<&str>) -> bool {
    let mut seen = BTreeSet::new();
    let mut handle = Some(from);
    while let Some(at) = handle.filter(|&at| seen.insert(at)) {
        let dispatch = state
            .dispatches
            .iter()
            .rev()
            .find(|d| d.assignee_handle == at && d.daemon == daemon);
        if dispatch.is_some_and(|d| d.bot.is_some()) {
            return true;
        }
        handle = dispatch.and_then(|d| d.creator.as_deref());
    }
    bot.is_some()
}

/// Take the task for a worker whose terminal is yet to come.
fn claim(
    world: &World,
    call: &Call,
    start: &Start,
    directory: &std::path::Path,
    follow: Option<&FollowUp>,
) -> Result<(Dispatch, String), Failure> {
    let from = world.caller(call, "from")?;
    let daemon = world.terminals.daemon();
    world.change(|state| {
        let (task, before) = if let Some(id) = call.optional("task") {
            let before = retried(state, call, id)?;
            (
                state.task(id).ok_or_else(|| tasks::no_task(id))?.clone(),
                before,
            )
        } else {
            let run = run_for(world, state, call, &from)?;
            (tasks::create_task(state, call, &run)?, None)
        };
        // The agent and folder of a terminal that is taken over.
        let there = start
            .terminal
            .as_deref()
            .and_then(terminal_of)
            .and_then(|id| world.terminals.agent(id));
        // What a follow-up takes over from the worker before, where the terminal does not tell it.
        let earlier = follow
            .and_then(|follow| state.dispatch(&follow.of))
            .and_then(|dispatch| dispatch.worker.clone());
        let agent = start
            .agent
            .clone()
            .or_else(|| there.as_ref().map(|(name, _)| agent_id(name)))
            .or_else(|| before.as_ref().map(|w| w.agent.clone()))
            .or_else(|| earlier.as_ref().map(|w| w.agent.clone()))
            .unwrap_or_default();
        let to = start
            .terminal
            .clone()
            .unwrap_or_else(|| "starting".to_owned());
        let made = dispatch::create_dispatch(
            state,
            &task.id,
            &to,
            Some(&from),
            &daemon,
            world.settings.depth(),
        )?;
        let new = ["new-child", "new-top-level"]
            .iter()
            .any(|&new| call.optional("worktree") == Some(new));
        // Made now, or by the attempt whose folder is taken over.
        let made_worktree = new
            || (there.is_none()
                && !call.has("worktree")
                && before.as_ref().is_some_and(|w| w.made_worktree));
        let elsewhere = there
            .map(|(_, folder)| folder)
            .or_else(|| before.map(|w| w.directory))
            .filter(|_| !call.has("worktree"));
        let worker = Worker {
            state: "starting".to_owned(),
            made_worktree,
            agent,
            model: call
                .optional("model")
                .map(str::to_owned)
                .or_else(|| earlier.and_then(|w| w.model)),
            directory: elsewhere.unwrap_or_else(|| directory.to_string_lossy().into_owned()),
            own_terminal: start.terminal.is_none(),
            // A worker in a workspace of its own is the chat of that workspace, so it stays. One that works for a
            // bot closes: the bot follows the work on its items.
            keep_open: call.has("keep-open")
                || (new
                    && !started_for_bot(state, &from, &daemon, world.environment.bot.as_deref())),
            ..Worker::default()
        };
        let bot = world.environment.bot.clone();
        for found in state.dispatches.iter_mut().filter(|d| d.id == made.id) {
            found.worker = Some(worker.clone());
            found.creator = Some(from.clone());
            found.bot.clone_from(&bot);
            found.follow_up_of = follow.map(|follow| follow.of.clone());
        }
        // Reusing a settled worker's terminal cancels its release.
        if start.terminal.is_some() {
            for old in state
                .dispatches
                .iter_mut()
                .filter(|d| d.assignee_handle == to && d.id != made.id)
            {
                if let Some(worker) = &mut old.worker {
                    worker.release_at = None;
                    worker.own_terminal = false;
                }
            }
        }
        let dispatch = found(state, &made.id)?.clone();
        Ok((dispatch, task.spec))
    })
}

/// What makes a start the next task of a worker that finished.
pub struct FollowUp {
    /// The Dispatch before.
    pub of: String,
    /// The conversation that a new terminal takes up.
    pub resume: Option<String>,
}

/// Keep how the start of the worker of `claimed` went, and what its worktree was opened with. Also gives the terminals
/// of failed setups that a retry replaces.
fn record_started(
    world: &World,
    call: &Call,
    claimed: &Dispatch,
    started: &Result<u64, String>,
    tabs: &Prepared,
) -> Result<(Dispatch, Vec<u64>), Failure> {
    let reports = started
        .as_ref()
        .ok()
        .and_then(|&id| world.terminals.status_file(id));
    let daemon = world.terminals.daemon();
    let mut replaced = Vec::new();
    let dispatch = world.change(|state| {
        if let &Ok(id) = started {
            if call.has("retry-of") {
                replaced = lifetime::retried_setups(state, &daemon, &claimed.task_id);
            }
            bind_tabs(state, &daemon, claimed, id, tabs);
        }
        if let Err(error) = started {
            state.fail_dispatch(&claimed.id, error);
        }
        for found in state.dispatches.iter_mut().filter(|d| d.id == claimed.id) {
            if let &Ok(id) = started {
                found.assignee_handle = format!("term_{id}");
            }
            if let Some(worker) = &mut found.worker {
                let now = if started.is_ok() { "ready" } else { "failed" };
                // A worker can have reported before this is written.
                if worker.state == "starting" {
                    now.clone_into(&mut worker.state);
                }
                worker.status_file.clone_from(&reports);
            }
        }
        Ok(found(state, &claimed.id)?.clone())
    })?;
    Ok((dispatch, replaced))
}

pub fn start(world: &World, call: &Call) -> Result<Reply, Failure> {
    start_following(world, call, None)
}

pub fn start_following(
    world: &World,
    call: &Call,
    follow: Option<&FollowUp>,
) -> Result<Reply, Failure> {
    let request = call.optional("retry-request");
    if let Some(request) = request
        && let Some((_, result, text)) = world.read()?.receipts.get(request)
    {
        return Ok(Reply {
            result: result.clone(),
            text: text.clone(),
        });
    }
    let mut start = checked(call)?;
    if let Some(follow) = follow
        && let Some(session) = &follow.resume
    {
        let agent = start.agent.clone().unwrap_or_default();
        add_resume_arguments(&mut start.arguments, &agent, session);
    }
    let item = wanted_item(world, call)?;
    let (directory, made) = if start.terminal.is_some() && !call.has("worktree") {
        (call.here.to_path_buf(), None)
    } else {
        placed(call)?
    };
    let (tabs, mut notes) = made.as_ref().map_or_else(
        || (Prepared::default(), Vec::new()),
        |made| prepared(world, &directory, made.setup),
    );
    let (claimed, spec) = claim(world, call, &start, &directory, follow)
        .inspect_err(|_| show_made(world, &directory, None, &tabs))?;
    let worker = claimed.worker.clone().unwrap_or_default();
    let started = match &start.terminal {
        Some(handle) => terminal_of(handle)
            .ok_or_else(|| format!("{handle} is not the handle of a terminal"))
            .and_then(|id| {
                let brief = preamble(&claimed.task_id, &claimed.id, handle, &spec);
                world.terminals.enter(id, &brief).map(|()| id)
            }),
        None => world.terminals.start(&Launching {
            agent: worker.agent.clone(),
            directory: PathBuf::from(&worker.directory),
            arguments: start.arguments.clone(),
            prompt: preamble(&claimed.task_id, &claimed.id, OWN_HANDLE, &spec),
        }),
    };
    let (dispatch, replaced) = record_started(world, call, &claimed, &started, &tabs)?;
    close_all(world, &replaced);
    if made.is_some() {
        let agent = started.as_ref().ok().copied();
        show_made(world, &directory, agent, &tabs);
    }
    if let (Some(number), Ok(_)) = (item, &started)
        && let Err(error) = link_item(world, number, &dispatch.id)
    {
        notes.push(format!("item {number} was not linked: {error}"));
    }
    let retry = format!(
        "Retry with --task {} --retry-of {}.",
        dispatch.task_id, dispatch.id
    );
    let terminal = match started {
        Ok(terminal) => terminal,
        Err(error) => return Err(Failure::new("worker_start_failed", error).next(retry)),
    };
    notes.extend(first_worker(world));
    // A terminal that is taken over has its agent there already.
    let pending = match &start.terminal {
        Some(_) => None,
        None => await_agent(world, &dispatch, terminal, start.timeout)
            .map_err(|failure| failure.next(retry))?,
    };
    let reply = match pending {
        Some((mut result, mut text)) => {
            if !notes.is_empty() {
                result["warnings"] = json!(notes);
                for note in &notes {
                    text = format!("{text}\n{note}");
                }
            }
            Reply { result, text }
        }
        None => started_reply(&dispatch, &notes),
    };
    if let Some(request) = request {
        world.change(|state| {
            let receipt = (
                "worker-start".to_owned(),
                reply.result.clone(),
                reply.text.clone(),
            );
            state.receipts.insert(request.to_owned(), receipt);
            Ok(())
        })?;
    }
    Ok(reply)
}

/// Wait for the agent of a new worker. Gives what is answered when the start goes on without it.
fn await_agent(
    world: &World,
    dispatch: &Dispatch,
    terminal: u64,
    timeout: Duration,
) -> Result<Option<(Value, String)>, Failure> {
    let agent = dispatch.worker.as_ref().map_or("", |w| w.agent.as_str());
    let blocked = match readiness::wait(world, terminal, agent, timeout) {
        Seen::Ready => return Ok(None),
        Seen::Waiting(blocked) => blocked,
        Seen::Ended => {
            let cause = "Agent did not become ready (exited).";
            world.change(|state| {
                state.fail_dispatch(&dispatch.id, cause);
                for found in state.dispatches.iter_mut().filter(|d| d.id == dispatch.id) {
                    if let Some(worker) = &mut found.worker {
                        "failed".clone_into(&mut worker.state);
                    }
                }
                Ok(())
            })?;
            return Err(Failure::new("worker_start_failed", cause));
        }
    };
    let ready_by = seconds() + readiness::DEADLINE;
    let shown = readiness::screen(world, terminal);
    let waits = world.change(|state| {
        let mut waits = false;
        for found in state.dispatches.iter_mut().filter(|d| d.id == dispatch.id) {
            let active = found.is_active();
            if let Some(worker) = &mut found.worker
                && active
                && worker.state == "ready"
            {
                "starting".clone_into(&mut worker.state);
                worker.ready_by = Some(ready_by);
                waits = true;
            }
        }
        if let Some(blocked) = blocked {
            readiness::tell_blocked(state, &dispatch.id, blocked, shown.as_deref());
        }
        Ok(waits)
    })?;
    // One that reported meanwhile needs no waiting for.
    Ok(waits.then(|| readiness::pending(world, dispatch, terminal, ready_by, blocked)))
}

/// A start that waits for its agent, looked at again: it is ready, or it waits on, or it has failed.
fn tend_start(world: &World, dispatch: &Dispatch, terminal: u64) -> Result<(), Failure> {
    let Some(worker) = &dispatch.worker else {
        return Ok(());
    };
    let Some(ready_by) = worker.ready_by else {
        return Ok(());
    };
    let daemon = world.terminals.daemon();
    let seen = if dispatch.daemon == daemon {
        readiness::look(world, terminal, &worker.agent, true)
    } else {
        Seen::Ended
    };
    let late = seconds() >= ready_by;
    let shown = match seen {
        Seen::Ready => None,
        Seen::Waiting(None) if !late => return Ok(()),
        Seen::Waiting(Some(_)) if !late && worker.told.iter().any(|k| k == "start-blocked") => {
            return Ok(());
        }
        _ => readiness::screen(world, terminal),
    };
    world.change(|state| {
        match seen {
            Seen::Ready => {
                for found in state.dispatches.iter_mut().filter(|d| d.id == dispatch.id) {
                    if let Some(worker) = &mut found.worker
                        && worker.state == "starting"
                    {
                        "ready".clone_into(&mut worker.state);
                        worker.ready_by = None;
                    }
                }
            }
            Seen::Ended => readiness::fail(
                state,
                &dispatch.id,
                "Its terminal ended before the agent took its task.",
                shown.as_deref(),
            ),
            Seen::Waiting(_) if late => readiness::fail(
                state,
                &dispatch.id,
                "Its agent wasn't ready within 10 min.",
                shown.as_deref(),
            ),
            Seen::Waiting(Some(blocked)) => {
                readiness::tell_blocked(state, &dispatch.id, blocked, shown.as_deref());
            }
            Seen::Waiting(None) => {}
        }
        Ok(())
    })
}

/// What a bot is to say to its owner when this is the first worker it started for them.
fn first_worker(world: &World) -> Option<String> {
    let of = &world.environment;
    crate::work_intro::tip(
        of.bots.as_ref()?,
        of.bot.as_deref()?,
        of.status_file.as_deref()?,
        crate::work_intro::Topic::CodeWork,
    )
}

fn started_reply(dispatch: &Dispatch, notes: &[String]) -> Reply {
    let mut reply = Reply {
        result: json!({"runId": dispatch.run_id, "taskId": dispatch.task_id, "dispatchId": dispatch.id,
            "worker": shown(dispatch)}),
        text: format!(
            "Started {} for {} in {} [ready]",
            dispatch.id, dispatch.task_id, dispatch.assignee_handle
        ),
    };
    if dispatch.worker.as_ref().is_some_and(|w| w.keep_open) {
        reply.result["keptOpen"] = json!(true);
        reply.text = format!("{}\nKept open after it finishes", reply.text);
    }
    if !notes.is_empty() {
        reply.result["warnings"] = json!(notes);
        for note in notes {
            reply.text = format!("{}\n{note}", reply.text);
        }
    }
    reply
}

pub fn show(world: &World, call: &Call) -> Result<Reply, Failure> {
    let state = world.read()?;
    let dispatch = found(&state, call.required("dispatch")?)?;
    let mut reply = worker_reply(dispatch);
    let agent = terminal_of(&dispatch.assignee_handle)
        .filter(|_| dispatch.daemon == world.terminals.daemon())
        .and_then(|id| world.terminals.state(id));
    reply.result["observation"] = json!({
        "agentState": agent,
        "agentWait": (agent.as_deref() == Some("waiting")).then_some("hook"),
    });
    if let Some(agent) = agent {
        reply.text = format!("{}  agent {agent}", reply.text);
    }
    Ok(reply)
}

/// The file of the conversation of the agent of a worker, and the agent it is of.
fn transcript_of(worker: &Worker) -> Option<(String, PathBuf)> {
    let status = Path::new(worker.status_file.as_deref()?);
    let agent = worker.agent.split(':').next().unwrap_or_default();
    let told = std::fs::read_to_string(status.with_extension("transcript")).ok();
    let file = told.map(|path| PathBuf::from(path.trim()));
    let file = file.filter(|file| file.is_file()).or_else(|| {
        let id = crate::status::conversation(status)?;
        session_file_of(&Roots::of_user()?, agent, &id)
    })?;
    Some((agent.to_owned(), file))
}

/// One message as `worker-read` says it.
fn said_line(message: &orcxide_core::Message) -> String {
    let role = if message.from_user {
        "user"
    } else {
        "assistant"
    };
    let Some(call) = &message.call else {
        return format!("[{role}] {}", message.text);
    };
    let mut line = format!("[{role}] [tool {}] {}", call.name, message.text);
    if let Some(output) = &call.output {
        let kind = if call.failed {
            "tool result error"
        } else {
            "tool result"
        };
        let _ = write!(line, "\n[{kind}] {output}");
    }
    line
}

/// The messages of a conversation from `cursor` on, or its newest ones, and where to go on from.
fn transcript_page(
    id: &str,
    agent: &str,
    file: &Path,
    cursor: Option<&str>,
    limit: usize,
) -> Result<Reply, Failure> {
    let changed = || {
        Failure::new(
            "source_changed",
            "The cursor is of another source. Omit --cursor to start over.",
        )
    };
    let all: Vec<orcxide_core::Message> = orcxide_core::chat_window(agent, file, usize::MAX / 2)
        .messages
        .into_iter()
        .filter(|message| message.aside.is_none())
        .collect();
    let (from, to) = match cursor {
        Some(cursor) => {
            let from = cursor
                .strip_prefix("t.")
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|&from| from <= all.len())
                .ok_or_else(changed)?;
            (from, all.len().min(from.saturating_add(limit)))
        }
        None => (all.len().saturating_sub(limit), all.len()),
    };
    let shown: Vec<String> = all[from..to].iter().map(said_line).collect();
    let next = format!("t.{to}");
    let body = if shown.is_empty() {
        "No transcript messages returned. This exact transcript read did not request terminal evidence.".to_owned()
    } else {
        shown.join("\n\n")
    };
    Ok(Reply {
        result: json!({"dispatchId": id, "source": "transcript", "provider": agent,
            "transcript": {"messages": shown}, "cursor": next}),
        text: format!(
            "Source: transcript (provider={agent})\nContinuation cursor (opaque; pass unchanged to --cursor): \
             {next}\n\n{body}"
        ),
    })
}

pub fn read(world: &World, call: &Call) -> Result<Reply, Failure> {
    let source = call.optional("source").unwrap_or("auto");
    if !["auto", "transcript", "terminal"].contains(&source) {
        return Err(Failure::argument(
            "--source must be auto, transcript, or terminal",
        ));
    }
    let cursor = call.optional("cursor");
    let limit = usize::try_from(call.positive("limit")?.unwrap_or(120)).unwrap_or(usize::MAX);
    let state = world.read()?;
    let dispatch = found(&state, call.required("dispatch")?)?;
    let kept = dispatch.worker.as_ref().and_then(|w| w.output.as_deref());
    let transcript = (source != "terminal")
        .then(|| dispatch.worker.as_ref().and_then(transcript_of))
        .flatten();
    if let Some((agent, file)) = transcript {
        return transcript_page(&dispatch.id, &agent, &file, cursor, limit);
    }
    if source == "transcript" {
        return Err(Failure::new(
            "transcript_required",
            "This worker has no transcript or chat history to read. Retry with --source auto or terminal.",
        ));
    }
    if cursor.is_some() {
        return Err(Failure::new(
            "source_changed",
            "The cursor is of another source. Omit --cursor to start over.",
        ));
    }
    let output = if let Some(kept) = kept {
        let lines: Vec<&str> = kept.lines().collect();
        lines[lines.len().saturating_sub(limit)..].join("\n")
    } else {
        terminal_of(&dispatch.assignee_handle)
            .filter(|_| dispatch.daemon == world.terminals.daemon())
            .ok_or_else(|| Failure::new("source_unavailable", "Its output is no longer available."))
            .and_then(|id| {
                let limit = u64::try_from(limit).unwrap_or(u64::MAX);
                world.terminals.read(id, limit).map_err(Failure::runtime)
            })?
    };
    Ok(Reply {
        result: json!({"dispatchId": dispatch.id, "source": "terminal", "output": output}),
        text: output,
    })
}

/// The Dispatch and those that its terminal started, and theirs.
pub(super) fn with_helpers(state: &State, id: &str) -> Vec<Dispatch> {
    let mut found: Vec<Dispatch> = state.dispatch(id).cloned().into_iter().collect();
    let mut seen: BTreeSet<String> = found.iter().map(|d| d.id.clone()).collect();
    let mut at = 0;
    while at < found.len() {
        let (handle, daemon) = (found[at].assignee_handle.clone(), found[at].daemon.clone());
        let helpers = state.dispatches.iter().filter(|d| {
            d.is_active() && d.daemon == daemon && d.creator.as_deref() == Some(handle.as_str())
        });
        for helper in helpers {
            if seen.insert(helper.id.clone()) {
                found.push(helper.clone());
            }
        }
        at += 1;
    }
    found
}

/// Fence a Dispatch: its worker can no longer report, and the task can be handed out again.
pub(super) fn fence(state: &mut State, id: &str, how: &str, released: bool) {
    state.fail_dispatch(id, how);
    for found in state.dispatches.iter_mut().filter(|d| d.id == id) {
        if let Some(worker) = &mut found.worker {
            how.clone_into(&mut worker.state);
            worker.released |= released;
            worker.release_at = None;
            worker.held = false;
        }
    }
}

pub fn stop(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("dispatch")?;
    let state = world.read()?;
    let target = found(&state, id)?;
    if !target.is_active() {
        return Ok(worker_reply(target));
    }
    if user_kept(target) {
        return Err(Failure::new(
            "terminal_kept_open",
            format!(
                "The user chose Keep open for Dispatch {id}, so it was not stopped. Only the user can undo that, \
                 with Allow Auto-Close on its tab; then run worker-stop again."
            ),
        ));
    }
    let all = with_helpers(&state, id);
    let running: Vec<(String, u64)> = all
        .iter()
        .filter(|d| d.id == id || !d.worker.as_ref().is_some_and(|w| w.keep_open))
        .filter_map(|d| Some((d.id.clone(), own_terminal(world, d)?)))
        .collect();
    if !running.is_empty() {
        let lost: Vec<String> = running
            .iter()
            .map(|(dispatch, id)| format!("term_{id} (the worker of {dispatch})"))
            .collect();
        let bound: Vec<u64> = running
            .iter()
            .flat_map(|&(_, terminal)| bound_to(world, &state, terminal))
            .collect();
        confirmed(
            call,
            &format!(
                "what runs in {}: the conversation on screen and any work it has not reported{}. Files stay.",
                lost.join(", "),
                and_bound(&bound)
            ),
        )?;
    }
    let mut outputs = Vec::new();
    let mut closed = Vec::new();
    for (dispatch, terminal) in &running {
        outputs.push((
            dispatch.clone(),
            world.terminals.read(*terminal, KEPT_LINES).ok(),
        ));
        match world.terminals.close(*terminal) {
            Ok(()) => {
                close_bound(world, *terminal)?;
                closed.push(dispatch.clone());
            }
            Err(error) => return Err(Failure::new("stop_unknown", error)),
        }
    }
    let dispatch = world.change(|state| {
        for helper in &all {
            fence(state, &helper.id, "stopped", closed.contains(&helper.id));
        }
        keep_output(state, outputs);
        Ok(found(state, id)?.clone())
    })?;
    let mut reply = worker_reply(&dispatch);
    let helpers: Vec<&str> = all.iter().skip(1).map(|d| d.id.as_str()).collect();
    reply.result["helpers"] = json!(helpers);
    reply.result["processAction"] = json!(if closed.is_empty() {
        "none"
    } else {
        "closed_agent_terminal"
    });
    Ok(reply)
}

pub(super) fn keep_output(state: &mut State, outputs: Vec<(String, Option<String>)>) {
    for (id, output) in outputs {
        for found in state.dispatches.iter_mut().filter(|d| d.id == id) {
            if let Some(worker) = &mut found.worker {
                worker.output.clone_from(&output);
            }
        }
    }
}

pub fn abandon(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("dispatch")?;
    world.mutate(call, "worker-abandon", |state| {
        if found(state, id)?.is_active() {
            fence(state, id, "abandoned", false);
        }
        Ok(worker_reply(found(state, id)?))
    })
}

/// The terminals that close with the worker in `terminal`.
fn bound_to(world: &World, state: &State, terminal: u64) -> Vec<u64> {
    let daemon = world.terminals.daemon();
    lifetime::closing(state, &daemon, terminal, |id| world.terminals.alive(id))
}

/// Close what was bound to the worker in `terminal`. One that does not close does not fail the worker's own end.
fn close_bound(world: &World, terminal: u64) -> Result<(), Failure> {
    let daemon = world.terminals.daemon();
    let closes = world.change(|state| {
        Ok(lifetime::unbind(state, &daemon, terminal, |id| {
            world.terminals.alive(id)
        }))
    })?;
    close_all(world, &closes);
    Ok(())
}

fn close_all(world: &World, terminals: &[u64]) {
    for &id in terminals {
        if let Err(error) = world.terminals.close(id) {
            eprintln!("orcxide: terminal {id} was not closed: {error}");
        }
    }
}

/// What a confirmation says besides of the terminals that close with a worker.
fn and_bound(terminals: &[u64]) -> String {
    if terminals.is_empty() {
        return String::new();
    }
    let named: Vec<String> = terminals.iter().map(|id| format!("term_{id}")).collect();
    format!(
        "; and in {}, opened for it or by it, which close with it",
        named.join(", ")
    )
}

/// Close the terminal of a settled worker, keeping what it showed.
fn release_now(world: &World, id: &str, terminal: u64) -> Result<(), Failure> {
    let output = world.terminals.read(terminal, KEPT_LINES).ok();
    world
        .terminals
        .close(terminal)
        .map_err(|error| Failure::new("release_unknown", error))?;
    close_bound(world, terminal)?;
    world.change(|state| {
        for found in state.dispatches.iter_mut().filter(|d| d.id == id) {
            if let Some(worker) = &mut found.worker {
                worker.released = true;
                worker.keep_open = false;
                worker.user_kept = false;
                worker.held = false;
                worker.release_at = None;
                worker.output.clone_from(&output);
            }
        }
        Ok(())
    })
}

pub fn release(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("dispatch")?;
    let state = world.read()?;
    let target = found(&state, id)?;
    if target.is_active() {
        return Err(Failure::new(
            "dispatch_active",
            format!("Dispatch {id} is not settled."),
        )
        .next(format!("Wait for its worker_done, or run `orcxide orchestration worker-stop --dispatch {id}`.")));
    }
    let already = target.worker.as_ref().is_some_and(|w| w.released);
    // A kept worker is released only once its program has ended and its worktree is gone.
    if let Some(terminal) = own_terminal(world, target)
        && user_kept(target)
        && !(world.terminals.exited(terminal)
            && target
                .worker
                .as_ref()
                .is_some_and(|w| !Path::new(&w.directory).exists()))
    {
        return Err(Failure::new(
            "terminal_kept_open",
            format!(
                "The user chose Keep open for Dispatch {id}, so it was not released. worker-release clears that only \
                 once orcxide can confirm that the worker's process exited and its worktree was deleted."
            ),
        ));
    }
    let outcome = if already {
        "already_released"
    } else if let Some(terminal) = own_terminal(world, target) {
        confirmed(
            call,
            &format!(
                "what runs in term_{terminal}: its conversation on screen. The last {KEPT_LINES} lines stay for worker-read{}.",
                and_bound(&bound_to(world, &state, terminal))
            ),
        )?;
        release_now(world, id, terminal)?;
        "released"
    } else if let Some((terminal, bound)) = left_behind(world, &state, target) {
        // The worker's own terminal was closed by hand.
        confirmed(
            call,
            &format!(
                "what runs in the terminals that close with the worker of term_{terminal}{}.",
                and_bound(&bound)
            ),
        )?;
        close_bound(world, terminal)?;
        "released"
    } else {
        "retained"
    };
    let state = world.read()?;
    let mut reply = worker_reply(found(&state, id)?);
    reply.result["release"] = json!(outcome);
    reply.text = format!("{id}: {outcome}");
    Ok(reply)
}

/// What is still bound to a worker whose own terminal is gone.
fn left_behind(world: &World, state: &State, dispatch: &Dispatch) -> Option<(u64, Vec<u64>)> {
    let worker = dispatch.worker.as_ref()?;
    let terminal = terminal_of(&dispatch.assignee_handle)
        .filter(|_| worker.own_terminal && dispatch.daemon == world.terminals.daemon())?;
    let bound = bound_to(world, state, terminal);
    (!bound.is_empty()).then_some((terminal, bound))
}

pub fn keep_open(world: &World, call: &Call) -> Result<Reply, Failure> {
    let id = call.required("dispatch")?;
    world.mutate(call, "worker-keep-open", |state| {
        found(state, id)?;
        for found in state.dispatches.iter_mut().filter(|d| d.id == id) {
            if let Some(worker) = &mut found.worker {
                worker.keep_open = true;
                worker.release_at = None;
                worker.held = false;
            }
        }
        Ok(worker_reply(found(state, id)?))
    })
}

pub fn list(world: &World, call: &Call) -> Result<Reply, Failure> {
    let wanted = call.optional("terminal-state");
    if wanted.is_some_and(|wanted| !TERMINAL_STATES.contains(&wanted)) {
        return Err(Failure::argument(format!(
            "Invalid --terminal-state. Valid values: {}.",
            TERMINAL_STATES.join(", ")
        )));
    }
    let limit = call.positive("limit")?.map_or(100, |n| n.min(100));
    let limit = usize::try_from(limit).unwrap_or(100);
    let state = world.read()?;
    let run = runs::chosen(world, &state, call).ok();
    if run.is_none() && call.has("run") {
        return Err(runs::no_run(call.optional("run").unwrap_or_default()));
    }
    let mut rows = state.dispatches.iter().rev().peekable();
    if let Some(cursor) = call.optional("cursor") {
        while rows.next_if(|d| d.id != cursor).is_some() {}
        rows.next()
            .ok_or_else(|| Failure::argument("Invalid --cursor"))?;
    }
    let mut rows = rows
        .filter(|d| run.as_deref().is_none_or(|run| run == d.run_id))
        .filter(|d| wanted.is_none_or(|wanted| wanted == terminal_state(d)))
        .peekable();
    let page: Vec<&Dispatch> = rows.by_ref().take(limit).collect();
    let next = rows.peek().and_then(|_| page.last()).map(|d| d.id.clone());
    let mut text = if page.is_empty() {
        "No workers.".to_owned()
    } else {
        page.iter().map(|d| line(d)).collect::<Vec<_>>().join("\n")
    };
    if let Some(next) = &next {
        text = format!("{text}\nMore: --cursor {next}");
    }
    Ok(Reply {
        result: json!({"workers": page.iter().map(|d| shown(d)).collect::<Vec<_>>(), "nextCursor": next,
            "scope": {"run": run}}),
        text,
    })
}

/// A worker whose process is gone without a report: the coordinator is told.
fn lost(state: &mut State, id: &str, reason: &str) {
    let Some(dispatch) = state.dispatch(id).filter(|d| d.is_active()).cloned() else {
        return;
    };
    fence(state, id, "failed", false);
    for found in state.dispatches.iter_mut().filter(|d| d.id == id) {
        if let Some(worker) = &mut found.worker {
            worker.died = true;
        }
    }
    state.post(Message {
        run_id: Some(dispatch.run_id.clone()),
        from_handle: dispatch.address(),
        to_handle: format!("run:{}", dispatch.run_id),
        subject: "Worker stopped without worker_done".to_owned(),
        body: format!(
            "The worker of task {} stopped without reporting ({reason}).",
            dispatch.task_id
        ),
        kind: "escalation".to_owned(),
        priority: "high".to_owned(),
        payload: Some(
            json!({"taskId": dispatch.task_id, "dispatchId": dispatch.id, "stopReason": reason})
                .to_string(),
        ),
        ..Message::default()
    });
}

/// What the daemon does now and then: report the workers that stopped, and release those that are done.
pub fn tend(world: &World) -> Result<(), Failure> {
    let daemon = world.terminals.daemon();
    let state = world.read()?;
    let mut gone = Vec::new();
    let mut due = Vec::new();
    let mut turned = Vec::new();
    let mut news = Vec::new();
    for dispatch in &state.dispatches {
        let Some(worker) = &dispatch.worker else {
            continue;
        };
        let Some(id) = terminal_of(&dispatch.assignee_handle) else {
            continue;
        };
        if dispatch.is_active() {
            // Just after a restart its agent may still be brought back in a new terminal.
            let held = dispatch.daemon != daemon
                && restarted::held(
                    &daemon,
                    jiff::Timestamp::now().as_nanosecond().unsigned_abs(),
                );
            if worker.state == "starting" && worker.ready_by.is_some() && !held {
                tend_start(world, dispatch, id)?;
            } else if worker.state != "ready" || held {
            } else if dispatch.daemon != daemon || !world.terminals.alive(id) {
                gone.push((dispatch.id.clone(), "lost"));
            } else if world.terminals.exited(id) {
                gone.push((dispatch.id.clone(), "exited"));
            } else {
                news.extend(stalls::news(world, &state, dispatch, worker, id));
            }
            continue;
        }
        let Some(terminal) = own_terminal(world, dispatch) else {
            continue;
        };
        if worker.keep_open || (worker.release_at.is_none() && !worker.held) {
            continue;
        }
        // A turn that waits on the user has not finished.
        let agent = world.terminals.state(id);
        let in_turn = matches!(agent.as_deref(), Some("working" | "waiting"))
            || lifetime::followed_up(&state, dispatch);
        if in_turn == worker.release_at.is_some() {
            turned.push((dispatch.id.clone(), in_turn));
        } else if world.settings.auto_release
            && worker.release_at.is_some_and(|at| at <= seconds())
            && agent.as_deref() == Some("done")
        {
            due.push((dispatch.id.clone(), terminal));
        }
    }
    if !gone.is_empty() || !turned.is_empty() || !news.is_empty() {
        world.change(|state| {
            for news in &news {
                stalls::tell(state, news);
            }
            for (id, reason) in &gone {
                lost(state, id, reason);
            }
            for (id, in_turn) in &turned {
                for found in state.dispatches.iter_mut().filter(|d| d.id == *id) {
                    if let Some(worker) = &mut found.worker {
                        lifetime::observe(worker, *in_turn, seconds());
                    }
                }
            }
            Ok(())
        })?;
    }
    for (id, terminal) in due {
        release_now(world, &id, terminal)?;
    }
    Ok(())
}

#[cfg(test)]
mod keep_tests {
    use super::*;

    #[test]
    fn who_works_under_a_bot_is_known_through_the_workers_between() {
        let mut state = State::default();
        let dispatch = |to: &str, from: &str, bot: Option<&str>| Dispatch {
            assignee_handle: to.to_owned(),
            daemon: "1".to_owned(),
            creator: Some(from.to_owned()),
            bot: bot.map(str::to_owned),
            ..Dispatch::default()
        };
        state.dispatches = vec![
            dispatch("term_2", "term_1", Some("/bots/a")),
            dispatch("term_3", "term_2", None),
            dispatch("term_5", "term_4", None),
        ];
        assert!(started_for_bot(&state, "term_3", "1", None));
        assert!(started_for_bot(&state, "term_1", "1", Some("/bots/a")));
        assert!(!started_for_bot(&state, "term_5", "1", None));
        assert!(!started_for_bot(&state, "term_3", "2", None));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_agent_is_given_its_model_and_effort_its_way() {
        let said = |agent, model, effort| {
            super::model_arguments(agent, model, effort)
                .map(|a| a.join(" "))
                .ok()
        };
        assert_eq!(
            said("grok", "g", Some("high")).as_deref(),
            Some("--model g --reasoning-effort high")
        );
        assert_eq!(
            said("omp", "a/b", Some("low")).as_deref(),
            Some("--model a/b --thinking low")
        );
        assert_eq!(
            said("cursor", "auto", None).as_deref(),
            Some("--model auto")
        );
        assert_eq!(said("cursor", "auto", Some("high")), None);
        assert_eq!(
            said("antigravity", "gemini-low", Some("high")).as_deref(),
            Some("--model gemini --effort high")
        );
        assert_eq!(said("aider", "m", None), None);
    }
}
