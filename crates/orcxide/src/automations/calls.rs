// What is kept of a webhook's calls follows Orca (https://github.com/stablyai/orca), commit 2d3012bf3:
//   cloud/packages/connector-contract/src/webhook-routes.ts
//   cloud/packages/connector-contract/src/webhook-names.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The recent calls of the webhooks. Nothing of what was sent is kept.

use serde::{Deserialize, Serialize};

use super::Store;

const FILE: &str = "webhook-calls.json";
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
}

pub type Calls = std::collections::BTreeMap<String, Vec<Line>>;

impl Store {
    /// The calls of the hook of `name`, the newest last.
    pub fn calls(&self, name: &str) -> Result<Vec<Line>, String> {
        let mut all: Calls = self.read(FILE)?;
        Ok(all.remove(name).unwrap_or_default())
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
            }),
        }
        // Enough starts are kept to count an hour's.
        let extra = lines.len().saturating_sub(HOURLY.max(KEPT) + KEPT);
        lines.drain(..extra);
        self.write(FILE, &all)?;
        Ok(state)
    }

    /// Carry the calls of `old` over to `new`, or drop them with no `new`.
    pub(super) fn move_calls(&self, old: &str, new: Option<&str>) -> Result<(), String> {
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
    fn calls_are_counted_told_apart_and_bounded() {
        let root = std::env::temp_dir().join(format!("orcxide-calls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let take = |now, wanted, delivery| {
            store
                .take_call("hook", now, wanted, delivery, false)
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
