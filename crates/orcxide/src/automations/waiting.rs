// What an open run waits on follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/main/automations/observation/automation-run-waiting.ts
//   src/main/automations/observation/automation-run-owner-notice.ts
//   src/cli/automations/automation-run-waiting-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a run that has not ended waits on: a person, or an agent that says nothing any more.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::{Outcome, Run};
use crate::status::{Status, permission_file, question_file};

/// How long an agent at work may say nothing before it is told of.
const QUIET: Duration = Duration::from_mins(10);
/// How much of what is asked is shown.
const WHAT: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Permission,
    Question,
    Quiet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub on: On,
    /// Since when, in seconds since 1970.
    pub since: i64,
    pub what: Option<String>,
}

impl Waiting {
    /// As the machines name it.
    pub const fn name(&self) -> &'static str {
        match self.on {
            On::Permission => "permission",
            On::Question => "question",
            On::Quiet => "quiet",
        }
    }

    /// As `automations runs` says it.
    pub fn detail(&self) -> String {
        let label = match self.on {
            On::Permission => "waiting on a permission prompt",
            On::Question => "waiting on a question",
            On::Quiet => "no output",
        };
        let since = jiff::Timestamp::from_second(self.since)
            .map_or_else(|_| String::new(), |at| format!(" since {at}"));
        let what = self
            .what
            .as_ref()
            .map_or_else(String::new, |what| format!(": {what}"));
        format!("{label}{since}{what}")
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn seconds(at: SystemTime) -> i64 {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
}

/// One line of what is asked, no longer than a notice takes.
fn clean(what: &str) -> Option<String> {
    let line = what.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = line.chars().take(WHAT).collect();
    let more = if cut == line { "" } else { "…" };
    (!cut.is_empty()).then(|| cut + more)
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// What `run` waits on at `now`, by what its agent reports.
pub fn of(run: &Run, now: SystemTime) -> Option<Waiting> {
    if !matches!(run.outcome, Outcome::Started(_)) || run.ended.is_some() {
        return None;
    }
    let file = run.status_file.as_deref()?;
    let written = modified(file)?;
    match Status::read(file)? {
        Status::Waiting => {
            let question = read_json(&question_file(file));
            let (on, what) = question.map_or_else(
                || {
                    let asked = read_json(&permission_file(file));
                    let tool = asked.as_ref().and_then(|asked| asked["tool_name"].as_str());
                    (On::Permission, tool.and_then(clean))
                },
                |asked| {
                    let first = asked["questions"][0]["question"].as_str();
                    (On::Question, first.and_then(clean))
                },
            );
            Some(Waiting {
                on,
                since: seconds(written),
                what,
            })
        }
        Status::Working => {
            let transcript = fs::read_to_string(file.with_extension("transcript")).ok();
            let said = transcript.and_then(|path| modified(Path::new(path.trim())));
            let last = said.map_or(written, |said| said.max(written));
            let quiet = now.duration_since(last).unwrap_or_default();
            (quiet >= QUIET).then(|| Waiting {
                on: On::Quiet,
                since: seconds(last),
                what: None,
            })
        }
        _ => None,
    }
}

/// What the owner of the automation `name` is told of `waiting`, in Orca's words.
pub fn notice(name: &str, run: &str, waiting: &Waiting, now: SystemTime) -> String {
    let commands = format!(
        "Check status: orcxide automations runs --id '{name}'\nCancel run: orcxide automations cancel-run '{name}' \
         --run {run}"
    );
    let label = match waiting.on {
        On::Permission => "permission prompt",
        On::Question => "question",
        On::Quiet => {
            let minutes = ((seconds(now) - waiting.since + 30) / 60).max(1);
            return format!(
                "Automation \"{name}\" (run {run}) has had no output for {minutes} min. It is still running; \
                 nothing was stopped.\n\n{commands}"
            );
        }
    };
    let prompt = waiting
        .what
        .as_ref()
        .map_or_else(String::new, |what| format!("\n\nPrompt: {what}"));
    format!("Automation \"{name}\" (run {run}) is waiting on a {label}.{prompt}\n\n{commands}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::Cause;

    #[test]
    fn a_run_waits_on_a_prompt_or_on_nothing_that_comes() {
        let dir = std::env::temp_dir().join(format!("orcxide-waiting-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("status");
        let mut run = Run::new(1, Outcome::Started(1), Cause::Manual);
        run.status_file = Some(file.clone());
        let now = SystemTime::now();
        fs::write(&file, "working\n").expect("status");
        assert_eq!(of(&run, now), None);
        let quiet = of(&run, now + QUIET).expect("quiet");
        assert_eq!((quiet.on, quiet.what.clone()), (On::Quiet, None));
        assert!(notice("n", "r", &quiet, now + QUIET).contains("no output for 10 min"));
        fs::write(&file, "waiting\n").expect("status");
        fs::write(permission_file(&file), r#"{"tool_name":"Bash"}"#).expect("asked");
        let asked = of(&run, now).expect("asked");
        assert_eq!(
            (asked.on, asked.what.as_deref()),
            (On::Permission, Some("Bash"))
        );
        fs::write(
            question_file(&file),
            r#"{"questions":[{"question":"Which\none?"}]}"#,
        )
        .expect("question");
        let asked = of(&run, now).expect("question");
        assert_eq!(
            (asked.on, asked.what.as_deref()),
            (On::Question, Some("Which one?"))
        );
        assert!(asked.detail().starts_with("waiting on a question since "));
        run.ended = Some(crate::automations::Ended::Completed);
        assert_eq!(of(&run, now), None);
        let _ = fs::remove_dir_all(dir);
    }
}
