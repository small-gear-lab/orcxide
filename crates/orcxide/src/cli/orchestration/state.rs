//! What orchestration keeps: runs, tasks, dispatches, mail and gates, in one file beside the automations.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/main/runtime/orchestration/db/schema/`, `db/tasks/task-store.ts`,
//! `db/dispatch-context/dispatch-completion.ts`, `db/decision-gates/decision-gate-store.ts` and `db/generated-id.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read as _;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How often a task may fail before it is given up (Orca's circuit breaker).
pub const CIRCUIT_BREAK_FAILURES: u32 = 3;

/// How long a finished worker stays before it is released by itself, in seconds.
pub const RELEASE_AFTER: i64 = 120;

pub const TASK_STATUSES: [&str; 6] = [
    "pending",
    "ready",
    "dispatched",
    "completed",
    "failed",
    "blocked",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub objective: String,
    /// The terminal of the coordinator, and the daemon that numbered it.
    pub coordinator_handle: Option<String>,
    pub daemon: String,
    pub created_at: String,
    pub updated_at: String,
    /// The conversation of the agent that coordinates it, once it was told of.
    pub chat: Option<String>,
    /// The home of the bot whose Home Chat is to take it over, until that chat has its terminal.
    pub home: Option<String>,
}

impl Run {
    /// Whether the terminal `handle` of the daemon `daemon` coordinates it.
    fn coordinated_from(&self, handle: &str, daemon: &str) -> bool {
        self.coordinator_handle.as_deref() == Some(handle) && self.daemon == daemon
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    pub id: String,
    pub run_id: String,
    pub parent_id: Option<String>,
    #[serde(rename = "task_title")]
    pub given_title: Option<String>,
    pub display_name: Option<String>,
    pub spec: String,
    pub status: String,
    pub deps: Vec<String>,
    pub result: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

impl Task {
    /// What it is called in a list.
    pub fn title(&self) -> String {
        self.display_name
            .clone()
            .or_else(|| self.given_title.clone())
            .unwrap_or_else(|| self.spec.chars().take(60).collect())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dispatch {
    pub id: String,
    pub run_id: String,
    pub task_id: String,
    pub assignee_handle: String,
    pub daemon: String,
    /// `pending`, `dispatched`, `completed`, `failed` or `circuit_broken`.
    pub status: String,
    pub failure_count: u32,
    pub last_failure: Option<String>,
    pub depth: u32,
    pub dispatched_at: String,
    pub completed_at: Option<String>,
    /// What the worker last said it is doing.
    pub note: Option<String>,
    pub noted_at: Option<String>,
    /// The folder of the bot that handed it out.
    pub bot: Option<String>,
    /// The terminal that started it, when `worker-start` did.
    pub creator: Option<String>,
    /// What `worker-start` keeps of its worker; a Dispatch without is unsupervised.
    pub worker: Option<Worker>,
    /// The finished Dispatch whose worker takes this one on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_of: Option<String>,
}

/// The agent that `worker-start` gave a Dispatch.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Worker {
    /// `starting`, `ready`, `succeeded`, `failed`, `stopped` or `abandoned`.
    pub state: String,
    pub agent: String,
    /// The model it was started with, when one was named.
    pub model: Option<String>,
    pub directory: String,
    /// The worktree it works in was made for it.
    pub made_worktree: bool,
    /// Its terminal was opened for it, and is closed with it.
    pub own_terminal: bool,
    pub keep_open: bool,
    pub released: bool,
    /// When it is released by itself, in seconds since 1970.
    pub release_at: Option<i64>,
    /// That countdown is suspended while its agent works.
    pub held: bool,
    /// Where its agent says how it is.
    pub status_file: Option<String>,
    /// Its program ended without a report.
    pub died: bool,
    /// Its failure was cleared from the dock of the chat that started it.
    pub cleared: bool,
    /// It is kept open because the user chose Keep open: then only the user lets it be closed.
    pub user_kept: bool,
    /// What its terminal showed when it was closed.
    pub output: Option<String>,
    /// What its coordinator was told of its stops and silences, so that each is told once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told: Vec<String>,
    /// While its start waits for its agent: when that fails, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_by: Option<i64>,
}

impl Dispatch {
    pub fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "dispatched")
    }

    /// Its mailbox.
    pub fn address(&self) -> String {
        format!("dispatch:{}", self.id)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Message {
    pub id: String,
    pub run_id: Option<String>,
    pub from_handle: String,
    pub to_handle: String,
    pub subject: String,
    pub body: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub priority: String,
    pub thread_id: Option<String>,
    /// JSON, as it was given.
    pub payload: Option<String>,
    pub read: u8,
    pub sequence: u64,
    pub created_at: String,
    /// The recipient has been told of it, or has no need to be.
    pub woken: bool,
    /// The user took it out before the recipient got it.
    pub deleted: bool,
}

/// A permission prompt of a worker, that its coordinator was told of.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Approval {
    pub id: String,
    pub dispatch_id: String,
    /// The tool that asked, and what for.
    pub title: String,
    pub detail: String,
    /// `open` or `closed`.
    pub state: String,
    /// `allow` or `deny`, when the coordinator answered.
    pub decision: Option<String>,
    pub by: String,
    pub reason: Option<String>,
    /// When the agent's dialog blocks it on its own, in seconds since 1970, once its screen says.
    pub expires_at: Option<i64>,
    /// When it was asked, in seconds since 1970.
    pub asked_at: Option<i64>,
}

impl Approval {
    pub fn is_open(&self) -> bool {
        self.state == "open"
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Gate {
    pub id: String,
    pub run_id: String,
    pub task_id: String,
    pub question: String,
    pub options: Vec<String>,
    /// `pending` or `resolved`.
    pub status: String,
    pub resolution: Option<String>,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

/// A terminal that has run one of the commands, and where its agent says how it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub daemon: String,
    pub status_file: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub sequence: u64,
    pub runs: Vec<Run>,
    pub tasks: Vec<Task>,
    pub dispatches: Vec<Dispatch>,
    pub messages: Vec<Message>,
    pub gates: Vec<Gate>,
    pub approvals: Vec<Approval>,
    pub terminals: BTreeMap<String, Seen>,
    /// What a request of `--retry-request` answered: the command, the result and the text.
    pub receipts: BTreeMap<String, (String, Value, String)>,
    /// The terminals that close with a worker.
    pub bound: Vec<Bound>,
}

/// How a terminal came to close with a worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The setup of the worktree that was made for it.
    Setup,
    /// A default tab of that worktree.
    ConfiguredTab,
    /// Its agent made it with `terminal create` or `terminal split`.
    #[default]
    Created,
}

/// A terminal that closes with the worker in the terminal `worker`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Bound {
    pub terminal: u64,
    pub daemon: String,
    pub worker: u64,
    /// The task that the worker was given when the terminal was bound.
    pub task: String,
    pub role: Role,
    /// Where the terminal of a setup says how the script ended.
    pub marker: Option<String>,
}

/// An id as Orca makes them: `task_` and twelve hexadecimal digits.
pub fn generated_id(prefix: &str) -> String {
    let mut bytes = [0; 6];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .is_err()
    {
        let nanos = jiff::Timestamp::now().as_nanosecond().to_le_bytes();
        bytes.copy_from_slice(&nanos[..6]);
    }
    bytes.iter().fold(format!("{prefix}_"), |mut id, byte| {
        // Writing to a string does not fail.
        let _ = write!(id, "{byte:02x}");
        id
    })
}

/// The time, as Orca's database writes it (UTC).
pub fn now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

impl State {
    pub fn run(&self, id: &str) -> Option<&Run> {
        self.runs.iter().find(|run| run.id == id)
    }

    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    pub fn task_mut(&mut self, id: &str) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|task| task.id == id)
    }

