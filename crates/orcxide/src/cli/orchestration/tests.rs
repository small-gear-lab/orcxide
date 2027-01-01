//! The commands against a store in a temporary directory, with stand-ins for the terminals.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orcxide_core::{Bots, ItemChange, ItemStatus};
use serde_json::Value;

use super::state;
use super::world::{Environment, Launching, Terminals, World};
use super::*;
use crate::cli::automation::workspace::Prepared;
use crate::cli::orca::test_call;
use crate::config::OrchestrationConfig;

/// The terminal, the added arguments and the prompt of a start.
type Started = (u64, Vec<String>, String);

/// Terminals that keep what is typed into them.
#[derive(Clone, Default)]
pub struct Stand {
    pub typed: Arc<Mutex<BTreeMap<u64, Vec<String>>>>,
    pub states: Arc<Mutex<BTreeMap<u64, String>>>,
    /// The workers that were started: their terminal and what they were started with.
    pub started: Arc<Mutex<Vec<Started>>>,
    pub closed: Arc<Mutex<Vec<u64>>>,
    pub ended: Arc<Mutex<Vec<u64>>>,
    pub interrupted: Arc<Mutex<Vec<u64>>>,
    /// Those whose agent does not read.
    pub refusing: Arc<Mutex<Vec<u64>>>,
    /// What a screen shows below its output.
    pub dialog: Arc<Mutex<String>>,
    /// The terminals that were given a tab.
    pub shown: Arc<Mutex<Vec<u64>>>,
    /// A new agent says nothing yet.
    pub slow: Arc<Mutex<bool>>,
}

impl Terminals for Stand {
    fn daemon(&self) -> String {
        "1".to_owned()
    }

    fn state(&self, id: u64) -> Option<String> {
        self.states.lock().expect("states").get(&id).cloned()
    }

    fn agent(&self, id: u64) -> Option<(String, String)> {
        self.state(id)
            .map(|_| ("Claude".to_owned(), "/work".to_owned()))
    }

    fn start(&self, launching: &Launching) -> Result<u64, String> {
        if launching.agent == "nobody" {
            return Err("\"nobody\" is not installed".to_owned());
        }
        let mut started = self.started.lock().expect("started");
        let id = 10 + u64::try_from(started.len()).expect("few");
        started.push((id, launching.arguments.clone(), launching.prompt.clone()));
        drop(started);
        if *self.slow.lock().expect("slow") {
            self.states
                .lock()
                .expect("states")
                .insert(id, "running".to_owned());
        }
        Ok(id)
    }

    fn reports(&self, agent: &str) -> bool {
        agent != "mute"
    }

    fn alive(&self, id: u64) -> bool {
        !self.closed.lock().expect("closed").contains(&id)
    }

    fn exited(&self, id: u64) -> bool {
        self.ended.lock().expect("ended").contains(&id)
    }

    fn read(&self, id: u64, _limit: u64) -> Result<String, String> {
        let dialog = self.dialog.lock().expect("dialog").clone();
        Ok(format!("output of {id}{dialog}"))
    }

    fn close(&self, id: u64) -> Result<(), String> {
        self.closed.lock().expect("closed").push(id);
        Ok(())
    }

    fn status_file(&self, id: u64) -> Option<String> {
        Some(format!("/status/{id}"))
    }

    fn prepare(&self, _: &Path, _: Option<bool>) -> Result<Prepared, String> {
        Ok(Prepared::default())
    }

    fn show(&self, id: u64, _: &Path) {
        self.shown.lock().expect("shown").push(id);
    }

    fn interrupt(&self, id: u64) -> Result<(), String> {
        self.interrupted.lock().expect("interrupted").push(id);
        Ok(())
    }

    fn enter(&self, id: u64, text: &str) -> Result<(), String> {
        if id == 99 {
            return Err("there is no terminal 99".to_owned());
        }
        if self.refusing.lock().expect("refusing").contains(&id) {
            return Err(crate::cli::terminal::refusal(id));
        }
        self.typed
            .lock()
            .expect("typed")
            .entry(id)
            .or_default()
            .push(text.to_owned());
        Ok(())
    }
}

pub struct Orchestration {
    root: PathBuf,
    pub stand: Stand,
}

impl Drop for Orchestration {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Orchestration {
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-o-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        Self {
            root,
            stand: Stand::default(),
        }
    }

    /// What terminal `term` sees; its agent writes how it is to a file.
    pub fn world(&self, term: u64) -> World {
        World {
            store: Store::new(self.root.clone()),
            terminals: Box::new(self.stand.clone()),
            environment: Environment {
                handle: Some(format!("term_{term}")),
                status_file: Some(self.root.join(format!("status-{term}"))),
                bot: None,
                bots: None,
                items: Some(Bots::new(self.root.join("bots")).items()),
            },
            settings: OrchestrationConfig::default(),
            pause: Duration::from_millis(1),
        }
    }

    pub fn idle(&self, term: u64) {
        std::fs::write(self.root.join(format!("status-{term}")), "done").expect("status");
    }

    /// Run a command as typed in terminal `term`, and give its result.
    pub fn run(&self, term: u64, command: &str, words: &[&str]) -> Result<Value, Failure> {
        let spec = SPECS
            .iter()
            .find(|spec| spec.path == format!("orchestration {command}"))
            .expect("a command");
        let call = test_call(spec.path, Path::new("/"), words);
        let world = self.world(term);
        let done = match command {
            "run-create" => runs::create(&world, &call),
            "run-use" => runs::resume(&world, &call),
            "run-current" => runs::current(&world, &call),
            "run-list" => runs::list(&world, &call),
            "run-show" => runs::show(&world, &call),
            "reset" => runs::reset(&world, &call),
            "request-show" => runs::request_show(&world, &call),
            "task-create" => tasks::create(&world, &call),
            "task-list" => tasks::list(&world, &call),
            "task-update" => tasks::update(&world, &call),
            "gate-create" => tasks::gate_create(&world, &call),
            "gate-resolve" => tasks::gate_resolve(&world, &call),
            "gate-list" => tasks::gate_list(&world, &call),
            "dispatch" => dispatch::dispatch(&world, &call),
            "dispatch-show" => dispatch::show(&world, &call),
            "brief" => dispatch::brief(&world, &call),
            "send" => mail::send(&world, &call),
            "check" => mail::check(&world, &call),
            "reply" => mail::reply(&world, &call),
            "inbox" => mail::inbox(&world, &call),
            "ask" => mail::ask(&world, &call),
            "approve" => approvals::answer(&world, &call, true),
            "deny" => approvals::answer(&world, &call, false),
            "worker-start" => workers::start(&world, &call),
            "worker-show" => workers::show(&world, &call),
            "worker-read" => workers::read(&world, &call),
            "worker-stop" => workers::stop(&world, &call),
            "worker-abandon" => workers::abandon(&world, &call),
            "worker-release" => workers::release(&world, &call),
            "worker-keep-open" => workers::keep_open(&world, &call),
            "worker-list" => workers::list(&world, &call),
            _ => panic!("no test of {command}"),
        };
        done.map(|reply| reply.result)
    }

    pub fn ok(&self, term: u64, command: &str, words: &[&str]) -> Value {
        self.run(term, command, words)
            .unwrap_or_else(|failure| panic!("{command}: {}", failure.message))
    }
}

pub fn text(value: &Value) -> String {
    value.as_str().expect("a text").to_owned()
}

