//! The commands against a store in a temporary directory, with stand-ins for the terminals.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::world::{Environment, Terminals, World};
use super::*;
use crate::cli::orca::test_call;

/// Terminals that keep what is typed into them.
#[derive(Clone, Default)]
pub struct Stand {
    pub typed: Arc<Mutex<BTreeMap<u64, Vec<String>>>>,
    pub states: Arc<Mutex<BTreeMap<u64, String>>>,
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

    fn enter(&self, id: u64, text: &str) -> Result<(), String> {
        if id == 99 {
            return Err("there is no terminal 99".to_owned());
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
            },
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
    let timed = o.run(2, "ask", &["--resume", &id, "--timeout-ms", "1"]);
    assert_eq!(timed.expect_err("unanswered").code, "ask_timeout");
    let seen = o.ok(1, "check", &["--wait", "--types", "question"]);
    assert_eq!(seen["messages"][0]["payload"]["options"][1], "right");
    o.idle(2);
    o.ok(1, "reply", &["--id", &id, "--body", "left"]);
    assert!(o.stand.typed.lock().expect("typed").contains_key(&2));
    assert_eq!(o.ok(2, "ask", &["--resume", &id])["answer"], "left");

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
