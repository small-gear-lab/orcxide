//! `orcxide orchestration ...`: agents that coordinate other agents, with the commands of Orca.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/orchestration.ts`,
//! `src/cli/specs/orchestration-send-spec.ts` and `src/cli/specs/orchestration-gate-specs.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed, text_or_file};
use crate::automations::Store;
use crate::cleanup_rules::Made;
use world::World;

mod approvals;
pub mod bots;
mod dispatch;
mod dock;
mod follow_up;
pub mod handover;
mod inbox;
mod lifetime;
mod mail;
mod preamble;
mod readiness;
mod restarted;
mod retention;
mod runs;
mod stalls;
mod state;
mod tasks;
mod workers;
pub(super) use workers::model_arguments;
pub(in crate::cli) use workers::{set_up_new, setup_wanted};
mod world;

#[cfg(test)]
mod tests;

/// Run a command with what is the user's.
macro_rules! real {
    ($command:path) => {
        |call| $command(&World::of_user()?, call)
    };
}

/// How often the daemon looks for a recipient that has become idle.
const WAKE_EVERY: Duration = Duration::from_secs(2);
/// How often the Runs that are long settled are forgotten.
const SWEEP_EVERY: Duration = Duration::from_hours(1);

fn approve(world: &World, call: &Call) -> Result<Reply, Failure> {
    approvals::answer(world, call, true)
}

fn deny(world: &World, call: &Call) -> Result<Reply, Failure> {
    approvals::answer(world, call, false)
}

/// Whether a bot ever started a worker here.
pub fn bots_started_workers() -> bool {
    let state = super::automation::store()
        .ok()
        .and_then(|store| store.read::<state::State>(world::FILE).ok());
    state.is_some_and(|state| state.dispatches.iter().any(|d| d.bot.is_some()))
}

/// `orcxide hook approval`: what the permission hook of a worker answers, when its coordinator does.
pub fn hold_approval(input: &str) -> Option<String> {
    let world = World::of_user().ok()?;
    approvals::hold(&world, input, approvals::HELD).unwrap_or_else(|failure| {
        eprintln!("orcxide: {}", failure.message);
        None
    })
}

/// What a thread of the daemon does: tell idle agents of their mail, report the workers that stopped and release
/// those that are done.
pub fn wake_idle() {
    let mut swept = None;
    loop {
        thread::sleep(WAKE_EVERY);
        if swept.is_none_or(|at: Instant| at.elapsed() >= SWEEP_EVERY) {
            swept = Some(Instant::now());
            if let Ok(world) = World::of_user()
                && let Err(failure) = retention::sweep(&world, jiff::Timestamp::now())
            {
                eprintln!("orcxide: orchestration: {}", failure.message);
            }
        }
        crate::cli::agent::conversations::deliver_held();
        if let Ok(world) = World::of_user()
            && let Err(failure) = workers::tend(&world).and_then(|()| world.wake())
        {
            eprintln!("orcxide: orchestration: {}", failure.message);
        }
    }
}

/// What is said of a command that is not one of these.
pub fn unknown() -> String {
    "unknown orchestration command, or arguments it does not take: orcxide has Orca's now. See `orcxide help \
     orchestration`."
        .to_owned()
}

/// The workers that the bot in `folder` started: the title of each, how far it is and its terminal.
pub fn workers_of(store: &Store, folder: &str) -> Vec<(String, &'static str, Option<u64>)> {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let of_bot = state.dispatches.iter().rev();
    of_bot
        .filter(|d| d.bot.as_deref() == Some(folder))
        .map(|d| {
            let title = state.task(&d.task_id).map_or_default(state::Task::title);
            let status = match d.status.as_str() {
                "completed" => "completed",
                "failed" => "failed",
                "circuit_broken" => "circuit_broken",
                _ => "dispatched",
            };
            let terminal = d.assignee_handle.strip_prefix("term_");
            (title, status, terminal.and_then(|n| n.parse().ok()))
        })
        .collect()
}

/// A piece of work that a bot started, as `bot work list` says it.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWork {
    pub dispatch_id: String,
    pub title: String,
    pub agent: Option<String>,
    /// `working`, `finished`, `failed`, `stopped` or `out of contact`.
    pub state: &'static str,
    pub progress_note: Option<String>,
    /// When the note was written, and when the work was started, in seconds since 1970.
    pub noted_at: Option<i64>,
    pub started_at: Option<i64>,
    pub workspace: Option<String>,
}

