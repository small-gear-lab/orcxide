// What the subagents of Droid, DeepSeek Harness and Muse mean for the status of their agent follows Orca
// (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/shared/agent-hook-listener/pane-provider-session.ts
//   src/shared/agent-hook-listener/providers/droid/droid-events.ts
//   src/shared/agent-hook-listener/providers/dsh/dsh-events.ts
//   src/shared/agent-hook-listener/providers/dsh/dsh-child-liveness.ts
//   src/shared/agent-hook-listener/providers/muse/muse-events.ts
//   src/shared/agent-hook-listener/providers/muse/muse-child-hooks.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The subagents of agents that have no rows of their own: an agent whose turn ended goes on working while they do,
//! and what they say of themselves is not what it does.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead as _, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long a child of `DeepSeek Harness` may be silent, and longer while a tool of its own runs.
const DSH_SILENCE: u64 = 45 * 60;
const DSH_SILENCE_IN_TOOL: u64 = 4 * 60 * 60;
const MUSE_SILENCE: u64 = 10 * 60;
/// The most children that are remembered.
const MOST: usize = 256;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Child {
    /// When it last said something, in seconds since 1970.
    seen: u64,
    #[serde(default)]
    open_tools: u32,
    /// Whether it still counts: one that ended is remembered, so that what it says late is not taken for the agent's.
    running: bool,
    /// Muse keeps counting one that ended until the agent says something again.
    #[serde(default)]
    stopped: bool,
    #[serde(default)]
    ask: Ask,
}

/// A permission of a child: shown only once Muse says that the user is asked for it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Ask {
    #[default]
    Not,
    Requested,
    Shown,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    children: BTreeMap<String, Child>,
    /// Which child the other ids of Muse stand for.
    #[serde(default)]
    aliases: BTreeMap<String, String>,
    /// The end of the turn of the agent that waits for its children.
    #[serde(default)]
    held: Option<Vec<String>>,
}

/// What an event comes to.
#[derive(Debug, PartialEq, Eq)]
pub enum Sifted {
    /// The agent's own: taken as usual.
    Own,
    /// A child's: nothing of it is taken, but for these words of the status, when there are any.
    Child(Option<Vec<String>>),
    /// A child's, which says what the agent does but not which conversation it is in.
    Along,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

fn kept_file(status_file: &Path) -> PathBuf {
    status_file.with_extension("children")
}

/// Read and change what is kept, one hook at a time.
fn change<T>(status_file: &Path, make: impl FnOnce(&mut Kept) -> T) -> io::Result<T> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(kept_file(status_file))?;
    file.lock()?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let mut kept: Kept = serde_json::from_str(&text).unwrap_or_default();
    let result = make(&mut kept);
    let text = serde_json::to_string(&kept).map_err(io::Error::other)?;
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(text.as_bytes())?;
    Ok(result)
}

fn text<'a>(payload: &'a Value, field: &str) -> Option<&'a str> {
    let text = payload.get(field)?.as_str()?;
    (!text.is_empty() && text.len() <= 512).then_some(text)
}

fn status_of(status_file: &Path) -> String {
    fs::read_to_string(status_file).unwrap_or_default()
}

/// Whether Droid started this session for another one: its transcript says who called it.
fn droid_worker(payload: &Value) -> bool {
    let path = text(payload, "transcript_path").or_else(|| text(payload, "transcriptPath"));
    let Some(file) = path.and_then(|path| fs::File::open(path).ok()) else {
        return false;
    };
    let mut first = String::new();
    if io::BufReader::new(file.take(1 << 20))
        .read_line(&mut first)
        .is_err()
    {
        return false;
    }
    let record: Value = serde_json::from_str(&first).unwrap_or_default();
    text(&record, "callingSessionId").is_some()
}

