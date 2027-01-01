// What is kept of a webhook's calls follows Orca (https://github.com/stablyai/orca), commit 2d3012bf3:
//   cloud/packages/connector-contract/src/webhook-routes.ts
//   cloud/packages/connector-contract/src/webhook-names.ts
//   cloud/packages/connector-contract/src/webhook-envelope.ts
//   src/main/webhooks/webhook-call-inspection.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The recent calls of the webhooks. Of those that were let in and not ignored, a copy of what was sent is kept,
//! without the key and the headers that prove who sends.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Store;
use crate::webhook::Call;

const FILE: &str = "webhook-calls.json";
/// The copies of what was sent, apart from the lines that are read often.
const SENT: &str = "webhook-payloads.json";
/// The most that is kept of one body, and of one header.
const BODY: usize = 64 * 1024;
const HEADER: usize = 1024;
/// How many lines are kept of one hook.
const KEPT: usize = 50;
/// How many runs a hook may start in an hour.
pub const HOURLY: usize = 200;

/// What became of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    Started,
    /// It did not pass "Only when".
    Ignored,
    Paused,
    /// A wrong key or signature.
    Refused,
    OverBudget,
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub at: i64,
    pub state: CallState,
    /// How many of one minute are counted together.
    pub count: u32,
    #[serde(default)]
    pub sample: bool,
    /// What the sender names the delivery, so that one sent again starts nothing.
    #[serde(default)]
    pub delivery: Option<String>,
    /// The number of the kept copy of what was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<u64>,
}

/// What is kept of what a call sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub call: u64,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    /// The body was cut to fit; the filters ran on the whole of it first.
    pub truncated: bool,
}

/// Whether a header proves who sends or was added on the way, and so is not kept.
fn private_header(name: &str) -> bool {
    [
        "authorization",
        "cookie",
        "signature",
        "token",
        "secret",
        "api-key",
        "apikey",
        "-auth",
        "proxy",
        "forwarded",
        "x-real-ip",
    ]
    .iter()
    .any(|word| name.contains(word))
        || name.starts_with("cf-")
        || name == "via"
}

fn kept(number: u64, call: &Call) -> Sent {
    // A sender that echoes the key does not get it written down.
    let scrubbed = |text: &str| {
        if call.key.is_empty() {
            text.to_owned()
        } else {
            text.replace(&call.key, "[orcxide webhook key]")
        }
    };
    let mut body = scrubbed(&String::from_utf8_lossy(&call.body));
    let truncated = body.len() > BODY;
    if truncated {
        body.truncate(body.floor_char_boundary(BODY));
    }
    Sent {
        call: number,
        headers: call
            .headers
            .iter()
            .filter(|(name, _)| !private_header(name))
            .map(|(name, value)| {
                let value = scrubbed(value);
                let end = value.floor_char_boundary(HEADER);
                (name.clone(), value[..end].to_owned())
            })
            .collect(),
        body,
        truncated,
    }
}

pub type Calls = std::collections::BTreeMap<String, Vec<Line>>;

impl Store {
    /// The calls of the hook of `name`, the newest last.
    pub fn calls(&self, name: &str) -> Result<Vec<Line>, String> {
        let mut all: Calls = self.read(FILE)?;
        Ok(all.remove(name).unwrap_or_default())
    }

    /// The kept copy of the call `number` of the hook of `name`.
    pub fn sent(&self, name: &str, number: u64) -> Result<Option<Sent>, String> {
        let mut all: BTreeMap<String, Vec<Sent>> = self.read(SENT)?;
        let list = all.remove(name).unwrap_or_default();
        Ok(list.into_iter().find(|sent| sent.call == number))
    }