/// The work that the bot in `folder` started, the newest first. Without `daemon` none runs.
pub fn bot_work(store: &Store, daemon: Option<&str>, folder: &str) -> Vec<BotWork> {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    // Written in UTC, as `2026-01-02 03:04:05`.
    let at = |time: &str| {
        let time = format!("{}Z", time.replacen(' ', "T", 1));
        time.parse::<jiff::Timestamp>()
            .ok()
            .map(jiff::Timestamp::as_second)
    };
    let of_bot = state.dispatches.iter().rev();
    of_bot
        .filter(|d| d.bot.as_deref() == Some(folder))
        .map(|d| {
            let worker = d.worker.as_ref();
            let state_word = match (d.status.as_str(), worker.map(|w| w.state.as_str())) {
                (_, Some("stopped" | "abandoned")) => "stopped",
                ("completed", _) => "finished",
                ("failed" | "circuit_broken", _) => "failed",
                _ if daemon != Some(d.daemon.as_str()) => "out of contact",
                _ => "working",
            };
            BotWork {
                dispatch_id: d.id.clone(),
                title: state.task(&d.task_id).map_or_default(state::Task::title),
                agent: worker.map(|w| w.agent.clone()).filter(|a| !a.is_empty()),
                state: state_word,
                progress_note: d.note.clone().filter(|_| state_word == "working"),
                noted_at: d.noted_at.as_deref().and_then(at),
                started_at: at(&d.dispatched_at),
                workspace: worker
                    .map(|w| w.directory.clone())
                    .filter(|directory| !directory.is_empty()),
            }
        })
        .collect()
}

/// The status file of each worker among `links` that has not ended.
pub fn live_worker_files(store: &Store, links: &[String]) -> Vec<Option<PathBuf>> {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let linked = |id: &str| {
        links
            .iter()
            .any(|link| orcxide_core::link_dispatch(link) == id)
    };
    let live = state.dispatches.iter();
    let live = live.filter(|d| linked(&d.id) && d.is_active());
    live.map(|d| {
        let file = d.worker.as_ref()?.status_file.as_deref()?;
        Some(PathBuf::from(file))
    })
    .collect()
}

/// The titles of the workers among `links` that have not ended.
pub fn running_workers(store: &Store, links: &[String]) -> Vec<String> {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let linked = |id: &str| {
        links
            .iter()
            .any(|link| orcxide_core::link_dispatch(link) == id)
    };
    let running = state
        .dispatches
        .iter()
        .filter(|d| linked(&d.id) && d.is_active());
    running
        .map(|d| {
            let title = state.task(&d.task_id).map_or_default(state::Task::title);
            format!("dispatch:{} ({title})", d.id)
        })
        .collect()
}

/// The workers among `links`, running and ended, in the order they were handed out.
pub fn linked_workers(store: &Store, links: &[String]) -> Vec<LinkedWorker> {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let linked = |id: &str| {
        links
            .iter()
            .any(|link| orcxide_core::link_dispatch(link) == id)
    };
    let at = |time: &str| {
        let time = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", time).ok()?;
        let time = jiff::tz::TimeZone::UTC.to_timestamp(time).ok()?;
        Some(time.as_second())
    };
    let found = state.dispatches.iter().filter(|d| linked(&d.id));
    found
        .map(|d| LinkedWorker {
            title: state.task(&d.task_id).map_or_default(state::Task::title),
            started: at(&d.dispatched_at),
            ended: d.completed_at.as_deref().and_then(at),
            failed: matches!(d.status.as_str(), "failed" | "circuit_broken"),
            reason: d.last_failure.clone(),
        })
        .collect()
}

/// A worker that an item links, as its own record says.
pub struct LinkedWorker {
    pub title: String,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    pub failed: bool,
    pub reason: Option<String>,
}

