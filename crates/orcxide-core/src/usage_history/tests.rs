//! Transcripts that are made up here.

use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use serde_json::json;

use super::{Log, Query, Range, Scope, Source, Tokens, Worktree, pricing};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("orcxide-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }

    fn write(&self, file: &str, lines: &[serde_json::Value]) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        std::fs::write(path, text.join("\n")).expect("write");
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn query(range: Range, scope: Scope, worktree: &Path) -> Query {
    Query {
        range,
        scope,
        worktrees: vec![Worktree {
            path: worktree.to_path_buf(),
            name: "made-up".to_owned(),
        }],
        today: jiff::civil::date(2026, 6, 20),
        zone: TimeZone::UTC,
    }
}

fn claude(at: &str, id: &str, model: &str, cwd: &str, output: u64) -> serde_json::Value {
    json!({"type": "assistant", "sessionId": "one", "timestamp": at, "cwd": cwd, "gitBranch": "main",
        "requestId": "r", "message": {"id": id, "model": model, "usage": {
            "input_tokens": 1000, "output_tokens": output, "cache_read_input_tokens": 3000,
            "cache_creation_input_tokens": 2000,
            "cache_creation": {"ephemeral_1h_input_tokens": 500}}}})
}

#[test]
fn an_answer_of_claude_counts_once_and_by_range_and_scope() {
    let home = Home::new("claude");
    let records = [
        claude(
            "2026-06-20T10:00:00Z",
            "a",
            "claude-sonnet-4-6-20260101",
            "/w/made/up",
            10,
        ),
        claude(
            "2026-06-20T10:30:00Z",
            "a",
            "claude-sonnet-4-6-20260101",
            "/w/made/up",
            100,
        ),
        claude(
            "2026-06-01T09:00:00Z",
            "b",
            "claude-unknown-9",
            "/elsewhere/a/b",
            5,
        ),
    ];
    home.write("projects/x/one.jsonl", &records);
    // A fork copies what was before it.
    home.write("projects/x/two.jsonl", &records[..2]);
    let mut log = Log::default();
    log.scan(Source::Claude, std::slice::from_ref(&home.0));

    let all = log.report(
        Source::Claude,
        &query(Range::All, Scope::All, Path::new("/w/made")),
    );
    assert_eq!(all.summary.turns, 2);
    assert_eq!(all.summary.sessions, 1);
    assert_eq!(all.summary.tokens.output, 105);
    assert!(all.summary.unpriced);
    // 1000 × 3 + 100 × 15 + 3000 × 0.3 + 1500 × 3.75 + 500 × 6, in millionths.
    assert!((all.summary.cost.expect("cost") - 0.014_025).abs() < 1e-9);
    assert_eq!(all.days.len(), 2);
    assert_eq!(all.models[0].label, "claude-sonnet-4-6-20260101");
    let projects: Vec<_> = all.projects.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(projects, ["made-up", "a/b"]);
    assert_eq!(all.sessions[0].project, "");

    let week = log.report(
        Source::Claude,
        &query(Range::Week, Scope::Worktrees, Path::new("/w/made")),
    );
    assert_eq!(week.summary.turns, 1);
    assert!(!week.summary.unpriced);
    assert_eq!(week.sessions[0].project, "made-up");
    assert_eq!(week.sessions[0].branch.as_deref(), Some("main"));
}

fn count(at: &str, total: u64, last: u64) -> serde_json::Value {
    let usage =
        |n: u64| json!({"input_tokens": n, "cached_input_tokens": n / 2, "output_tokens": n / 10});
    json!({"type": "event_msg", "timestamp": at, "payload": {"type": "token_count",
        "info": {"total_token_usage": usage(total), "last_token_usage": usage(last)}}})
}

#[test]
fn codex_counts_what_each_record_adds() {
    let home = Home::new("codex");
    home.write(
        "sessions/2026/06/20/rollout-a.jsonl",
        &[
            json!({"type": "session_meta", "payload": {"id": "s", "cwd": "/w/made"}}),
            json!({"type": "turn_context", "payload": {"turn_id": "t", "model": "gpt-5.4-high"}}),
            count("2026-06-20T10:00:00Z", 1000, 1000),
            // Said again: nothing new.
            count("2026-06-20T10:00:01Z", 1000, 1000),
            count("2026-06-20T10:05:00Z", 3000, 2000),
        ],
    );
    let mut log = Log::default();
    log.scan(Source::Codex, std::slice::from_ref(&home.0));
    let report = log.report(
        Source::Codex,
        &query(Range::Month, Scope::Worktrees, Path::new("/w/made")),
    );
    assert_eq!(report.summary.turns, 2);
    assert_eq!(
        report.summary.tokens,
        Tokens {
            input: 3000,
            output: 300,
            cache_read: 1500,
            total: 3300,
            ..Tokens::default()
        }
    );
    // 1500 × 2.5 + 1500 × 0.25 + 300 × 15, in millionths.
    assert!((report.summary.cost.expect("cost") - 0.008_625).abs() < 1e-9);
    assert_eq!(report.sessions[0].minutes, 5);
}

#[test]
fn model_names_are_brought_to_those_of_the_prices() {
    let tokens = Tokens {
        output: 1_000_000,
        ..Tokens::default()
    };
    let cost = |source, model| pricing::cost(source, Some(model), &tokens, false);
    assert_eq!(
        cost(Source::Claude, "claude-3-5-sonnet-20241022"),
        Some(15.0)
    );
    assert_eq!(cost(Source::Claude, "claude-opus-4.0"), Some(75.0));
    assert_eq!(
        cost(
            Source::Claude,
            "us.anthropic.claude-haiku-4-5-20251001-v1:0"
        ),
        Some(5.0)
    );
    assert_eq!(cost(Source::Claude, "claude-opus-9"), None);
    assert_eq!(cost(Source::Codex, "gpt-5.1-codex-max-xhigh"), Some(10.0));
    assert_eq!(cost(Source::Codex, "gpt-5.4-mini (high)"), Some(4.5));
    assert_eq!(cost(Source::Codex, "gpt-5.2-2025-12-11"), Some(14.0));
    assert_eq!(cost(Source::Codex, "gpt-7"), None);
}

#[test]
fn what_one_session_used_counts_its_subagents_and_starts_at_a_time() {
    let home = Home::new("spent");
    let model = "claude-sonnet-4-6-20260101";
    home.write(
        "p/one.jsonl",
        &[claude("2026-06-20T10:00:00Z", "a", model, "/w", 10)],
    );
    home.write(
        "p/one/subagents/agent-x.jsonl",
        &[claude("2026-06-20T11:00:00Z", "b", model, "/w", 20)],
    );
    let file = home.0.join("p/one.jsonl");
    let (tokens, cost) = super::spent(Source::Claude, &file, 0).expect("read");
    assert_eq!(tokens, 6010 + 6020);
    assert!(cost.expect("priced") > 0.0);
    let since = "2026-06-20T10:30:00Z"
        .parse::<jiff::Timestamp>()
        .expect("time")
        .as_second();
    assert_eq!(
        super::spent(Source::Claude, &file, since).expect("read").0,
        6020
    );
    assert_eq!(super::spent(Source::Claude, &file, since + 3600), None);
    assert_eq!(
        super::spent(Source::Claude, &home.0.join("none.jsonl"), 0),
        None
    );
}

#[test]
fn what_muse_used_counts_for_its_session_with_those_of_its_subagents() {
    let home = Home::new("muse");
    let completed = |at: i64, input: u64| {
        json!({"payload_type": "runtime.session", "recorded_at": at, "payload": {"event": {
            "kind": "model_completed", "usage": {"input_tokens": input, "output_tokens": 10,
                "cached_tokens": 999_999, "reasoning_tokens": 3}}}})
    };
    let at = 1_781_949_600_000_000;
    let context = json!({"payload_type": "runtime.session.metadata",
        "payload": {"record": {"workspace_root": "/w/made/up", "model_id": "muse-1"}}});
    home.write(
        "2026/06/20/s-1/session.jsonl",
        &[context.clone(), completed(at, 100)],
    );
    // Framed, and a copy of what the parent has.
    let framed = json!({"children": [{"record_json": completed(at, 100).to_string()},
        {"record_json": completed(at + 1, 40).to_string()}]});
    home.write(
        "2026/06/20/s-1/subagent/c-1/session.jsonl",
        &[context, framed],
    );
    let mut log = Log::default();
    log.scan(Source::Muse, std::slice::from_ref(&home.0));
    let report = log.report(
        Source::Muse,
        &query(Range::All, Scope::All, Path::new("/w/made/up")),
    );
    assert_eq!(report.summary.sessions, 1);
    assert_eq!(report.summary.turns, 2);
    // What the cache held is at most the input.
    assert_eq!(report.summary.tokens.cache_read, 140);
    assert_eq!(report.summary.tokens.total, 160);
    assert_eq!(report.summary.cost, None);
    assert_eq!(report.summary.top_model.as_deref(), Some("muse-1"));
}

#[test]
fn what_opencode_used_is_split_over_its_messages_and_keeps_its_cost() {
    let home = Home::new("opencode");
    std::fs::create_dir_all(&home.0).expect("directory");
    let file = home.0.join("opencode.db");
    let db = rusqlite::Connection::open(&file).expect("database");
    db.execute_batch(
        "CREATE TABLE session (id TEXT, directory TEXT, title TEXT, model TEXT, project_id TEXT,
             time_created INTEGER, time_updated INTEGER, cost REAL, tokens_input INTEGER, tokens_output INTEGER,
             tokens_reasoning INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         INSERT INTO session VALUES ('s', '/w/made/up', 't', NULL, NULL, 1781949600000, 1781949600000,
             0.5, 100, 20, 0, 30, 10);
         INSERT INTO message VALUES ('m', 's', 1781949700000,
             '{\"role\":\"assistant\",\"modelID\":\"big\",\"providerID\":\"acme\",\"cost\":0.3,
               \"tokens\":{\"input\":60,\"output\":15,\"reasoning\":0,\"cache\":{\"read\":30,\"write\":10}}}');",
    )
    .expect("made");
    drop(db);
    let mut log = Log::default();
    log.scan(Source::OpenCode, std::slice::from_ref(&home.0));
    let report = log.report(
        Source::OpenCode,
        &query(Range::All, Scope::All, Path::new("/w/made/up")),
    );
    // The message, and what of the session no message holds.
    assert_eq!(report.summary.turns, 2);
    assert_eq!(report.summary.sessions, 1);
    assert_eq!(report.summary.tokens.input, 140);
    assert_eq!(report.summary.tokens.output, 20);
    assert_eq!(report.summary.tokens.cache_read, 40);
    assert!((report.summary.cost.expect("recorded") - 0.5).abs() < 1e-9);
    assert!(report.models.iter().any(|row| row.label == "acme/big"));
}

#[test]
fn a_fast_turn_and_what_is_written_to_the_cache_cost_more() {
    let tokens = Tokens {
        input: 1_000_000,
        cache_read: 0,
        cache_write: 1_000_000,
        output: 0,
        ..Tokens::default()
    };
    let cost =
        |model, fast| pricing::cost(Source::Codex, Some(model), &tokens, fast).expect("priced");
    let near = |found: f64, wanted: f64| assert!((found - wanted).abs() < 1e-9, "{found}");
    // Older models: writes cost nothing extra, and a long prompt has no fast price.
    near(cost("gpt-5.4", false), 5.0);
    near(cost("gpt-5.4", true), 5.0);
    // From GPT-5.6 on: writes a quarter more, and the fast tier twice.
    near(cost("gpt-6-sol", false), 5.0);
    near(cost("gpt-6-sol", true), 10.0);
}

#[test]
fn a_compressed_rollout_is_read_unless_its_plain_twin_is_there() {
    let home = Home::new("zst");
    let records = [
        json!({"type": "session_meta", "payload": {"id": "packed", "cwd": "/w"}}),
        json!({"type": "turn_context", "payload": {"model": "gpt-6-sol", "turn_id": "t"}}),
        json!({"type": "event_msg", "payload": {"type": "thread_settings_applied",
            "thread_settings": {"service_tier": "priority"}}}),
        json!({"type": "event_msg", "timestamp": "2026-06-20T10:00:00Z", "payload": {"type": "token_count",
            "info": {"total_token_usage": {"input_tokens": 100, "cache_write_input_tokens": 40,
                "output_tokens": 5}}}}),
    ];
    home.write("sessions/a.jsonl", &records);
    let pack = || {
        let done = std::process::Command::new("zstd")
            .args(["--quiet", "--force"])
            .arg(home.0.join("sessions/a.jsonl"))
            .status()
            .expect("zstd");
        assert!(done.success());
    };
    pack();
    let mut log = Log::default();
    let homes = [home.0.clone()];
    log.scan(Source::Codex, &homes);
    let events = log.events(Source::Codex);
    // Both are there, and the plain one is read.
    assert_eq!(events.len(), 1);
    std::fs::remove_file(home.0.join("sessions/a.jsonl")).expect("remove");
    log.scan(Source::Codex, &homes);
    let events = log.events(Source::Codex);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].session, "packed");
    assert_eq!((events[0].tokens.cache_write, events[0].fast), (40, true));
}
