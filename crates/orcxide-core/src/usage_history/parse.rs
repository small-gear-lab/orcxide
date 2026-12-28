//! The records of the transcripts.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028):
//! `src/main/claude-usage/{transcript-record-parser,claude-usage-dedupe-key}.ts` and
//! `src/main/codex-usage/{codex-usage-record-parser,codex-usage-token-delta}.ts` and
//! `src/main/muse-usage/muse-usage-record-parser.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::Value;

use super::{Event, Tokens};

fn text(value: &Value) -> Option<String> {
    let found = value.as_str()?.trim();
    (!found.is_empty()).then(|| found.to_owned())
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

fn seconds(value: &Value) -> Option<i64> {
    let stamp: jiff::Timestamp = value.as_str()?.parse().ok()?;
    Some(stamp.as_second())
}

pub(super) fn claude(transcript: &str, file_session: &str) -> Vec<Event> {
    transcript
        .lines()
        .filter(|line| line.contains("assistant"))
        .filter_map(|line| {
            let record: Value = serde_json::from_str(line).ok()?;
            if record["type"] != "assistant" {
                return None;
            }
            let usage = &record["message"]["usage"];
            let cache_write = number(&usage["cache_creation_input_tokens"]);
            let mut tokens = Tokens {
                input: number(&usage["input_tokens"]),
                output: number(&usage["output_tokens"]),
                cache_read: number(&usage["cache_read_input_tokens"]),
                cache_write,
                cache_write_1h: number(&usage["cache_creation"]["ephemeral_1h_input_tokens"])
                    .min(cache_write),
                reasoning: 0,
                total: 0,
            };
            tokens.total = tokens.input + tokens.output + tokens.cache_read + tokens.cache_write;
            if tokens.total == 0 {
                return None;
            }
            let message = text(&record["message"]["id"]);
            let key = match (message, text(&record["requestId"])) {
                (Some(message), Some(request)) => Some(format!("{message}:{request}")),
                (Some(message), None) => Some(format!("msg:{message}")),
                (None, _) => text(&record["uuid"]).map(|id| format!("uuid:{id}")),
            };
            Some(Event {
                session: text(&record["sessionId"]).unwrap_or_else(|| file_session.to_owned()),
                at: seconds(&record["timestamp"])?,
                model: text(&record["message"]["model"]),
                cwd: text(&record["cwd"]),
                branch: text(&record["gitBranch"]),
                tokens,
                key,
                fast: false,
                cost: None,
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Usage {
    input: u64,
    cached: u64,
    /// What the cache was given to hold, which is part of the input.
    written: u64,
    output: u64,
    reasoning: u64,
    total: u64,
}

impl Usage {
    fn of(value: &Value) -> Option<Self> {
        value.as_object()?;
        let input = number(&value["input_tokens"]);
        let output = number(&value["output_tokens"]);
        let total = number(&value["total_tokens"]);
        let cached = value.get("cached_input_tokens");
        Some(Self {
            input,
            cached: number(cached.unwrap_or_else(|| &value["cache_read_input_tokens"])),
            written: number(&value["cache_write_input_tokens"]),
            output,
            reasoning: number(&value["reasoning_output_tokens"]),
            total: if total > 0 { total } else { input + output },
        })
    }

    const fn since(self, before: Self) -> Self {
        Self {
            input: self.input.saturating_sub(before.input),
            cached: self.cached.saturating_sub(before.cached),
            written: self.written.saturating_sub(before.written),
            output: self.output.saturating_sub(before.output),
            reasoning: self.reasoning.saturating_sub(before.reasoning),
            total: self.total.saturating_sub(before.total),
        }
    }

    const fn plus(self, more: Self) -> Self {
        Self {
            input: self.input + more.input,
            cached: self.cached + more.cached,
            written: self.written + more.written,
            output: self.output + more.output,
            reasoning: self.reasoning + more.reasoning,
            total: self.total + more.total,
        }
    }

    const fn grew_from(self, before: Self) -> bool {
        self.input >= before.input
            && self.cached >= before.cached
            && self.output >= before.output
            && self.reasoning >= before.reasoning
    }

    const fn size(self) -> u64 {
        self.input + self.cached + self.output + self.reasoning
    }

    fn written(self) -> String {
        let Self {
            input,
            cached,
            output,
            reasoning,
            written: _,
            total,
        } = self;
        format!("{input},{cached},{output},{reasoning},{total}")
    }
}

/// What a `token_count` record adds, and the totals after it. `None` for a repeated or stale record.
fn delta(
    total: Option<Usage>,
    last: Option<Usage>,
    before: Option<Usage>,
) -> (Option<Usage>, Option<Usage>) {
    match (total, last, before) {
        (Some(total), Some(last), Some(before)) => {
            let same = total.since(before).size() == 0 && before.since(total).size() == 0;
            // A copy of an earlier count that arrives late: nearly as much as what was counted.
            let stale = !total.grew_from(before)
                && total.size() > 0
                && last.size() > 0
                && (total.size() * 100 >= before.size() * 98
                    || total.size() + last.size() * 2 >= before.size());
            if same || stale {
                (None, Some(before))
            } else {
                (Some(last), Some(total))
            }
        }
        (Some(total), Some(last), None) => (Some(last), Some(total)),
        (Some(total), None, Some(before)) => {
            let grown = total.grew_from(before) && total.size() > before.size();
            (grown.then(|| total.since(before)), Some(total))
        }
        (Some(total), None, None) => (Some(total), Some(total)),
        (None, Some(last), before) => (Some(last), before.map(|b| b.plus(last))),
        (None, None, before) => (None, before),
    }
}

fn model_of(payload: &Value) -> Option<String> {
    let info = &payload["info"];
    [
        &payload["model"],
        &payload["model_name"],
        &info["model"],
        &info["model_name"],
        &info["metadata"]["model"],
        &payload["metadata"]["model"],
    ]
    .into_iter()
    .find_map(text)
}

pub(super) fn codex(transcript: &str, file_session: &str) -> Vec<Event> {
    let mut session = file_session.to_owned();
    let (mut cwd, mut model, mut turn) = (None, None, None);
    let mut fast = false;
    let mut before = None;
    let mut events = Vec::new();
    for line in transcript.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = &record["payload"];
        match record["type"].as_str() {
            Some("session_meta") => {
                session = text(&payload["id"]).unwrap_or(session);
                cwd = cwd.or_else(|| text(&payload["cwd"]));
                continue;
            }
            Some("turn_context") => {
                turn = text(&payload["turn_id"]);
                cwd = text(&payload["cwd"]).or(cwd);
                model = model_of(payload).or(model);
                continue;
            }
            // A fork writes its own settings after the history it copied, so the latest ones hold.
            Some("event_msg") if payload["type"] == "thread_settings_applied" => {
                let tier = payload["thread_settings"]["service_tier"].as_str();
                fast = matches!(tier, Some("priority" | "fast"));
                continue;
            }
            Some("event_msg") if payload["type"] == "token_count" => {}
            _ => continue,
        }
        let total = Usage::of(&payload["info"]["total_token_usage"]);
        let last = Usage::of(&payload["info"]["last_token_usage"]);
        let (added, after) = delta(total, last, before);
        before = after;
        let (Some(added), Some(at)) = (added, seconds(&record["timestamp"])) else {
            continue;
        };
        if added.size() == 0 && added.total == 0 {
            continue;
        }
        let stamp = record["timestamp"].as_str().unwrap_or_default();
        let identity = turn.as_deref().filter(|_| total.is_some()).unwrap_or(stamp);
        let tuple = |usage: Option<Usage>| usage.map_or_else(String::new, Usage::written);
        events.push(Event {
            session: session.clone(),
            at,
            model: model_of(payload).or_else(|| model.clone()),
            cwd: cwd.clone(),
            branch: None,
            tokens: Tokens {
                input: added.input,
                output: added.output,
                cache_read: added.cached.min(added.input),
                // Part of the input that the cache did not hold.
                cache_write: added
                    .written
                    .min(added.input - added.cached.min(added.input)),
                cache_write_1h: 0,
                reasoning: added.reasoning,
                total: added.total,
            },
            key: Some(format!("{identity}|{}|{}", tuple(total), tuple(last))),
            fast,
            cost: None,
        });
    }
    events
}

/// A log of Muse. Its records can be batched into frames that hold them as texts.
pub(super) fn muse(log: &str, session: &str) -> Vec<Event> {
    const MARKERS: [&str; 5] = [
        "model_completed",
        "runtime.session.metadata",
        "runtime.session.route_facts",
        "run.model.configured",
        "runtime.model_reconfigure.completed",
    ];
    let (mut cwd, mut current) = (None, None);
    let mut events = Vec::new();
    let lines = log
        .lines()
        .filter(|line| MARKERS.iter().any(|marker| line.contains(marker)))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    for line in lines {
        let records = line["children"].as_array().map_or_else(
            || vec![line.clone()],
            |children| {
                let framed = children.iter();
                framed
                    .filter_map(|child| serde_json::from_str(child["record_json"].as_str()?).ok())
                    .collect()
            },
        );
        for entry in records {
            let kind = entry["payload_type"].as_str().unwrap_or_default();
            let inner = &entry["payload"]["record"];
            match kind {
                "runtime.session.metadata" => {
                    cwd = text(&inner["workspace_root"]).or(cwd);
                    current = current.or_else(|| text(&inner["model_id"]));
                }
                "runtime.session.route_facts" => cwd = cwd.or_else(|| text(&inner["cwd"])),
                "run.model.configured" => current = text(&inner["model_id"]).or(current),
                "runtime.model_reconfigure.completed" => {
                    current = text(&inner["effective"]["model_id"]).or(current);
                }
                _ => {}
            }
            let event = &entry["payload"]["event"];
            if kind != "runtime.session" || event["kind"] != "model_completed" {
                continue;
            }
            // Microseconds since 1970.
            let Some(recorded) = entry["recorded_at"].as_i64().filter(|&at| at > 0) else {
                continue;
            };
            let usage = &event["usage"];
            let input = number(&usage["input_tokens"]);
            let output = number(&usage["output_tokens"]);
            let cached = match number(&usage["cached_tokens"]) {
                0 => number(&usage["cache_read_tokens"]),
                cached => cached,
            }
            .min(input);
            let reasoning = number(&usage["reasoning_tokens"]).min(output);
            if input + output == 0 {
                continue;
            }
            events.push(Event {
                session: session.to_owned(),
                at: recorded / 1_000_000,
                model: text(&event["model"]).or_else(|| current.clone()),
                cwd: cwd.clone(),
                branch: None,
                tokens: Tokens {
                    input,
                    output,
                    cache_read: cached,
                    reasoning,
                    total: input + output,
                    ..Tokens::default()
                },
                // By what it says, as a fork copies records under new ids.
                key: Some(format!("{recorded}:{input}:{cached}:{output}:{reasoning}")),
                fast: false,
                cost: None,
            });
        }
    }
    events
}