#[test]
fn every_command_has_a_test_name_and_the_old_words_are_refused() {
    for spec in SPECS {
        assert!(spec.path.starts_with("orchestration "), "{}", spec.path);
    }
    let mut out = Vec::new();
    let words = ["orchestration", "create", "title"].map(str::to_owned);
    let refused = crate::cli::run(&words, Path::new("/"), &mut out).expect_err("refused");
    assert!(refused.contains("Orca's now"), "{refused}");
}

#[test]
fn tasks_go_from_a_coordinator_to_workers_and_their_reports_come_back() {
    let o = Orchestration::new("flow");
    assert_eq!(
        o.run(1, "task-create", &["--spec", "x"])
            .expect_err("no run")
            .code,
        "run_required"
    );
    let run = text(&o.ok(1, "run-create", &["--objective", "parser"])["run"]["id"]);
    let first = o.ok(
        1,
        "task-create",
        &["--spec", "parse", "--retry-request", "r1"],
    );
    let again = o.ok(
        1,
        "task-create",
        &["--spec", "parse", "--retry-request", "r1"],
    );
    assert_eq!(again["task"]["id"], first["task"]["id"]);
    assert_eq!(again["replayed"], true);
    let shown = o.ok(1, "request-show", &["--request", "r1"]);
    assert_eq!(shown["state"], "completed");
    let first = text(&first["task"]["id"]);
    let deps = format!("[\"{first}\"]");
    let second = o.ok(1, "task-create", &["--spec", "use it", "--deps", &deps]);
    assert_eq!(second["task"]["status"], "pending");
    let second = text(&second["task"]["id"]);
    let ready = o.ok(1, "task-list", &["--ready"]);
    assert_eq!(ready["count"], 1);

    let dispatched = o.ok(
        1,
        "dispatch",
        &["--task", &first, "--to", "term_2", "--inject"],
    );
    let ctx = text(&dispatched["dispatch"]["id"]);
    assert!(ctx.starts_with("ctx_") && ctx.len() == 16);
    let told = o.stand.typed.lock().expect("typed")[&2][0].clone();
    assert!(
        told.contains(&format!("--dispatch-id {ctx}")) && told.ends_with("=== TASK ===\nparse")
    );
    let busy = o.run(1, "dispatch", &["--task", &second, "--to", "term_2"]);
    assert_eq!(busy.expect_err("pending").code, "task_not_startable");

    // Only the assignee reports, with an outcome and a body.
    let done = [
        "--type",
        "worker_done",
        "--subject",
        "done",
        "--body",
        "parsed",
        "--task-id",
        &first,
        "--dispatch-id",
        &ctx,
        "--outcome",
        "succeeded",
    ];
    assert_eq!(
        o.run(3, "send", &done).expect_err("not it").code,
        "consumer_fenced"
    );
    assert!(o.run(2, "send", &done[..done.len() - 2]).is_err());
    o.idle(1);
    o.ok(2, "send", &done);
    let tasks = o.ok(1, "task-list", &[]);
    assert_eq!(tasks["tasks"][0]["status"], "completed");
    assert_eq!(tasks["tasks"][0]["result"], "parsed");
    assert_eq!(tasks["tasks"][1]["status"], "ready");
    // The idle coordinator is told once, and reads the report from its Run.
    let woken = o.stand.typed.lock().expect("typed")[&1].clone();
    assert_eq!(woken.len(), 1);
    assert!(woken[0].contains("orchestration check --terminal term_1"));
    let mail = o.ok(1, "check", &[]);
    assert_eq!(mail["messages"][0]["type"], "worker_done");
    assert_eq!(mail["messages"][0]["from"], ctx.as_str());
    assert_eq!(o.ok(1, "check", &[])["count"], 0);
    assert_eq!(o.ok(1, "inbox", &["--run", &run])["count"], 1);
}

#[test]
fn a_worker_asks_and_the_answer_comes_back_to_it() {
    let o = Orchestration::new("ask");
    o.ok(1, "run-create", &["--objective", "x"]);
    let task = text(&o.ok(1, "task-create", &["--spec", "do"])["task"]["id"]);
    let ctx = text(&o.ok(1, "dispatch", &["--task", &task, "--to", "term_2"])["dispatch"]["id"]);
    let asked = o.ok(
        2,
        "ask",
        &["--question", "which way?", "--options", "left,right"],
    );
    assert_eq!(asked["pending"], true);
    let id = text(&asked["messageId"]);
    let pending = o.ok(1, "inbox", &["--pending-questions"]);
    assert_eq!(pending["messages"][0]["questionStatus"], "pending");
    let timed = o.run(2, "ask", &["--resume", &id, "--timeout-ms", "1"]);
    assert_eq!(timed.expect_err("unanswered").code, "ask_timeout");
    let seen = o.ok(1, "check", &["--wait", "--types", "question"]);
    assert_eq!(seen["messages"][0]["payload"]["options"][1], "right");
    o.idle(2);
    o.ok(1, "reply", &["--id", &id, "--body", "left"]);
    assert!(o.stand.typed.lock().expect("typed").contains_key(&2));
    assert_eq!(o.ok(2, "ask", &["--resume", &id])["answer"], "left");
    assert_eq!(o.ok(1, "inbox", &["--pending-questions"])["count"], 0);

    // Progress is noted without waking anyone, and a failed report fails the task.
    let noted = o.ok(2, "task-update", &["--note", "half way"]);
    assert_eq!(noted["dispatchId"], ctx.as_str());
    let failed = [
        "--type",
        "worker_done",
        "--subject",
        "no",
        "--body",
        "no access",
        "--task-id",
        &task,
        "--dispatch-id",
        &ctx,
        "--outcome",
        "failed",
    ];
    o.ok(2, "send", &failed);
    assert_eq!(
        o.ok(1, "dispatch-show", &["--task", &task])["dispatch"]["status"],
        "failed"
    );
    let brief = o.ok(1, "brief", &["--dispatch", &ctx]);
    assert!(text(&brief["preamble"]).contains("dispatched worker"));
}

#[test]
fn a_task_that_cannot_be_typed_to_its_worker_is_given_up_after_three_times() {
    let o = Orchestration::new("break");
    o.ok(1, "run-create", &["--objective", "x"]);
    let task = text(&o.ok(1, "task-create", &["--spec", "do"])["task"]["id"]);
    let words = ["--task", &task, "--to", "term_99", "--inject"];
    for _ in 0..3 {
        assert!(o.run(1, "dispatch", &words).is_err());
    }
    let shown = o.ok(1, "dispatch-show", &["--task", &task]);
    assert_eq!(shown["dispatch"]["status"], "circuit_broken");
    assert_eq!(o.ok(1, "task-list", &[])["tasks"][0]["status"], "failed");
}

#[test]
fn a_gate_blocks_a_task_until_it_is_resolved() {
    let o = Orchestration::new("gate");
    o.ok(1, "run-create", &["--objective", "x"]);
    let task = text(&o.ok(1, "task-create", &["--spec", "do"])["task"]["id"]);
    let gate = o.ok(
        1,
        "gate-create",
        &[
            "--task",
            &task,
            "--question",
            "go?",
            "--options",
            "[\"yes\"]",
        ],
    );
    let gate = text(&gate["gate"]["id"]);
    assert_eq!(o.ok(1, "task-list", &[])["tasks"][0]["status"], "blocked");
    o.ok(1, "gate-resolve", &["--id", &gate, "--resolution", "yes"]);
    let other = o.run(1, "gate-resolve", &["--id", &gate, "--resolution", "no"]);
    assert_eq!(other.expect_err("resolved").code, "answer_conflict");
    assert_eq!(o.ok(1, "task-list", &[])["tasks"][0]["status"], "ready");
    assert_eq!(o.ok(1, "gate-list", &["--status", "resolved"])["count"], 1);
}