/// The workspaces that the workers of the bots of the daemon `daemon` are in, with the folder of each bot.
pub fn bot_workers(store: &Store, daemon: &str) -> Vec<(String, crate::workbench::Work)> {
    let workers = started(store, daemon);
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let of_bots = state.dispatches.iter().filter(|d| d.daemon == daemon);
    of_bots
        .filter_map(|d| {
            let worker = d.worker.as_ref().filter(|worker| !worker.released)?;
            let terminal = d
                .assignee_handle
                .strip_prefix("term_")
                .and_then(|n| n.parse().ok());
            let now = workers
                .iter()
                .find(|w| w.terminal == terminal && w.directory == worker.directory);
            let creator = d.creator.as_deref().and_then(|c| c.strip_prefix("term_"));
            Some((
                d.bot.clone()?,
                crate::workbench::Work {
                    creator: creator.and_then(|n| n.parse().ok()),
                    directory: PathBuf::from(&worker.directory),
                    status: now.map(|w| w.status),
                },
            ))
        })
        .collect()
}

/// The worktrees that were made for workers that are all released since, and whether a bot started one of them.
pub fn made_worktrees(store: &Store) -> Vec<(PathBuf, Made)> {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let workers = || {
        state
            .dispatches
            .iter()
            .filter_map(|d| Some((d, d.worker.as_ref()?)))
    };
    let mut made: BTreeMap<PathBuf, Made> = BTreeMap::new();
    for (dispatch, worker) in workers().filter(|(_, w)| w.made_worktree) {
        let by = made
            .entry(PathBuf::from(&worker.directory))
            .or_insert(Made::Coordinator);
        if dispatch.bot.is_some() {
            *by = Made::Bot;
        }
    }
    // One that still works there holds it, whoever had it made.
    for (_, worker) in workers().filter(|(_, w)| !w.released) {
        made.remove(Path::new(&worker.directory));
    }
    made.into_iter().collect()
}

pub use dock::{
    Answered, Dock, DockRow, DockState, How, SessionWorker, WorkerState, bound_plan, clear_failed,
    dock, stop_plan, stop_worker,
};
pub use inbox::{
    Mail, coordinator_of, inbox, mail_notice, noticed, rewrite as rewrite_mail, settle,
    typed_message, typed_task,
};
pub use lifetime::{Lifetime, keep, lifetimes};
#[cfg(test)]
pub use preamble::preamble;
pub use restarted::{Moved, follow_restart};
pub(in crate::cli) use workers::bind_caller;

/// Answer what a worker asks for, as the person at its coordinator does.
pub fn answer_approval(store: &Store, id: &str, allow: bool) -> Result<(), String> {
    approvals::by_person(store, id, allow)
}

/// A permission that a worker waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    /// The tool it asks to use.
    pub title: String,
    pub detail: String,
    /// When the agent's own dialog blocks it, in seconds since 1970.
    pub expires_at: Option<i64>,
}

/// A worker that a terminal of this daemon started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// What it waits to be allowed, oldest first.
    pub asked: Vec<Asked>,
    /// The terminal that started it.
    pub creator: u64,
    /// Its own terminal.
    pub terminal: Option<u64>,
    pub title: String,
    pub agent: String,
    pub directory: String,
    /// Where its agent says how it is.
    pub status_file: Option<std::path::PathBuf>,
    pub status: crate::status::Status,
}

/// The terminal that the task `task` was dispatched to last, when that was one of the daemon `daemon`.
pub fn assignee_of(store: &Store, daemon: &str, task: &str) -> Option<String> {
    let state = store.read::<state::State>(world::FILE).ok()?;
    let dispatch = state.latest_dispatch(task)?;
    (dispatch.daemon == daemon).then(|| dispatch.assignee_handle.clone())
}

/// How long a settled Dispatch still says whom the agent of its terminal reports to, in seconds: as long as Orca
/// takes the status of an agent for fresh.
const RECENT: i64 = 30 * 60;