    /// What becomes of a call that was let in, written down with it: `wanted` when it is to start a run unless it
    /// came already or too many did.
    pub fn take_call(
        &self,
        name: &str,
        now: i64,
        wanted: CallState,
        delivery: Option<&str>,
        sample: bool,
        sent: Option<&Call>,
    ) -> Result<CallState, String> {
        let _held = self.lock()?;
        let mut all: Calls = self.read(FILE)?;
        let lines = all.entry(name.to_owned()).or_default();
        let seen = delivery.is_some()
            && lines
                .iter()
                .any(|line| line.delivery.as_deref() == delivery);
        let started = lines
            .iter()
            .filter(|line| line.state == CallState::Started && line.at > now - 3600)
            .count();
        let state = match wanted {
            CallState::Started if seen => CallState::Duplicate,
            CallState::Started if started >= HOURLY => CallState::OverBudget,
            other => other,
        };
        // What was turned away is counted by the minute, so that it cannot push out the rest.
        let counted = matches!(
            state,
            CallState::Refused | CallState::OverBudget | CallState::Duplicate
        );
        // One that was ignored or turned away leaves no copy.
        let sent = sent.filter(|_| matches!(state, CallState::Started | CallState::Paused));
        let number = sent.map(|_| lines.iter().filter_map(|line| line.call).max().unwrap_or(0) + 1);
        match lines.last_mut() {
            Some(last) if counted && last.state == state && last.at / 60 == now / 60 => {
                last.count = last.count.saturating_add(1);
            }
            _ => lines.push(Line {
                at: now,
                state,
                count: 1,
                sample,
                delivery: delivery.filter(|_| !counted).map(str::to_owned),
                call: number,
            }),
        }
        // Enough starts are kept to count an hour's.
        let extra = lines.len().saturating_sub(HOURLY.max(KEPT) + KEPT);
        lines.drain(..extra);
        self.write(FILE, &all)?;
        if let Some((sent, number)) = sent.zip(number) {
            let mut all: BTreeMap<String, Vec<Sent>> = self.read(SENT)?;
            let list = all.entry(name.to_owned()).or_default();
            list.push(kept(number, sent));
            let extra = list.len().saturating_sub(KEPT);
            list.drain(..extra);
            self.write(SENT, &all)?;
        }
        Ok(state)
    }

    /// Carry the calls of `old` over to `new`, or drop them with no `new`.
    pub(super) fn move_calls(&self, old: &str, new: Option<&str>) -> Result<(), String> {
        let mut sent: BTreeMap<String, Vec<Sent>> = self.read(SENT)?;
        if let Some(list) = sent.remove(old) {
            if let Some(new) = new {
                sent.insert(new.to_owned(), list);
            }
            self.write(SENT, &sent)?;
        }
        let mut all: Calls = self.read(FILE)?;
        let Some(lines) = all.remove(old) else {
            return Ok(());
        };
        if let Some(new) = new {
            all.insert(new.to_owned(), lines);
        }
        self.write(FILE, &all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_a_call_is_kept_without_what_proves_who_sent_it() {
        let root = std::env::temp_dir().join(format!("orcxide-payload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let header = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let call = Call {
            name: "hook".to_owned(),
            key: "k3y".to_owned(),
            headers: [
                header("authorization", "Bearer k3y"),
                header("x-hub-signature-256", "sha256=abc"),
                header("x-forwarded-for", "10.0.0.1"),
                header("x-event", "push k3y"),
            ]
            .into(),
            body: br#"{"echo":"k3y"}"#.to_vec(),
        };
        let take = |wanted| {
            store
                .take_call("hook", 60, wanted, None, false, Some(&call))
                .expect("kept")
        };
        take(CallState::Ignored);
        take(CallState::Started);
        let lines = store.calls("hook").expect("lines");
        assert_eq!((lines[0].call, lines[1].call), (None, Some(1)));
        let sent = store.sent("hook", 1).expect("read").expect("there");
        assert_eq!(
            sent.headers,
            [header("x-event", "push [orcxide webhook key]")].into()
        );
        assert_eq!(sent.body, r#"{"echo":"[orcxide webhook key]"}"#);
        store.move_calls("hook", None).expect("dropped");
        assert_eq!(store.sent("hook", 1), Ok(None));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn calls_are_counted_told_apart_and_bounded() {
        let root = std::env::temp_dir().join(format!("orcxide-calls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let take = |now, wanted, delivery| {
            store
                .take_call("hook", now, wanted, delivery, false, None)
                .expect("kept")
        };
        assert_eq!(take(60, CallState::Started, Some("a")), CallState::Started);
        assert_eq!(
            take(61, CallState::Started, Some("a")),
            CallState::Duplicate
        );
        for _ in 0..3 {
            take(62, CallState::Refused, None);
        }
        let lines = store.calls("hook").expect("read");
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[2].state, lines[2].count), (CallState::Refused, 3));
        for at in 1..HOURLY {
            let at = 100 + i64::try_from(at).expect("small");
            assert_eq!(take(at, CallState::Started, None), CallState::Started);
        }
        assert_eq!(take(400, CallState::Started, None), CallState::OverBudget);
        // An hour later there is room again.
        assert_eq!(take(9000, CallState::Started, None), CallState::Started);
        assert!(store.calls("hook").expect("read").len() <= HOURLY + KEPT);
        store.move_calls("hook", Some("new")).expect("moved");
        assert_eq!(store.calls("hook").expect("read"), []);
        assert_ne!(store.calls("new").expect("read"), []);
        store.move_calls("new", None).expect("dropped");
        assert_eq!(store.calls("new").expect("read"), []);
        let _ = std::fs::remove_dir_all(&root);
    }
}
