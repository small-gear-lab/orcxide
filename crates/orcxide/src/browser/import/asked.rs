// What an agent is allowed to ask for when it imports cookies follows Orca (https://github.com/stablyai/orca),
// commit 2f0351315a:
//   src/cli/specs/browser-cookie-import.ts
//   src/renderer/src/components/browser-pane/page-prompts/browser-cookie-import-prompt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The requests of the command line for cookies of another browser. The command line only asks: the window, where the
//! person answers, reads the other browser and writes the cookies, so that an answer cannot be made up for it.

use serde::{Deserialize, Serialize};

use crate::automations::Store;

const FILE: &str = "browser-cookie-requests.json";

/// How long a request waits for the person, in seconds. One that is older was given up.
pub const WAITS: i64 = 300;

/// The most sites one import may ask for.
pub const MOST: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wanted {
    /// The cookies of `sites` of the browser of `family`: of its profile `directory`, else of the one used last.
    Import {
        family: String,
        directory: Option<String>,
        sites: Vec<String>,
    },
    /// What was imported before, again.
    Refresh { include_changed: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub done: bool,
    pub said: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub wanted: Wanted,
    /// The id or name of the profile of the in-app browser; the one in use without it.
    pub profile: Option<String>,
    /// Seconds since 1970.
    pub at: i64,
    pub answer: Option<Answer>,
}

fn change(store: &Store, change: impl FnOnce(&mut Vec<Request>)) -> Result<(), String> {
    let _held = store.lock()?;
    let mut all: Vec<Request> = store.read(FILE)?;
    change(&mut all);
    store.write(FILE, &all)
}

/// Leave `request` for the window.
pub fn ask(store: &Store, request: Request) -> Result<(), String> {
    change(store, |all| {
        all.retain(|old| request.at - old.at < WAITS);
        all.push(request);
    })
}

/// The oldest request that waits for an answer at `now`.
pub fn waiting(store: &Store, now: i64) -> Option<Request> {
    let all: Vec<Request> = store.read(FILE).ok()?;
    all.into_iter()
        .find(|request| request.answer.is_none() && now - request.at < WAITS)
}

/// Whether the request of `id` is still there.
pub fn holds(store: &Store, id: &str) -> bool {
    let all: Result<Vec<Request>, String> = store.read(FILE);
    all.is_ok_and(|all| all.iter().any(|request| request.id == id))
}

pub fn answer(store: &Store, id: &str, answer: Answer) -> Result<(), String> {
    change(store, |all| {
        if let Some(request) = all.iter_mut().find(|request| request.id == id) {
            request.answer = Some(answer);
        }
    })
}

/// The answer to the request of `id`, once there is one.
pub fn answered(store: &Store, id: &str) -> Option<Answer> {
    let all: Vec<Request> = store.read(FILE).ok()?;
    all.into_iter().find(|request| request.id == id)?.answer
}

/// Take the request of `id` away: it was answered, or is given up.
pub fn forget(store: &Store, id: &str) {
    let _ = change(store, |all| all.retain(|request| request.id != id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_waits_until_it_is_answered_or_too_old() {
        let directory = std::env::temp_dir().join(format!("orcxide-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let store = Store::new(directory.clone());
        let request = |id: &str, at| Request {
            id: id.to_owned(),
            wanted: Wanted::Refresh {
                include_changed: false,
            },
            profile: None,
            at,
            answer: None,
        };
        ask(&store, request("a", 1000)).expect("asked");
        assert_eq!(waiting(&store, 1001).map(|r| r.id).as_deref(), Some("a"));
        assert_eq!(waiting(&store, 1000 + WAITS), None);
        let said = Answer {
            done: false,
            said: "no".to_owned(),
        };
        answer(&store, "a", said.clone()).expect("answered");
        assert_eq!(waiting(&store, 1001), None);
        assert_eq!(answered(&store, "a"), Some(said));
        forget(&store, "a");
        assert!(!holds(&store, "a"));
        let _ = std::fs::remove_dir_all(&directory);
    }
}
