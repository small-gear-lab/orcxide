// How long a turn works or worked, and what it does while it works, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/native-chat/transcript/turns/native-chat-turn-status.ts
//   src/shared/native-chat/transcript/turns/native-chat-duration.ts
//   src/shared/native-chat/transcript/turns/native-chat-retry-status.ts
//   src/renderer/src/components/native-chat/conversation/turns/NativeChatWorkingStatus.tsx
//   src/renderer/src/components/native-chat/messages/reasoning/NativeChatTurnActivityLine.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The line under a message that says how long its turn took, and the line at the end of the chat that says what the
//! agent does.

use std::time::{SystemTime, UNIX_EPOCH};

use orcxide_core::{Aside, Message};

use crate::i18n::{tr, trf};
use crate::structured::{Activity, Retry, Trouble};

/// A time in seconds, without an ever-growing count of them.
pub(in crate::workbench) fn duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (minutes, rest) = (seconds / 60, (seconds % 60).to_string());
    if seconds < 60 {
        trf("{}s", &[&rest])
    } else if minutes < 60 {
        trf("{}m {}s", &[&minutes.to_string(), &rest])
    } else {
        let (hours, minutes) = ((minutes / 60).to_string(), (minutes % 60).to_string());
        trf("{}h {}m {}s", &[&hours, &minutes, &rest])
    }
}

/// Now, in seconds since 1970.
pub(in crate::workbench) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

/// What the line under the message at `at` says of its turn; nothing where the times are not known.
pub(super) fn turn_line(
    messages: &[Message],
    at: usize,
    working: bool,
    now: i64,
) -> Option<String> {
    let asked = messages.get(at).filter(|message| message.from_user)?.at?;
    let rest = messages.get(at + 1..)?;
    let next = rest.iter().position(|message| message.from_user);
    let turn = &rest[..next.unwrap_or(rest.len())];
    if working && next.is_none() {
        return Some(trf("Working for {}", &[&duration(now - asked)]));
    }
    let ended = turn.iter().filter_map(|message| message.at).max()?;
    let took = duration(ended - asked);
    let stopped = turn.iter().any(|m| m.aside == Some(Aside::Interrupted));
    // One that was got over and answered did not fail.
    let failed = turn
        .iter()
        .rfind(|message| !message.tool)
        .is_some_and(|message| message.aside == Some(Aside::Error));
    let words = if stopped {
        "Interrupted after {}"
    } else if failed {
        "Failed after {}"
    } else {
        "Worked for {}"
    };
    Some(trf(words, &[&took]))
}

/// What the line at the end of a chat whose agent works says.
pub(super) fn activity_line(
    messages: &[Message],
    activity: Option<&Activity>,
    agent: &str,
    stopping: bool,
    now_ms: u64,
) -> String {
    if stopping {
        return tr("Stopping…").to_owned();
    }
    match activity {
        Some(Activity::Retrying(retry)) => retry_line(retry, now_ms),
        Some(Activity::Compacting) => tr("Compacting context…").to_owned(),
        // Nothing has come of the prompt yet.
        None if messages.last().is_some_and(|message| message.from_user) => {
            trf("Waiting for {}…", &[agent])
        }
        None => quiet_line(messages.last(), now_ms),
    }
}

/// What is said while nothing but the agent goes on: how long it has thought since the last step ended.
fn quiet_line(last: Option<&Message>, now_ms: u64) -> String {
    let running = last
        .and_then(|message| message.call.as_ref())
        .is_some_and(|call| call.output.is_none());
    let now = i64::try_from(now_ms / 1000).unwrap_or(i64::MAX);
    match last.and_then(|message| message.at) {
        Some(at) if !running && now > at => trf("Thinking for {}", &[&duration(now - at)]),
        _ => tr("Thinking").to_owned(),
    }
}

/// Why a request is retried, when it is, and which try it is.
fn retry_line(retry: &Retry, now_ms: u64) -> String {
    let mut line = tr(match retry.kind {
        Trouble::RateLimited => "Rate limited",
        Trouble::ServerBusy => "Server busy",
        Trouble::Connection => "Connection problem",
        Trouble::Temporary => "Temporary error",
    })
    .to_owned();
    let left = retry
        .at_ms
        .map_or(0, |at| at.saturating_sub(now_ms).div_ceil(1000));
    let retrying = if left > 0 {
        let left = duration(i64::try_from(left).unwrap_or(i64::MAX));
        trf("retrying in {}", &[&left])
    } else {
        tr("retrying").to_owned()
    };
    line = format!("{line} · {retrying}");
    if let Some((attempt, most)) = retry.attempt.zip(retry.most)
        && attempt > 0
        && most >= attempt
    {
        line = format!("{line} ({attempt}/{most})");
    }
    if let Some(status) = retry.status.filter(|_| retry.kind == Trouble::Temporary) {
        line = format!("{line} (HTTP {status})");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(from_user: bool, at: i64, aside: Option<Aside>) -> Message {
        Message {
            from_user,
            text: "x".to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: Some(at),
            aside,
            record: None,
        }
    }

    #[test]
    fn a_turn_says_how_long_it_took_and_how_it_ended() {
        let messages = [
            said(true, 100, None),
            said(false, 165, None),
            said(true, 200, None),
            said(false, 203, Some(Aside::Interrupted)),
            said(true, 300, None),
            said(false, 4000, Some(Aside::Error)),
            said(true, 5000, None),
        ];
        let line = |at, working| turn_line(&messages, at, working, 5009);
        assert_eq!(line(0, true).as_deref(), Some("Worked for 1m 5s"));
        assert_eq!(line(2, false).as_deref(), Some("Interrupted after 3s"));
        assert_eq!(line(4, false).as_deref(), Some("Failed after 1h 1m 40s"));
        assert_eq!(line(6, true).as_deref(), Some("Working for 9s"));
        // Nothing came of the last one.
        assert_eq!(line(6, false), None);
        assert_eq!(line(1, false), None);
    }

    #[test]
    fn the_line_of_the_agent_says_what_it_does_now() {
        let asked = [said(true, 100, None)];
        let answered = [said(true, 100, None), said(false, 101, None)];
        let line = |messages, stopping| activity_line(messages, None, "Claude", stopping, 0);
        assert_eq!(line(&asked, false), "Waiting for Claude…");
        assert_eq!(line(&answered, false), "Thinking");
        assert_eq!(line(&asked, true), "Stopping…");
    }

    #[test]
    fn a_quiet_agent_has_thought_since_the_last_step() {
        let messages = [said(false, 100, None)];
        let line = |messages: &[Message]| activity_line(messages, None, "Claude", false, 165_000);
        assert_eq!(line(&messages), "Thinking for 1m 5s");
        assert_eq!(line(&[]), "Thinking");
    }

    #[test]
    fn a_retry_counts_down() {
        let retry = Retry {
            kind: Trouble::Temporary,
            attempt: Some(2),
            most: Some(10),
            at_ms: Some(9_500),
            status: Some(500),
        };
        assert_eq!(
            retry_line(&retry, 5_000),
            "Temporary error · retrying in 5s (2/10) (HTTP 500)"
        );
        assert_eq!(
            retry_line(&retry, 10_000),
            "Temporary error · retrying (2/10) (HTTP 500)"
        );
    }
}