impl Kept {
    /// Forget what was silent for too long, and say whether a child still counts.
    fn live(&mut self, agent: &str) -> bool {
        let now = now();
        for child in self.children.values_mut().filter(|child| child.running) {
            let limit = match agent {
                "muse" if child.ask == Ask::Shown => u64::MAX,
                "muse" => MUSE_SILENCE,
                _ if child.open_tools > 0 => DSH_SILENCE_IN_TOOL,
                _ => DSH_SILENCE,
            };
            if now.saturating_sub(child.seen) >= limit {
                child.running = false;
            }
        }
        self.children.values().any(|child| child.running)
    }

    fn start(&mut self, id: &str) {
        while self.children.len() >= MOST {
            let oldest = self
                .children
                .iter()
                .min_by_key(|(_, c)| (c.running, c.seen));
            let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                break;
            };
            self.children.remove(&oldest);
        }
        let child = self.children.entry(id.to_owned()).or_default();
        child.seen = now();
        child.running = true;
        child.stopped = false;
    }

    /// The end of the turn that waited, once no child counts.
    fn release(&mut self, agent: &str) -> Option<Vec<String>> {
        if self.live(agent) {
            return None;
        }
        self.held.take()
    }
}

/// When the turn of Muse with this id was made, from its UUID of version 7.
fn made_at(turn: &str) -> u64 {
    let hex: String = turn.chars().filter(|c| *c != '-').take(12).collect();
    let millis = u64::from_str_radix(&hex, 16).ok();
    millis
        .filter(|_| turn.as_bytes().get(14) == Some(&b'7'))
        .map_or(0, |millis| millis / 1000)
}