#[test]
fn runs_are_bound_to_one_coordinator_and_listed_by_pages() {
    let o = Orchestration::new("runs");
    let one = text(&o.ok(1, "run-create", &["--objective", "one"])["run"]["id"]);
    let two = text(&o.ok(1, "run-create", &["--objective", "two"])["run"]["id"]);
    assert_eq!(o.ok(1, "run-current", &[])["run"]["id"], two.as_str());
    assert!(o.ok(1, "run-show", &["--id", &one])["run"]["coordinator_handle"].is_null());
    o.ok(4, "run-use", &["--id", &one]);
    assert_eq!(o.ok(4, "run-current", &[])["run"]["id"], one.as_str());
    let page = o.ok(1, "run-list", &["--limit", "1"]);
    assert_eq!(page["nextCursor"], two.as_str());
    let rest = o.ok(1, "run-list", &["--cursor", &two]);
    assert_eq!(rest["runs"][0]["id"], one.as_str());
    assert!(rest["nextCursor"].is_null());
}

#[test]
fn reset_says_what_would_be_lost_and_deletes_only_with_force() {
    let o = Orchestration::new("reset");
    // Nothing to lose.
    o.ok(1, "reset", &["--all"]);
    o.ok(1, "run-create", &["--objective", "x"]);
    o.ok(1, "task-create", &["--spec", "do"]);
    o.ok(2, "send", &["--to", "term_1", "--subject", "hello"]);
    assert!(o.run(1, "reset", &["--all", "--tasks"]).is_err());
    let refused = o.run(1, "reset", &["--all"]).expect_err("refused");
    assert_eq!(refused.code, "confirmation_required");
    assert!(
        refused.message.contains("1 task(s)") && refused.message.contains("1 message(s), 1 unread")
    );
    assert_eq!(o.ok(1, "task-list", &[])["count"], 1);
    o.ok(1, "reset", &["--tasks", "--force"]);
    assert_eq!(o.ok(1, "task-list", &[])["count"], 0);
    assert_eq!(o.ok(1, "inbox", &[])["count"], 1);
    o.ok(1, "reset", &["--all", "--force"]);
    assert_eq!(o.ok(1, "run-list", &[])["runs"], serde_json::json!([]));
}

#[test]
fn group_addresses_reach_the_live_dispatches_of_the_run() {
    let o = Orchestration::new("group");
    o.ok(1, "run-create", &["--objective", "x"]);
    for term in ["term_2", "term_3"] {
        let task = text(&o.ok(1, "task-create", &["--spec", "do"])["task"]["id"]);
        o.ok(1, "dispatch", &["--task", &task, "--to", term]);
    }
    o.stand
        .states
        .lock()
        .expect("states")
        .insert(3, "done".to_owned());
    let all = o.ok(1, "send", &["--to", "@all", "--subject", "stop"]);
    assert_eq!(all["messageIds"].as_array().map(Vec::len), Some(2));
    let idle = o.ok(1, "send", &["--to", "@idle", "--subject", "go"]);
    assert_eq!(idle["messageIds"].as_array().map(Vec::len), Some(1));
    assert!(
        o.run(1, "send", &["--to", "@codex", "--subject", "go"])
            .is_err()
    );
    assert_eq!(o.ok(3, "check", &["--peek"])["count"], 2);
    assert_eq!(o.ok(2, "check", &["--all"])["count"], 1);
}

/// Report the worker of `dispatch` as done, from its terminal.
fn report(o: &Orchestration, term: u64, task: &str, dispatch: &str) {
    let words = [
        "--type",
        "worker_done",
        "--subject",
        "done",
        "--body",
        "did it",
        "--task-id",
        task,
        "--dispatch-id",
        dispatch,
        "--outcome",
        "succeeded",
    ];
    o.ok(term, "send", &words);
}

#[test]
fn a_worker_is_started_reports_and_is_released_keeping_its_output() {
    let o = Orchestration::new("worker");
    let started = o.ok(
        1,
        "worker-start",
        &[
            "--spec", "parse", "--agent", "claude", "--model", "opus", "--effort", "high",
        ],
    );
    let (task, ctx) = (text(&started["taskId"]), text(&started["dispatchId"]));
    assert_eq!(started["worker"]["terminal"], "term_10");
    assert_eq!(o.ok(1, "run-current", &[])["run"]["objective"], "parse");
    let (_, arguments, prompt) = o.stand.started.lock().expect("started")[0].clone();
    assert_eq!(arguments, ["--model", "opus", "--effort", "high"]);
    assert!(prompt.contains("--from \"$ORCXIDE_TERMINAL_HANDLE\"") && prompt.ends_with("parse"));
    let gate = o.run(1, "gate-create", &["--task", &task, "--question", "?"]);
    assert_eq!(gate.expect_err("active").code, "task_not_startable");
    let early = o.run(1, "worker-release", &["--dispatch", &ctx, "--force"]);
    assert_eq!(early.expect_err("active").code, "dispatch_active");

    report(&o, 10, &task, &ctx);
    let shown = o.ok(1, "worker-show", &["--dispatch", &ctx]);
    assert_eq!(shown["worker"]["state"], "succeeded");
    assert!(shown["worker"]["autoReleaseAt"].is_string());
    assert_eq!(
        o.ok(1, "worker-list", &["--terminal-state", "reclaimable"])["workers"][0]["dispatchId"],
        ctx.as_str()
    );
    let refused = o
        .run(1, "worker-release", &["--dispatch", &ctx])
        .expect_err("asks");
    assert!(refused.message.contains("term_10"), "{}", refused.message);
    assert!(o.stand.closed.lock().expect("closed").is_empty());
    let released = o.ok(1, "worker-release", &["--dispatch", &ctx, "--force"]);
    assert_eq!(released["release"], "released");
    assert_eq!(
        o.ok(1, "worker-release", &["--dispatch", &ctx])["release"],
        "already_released"
    );
    assert_eq!(
        o.ok(1, "worker-read", &["--dispatch", &ctx])["output"],
        "output of 10"
    );
    assert!(
        o.run(
            1,
            "worker-read",
            &["--dispatch", &ctx, "--source", "transcript"]
        )
        .is_err()
    );
}