/// Whether an agent reports to another one: its terminal, one of the `sessions` of the daemon `daemon` or one that
/// reports in one of `files`, works on a Dispatch that another terminal handed out. A coordinator that dispatched to
/// itself is the user's own agent.
// As `dispatched-worker-attention.ts`, `dispatch-presentation.ts` and the parties of
// `orchestration-dispatch-context.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
pub fn reports_to_another(
    store: &Store,
    daemon: Option<&str>,
    sessions: &[u64],
    files: &[&Path],
) -> bool {
    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return false;
    };
    let of_terminal = |d: &&state::Dispatch| {
        let kept = d.worker.as_ref().and_then(|w| w.status_file.as_deref());
        kept.is_some_and(|kept| files.iter().any(|file| *file == Path::new(kept)))
            || daemon == Some(d.daemon.as_str())
                && sessions
                    .iter()
                    .any(|n| d.assignee_handle == format!("term_{n}"))
    };
    let cutoff = (jiff::Timestamp::now() - jiff::SignedDuration::from_secs(RECENT))
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string();
    let mine = || state.dispatches.iter().rev().filter(of_terminal);
    let found = mine().find(|d| d.is_active()).or_else(|| {
        mine()
            .next()
            .filter(|d| d.completed_at.as_ref().is_some_and(|at| *at >= cutoff))
    });
    found.is_some_and(|dispatch| {
        let run = state.run(&dispatch.run_id);
        let coordinator = run.and_then(|run| run.coordinator_handle.as_ref());
        let mut parents = dispatch.creator.iter().chain(coordinator).peekable();
        if parents.peek().is_none() {
            return run.is_some_and(|run| run.home.is_some());
        }
        parents.any(|parent| *parent != dispatch.assignee_handle)
    })
}

/// The workers of the daemon `daemon` that run, or whose terminal is still kept.
pub fn started(store: &Store, daemon: &str) -> Vec<Started> {
    use crate::status::Status;

    let Ok(state) = store.read::<state::State>(world::FILE) else {
        return Vec::new();
    };
    let number = |handle: &str| handle.strip_prefix("term_")?.parse().ok();
    let shown = state.dispatches.iter().filter(|d| d.daemon == daemon);
    shown
        .filter_map(|d| {
            let worker = d.worker.as_ref().filter(|worker| !worker.released)?;
            let asked: Vec<Asked> = state
                .approvals
                .iter()
                .filter(|a| a.dispatch_id == d.id && a.is_open())
                .map(|a| Asked {
                    id: a.id.clone(),
                    title: a.title.clone(),
                    detail: a.detail.clone(),
                    expires_at: a.expires_at,
                })
                .collect();
            Some(Started {
                creator: number(d.creator.as_deref()?)?,
                terminal: number(&d.assignee_handle),
                title: state.task(&d.task_id).map_or_default(state::Task::title),
                agent: worker.agent.clone(),
                directory: worker.directory.clone(),
                status_file: worker.status_file.clone().map(Into::into),
                status: match d.status.as_str() {
                    "completed" => Status::Done,
                    "failed" | "circuit_broken" => Status::Failed,
                    _ if !asked.is_empty() => Status::Waiting,
                    _ => Status::Working,
                },
                asked,
            })
        })
        .collect()
}

/// A call of the command `path` with `words`, as one command makes of another.
fn called<'a>(
    path: &str,
    here: &'a std::path::Path,
    words: &[String],
) -> Result<Call<'a>, Failure> {
    let spec = SPECS
        .iter()
        .find(|spec| spec.path == path)
        .ok_or_else(|| Failure::runtime("no such command"))?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    crate::cli::orca::call(spec, here, &words)
}

