// How full the context is and what a usage limit says follow Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/shared/agent-session/conversation-context/agent-session-context-usage.ts
//   src/shared/native-chat/native-chat-context-usage.ts
//   src/main/claude/structured/journal/claude-limit-line.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How much of the context of the agent is used, and the usage limit its last turn ran into.

use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ZonedDateTime};
use serde_json::Value;

use super::Reading;

/// The window Claude Code is taken to have when the model does not say.
const CLAUDE_WINDOW: u64 = 200_000;
const CLAUDE_LONG_WINDOW: u64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    /// Everything the model read on its last request.
    pub used: u64,
    pub window: u64,
    /// The window is not told by the agent.
    pub assumed: bool,
}

impl Context {
    #[must_use]
    pub const fn percentage(self) -> u64 {
        (self.used * 100 + self.window / 2) / self.window
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageLimit {
    /// When there is usage again, in seconds since 1970.
    pub resets: Option<i64>,
}

/// The prompt cache of the main thread of a Claude, as its last request left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptCache {
    /// When the request was made, in seconds since 1970: the cache lives from then.
    pub at: i64,
    /// It is kept for an hour; else for five minutes.
    pub hour: bool,
    /// Everything the model read on that request.
    pub tokens: u64,
}

fn count(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or_default()
}

impl Reading {
    /// Note the tokens and the limits a record of Claude Code tells.
    pub(super) fn claude_meters(&mut self, line: &Value) {
        let flag = |name| line.get(name).and_then(Value::as_bool) == Some(true);
        if flag("isSidechain") {
            return;
        }
        if line.get("subtype").and_then(Value::as_str) == Some("compact_boundary") {
            self.context = None;
            // The cache held what was compacted away.
            self.cache = None;
        }
        if line.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        if flag("isApiErrorMessage") {
            let text = super::said(line.pointer("/message/content").unwrap_or(&Value::Null));
            if let Some(limit) = limit_line(&text, self.at) {
                self.spent = Some(limit);
            }
            return;
        }
        // An answer: there was usage for it.
        self.spent = None;
        let model = line.pointer("/message/model").and_then(Value::as_str);
        // Claude Code writes its own notes under a model in angle brackets.
        if let Some(model) = model.filter(|model| !model.starts_with('<')) {
            self.model = Some(model.to_owned());
        }
        let Some(usage) = line.pointer("/message/usage") else {
            return;
        };
        let used = count(usage, "input_tokens")
            + count(usage, "cache_creation_input_tokens")
            + count(usage, "cache_read_input_tokens");
        if used == 0 {
            return;
        }
        let long = model.is_some_and(|model| model.ends_with("[1m]"));
        let written = |kept: &str| {
            usage
                .get("cache_creation")
                .map_or(0, |written| count(written, kept))
        };
        // Any five-minute write bounds the whole prompt; a pure read renews the lifetime it read.
        let hour = if written("ephemeral_5m_input_tokens") > 0 {
            Some(false)
        } else if written("ephemeral_1h_input_tokens") > 0 {
            Some(true)
        } else if count(usage, "cache_read_input_tokens") > 0 {
            self.cache.map(|cache| cache.hour)
        } else {
            None
        };
        self.cache = hour.zip(self.at).map(|(hour, at)| PromptCache {
            at,
            hour,
            tokens: used,
        });
        self.context = Some(Context {
            used,
            // More than the shorter window holds is a session with the longer one.
            window: if long || used > CLAUDE_WINDOW {
                CLAUDE_LONG_WINDOW
            } else {
                CLAUDE_WINDOW
            },
            assumed: !long,
        });
    }

    /// Note what an event of Codex tells of tokens and limits.
    pub(super) fn codex_meters(&mut self, payload: &Value) {
        match payload.get("type").and_then(Value::as_str) {
            Some("context_compacted") => self.context = None,
            Some("token_count") => {}
            _ => return,
        }
        if let Some(info) = payload.get("info") {
            let used = info
                .get("last_token_usage")
                .map_or(0, |usage| count(usage, "input_tokens"));
            let window = count(info, "model_context_window");
            if used > 0 && window > 0 {
                self.context = Some(Context {
                    used,
                    window,
                    assumed: false,
                });
            }
        }
        if let Some(rates) = payload.get("rate_limits") {
            // The limit that holds the longest.
            let spent = ["primary", "secondary"]
                .iter()
                .filter_map(|window| rates.get(window))
                .filter(|window| {
                    let used = window.get("used_percent").and_then(Value::as_f64);
                    used.is_some_and(|used| used >= 100.0)
                })
                .map(|window| window.get("resets_at").and_then(Value::as_i64))
                .max();
            self.spent = spent.map(|resets| UsageLimit { resets });
        }
    }
}

/// The limit a line of Claude Code tells, with when it was written.
fn limit_line(text: &str, at: Option<i64>) -> Option<UsageLimit> {
    let mut line = text.trim();
    // Its own prefix of a refused request.
    if let Some(rest) = line.strip_prefix("API Error: Request rejected (429) · ") {
        line = rest.trim();
    }
    if let Some(reset) = line.strip_prefix("Claude AI usage limit reached|") {
        return Some(UsageLimit {
            resets: reset.trim().parse().ok(),
        });
    }
    let hit = line
        .strip_prefix("You've hit your ")
        .or_else(|| line.strip_prefix("You’ve hit your "))?;
    let (meter, _) = hit.split_once("limit")?;
    let meters = [
        "",
        "session",
        "5-hour",
        "weekly",
        "fable",
        "opus",
        "sonnet",
        "usage",
        "spend",
        "monthly spend",
    ];
    if !meters.contains(&meter.trim().to_lowercase().as_str()) {
        return None;
    }
    let now = at.and_then(|at| Timestamp::from_second(at).ok());
    Some(UsageLimit {
        resets: now.and_then(|now| reset_after(line, now)),
    })
}

/// The month of its short name.
fn month(name: &str) -> Option<i8> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let at = months.iter().position(|&month| month == name)?;
    i8::try_from(at + 1).ok()
}