#[test]
fn stopping_a_worker_asks_and_takes_its_helpers_with_it() {
    let o = Orchestration::new("stop");
    let first = o.ok(1, "worker-start", &["--spec", "lead", "--agent", "claude"]);
    let ctx = text(&first["dispatchId"]);
    let helper = o.ok(10, "worker-start", &["--spec", "help", "--agent", "codex"]);
    let refused = o
        .run(1, "worker-stop", &["--dispatch", &ctx])
        .expect_err("asks");
    assert_eq!(refused.code, "confirmation_required");
    assert!(refused.message.contains("term_10") && refused.message.contains("term_11"));
    assert!(o.stand.closed.lock().expect("closed").is_empty());
    let stopped = o.ok(1, "worker-stop", &["--dispatch", &ctx, "--force"]);
    assert_eq!(stopped["worker"]["state"], "stopped");
    assert_eq!(stopped["helpers"][0], helper["dispatchId"]);
    assert_eq!(*o.stand.closed.lock().expect("closed"), [10, 11]);
    // The task can be handed out again.
    let task = text(&first["taskId"]);
    let again = o.ok(1, "worker-start", &["--task", &task, "--agent", "claude"]);
    let again = text(&again["dispatchId"]);
    let abandoned = o.ok(1, "worker-abandon", &["--dispatch", &again]);
    assert_eq!(abandoned["worker"]["state"], "abandoned");
    let retry = o.ok(1, "worker-start", &["--task", &task, "--retry-of", &again]);
    assert_eq!(retry["worker"]["agent"], "claude");
}

#[test]
fn a_worker_that_stops_or_goes_quiet_is_told_of_once() {
    let o = Orchestration::new("stalls");
    o.ok(1, "run-create", &["--objective", "Ship"]);
    let started = o.ok(
        1,
        "worker-start",
        &["--agent", "claude", "--spec", "Fix it"],
    );
    assert!(started["dispatchId"].is_string(), "{started}");
    let term: u64 = o.stand.started.lock().expect("started")[0].0;
    let status = o.root.join(format!("status-of-{term}"));
    let file = o.root.join("orchestration-state.json");
    let mut state: Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("state")).expect("json");
    state["dispatches"][0]["worker"]["status_file"] = serde_json::json!(status);
    state["dispatches"][0]["dispatched_at"] = serde_json::json!("2000-01-01 00:00:00");
    std::fs::write(&file, state.to_string()).expect("state");
    let ago = |seconds: u64, path: &Path| {
        let file = std::fs::File::options()
            .append(true)
            .create(true)
            .open(path)
            .expect("file");
        let then = std::time::SystemTime::now() - Duration::from_secs(seconds);
        file.set_modified(then).expect("time");
    };
    let is = |word: &str, seconds: u64| {
        o.stand
            .states
            .lock()
            .expect("states")
            .insert(term, word.to_owned());
        std::fs::write(&status, word).expect("status");
        ago(seconds, &status);
        workers::tend(&o.world(1)).expect("tend");
        workers::tend(&o.world(1)).expect("tend");
        let mail = o.ok(1, "check", &["--all", "--types", "escalation"]);
        let subjects = mail["messages"].as_array().expect("messages").iter();
        subjects.map(|m| text(&m["subject"])).collect::<Vec<_>>()
    };
    // A turn that has just ended may still report.
    assert_eq!(is("done", 0), Vec::<String>::new());
    assert_eq!(is("working", 9 * 60), Vec::<String>::new());
    let mut said = vec!["Worker has made no progress".to_owned()];
    assert_eq!(is("working", 11 * 60), said);
    // A tool that runs is waited for longer.
    let transcript = o.root.join("session.jsonl");
    let call = r#"{"message":{"content":[{"type":"tool_use","id":"t1","name":"Bash"}]}}"#;
    std::fs::write(&transcript, call).expect("transcript");
    std::fs::write(
        status.with_extension("transcript"),
        transcript.to_str().expect("path"),
    )
    .expect("kept");
    ago(12 * 60, &transcript);
    assert_eq!(is("working", 13 * 60), said);
    ago(16 * 60, &transcript);
    said.push("Worker tool has gone quiet".to_owned());
    assert_eq!(is("working", 17 * 60), said);
    said.push("Worker is waiting on a prompt".to_owned());
    assert_eq!(is("waiting", 60), said);
    said.push("Worker stopped without reporting".to_owned());
    assert_eq!(is("done", 30), said);
    // The Dispatch stays open.
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("state")).expect("json");
    assert_eq!(state["dispatches"][0]["status"], "dispatched");
}

#[test]
fn a_worker_that_stops_is_told_of_and_a_finished_one_goes_by_itself() {
    let o = Orchestration::new("tend");
    let failed = o.run(1, "worker-start", &["--spec", "x", "--agent", "nobody"]);
    assert_eq!(failed.expect_err("no agent").code, "worker_start_failed");
    let gone = o.ok(1, "worker-start", &["--spec", "a", "--agent", "claude"]);
    let done = o.ok(1, "worker-start", &["--spec", "b", "--agent", "claude"]);
    let kept = o.ok(
        1,
        "worker-start",
        &["--spec", "c", "--agent", "claude", "--keep-open"],
    );
    for (term, worker) in [(11, &done), (12, &kept)] {
        report(
            &o,
            term,
            &text(&worker["taskId"]),
            &text(&worker["dispatchId"]),
        );
        o.stand
            .states
            .lock()
            .expect("states")
            .insert(term, "done".to_owned());
    }
    o.stand.ended.lock().expect("ended").push(10);
    o.ok(1, "check", &[]);
    workers::tend(&o.world(1)).expect("tend");
    let mail = o.ok(1, "check", &[]);
    assert_eq!(mail["messages"][0]["type"], "escalation");
    assert_eq!(mail["messages"][0]["payload"]["stopReason"], "exited");
    assert_eq!(
        mail["messages"][0]["payload"]["dispatchId"],
        gone["dispatchId"]
    );
    // Not yet: the release waits.
    assert!(o.stand.closed.lock().expect("closed").is_empty());
    let world = o.world(1);
    world
        .change(|state| {
            for worker in state
                .dispatches
                .iter_mut()
                .filter_map(|d| d.worker.as_mut())
            {
                worker.release_at = worker.release_at.map(|_| 0);
            }
            Ok(())
        })
        .expect("change");
    workers::tend(&world).expect("tend");
    assert_eq!(*o.stand.closed.lock().expect("closed"), [11]);
}

#[test]
fn a_countdown_waits_for_the_agent_and_a_worker_the_user_keeps_is_not_stopped_or_released() {
    let o = Orchestration::new("lifetime");
    let worker = o.ok(1, "worker-start", &["--spec", "a", "--agent", "claude"]);
    let dispatch = text(&worker["dispatchId"]);
    let set = |how: &str| {
        o.stand
            .states
            .lock()
            .expect("states")
            .insert(10, how.to_owned());
    };
    set("working");
    let store = o.world(1).store;
    assert_eq!(lifetimes(&store, "1"), [(10, Lifetime::Closes(None))]);
    report(&o, 10, &text(&worker["taskId"]), &dispatch);
    let release_at = || {
        let state = o.world(1).read().expect("state");
        state.dispatches[0]
            .worker
            .as_ref()
            .expect("a worker")
            .release_at
    };
    // Its window knows where its agent says how it is.
    let shown = super::started(&store, "1");
    assert_eq!(shown[0].status_file, Some("/status/10".into()));
    // The agent is still in the turn in which it reported.
    workers::tend(&o.world(1)).expect("tend");
    assert_eq!(release_at(), None);
    assert_eq!(lifetimes(&store, "1"), [(10, Lifetime::Closes(None))]);
    set("done");
    workers::tend(&o.world(1)).expect("tend");
    let first = release_at().expect("a countdown");
    assert_eq!(
        lifetimes(&store, "1"),
        [(10, Lifetime::Closes(Some(first)))]
    );

    keep(&store, "1", 10, true, false).expect("kept");
    assert_eq!(lifetimes(&store, "1"), [(10, Lifetime::Kept)]);
    let refused = o.run(1, "worker-release", &["--dispatch", &dispatch, "--force"]);
    assert_eq!(refused.expect_err("kept").code, "terminal_kept_open");
    keep(&store, "1", 10, false, true).expect("allowed");
    assert_eq!(release_at(), None);
    set("done");
    workers::tend(&o.world(1)).expect("tend");
    assert!(release_at().is_some());

    let other = o.ok(1, "worker-start", &["--spec", "b", "--agent", "claude"]);
    keep(&store, "1", 11, true, false).expect("kept");
    let refused = o.run(
        1,
        "worker-stop",
        &["--dispatch", &text(&other["dispatchId"]), "--force"],
    );
    assert_eq!(refused.expect_err("kept").code, "terminal_kept_open");
    assert!(o.stand.closed.lock().expect("closed").is_empty());
}