    pub fn dispatch(&self, id: &str) -> Option<&Dispatch> {
        self.dispatches.iter().find(|dispatch| dispatch.id == id)
    }

    /// The newest Dispatch of a task.
    pub fn latest_dispatch(&self, task: &str) -> Option<&Dispatch> {
        self.dispatches.iter().rfind(|d| d.task_id == task)
    }

    /// The Runs that the terminal coordinates, the newest first: it has more than one after a handover.
    pub fn bound_runs<'a>(
        &'a self,
        handle: &'a str,
        daemon: &'a str,
    ) -> impl Iterator<Item = &'a Run> {
        self.runs
            .iter()
            .rev()
            .filter(move |run| run.coordinated_from(handle, daemon))
    }

    /// The current one of them.
    pub fn bound_run(&self, handle: &str, daemon: &str) -> Option<&Run> {
        self.runs
            .iter()
            .rfind(|run| run.coordinated_from(handle, daemon))
    }

    /// The newest Dispatch of the terminal: the one that is active, when there is one.
    pub fn dispatch_of(&self, handle: &str, daemon: &str) -> Option<&Dispatch> {
        let mine = || {
            self.dispatches
                .iter()
                .rev()
                .filter(|d| d.assignee_handle == handle && d.daemon == daemon)
        };
        mine().find(|d| d.is_active()).or_else(|| mine().next())
    }

    /// Put a message into its mailbox, with a number and an id.
    pub fn post(&mut self, mut message: Message) -> Message {
        self.sequence += 1;
        message.sequence = self.sequence;
        message.id = generated_id("msg");
        message.created_at = now();
        if message.priority.is_empty() {
            "normal".clone_into(&mut message.priority);
        }
        self.messages.push(message.clone());
        message
    }

    /// Children whose dependencies are now all completed become ready.
    fn promote_ready(&mut self, completed: &str) {
        let done: Vec<String> = self
            .tasks
            .iter()
            .filter(|task| task.status == "completed")
            .map(|task| task.id.clone())
            .collect();
        for task in &mut self.tasks {
            if task.status == "pending"
                && task.deps.iter().any(|dep| dep == completed)
                && task.deps.iter().all(|dep| done.contains(dep))
            {
                "ready".clone_into(&mut task.status);
            }
        }
    }

    pub fn unmet_dependencies(&self, deps: &[String]) -> bool {
        deps.iter()
            .any(|dep| self.task(dep).is_none_or(|task| task.status != "completed"))
    }

    /// End the active Dispatches of a task, as completed or failed.
    pub fn settle_dispatches(&mut self, task: &str, status: &str, failure: Option<&str>) {
        for dispatch in &mut self.dispatches {
            if dispatch.task_id != task || !dispatch.is_active() {
                continue;
            }
            status.clone_into(&mut dispatch.status);
            dispatch.completed_at = Some(now());
            if let Some(worker) = &mut dispatch.worker {
                let ended = if status == "completed" {
                    "succeeded"
                } else {
                    "failed"
                };
                ended.clone_into(&mut worker.state);
                worker.held = false;
                worker.release_at = (worker.own_terminal && !worker.keep_open)
                    .then(|| jiff::Timestamp::now().as_second() + RELEASE_AFTER);
            }
            if status == "failed" {
                dispatch.failure_count += 1;
                dispatch.last_failure = failure.map(str::to_owned);
                if dispatch.failure_count >= CIRCUIT_BREAK_FAILURES {
                    "circuit_broken".clone_into(&mut dispatch.status);
                }
            }
        }
    }

    /// Give a task a status, with what follows from it.
    pub fn set_task(&mut self, id: &str, status: &str, result: Option<&str>) {
        match status {
            "failed" => self.settle_dispatches(id, "failed", result),
            "completed" | "pending" | "ready" | "blocked" => {
                self.settle_dispatches(id, "completed", None);
            }
            _ => {}
        }
        if let Some(task) = self.task_mut(id) {
            status.clone_into(&mut task.status);
            if let Some(result) = result {
                task.result = Some(result.to_owned());
            }
            task.completed_at = matches!(status, "completed" | "failed").then(now);
        }
        if status == "completed" {
            self.promote_ready(id);
        }
    }

    /// The attempt of a Dispatch failed without a report: the task can be handed out again, until it has failed
    /// too often.
    pub fn fail_dispatch(&mut self, id: &str, why: &str) {
        let Some(task) = self.dispatch(id).filter(|d| d.is_active()) else {
            return;
        };
        let task = task.task_id.clone();
        self.settle_dispatches(&task, "failed", Some(why));
        let broken = self
            .dispatch(id)
            .is_some_and(|d| d.status == "circuit_broken");
        if let Some(task) = self.task_mut(&task)
            && task.status == "dispatched"
        {
            if broken { "failed" } else { "ready" }.clone_into(&mut task.status);
        }
    }
}