fn spawned_id(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn dsh(status_file: &Path, event: &str, payload: &Value) -> io::Result<Sifted> {
    let session = text(payload, "session_id");
    let child = text(payload, "agent_id").or(session);
    let lead = fs::read_to_string(crate::status::session_file(status_file)).ok();
    let open = !status_of(status_file).starts_with("done");
    change(status_file, |kept| match event {
        "SubagentStart" => {
            if let Some(child) = child {
                kept.start(child);
            }
            Sifted::Child(None)
        }
        "SubagentStop" => {
            if let Some(one) = child.and_then(|child| kept.children.get_mut(child)) {
                one.running = false;
            }
            Sifted::Child(kept.release("dsh"))
        }
        _ => {
            let Some(session) = session else {
                return Sifted::Own;
            };
            // Another session that begins while the lead is at work is one of its own.
            let another = matches!(event, "SessionStart" | "UserPromptSubmit")
                && (open || kept.held.is_some())
                && lead.as_deref().is_some_and(|lead| lead != session);
            if let Some(one) = kept.children.get_mut(session) {
                one.seen = now();
                match event {
                    "PreToolUse" => one.open_tools += 1,
                    "PostToolUse" => one.open_tools = one.open_tools.saturating_sub(1),
                    _ => {}
                }
                return Sifted::Child(None);
            }
            if another {
                return Sifted::Child(None);
            }
            // A new session or turn of the agent: nothing of the one before is waited for.
            if lead.as_deref().is_some_and(|lead| lead != session) {
                kept.children.clear();
            }
            if event != "Stop" {
                kept.held = None;
            }
            Sifted::Own
        }
    })
}

fn muse(status_file: &Path, event: &str, payload: &Value) -> io::Result<Sifted> {
    let session = text(payload, "session_id").unwrap_or_default();
    let turn = text(payload, "turn_id").unwrap_or_default();
    let status = status_of(status_file);
    let ended = status.starts_with("done");
    change(status_file, |kept| {
        if event == "SubagentStart" || event == "SubagentStop" {
            let session = text(payload, "child_session_id").unwrap_or(session);
            let agent = text(payload, "subagent_id").unwrap_or_default();
            let spawned = spawned_id(agent);
            let id = if spawned { agent } else { session };
            if !id.is_empty() {
                kept.aliases.insert(id.to_owned(), id.to_owned());
                kept.aliases.insert(session.to_owned(), id.to_owned());
            }
            if event == "SubagentStop" {
                if let Some(child) = kept.children.get_mut(id) {
                    child.stopped = true;
                    child.ask = Ask::Not;
                    child.seen = now();
                }
                return Sifted::Child(None);
            }
            if !spawned {
                return Sifted::Child(None);
            }
            kept.start(id);
            // A child that begins after the turn keeps the agent at work.
            let back = ended.then(|| {
                kept.held = Some(status.split_whitespace().map(str::to_owned).collect());
                vec!["working".to_owned()]
            });
            return Sifted::Child(back);
        }
        let own = text(payload, "agent_id").filter(|agent| *agent != session);
        let known = own
            .map(str::to_owned)
            .or_else(|| kept.aliases.get(turn).cloned())
            .or_else(|| kept.aliases.get(session).cloned())
            .or_else(|| (!turn.is_empty() && turn == session).then(|| session.to_owned()));
        let Some(id) = known else {
            // The agent's own: those of its children that ended are done with.
            if matches!(event, "SessionStart" | "SessionEnd") {
                kept.children.clear();
                kept.aliases.clear();
            }
            let before = if matches!(event, "Stop" | "StopFailure") {
                made_at(turn)
            } else {
                u64::MAX
            };
            kept.children
                .retain(|_, child| !child.stopped || child.seen >= before);
            if !matches!(event, "Stop" | "StopFailure" | "Interrupt") {
                kept.held = None;
            }
            return Sifted::Own;
        };
        if let Some(agent) = own
            && !turn.is_empty()
        {
            kept.aliases.insert(turn.to_owned(), agent.to_owned());
        }
        if !kept.children.contains_key(&id) && own.is_some() && spawned_id(&id) {
            kept.start(&id);
        }
        let waited = kept.children.values().any(|child| child.ask == Ask::Shown);
        let Some(child) = kept.children.get_mut(&id) else {
            return Sifted::Child(None);
        };
        child.seen = now();
        child.running = true;
        child.stopped = false;
        match event {
            "PermissionRequest" => child.ask = Ask::Requested,
            "Notification" => {
                if payload["notification_type"] == "permission_prompt" && child.ask != Ask::Not {
                    child.ask = Ask::Shown;
                }
            }
            "PreToolUse" if child.ask != Ask::Shown => {}
            _ => child.ask = Ask::Not,
        }
        let waits = kept.children.values().any(|child| child.ask == Ask::Shown);
        let said = match (waited, waits) {
            (false, true) => {
                if ended {
                    kept.held = Some(status.split_whitespace().map(str::to_owned).collect());
                }
                Some(vec!["waiting".to_owned()])
            }
            (true, false) => Some(vec!["working".to_owned()]),
            _ => None,
        };
        Sifted::Child(said)
    })
}

/// Sort the event of a hook of `agent` into its own and those of its subagents.
pub fn sift(status_file: &Path, agent: &str, event: &str, payload: &Value) -> io::Result<Sifted> {
    match agent {
        "dsh" => dsh(status_file, event, payload),
        "muse" => muse(status_file, event, payload),
        "droid" if droid_worker(payload) => {
            let starts = matches!(event, "SessionStart" | "UserPromptSubmit");
            let ends = crate::hook_events::state(agent, event, payload) == Some("done");
            Ok(if starts || ends {
                Sifted::Child(None)
            } else {
                Sifted::Along
            })
        }
        _ => Ok(Sifted::Own),
    }
}

/// Keep the end of a turn back while children of `agent` work: `words` then say that it does.
pub fn hold(status_file: &Path, agent: &str, words: &mut Vec<String>) -> io::Result<()> {
    if !matches!(agent, "dsh" | "muse") || words.first().is_none_or(|word| word != "done") {
        return Ok(());
    }
    change(status_file, |kept| {
        if kept.live(agent) {
            kept.held = Some(words.clone());
            *words = vec!["working".to_owned()];
        } else {
            kept.held = None;
        }
    })
}

/// The end of a turn that waited for children which have since been silent too long.
pub fn expired(status_file: &Path, agent: &str) -> Option<Vec<String>> {
    if !matches!(agent, "dsh" | "muse") || !kept_file(status_file).exists() {
        return None;
    }
    change(status_file, |kept| kept.release(agent)).ok()?
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use crate::status::report_hook;

    fn place(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let directory =
            std::env::temp_dir().join(format!("orcxide-{name}-children-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let file = directory.join("status");
        (directory, file)
    }

    fn told(file: &std::path::Path) -> String {
        let said = fs::read_to_string(file).unwrap_or_default();
        said.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn dsh_works_on_while_its_children_do() {
        let (directory, file) = place("dsh");
        let say = |event: &str, payload: serde_json::Value| {
            report_hook(&file, "dsh", event, &payload.to_string()).expect("told");
        };
        say("UserPromptSubmit", json!({ "session_id": "lead" }));
        say("SubagentStart", json!({ "agent_id": "child" }));
        // What the child does is not what the agent does.
        say("UserPromptSubmit", json!({ "session_id": "child" }));
        say("Stop", json!({ "session_id": "child" }));
        assert_eq!(told(&file), "working");
        say("Stop", json!({ "session_id": "lead" }));
        assert_eq!(told(&file), "working");
        say("SubagentStop", json!({ "agent_id": "child" }));
        assert_eq!(told(&file), "done");
        let session = fs::read_to_string(crate::status::session_file(&file)).expect("session");
        assert_eq!(session, "lead");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn muse_asks_for_its_children_and_works_until_they_end() {
        let (directory, file) = place("muse");
        let say = |event: &str, payload: serde_json::Value| {
            report_hook(&file, "muse", event, &payload.to_string()).expect("told");
        };
        let child = "01234567-89ab-7def-8123-456789abcdef";
        say("UserPromptSubmit", json!({ "session_id": "lead" }));
        say(
            "SubagentStart",
            json!({ "session_id": "lead", "child_session_id": "other", "subagent_id": child }),
        );
        say("Stop", json!({ "session_id": "lead" }));
        assert_eq!(told(&file), "working");
        let of_child = json!({
            "session_id": "lead", "agent_id": child, "notification_type": "permission_prompt"
        });
        say("PermissionRequest", of_child.clone());
        assert_eq!(told(&file), "working");
        say("Notification", of_child.clone());
        assert_eq!(told(&file), "waiting");
        say("PostToolUse", of_child);
        assert_eq!(told(&file), "working");
        say(
            "SubagentStop",
            json!({ "session_id": "other", "subagent_id": child }),
        );
        // The agent is woken with what its child found, and ends its turn.
        say("UserPromptSubmit", json!({ "session_id": "lead" }));
        say("Stop", json!({ "session_id": "lead" }));
        assert_eq!(told(&file), "done");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn a_worker_of_droid_does_not_end_the_turn_of_droid() {
        let (directory, file) = place("droid");
        let worker = directory.join("worker.jsonl");
        fs::write(&worker, "{\"callingSessionId\":\"lead\"}\n").expect("write");
        let say = |event: &str, payload: serde_json::Value| {
            report_hook(&file, "droid", event, &payload.to_string()).expect("told");
        };
        say("UserPromptSubmit", json!({ "session_id": "lead" }));
        let of_worker = json!({ "session_id": "worker", "transcript_path": worker });
        say("PostToolUse", of_worker.clone());
        say("Stop", of_worker);
        assert_eq!(told(&file), "working");
        let session = fs::read_to_string(crate::status::session_file(&file)).expect("session");
        assert_eq!(session, "lead");
        let _ = fs::remove_dir_all(directory);
    }
}