#[test]
fn the_dock_lists_what_runs_and_what_failed_until_it_is_cleared() {
    let o = Orchestration::new("dock");
    let first = o.ok(1, "worker-start", &["--spec", "a", "--agent", "claude"]);
    let second = o.ok(1, "worker-start", &["--spec", "b", "--agent", "claude"]);
    let store = o.world(1).store;
    let listed = |terminal| {
        let dock = dock(&store, "1", terminal);
        let rows: Vec<(Option<u64>, DockState)> = dock
            .rows
            .iter()
            .map(|row| (row.terminal, row.state))
            .collect();
        (rows, dock.elsewhere)
    };
    let (rows, _) = listed(1);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|(_, state)| *state == DockState::Running));
    assert_eq!(
        stop_plan(&store, "1", &text(&first["dispatchId"])).map(|p| p.len()),
        Some(1)
    );
    // One whose program ended without a report is listed first, and is cleared.
    o.stand.ended.lock().expect("ended").push(10);
    workers::tend(&o.world(1)).expect("tend");
    let (rows, _) = listed(1);
    assert_eq!(rows[0], (Some(10), DockState::Unexpected));
    assert_eq!(stop_plan(&store, "1", &text(&first["dispatchId"])), None);
    clear_failed(&store, &[text(&first["dispatchId"])]).expect("cleared");
    assert_eq!(listed(1).0, [(Some(11), DockState::Running)]);
    // Who coordinates the Run without having started its workers is told where they are.
    report(
        &o,
        11,
        &text(&second["taskId"]),
        &text(&second["dispatchId"]),
    );
    assert_eq!(listed(1).0, []);
    // The Activity page lists those that ended too.
    let all: Vec<(Option<u64>, super::WorkerState)> = dock(&store, "1", 1)
        .all
        .iter()
        .map(|worker| (worker.terminal, worker.state))
        .collect();
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(
        all.iter()
            .all(|(_, state)| *state != super::WorkerState::Running)
    );
}

#[test]
fn a_message_stops_a_turn_or_is_refused_where_that_is_asked() {
    let o = Orchestration::new("interrupt");
    let worker = o.ok(1, "worker-start", &["--spec", "a", "--agent", "claude"]);
    let to = format!("dispatch:{}", text(&worker["dispatchId"]));
    let set = |how: &str| {
        o.stand
            .states
            .lock()
            .expect("states")
            .insert(10, how.to_owned());
    };
    let send = |more: &[&str]| {
        let args = [["--to", to.as_str(), "--subject", "s"].as_slice(), more].concat();
        o.run(1, "send", &args)
    };
    set("working");
    let refused = send(&["--delivery", "immediate"]).expect_err("busy");
    assert_eq!(refused.code, "recipient_busy");
    let receipt = send(&["--interrupt"]).expect("sent");
    assert_eq!(receipt["interrupt"], "stopped current turn");
    assert_eq!(*o.stand.interrupted.lock().expect("interrupted"), [10]);
    // A permission prompt is not answered by stopping it.
    set("waiting");
    let receipt = send(&["--interrupt"]).expect("sent");
    assert_eq!(
        receipt["interrupt"],
        "not available for this agent (delivered as normal mail)"
    );
    assert_eq!(o.stand.interrupted.lock().expect("interrupted").len(), 1);
    set("done");
    send(&["--delivery", "immediate"]).expect("sent");
    let both = send(&["--delivery", "immediate", "--interrupt"]).expect_err("both");
    assert_eq!(
        both.message,
        "--delivery immediate cannot be combined with --interrupt."
    );
    let file = send(&["--file", "x"]).expect_err("not to a bot");
    assert_eq!(
        file.message,
        "--file names one of a bot's items, so send it with --to bot:<name>."
    );
    report(
        &o,
        10,
        &text(&worker["taskId"]),
        &text(&worker["dispatchId"]),
    );
    let settled = send(&["--delivery", "immediate"]).expect_err("settled");
    assert_eq!(settled.code, "recipient_busy");
}