/// `3pm`, `3:30pm`.
fn clock(word: &str) -> Option<Time> {
    let (number, pm) = word
        .strip_suffix("am")
        .map(|number| (number, false))
        .or_else(|| word.strip_suffix("pm").map(|number| (number, true)))?;
    let (hour, minute) = number.split_once(':').unwrap_or((number, "0"));
    let hour: i8 = hour.parse().ok().filter(|hour| (1..=12).contains(hour))?;
    let hour = hour % 12 + if pm { 12 } else { 0 };
    Time::new(hour, minute.parse().ok()?, 0, 0).ok()
}

/// The next time after `now` that "resets [Nov 20[, 2027][,| at]] 3pm [(Zone)]" names.
fn reset_after(line: &str, now: Timestamp) -> Option<i64> {
    let (_, said) = line.split_once("resets ")?;
    let (said, zone) = match said.split_once('(') {
        Some((said, rest)) => (said, TimeZone::get(rest.split_once(')')?.0).ok()?),
        None => (said, TimeZone::system()),
    };
    let said = said.split('·').next()?.replace(',', " ");
    let words: Vec<&str> = said.split_whitespace().filter(|w| *w != "at").collect();
    let now: ZonedDateTime = now.to_zoned_datetime(zone.clone());
    let at = |date: jiff::civil::Date, time: Time| {
        let at = date
            .to_datetime(time)
            .to_zoned_datetime(zone.clone())
            .ok()?;
        Some(at.timestamp().as_second())
    };
    let time = clock(words.last()?.trim_end_matches('.'))?;
    match words.as_slice() {
        [_] => {
            let today = at(now.date(), time)?;
            if today > now.timestamp().as_second() {
                Some(today)
            } else {
                at(now.date().checked_add(Span::new().days(1)).ok()?, time)
            }
        }
        [name, day, rest @ ..] => {
            let year = match rest {
                [year, _] => year.parse().ok()?,
                _ => now.year(),
            };
            let date = jiff::civil::Date::new(year, month(name)?, day.parse().ok()?).ok()?;
            at(date, time).filter(|&at| at > now.timestamp().as_second())
        }
        [] => None,
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::super::chat_window;
    use super::super::testing::Place;
    use super::{UsageLimit, limit_line};

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().expect("time").as_second()
    }

    #[test]
    fn a_limit_line_names_its_next_reset() {
        let now = Some(at("2026-03-02T09:00:00Z"));
        let reset = |text: &str| limit_line(text, now).and_then(|limit| limit.resets);
        assert_eq!(
            reset("You've hit your session limit · resets 3pm (UTC)"),
            Some(at("2026-03-02T15:00:00Z"))
        );
        assert_eq!(
            reset("You've hit your limit · resets 8:30am (Asia/Tokyo)"),
            Some(at("2026-03-02T23:30:00Z"))
        );
        assert_eq!(
            reset("You've hit your weekly limit · resets Mar 9 at 1am (UTC)"),
            Some(at("2026-03-09T01:00:00Z"))
        );
        assert_eq!(
            reset("Claude AI usage limit reached|1800000000"),
            Some(1_800_000_000)
        );
        assert_eq!(
            limit_line("You've hit your session limit", now),
            Some(UsageLimit { resets: None })
        );
        assert_eq!(limit_line("You've hit your head on the limit", now), None);
    }

    #[test]
    fn the_context_and_the_limit_are_those_of_the_last_turn() {
        let place = Place::new("meters-claude");
        let answer = r#"{"type":"assistant","message":{"model":"m","content":"ok","usage":{"input_tokens":10,"cache_read_input_tokens":99990,"output_tokens":5}}}"#;
        let limited = r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-03-02T09:00:00Z","message":{"content":[{"type":"text","text":"You've hit your session limit · resets 3pm (UTC)"}]}}"#;
        place.write("t.jsonl", &format!("{answer}\n{limited}\n"));
        let shown = chat_window("claude", &place.path("t.jsonl"), 10);
        let context = shown.context.expect("context");
        assert_eq!((context.percentage(), context.assumed), (50, true));
        assert!(shown.limit.is_some());
        place.write("t.jsonl", &format!("{limited}\n{answer}\n"));
        assert_eq!(
            chat_window("claude", &place.path("t.jsonl"), 10).limit,
            None
        );
    }

    #[test]
    fn codex_tells_its_window_and_its_limits() {
        let place = Place::new("meters-codex");
        place.write(
            "t.jsonl",
            concat!(
                r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":27200},"model_context_window":272000},"rate_limits":{"primary":{"used_percent":100.0,"resets_at":1800000000},"secondary":{"used_percent":20.0}}}}"#,
                "\n",
            ),
        );
        let shown = chat_window("codex", &place.path("t.jsonl"), 10);
        assert_eq!(shown.context.map(super::Context::percentage), Some(10));
        assert_eq!(
            shown.limit,
            Some(UsageLimit {
                resets: Some(1_800_000_000)
            })
        );
    }
}