/// The help of the flags of these commands.
pub fn flag_help(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "all" => "--all                  Everything (reset), or recent messages (check)",
        "agent" => "--agent <agent>        Agent of the worker, as claude or codex",
        "keep-open" => "--keep-open            Keep the worker open after it finishes",
        "model" => "--model <id>           Model of the worker",
        "effort" => "--effort <level>       Reasoning effort; needs --model",
        "worktree" => "--worktree <where>     current, a selector, new-child or new-top-level",
        "setup" => "--setup <run|skip|inherit> Whether the setup script of a new worktree runs",
        "item" => "--item <n>             Link the worker to an item of your bot",
        "pending-questions" => "--pending-questions    Worker questions no one has answered",
        "retry-of" => "--retry-of <id>        The failed Dispatch that is tried again",
        "prompt" => "--prompt <id>          The approval id from the escalation",
        "reason" => "--reason <text>        Why, which the worker is told",
        "dispatch" => "--dispatch <id>        The Dispatch",
        "body" => "--body <text>          Message body",
        "body-file" => "--body-file <path|->   Read the body from a file or stdin",
        "brief" => "--brief                Cap each spec at 160 characters",
        "deps" => "--deps <json_array>    Ids of the tasks that must complete first",
        "interrupt" => {
            "--interrupt            Stop the worker's current turn, so the message is its next input"
        }
        "delivery" => "--delivery <queue|immediate> Whether a busy worker is refused",
        "file" => "--file <path>          File sent with the message about an item (repeatable)",
        "chat" => "--chat <id|new>        Chat of the bot that takes the message",
        "dry-run" => "--dry-run              Show the preamble without dispatching",
        "force" => "--force                Confirm that what is named is lost",
        "from" => "--from <handle>        The calling terminal",
        "inject" => "--inject               Type the preamble and task into the terminal",
        "options" => "--options <list>       Choices of a question or gate",
        "retry-request" => "--retry-request <id>   Repeat a request without doing it twice",
        "run" => "--run <run_id>         The Run",
        "spec" => "--spec <text>          What the task is",
        "spec-file" => "--spec-file <path|->   Read the spec from a file or stdin",
        "terminal" => "--terminal <handle>    The calling terminal",
        "timeout-ms" => "--timeout-ms <n>       Longest wait in milliseconds",
        "wait" => "--wait                 Block until there is an answer or a message",
        _ => return None,
    })
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "orchestration run-create",
        summary: "Create and bind a lightweight orchestration Run",
        usage: "orchestration run-create --objective <text> [--from <handle>] [--retry-request <id>] [--json]",
        flags: "objective from retry-request",
        notes: &["A Run is a namespace and home inbox. It never schedules or places workers."],
        run: real!(runs::create),
        ..SPEC
    },
    Spec {
        path: "orchestration run-use",
        summary: "Resume coordinating a Run",
        usage: "orchestration run-use --id <run_id> [--from <handle>] [--retry-request <id>] [--json]",
        flags: "id from retry-request",
        notes: &[
            "This binds the selected Run to you and unbinds you from every other Run you coordinate.",
        ],
        run: real!(runs::resume),
        ..SPEC
    },
    Spec {
        path: "orchestration run-current",
        summary: "Show the Run bound to this coordinator",
        usage: "orchestration run-current [--from <handle>] [--json]",
        flags: "from",
        run: real!(runs::current),
        ..SPEC
    },
    Spec {
        path: "orchestration run-list",
        summary: "List lightweight orchestration Runs",
        usage: "orchestration run-list [--limit <n>] [--cursor <cursor>] [--json]",
        flags: "limit cursor",
        run: real!(runs::list),
        ..SPEC
    },
    Spec {
        path: "orchestration run-show",
        summary: "Show one lightweight orchestration Run",
        usage: "orchestration run-show --id <run_id> [--json]",
        flags: "id",
        run: real!(runs::show),
        ..SPEC
    },
    Spec {
        path: "orchestration send",
        summary: "Send an inter-agent message",
        usage: "orchestration send --subject <text> [--to <run:id|dispatch:id|term_N|bot:name|@group>] [--interrupt | --delivery <queue|immediate>] [--chat <id|new> | --item <n> [--file <path>]...] [--run <run_id>] [--from <handle>] [--body <text> | --body-file <path|->] [--type <type>] [--priority <level>] [--thread-id <id>] [--payload <json>] [--task-id <id>] [--dispatch-id <id>] [--outcome <succeeded|failed>] [--files-modified <csv>] [--report-path <path>] [--phase <text>] [--retry-request <id>] [--json]",
        flags: "to subject run from body body-file type priority thread-id payload task-id dispatch-id outcome files-modified report-path phase retry-request interrupt delivery file chat item",
        switches: "interrupt",
        notes: &[
            "Add --interrupt to stop a busy worker's current turn so the message is its next input; if that worker can't be interrupted it arrives as normal mail, and the receipt says which.",
            "Add --delivery immediate (default: queue) to refuse busy or settled workers immediately instead of queuing behind an active turn.",
            "With --to bot:<name>, --chat <id> (from `orcxide bot chats`) lands it in that chat of the bot instead of its Home Chat, and --chat new starts a new chat on the bot for a handoff or question, titled from --subject. Without --chat it lands in the Home Chat. All three work for your own bot too; only the chat you send from is refused, and nothing is sent.",
            "Mail about one of a bot's items goes to the chat that owns it: --item <n> with --to bot:<name> (yours too) lands it there, or in the Home Chat once that chat is gone. --file <path> (repeat it) sends files with it (not with a bot's --type status, which refuses --file), copied into the bot's home.",
            "From a worker, an omitted recipient defaults to its coordinator.",
            "A status, dispatch or handoff to dispatch:<id> of a worker that finished becomes its next task: in its terminal while its agent runs, else in its saved conversation, else with a fresh agent. With --item <n> that work is for the item, as with worker-start --item.",
            "--to bot:<name> mails a bot with --type handoff (it takes over), --type question (it answers you) or --type status, typed by the window of orcxide. A bot's status to a bot (another bot or its own other chat) is recorded on an item instead of delivered, so it wakes no one: the item --item names, else your chat's one open item.",
            "worker_done requires --outcome succeeded or --outcome failed, and completes or fails the task of the Dispatch. failed means only that the worker could not finish.",
            "Group addresses (@all, @idle, @codex, @worktree:<path>) reach the live Dispatches of your own Run.",
        ],
        run: real!(mail::send),
        ..SPEC
    },
    Spec {
        path: "orchestration check",
        summary: "Check this agent's messages",
        usage: "orchestration check [--terminal <handle>] [--run <run_id>] [--dispatch <dispatch_id>] [--ack <delivery_id>] [--unread | --peek | --all] [--types <type,...>] [--format] [--wait] [--timeout-ms <n>] [--retry-request <id>] [--json]",
        flags: "terminal run dispatch ack unread peek all types format wait timeout-ms retry-request",
        switches: "unread peek all format wait",
        notes: &[
            "By default the unread messages are returned oldest first and marked handled.",
            "--peek returns them without marking; --all returns recent messages and does not mark.",
            "--wait blocks until a matching message arrives or --timeout-ms expires, with keepalive lines on stderr.",
        ],
        run: real!(mail::check),
        ..SPEC
    },
    Spec {
        path: "orchestration reply",
        summary: "Reply to a message",
        usage: "orchestration reply --id <msg_id> (--body <text> | --body-file <path|->) [--run <run_id>] [--from <handle>] [--retry-request <id>] [--json]",
        flags: "id body body-file run from retry-request",
        run: real!(mail::reply),
        ..SPEC
    },
    Spec {
        path: "orchestration inbox",
        summary: "Show messages across (or for) recipients",
        usage: "orchestration inbox [--limit <n>] [--terminal <handle>] [--run <run_id>] [--pending-questions] [--full] [--json]",
        flags: "limit terminal run pending-questions full",
        switches: "pending-questions full",
        notes: &["Rows preview each body in 200 characters; --full prints them whole."],
        run: real!(mail::inbox),
        ..SPEC
    },
    Spec {
        path: "orchestration task-create",
        summary: "Create an orchestration task",
        usage: "orchestration task-create (--spec <text> | --spec-file <path|->) [--task-title <text>] [--display-name <text>] [--deps <json_array>] [--parent <task_id>] [--run <run_id>] [--from <handle>] [--retry-request <id>] [--json]",
        flags: "spec spec-file task-title display-name deps parent run from retry-request",
        run: real!(tasks::create),
        ..SPEC
    },
    Spec {
        path: "orchestration task-list",
        summary: "List orchestration tasks",
        usage: "orchestration task-list [--status <status>] [--ready] [--brief] [--run <run_id>] [--from <handle>] [--json]",
        flags: "status ready brief run from",
        switches: "ready brief",
        run: real!(tasks::list),
        ..SPEC
    },
    Spec {
        path: "orchestration task-update",
        summary: "Update a task status or passive worker note",
        usage: "orchestration task-update [--id <task_id>] (--status <status> [--result <text>] | --note <text> | --note-file <path|->) [--run <run_id>] [--from <handle>] [--retry-request <id>] [--json]",
        flags: "id status result note note-file run from retry-request",
        notes: &["Valid --status values: pending, ready, dispatched, completed, failed, blocked."],
        run: real!(tasks::update),
        ..SPEC
    },
    Spec {
        path: "orchestration dispatch",
        summary: "Dispatch a task to a terminal",
        usage: "orchestration dispatch --task <task_id> --to <handle> [--from <handle>] [--run <run_id>] [--inject] [--dry-run] [--return-preamble] [--retry-request <id>] [--json]",
        flags: "task to from run inject dry-run return-preamble retry-request",
        switches: "inject dry-run return-preamble",
        run: real!(dispatch::dispatch),
        ..SPEC
    },
    Spec {
        path: "orchestration request-show",
        summary: "Ask whether one orchestration mutation request already took effect",
        usage: "orchestration request-show --request <request_id> [--json]",
        flags: "request",
        run: real!(runs::request_show),
        ..SPEC
    },
    Spec {
        path: "orchestration dispatch-show",
        summary: "Show dispatch context for a task",
        usage: "orchestration dispatch-show --task <task_id> [--preamble] [--from <handle>] [--json]",
        flags: "task preamble from",
        switches: "preamble",
        run: real!(dispatch::show),
        ..SPEC
    },
    Spec {
        path: "orchestration brief",
        summary: "Print the full dispatch brief (preamble and task) for a Dispatch",
        usage: "orchestration brief --dispatch <dispatch_id> [--json]",
        flags: "dispatch",
        run: real!(dispatch::brief),
        ..SPEC
    },
    Spec {
        path: "orchestration ask",
        summary: "Ask the coordinator a question; orcxide wakes you with the answer",
        usage: "orchestration ask (--question <text> | --resume <message_id>) [--to <run:id>] [--run <run_id>] [--options <csv>] [--wait] [--timeout-ms <n>] [--from <handle>] [--retry-request <id>] [--json]",
        flags: "question resume to run options wait timeout-ms from retry-request",
        switches: "wait",
        notes: &[
            "A new question returns at once: end your turn, and orcxide wakes you with the answer as mail.",
            "--wait and --resume block until the answer; --timeout-ms is at most 1800000 (default 600000), and a timeout leaves the question pending.",
        ],
        run: real!(mail::ask),
        ..SPEC
    },
    Spec {
        path: "orchestration gate-create",
        summary: "Create a decision gate blocking a task",
        usage: "orchestration gate-create --task <task_id> --question <text> [--options <json_array>] [--from <handle>] [--retry-request <id>] [--json]",
        flags: "task question options from retry-request",
        run: real!(tasks::gate_create),
        ..SPEC
    },
    Spec {
        path: "orchestration gate-resolve",
        summary: "Resolve a pending decision gate",
        usage: "orchestration gate-resolve --id <gate_id> --resolution <text> [--from <handle>] [--retry-request <id>] [--json]",
        flags: "id resolution from retry-request",
        run: real!(tasks::gate_resolve),
        ..SPEC
    },
    Spec {
        path: "orchestration gate-list",
        summary: "List decision gates",
        usage: "orchestration gate-list [--task <task_id>] [--status <status>] [--run <run_id>] [--from <handle>] [--json]",
        flags: "task status run from",
        run: real!(tasks::gate_list),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-start",
        summary: "Start one supervised worker",
        usage: "orchestration worker-start (--task <task_id> | --spec <text> | --spec-file <path|->) (--agent <agent> | --terminal <handle>) [--keep-open] [--worktree <current|selector|new-child|new-top-level>] [--task-title <text>] [--deps <json_array>] [--parent <task_id>] [--model <id>] [--effort <level>] [--name <name>] [--repo <selector>] [--base-branch <ref>] [--display-name <text>] [--comment <text>] [--setup <run|skip|inherit>] [--item <n>] [--retry-of <dispatch_id>] [--timeout-ms <n>] [--run <run_id>] [--from <handle>] [--retry-request <id>] [--json]",
        flags: "task spec spec-file keep-open task-title display-name deps parent worktree name repo base-branch comment agent model effort terminal retry-of timeout-ms run from retry-request setup item",
        switches: "keep-open",
        notes: &[
            "With --spec and no bound Run, a coordinator gets a new Run bound to it, named after the Task title.",
            "Waits until the agent takes the task, up to --timeout-ms (default 60000). An agent that is not ready by then is waited for in the background, and its start fails after 10 minutes.",
            "--model is supported for claude, codex, antigravity, copilot, cursor, grok, muse, omp and opencode; --effort requires --model; neither combines with --terminal.",
            "Finished workers close on their own unless started with --keep-open; a worker started in a new worktree (new-child or new-top-level) is kept open too, unless it works for a bot, so release it when no one will use its chat.",
            "A closing worker also closes the setup terminal and default tabs that its start opened, and the terminals that its agent made without --keep-open. A failed setup stays open.",
        ],
        run: real!(workers::start),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-show",
        summary: "Inspect one supervised worker Dispatch",
        usage: "orchestration worker-show --dispatch <dispatch_id> [--json]",
        flags: "dispatch",
        run: real!(workers::show),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-read",
        summary: "Read bounded output from one supervised worker",
        usage: "orchestration worker-read --dispatch <dispatch_id> [--source <auto|transcript|terminal>] [--cursor <cursor>] [--limit <n>] [--json]",
        flags: "dispatch source cursor limit",
        notes: &[
            "The default --source auto prefers the transcript of the worker's conversation and falls back to the output of its terminal.",
            "A cursor is tied to its source. Omit --cursor to switch sources or start over after source_changed.",
            "Output stays readable after the terminal is released.",
        ],
        run: real!(workers::read),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-stop",
        summary: "Fence one Dispatch and stop its supervised agent terminal and its helpers",
        usage: "orchestration worker-stop --dispatch <dispatch_id> [--force] [--retry-request <id>] [--json]",
        flags: "dispatch force retry-request",
        switches: "force",
        notes: &[
            "What runs in its terminal is stopped, so it is refused without --force, which says what would be lost.",
            "A worker attached with --terminal is fenced and its terminal stays open.",
        ],
        run: real!(workers::stop),
        ..SPEC
    },
    Spec {
        path: "orchestration approve",
        summary: "Allow a worker's permission prompt with a reason, when the user lets coordinators approve",
        usage: "orchestration approve --dispatch <dispatch_id> --prompt <approval_id> --reason <text> [--from <handle>] [--retry-request <id>] [--json]",
        flags: "dispatch prompt reason from retry-request",
        notes: &[
            "Refused unless the user turned on 'Let coordinators approve worker permissions' (orchestration.coordinator_approvals).",
            "The user still has the dialog in the worker's terminal; the first answer wins.",
            "Only the one prompt is allowed, never a standing rule.",
        ],
        run: real!(approve),
        ..SPEC
    },
    Spec {
        path: "orchestration deny",
        summary: "Deny a worker's permission prompt with a reason; the worker carries on",
        usage: "orchestration deny --dispatch <dispatch_id> --prompt <approval_id> --reason <text> [--from <handle>] [--retry-request <id>] [--json]",
        flags: "dispatch prompt reason from retry-request",
        notes: &["The approval id is in the escalation that reported the prompt."],
        run: real!(deny),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-abandon",
        summary: "Fence a worker without claiming its process stopped",
        usage: "orchestration worker-abandon --dispatch <dispatch_id> [--retry-request <id>] [--json]",
        flags: "dispatch retry-request",
        run: real!(workers::abandon),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-release",
        summary: "Release the terminal of one settled supervised worker",
        usage: "orchestration worker-release --dispatch <dispatch_id> [--force] [--retry-request <id>] [--json]",
        flags: "dispatch force retry-request",
        switches: "force",
        notes: &[
            "The terminal and its conversation are closed, so it is refused without --force. Its last lines stay for worker-read.",
        ],
        run: real!(workers::release),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-keep-open",
        aliases: &["orchestration worker-retain"],
        summary: "Keep a worker open after it finishes",
        usage: "orchestration worker-keep-open --dispatch <dispatch_id> [--retry-request <id>] [--json]",
        flags: "dispatch retry-request",
        run: real!(workers::keep_open),
        ..SPEC
    },
    Spec {
        path: "orchestration worker-list",
        summary: "List supervised worker terminal resource accounting",
        usage: "orchestration worker-list [--run <run_id>] [--terminal-state <active|reclaimable|retained|release_pending|release_unknown|released>] [--cursor <cursor>] [--limit <1-100>] [--json]",
        flags: "run terminal-state cursor limit",
        run: real!(workers::list),
        ..SPEC
    },
    Spec {
        path: "orchestration reset",
        summary: "Reset one explicit orchestration state scope",
        usage: "orchestration reset (--all | --tasks | --messages) [--force] [--retry-request <id>] [--json]",
        flags: "all tasks messages force retry-request",
        switches: "all tasks messages force",
        notes: &[
            "What is deleted cannot be brought back, so it is refused without --force, which says what it is.",
        ],
        run: real!(runs::reset),
        ..SPEC
    },
];