/// Run the permission hook of the worker in `term` while `meanwhile` answers it.
fn prompted(o: &Orchestration, term: u64, meanwhile: impl FnOnce(&str)) -> Option<String> {
    let input = r#"{"tool_name":"Bash","tool_input":{"command":"rm -r build"}}"#;
    std::thread::scope(|scope| {
        let held = scope.spawn(|| approvals::hold(&o.world(term), input, Duration::from_secs(20)));
        let id = loop {
            let state = o.world(1).read().expect("state");
            if let Some(open) = state.approvals.iter().find(|a| a.is_open()) {
                break open.id.clone();
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        meanwhile(&id);
        held.join().expect("thread").expect("hold")
    })
}

#[test]
fn a_coordinator_denies_or_when_allowed_approves_a_prompt() {
    let o = Orchestration::new("approvals");
    let worker = o.ok(1, "worker-start", &["--spec", "x", "--agent", "claude"]);
    let ctx = text(&worker["dispatchId"]);
    "\nClaude Code will automatically block this request in 1:59, or answer now."
        .clone_into(&mut o.stand.dialog.lock().expect("dialog"));
    let answer = prompted(&o, 10, |id| {
        let words = ["--dispatch", &ctx, "--prompt", id, "--reason", "keep it"];
        let refused = o.run(1, "approve", &words).expect_err("off");
        assert_eq!(refused.code, "approval_requires_person");
        let own = o.run(10, "deny", &words).expect_err("its own");
        assert_eq!(own.code, "approval_refused");
        let bare = o.run(1, "deny", &words[..4]).expect_err("reason");
        assert_eq!(bare.code, "invalid_argument");
        let mail = o.ok(1, "check", &[]);
        let body = text(&mail["messages"][0]["body"]);
        assert!(body.contains("rm -r build") && body.contains("orchestration deny --dispatch"));
        assert!(!body.contains("orchestration approve"));
        // The countdown of the dialog is read from the worker's screen.
        let left = loop {
            let state = o.world(1).read().expect("state");
            if let Some(at) = state.approvals[0].expires_at {
                break at - jiff::Timestamp::now().as_second();
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!((100..=119).contains(&left), "{left}");
        o.ok(1, "deny", &words);
    })
    .expect("answered");
    assert!(
        answer.contains(r#""behavior":"deny""#) && answer.contains("keep it"),
        "{answer}"
    );

    let answer = prompted(&o, 10, |id| {
        let words = [
            "--dispatch",
            ctx.as_str(),
            "--prompt",
            id,
            "--reason",
            "fine",
        ];
        let here = std::env::temp_dir();
        let call = test_call("orchestration approve", &here, &words);
        let mut on = o.world(1);
        on.settings.coordinator_approvals = true;
        let done = approvals::answer(&on, &call, true).expect("approve");
        assert!(done.result["reasonMessageId"].is_string());
        let again = approvals::answer(&on, &call, true).err().expect("closed");
        assert_eq!(again.code, "approval_not_open");
    })
    .expect("answered");
    assert!(answer.contains(r#""behavior":"allow""#), "{answer}");
    // Both stay in the chat of the coordinator, each with who answered and why.
    let records = super::dock(&o.world(1).store, "1", 1).answered;
    let how: Vec<_> = records.iter().map(|r| (r.how, r.reason.clone())).collect();
    assert_eq!(
        how,
        [
            (
                super::How::Coordinator(false),
                Some(("keep it".to_owned(), false))
            ),
            (
                super::How::Coordinator(true),
                Some(("fine".to_owned(), true))
            ),
        ]
    );
}

#[test]
fn a_prompt_answered_in_the_terminal_or_of_no_worker_says_nothing() {
    let o = Orchestration::new("unanswered");
    let input = r#"{"tool_name":"Bash","tool_input":{}}"#;
    let hold = |term, input| approvals::hold(&o.world(term), input, Duration::ZERO).expect("hold");
    // Not a worker: nothing is waited for.
    assert!(hold(1, input).is_none());
    o.ok(1, "worker-start", &["--spec", "x", "--agent", "claude"]);
    let answer = prompted(&o, 10, |_| {
        std::fs::write(o.root.join("status-10"), "working").expect("status");
    });
    assert!(answer.is_none());
    let state = o.world(1).read().expect("state");
    assert_eq!(state.approvals[0].by, "worker-terminal");
    // Nobody answers in time.
    assert!(hold(10, input).is_none());
    assert_eq!(
        o.world(1).read().expect("state").approvals[1].by,
        "terminal-only"
    );
    // A countdown that has run out means the agent blocked it itself.
    "\nClaude Code will automatically block this request in 0:00."
        .clone_into(&mut o.stand.dialog.lock().expect("dialog"));
    assert!(hold(10, input).is_none());
    let records = super::dock(&o.world(1).store, "1", 1).answered;
    assert!(
        records.iter().any(|r| r.how == super::How::Lapsed),
        "{records:?}"
    );
    o.stand.dialog.lock().expect("dialog").clear();
    let question = r#"{"tool_name":"AskUserQuestion","tool_input":{}}"#;
    assert!(hold(10, question).is_none());
    assert_eq!(o.world(1).read().expect("state").approvals.len(), 3);
}

#[test]
fn the_settings_bound_the_depth_and_keep_finished_workers() {
    let o = Orchestration::new("settings");
    let worker = o.ok(1, "worker-start", &["--spec", "x", "--agent", "claude"]);
    let here = std::env::temp_dir();
    let words = ["--spec", "y", "--agent", "claude"];
    let call = test_call("orchestration worker-start", &here, &words);
    let mut shallow = o.world(10);
    shallow.settings.max_depth = 1;
    let refused = workers::start(&shallow, &call).err().expect("too deep");
    assert_eq!(refused.code, "nested_worker_depth_exceeded");

    report(
        &o,
        10,
        &text(&worker["taskId"]),
        &text(&worker["dispatchId"]),
    );
    o.stand
        .states
        .lock()
        .expect("states")
        .insert(10, "done".to_owned());
    let mut keeping = o.world(1);
    keeping.settings.auto_release = false;
    keeping
        .change(|state| {
            for worker in state
                .dispatches
                .iter_mut()
                .filter_map(|d| d.worker.as_mut())
            {
                worker.release_at = worker.release_at.map(|_| 0);
            }
            Ok(())
        })
        .expect("change");
    workers::tend(&keeping).expect("tend");
    assert!(o.stand.closed.lock().expect("closed").is_empty());
    workers::tend(&o.world(1)).expect("tend");
    assert_eq!(*o.stand.closed.lock().expect("closed"), [10]);
}

#[test]
fn a_terminal_that_is_there_is_given_the_task_and_stays() {
    let o = Orchestration::new("attached");
    o.stand
        .states
        .lock()
        .expect("states")
        .insert(5, "done".to_owned());
    let words = ["--spec", "x", "--terminal", "term_5"];
    let worker = o.ok(1, "worker-start", &words);
    let ctx = text(&worker["dispatchId"]);
    assert_eq!(worker["worker"]["terminal"], "term_5");
    assert!(o.stand.started.lock().expect("started").is_empty());
    // It is not closed, neither by stop nor by release.
    let stopped = o.ok(1, "worker-stop", &["--dispatch", &ctx]);
    assert_eq!(stopped["processAction"], "none");
    assert_eq!(
        o.ok(1, "worker-release", &["--dispatch", &ctx])["release"],
        "retained"
    );
    assert!(o.stand.closed.lock().expect("closed").is_empty());
}

#[test]
fn a_worker_is_linked_to_an_item_of_the_bot_that_starts_it() {
    let o = Orchestration::new("item");
    let items = Bots::new(o.root.join("bots")).items();
    let change = ItemChange {
        title: Some("Fix the build".to_owned()),
        ..ItemChange::default()
    };
    let number = items.add("scout", change, None, 1).expect("added");
    let words = ["--spec", "fix", "--agent", "claude", "--item", "1"];
    let refused = o.run(1, "worker-start", &words).expect_err("no bot");
    assert_eq!(refused.code, "invalid_argument");

    let mut world = o.world(1);
    world.environment.bot = Some("scout".to_owned());
    let call = test_call("orchestration worker-start", Path::new("/"), &words);
    let reply = workers::start(&world, &call).expect("started");
    let item = items.list().expect("items").remove(0);
    assert_eq!((item.number, item.status), (number, ItemStatus::InProgress));
    assert_eq!(item.links, [text(&reply.result["dispatchId"])]);
    let words = ["--spec", "x", "--agent", "claude", "--item", "7"];
    let call = test_call("orchestration worker-start", Path::new("/"), &words);
    assert!(workers::start(&world, &call).is_err());
}

/// The conversation that the agent in terminal `term` is in.
fn in_conversation(o: &Orchestration, term: u64, id: &str) {
    let file = o.world(term).environment.status_file.expect("a file");
    std::fs::write(crate::status::session_file(&file), id).expect("session");
}

#[test]
fn the_open_runs_of_a_chat_that_is_gone_move_to_the_home_chat_and_finished_ones_are_let_go() {
    let o = Orchestration::new("handover");
    let home = o.root.join("bots/fixer");
    std::fs::create_dir_all(&home).expect("home");
    in_conversation(&o, 1, "side-chat");
    // A Run with a worker at work, one with nothing left to do, and one of another chat.
    let open = text(&o.ok(1, "run-create", &["--objective", "mend the roof"])["run"]["id"]);
    let started = o.ok(
        1,
        "worker-start",
        &["--spec", "tar the roof", "--agent", "claude"],
    );
    let dispatch = text(&started["dispatchId"]);
    let asked = o.ok(
        10,
        "ask",
        &["--to", &format!("run:{open}"), "--question", "Which tar?"],
    );
    let question = text(&asked["messageId"]);
    // Read by the chat, and not answered.
    assert_eq!(o.ok(1, "check", &[])["count"], 1);
    let other = text(&o.ok(2, "run-create", &["--objective", "other"])["run"]["id"]);
    let own = text(&o.ok(3, "run-create", &["--objective", "home's"])["run"]["id"]);

    let store = Store::new(o.root.clone());
    let left = handover::Left {
        session: Some("side-chat"),
        status_file: None,
        title: Some("Roof   work"),
    };
    let moved = handover::hand_over_chat(&store, "1", &home, left, handover::Why::Replaced);
    assert_eq!(moved, Ok(true));
    let coordinator = |id: &str| o.ok(2, "run-show", &["--id", id])["run"].clone();
    assert_eq!(coordinator(&open)["coordinator_handle"], Value::Null);
    assert_eq!(coordinator(&other)["coordinator_handle"], "term_2");
    assert_eq!(
        handover::waiting_homes(&store),
        [home.to_string_lossy().into_owned()]
    );
    let owed = orcxide_core::ChatResults::new(&home).owed();
    assert_eq!(
        owed[0].words,
        format!(
            "Your previous Home Chat (\"Roof work\" (chat:side-chat)) was replaced. Its active orchestration Runs \
             were handed over here.\nActive workers: dispatch:{dispatch} (\"tar the roof\")."
        )
    );

    // The Home Chat takes it beside its own Run, is asked the question again, and is woken for it.
    let status = o.root.join("status-3");
    o.idle(3);
    handover::take(&store, "1", &home.to_string_lossy(), "term_3", &status).expect("taken");
    assert_eq!(coordinator(&open)["coordinator_handle"], "term_3");
    assert_eq!(coordinator(&own)["coordinator_handle"], "term_3");
    assert_eq!(handover::waiting_homes(&store), [""; 0]);
    o.world(3).wake().expect("woken");
    let typed = o.stand.typed.lock().expect("typed")[&3].clone();
    assert!(typed[0].starts_with("You have 1 new"), "{typed:?}");
    let checked = o.ok(3, "check", &[]);
    assert_eq!(checked["messages"][0]["id"], question.as_str());
    o.ok(3, "reply", &["--id", &question, "--body", "the black one"]);
    let answered = o.ok(10, "ask", &["--resume", &question, "--wait"]);
    assert_eq!(answered["answer"], "the black one");
    // What the worker says next reaches the Home Chat too.
    report(&o, 10, &text(&started["taskId"]), &dispatch);
    assert_eq!(o.ok(3, "check", &[])["count"], 1);
}

#[test]
fn a_run_with_nothing_open_is_let_go_of_and_no_home_chat_waits_for_it() {
    let o = Orchestration::new("handover-finished");
    let home = o.root.join("bots/fixer");
    std::fs::create_dir_all(&home).expect("home");
    in_conversation(&o, 1, "side-chat");
    let run = text(&o.ok(1, "run-create", &["--objective", "nothing"])["run"]["id"]);
    // The terminal is of the daemon before: the conversation that was kept tells whose the Run is.
    let store = Store::new(o.root.clone());
    let left = handover::Left {
        session: Some("side-chat"),
        ..handover::Left::default()
    };
    let moved = handover::hand_over_chat(&store, "2", &home, left, handover::Why::Deleted);
    assert_eq!(moved, Ok(false));
    let shown = o.ok(2, "run-show", &["--id", &run]);
    assert_eq!(shown["run"]["coordinator_handle"], Value::Null);
    assert_eq!(handover::waiting_homes(&store), [""; 0]);
    assert_eq!(orcxide_core::ChatResults::new(&home).owed().len(), 0);
}

#[test]
fn mail_for_an_agent_that_does_not_read_is_told_of_later() {
    let o = Orchestration::new("gone");
    o.idle(1);
    // It has used these commands, and so is known.
    o.ok(1, "run-create", &["--objective", "x"]);
    o.stand.refusing.lock().expect("refusing").push(1);
    // The mail is kept, though nothing can be typed now.
    o.ok(2, "send", &["--to", "term_1", "--subject", "hello"]);
    assert!(o.stand.typed.lock().expect("typed").is_empty());
    o.stand.refusing.lock().expect("refusing").clear();
    o.world(2).wake().expect("woken");
    let typed = o.stand.typed.lock().expect("typed").clone();
    assert!(typed[&1][0].contains("1 new orchestration message(s)"));
}

#[test]
fn an_idle_agent_that_never_ran_a_command_is_told_of_its_mail() {
    let o = Orchestration::new("addressed");
    o.ok(1, "send", &["--to", "term_5", "--subject", "hello"]);
    let told = || o.stand.typed.lock().expect("typed").contains_key(&5);
    o.world(1).wake().expect("woken");
    assert!(!told(), "it is not known to be idle");
    let mut states = o.stand.states.lock().expect("states");
    states.insert(5, "done".to_owned());
    drop(states);
    o.world(1).wake().expect("woken");
    assert!(told());
}

#[test]
fn a_message_to_a_finished_worker_is_its_next_task() {
    let o = Orchestration::new("follow-up");
    let started = o.ok(
        1,
        "worker-start",
        &["--spec", "tar the roof", "--agent", "claude"],
    );
    let (task, first) = (text(&started["taskId"]), text(&started["dispatchId"]));
    let to = |dispatch: &str| format!("dispatch:{dispatch}");
    // While it works, a message is mail to it.
    let mail = o.ok(1, "send", &["--to", &to(&first), "--subject", "careful"]);
    assert!(mail.get("followUpOf").is_none(), "{mail}");
    report(&o, 10, &task, &first);

    // Its agent still runs: it takes the task in its terminal.
    let next = o.ok(
        1,
        "send",
        &["--to", &to(&first), "--subject", "now the gutter"],
    );
    assert_eq!(next["delivery"], "follow_up");
    assert_eq!(next["followUpOf"], first.as_str());
    let second = text(&next["dispatchId"]);
    assert_eq!(next["worker"]["terminal"], "term_10", "{next}");
    // The Dispatch before passes mail on to the one that works.
    let passed = o.ok(1, "send", &["--to", &to(&first), "--subject", "and more"]);
    assert_eq!(passed["message"]["to_handle"], to(&second).as_str());
    report(&o, 10, &text(&next["taskId"]), &second);

    // Its terminal is closed and it named no conversation: a fresh agent is told what was done.
    o.stand.closed.lock().expect("closed").push(10);
    let fresh = o.ok(1, "send", &["--to", &to(&first), "--subject", "the drain"]);
    assert_eq!(fresh["delivery"], "started_fresh", "{fresh}");
    assert_eq!(fresh["followUpOf"], second.as_str());
}

#[test]
fn a_worker_and_its_coordinator_go_on_in_new_terminals_after_a_restart() {
    let o = Orchestration::new("restarted");
    let worker = o.ok(1, "worker-start", &["--spec", "a", "--agent", "claude"]);
    let store = o.world(1).store;
    let moved = |from, to, old: &str, new: &str| super::Moved {
        from,
        to,
        status: (old.into(), new.into()),
    };
    super::follow_restart(
        &store,
        "2",
        &[
            moved(10, 3, "/status/10", "/status/3"),
            moved(1, 2, "/status/1", "/status/2"),
        ],
    )
    .expect("followed");
    let state = o.world(1).read().expect("state");
    let dispatch = &state.dispatches[0];
    assert_eq!(dispatch.id, text(&worker["dispatchId"]));
    assert_eq!(
        (dispatch.assignee_handle.as_str(), dispatch.daemon.as_str()),
        ("term_3", "2")
    );
    assert_eq!(
        dispatch.worker.as_ref().and_then(|w| w.status_file.clone()),
        Some("/status/3".to_owned())
    );
    assert_eq!(dispatch.creator.as_deref(), Some("term_2"));
    assert_eq!(state.runs[0].coordinator_handle.as_deref(), Some("term_2"));
}

#[test]
fn what_was_opened_for_a_worker_closes_with_it_and_a_failed_setup_stays() {
    let o = Orchestration::new("bound");
    o.ok(1, "run-create", &["--objective", "parser"]);
    let started = o.ok(1, "worker-start", &["--spec", "parse", "--agent", "claude"]);
    let ctx = text(&started["dispatchId"]);
    let failed = o.root.join("setup-ended");
    std::fs::write(&failed, "1").expect("marker");
    let world = o.world(1);
    workers::bind_made(&world.store, "1", 10, 20).expect("bound");
    workers::bind_made(&world.store, "1", 7, 30).expect("not a worker");
    world
        .change(|state| {
            state.bound.push(state::Bound {
                terminal: 21,
                daemon: "1".to_owned(),
                worker: 10,
                role: state::Role::Setup,
                marker: Some(failed.to_string_lossy().into_owned()),
                ..state::Bound::default()
            });
            Ok(())
        })
        .expect("kept");
    let refused = o
        .run(1, "worker-stop", &["--dispatch", &ctx])
        .expect_err("asked");
    assert!(refused.message.contains("term_20"), "{}", refused.message);
    assert!(!refused.message.contains("term_21"), "{}", refused.message);
    assert!(o.stand.closed.lock().expect("closed").is_empty());
    o.ok(1, "worker-stop", &["--dispatch", &ctx, "--force"]);
    assert_eq!(*o.stand.closed.lock().expect("closed"), [10, 20]);
    let left: Vec<u64> = o
        .world(1)
        .read()
        .expect("state")
        .bound
        .iter()
        .map(|b| b.terminal)
        .collect();
    assert_eq!(left, [21]);
}

#[test]
fn a_bound_terminal_counts_down_with_its_worker_until_it_is_kept() {
    let o = Orchestration::new("bound-strip");
    o.ok(1, "run-create", &["--objective", "parser"]);
    o.ok(1, "worker-start", &["--spec", "parse", "--agent", "claude"]);
    let store = o.world(1).store;
    workers::bind_made(&store, "1", 10, 20).expect("bound");
    let bound = || {
        crate::cli::lifetimes(&store, "1")
            .into_iter()
            .find(|&(terminal, _)| terminal == 20)
            .map(|(_, lifetime)| lifetime)
    };
    let with = crate::cli::Lifetime::Bound {
        worker: 10,
        closes: None,
    };
    assert_eq!(bound(), Some(with));
    crate::cli::keep_worker(&store, "1", 20, true, false).expect("kept");
    assert_eq!(bound(), None);
    assert!(o.world(1).read().expect("state").bound.is_empty());
}

#[test]
fn a_start_waits_for_its_agent_and_goes_on_in_the_background() {
    let o = Orchestration::new("slow");
    *o.stand.slow.lock().expect("slow") = true;
    let words = ["--spec", "x", "--agent", "claude", "--timeout-ms", "5"];
    let started = o.ok(1, "worker-start", &words);
    assert_eq!(
        (started["state"].as_str(), started["stage"].as_str()),
        (Some("starting"), Some("awaiting_agent"))
    );
    let id = started["dispatchId"].as_str().expect("id").to_owned();
    let state_of = || {
        let state = o.world(1).read().expect("state");
        let dispatch = state.dispatch(&id).expect("dispatch");
        dispatch.worker.as_ref().expect("worker").state.clone()
    };
    workers::tend(&o.world(1)).expect("tend");
    assert_eq!(state_of(), "starting");
    o.stand
        .states
        .lock()
        .expect("states")
        .insert(10, "working".to_owned());
    workers::tend(&o.world(1)).expect("tend");
    assert_eq!(state_of(), "ready");
}

#[test]
fn a_dialog_is_told_of_and_a_start_that_is_never_ready_fails() {
    let o = Orchestration::new("blocked");
    *o.stand.slow.lock().expect("slow") = true;
    *o.stand.dialog.lock().expect("dialog") = "\nDo you trust this folder?".to_owned();
    let started = o.ok(1, "worker-start", &["--spec", "x", "--agent", "claude"]);
    assert_eq!(started["blockedReason"], "agent-trust-workspace");
    let id = started["dispatchId"].as_str().expect("id").to_owned();
    let told = |subject: &str| {
        let state = o.world(1).read().expect("state");
        state
            .messages
            .iter()
            .filter(|m| m.subject == subject)
            .count()
    };
    workers::tend(&o.world(1)).expect("tend");
    assert_eq!(told("Worker needs a person before it can start"), 1);
    o.world(1)
        .change(|state| {
            for d in &mut state.dispatches {
                d.worker.as_mut().expect("worker").ready_by = Some(0);
            }
            Ok(())
        })
        .expect("late");
    workers::tend(&o.world(1)).expect("tend");
    assert_eq!(told("Worker never became ready"), 1);
    let state = o.world(1).read().expect("state");
    assert!(!state.dispatch(&id).expect("dispatch").is_active());
    assert!(o.stand.closed.lock().expect("closed").is_empty());
}

#[test]
fn worker_read_takes_the_transcript_and_goes_on_from_its_cursor() {
    let o = Orchestration::new("transcript");
    let id = text(&o.ok(1, "worker-start", &["--spec", "x", "--agent", "claude"])["dispatchId"]);
    let refused = o.run(
        1,
        "worker-read",
        &["--dispatch", &id, "--source", "transcript"],
    );
    assert_eq!(refused.expect_err("none").code, "transcript_required");
    let status =
        std::env::temp_dir().join(format!("orcxide-o-transcript-s-{}", std::process::id()));
    let file = status.with_extension("jsonl");
    let line = |role: &str, text: &str| {
        format!(
            "{{\"type\":\"{role}\",\"message\":{{\"role\":\"{role}\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n"
        )
    };
    std::fs::write(&file, line("user", "do it") + &line("assistant", "done")).expect("file");
    std::fs::write(
        status.with_extension("transcript"),
        file.display().to_string(),
    )
    .expect("told");
    o.world(1)
        .change(|state| {
            for d in &mut state.dispatches {
                let worker = d.worker.as_mut().expect("worker");
                worker.status_file = Some(status.display().to_string());
            }
            Ok(())
        })
        .expect("changed");
    let read = o.ok(1, "worker-read", &["--dispatch", &id]);
    assert_eq!(read["source"], "transcript");
    assert_eq!(read["transcript"]["messages"][1], "[assistant] done");
    let cursor = text(&read["cursor"]);
    let more = o.ok(1, "worker-read", &["--dispatch", &id, "--cursor", &cursor]);
    assert_eq!(more["transcript"]["messages"], serde_json::json!([]));
    let stale = o.run(1, "worker-read", &["--dispatch", &id, "--cursor", "t.9"]);
    assert_eq!(stale.expect_err("stale").code, "source_changed");
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(status.with_extension("transcript"));
}
