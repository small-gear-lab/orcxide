// What is kept of a run when its agent is done, and what a run that is run again is told, follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/main/automations/observation/automation-run-agent-evidence.ts
//   src/main/automations/automation-rerun.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The answer and the usage of a run, and running one again.

use std::fs;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::usage_history::{Source, spent};
use orcxide_core::{Roots, session_file_of};

use super::super::agent::{self, Context};
use crate::automations::{Automation, Run, RunUsage, Store};
use crate::said::Said;
use crate::status::session_file;

/// Where the transcripts of the usual sign-in and of each account are.
fn places(context: &Context) -> Vec<Roots> {
    let accounts = context.agents.accounts.iter().map(|account| {
        // Only the directory of its agent is looked in.
        let mut roots = Roots::under(&account.directory.join("none"));
        if account.agent == "codex" {
            roots.codex.clone_from(&account.directory);
        } else {
            roots.claude.clone_from(&account.directory);
        }
        roots
    });
    context.roots.clone().into_iter().chain(accounts).collect()
}

/// Write down what the agent of `run`, in the terminal `terminal`, last said and what it used.
pub(super) fn keep(
    context: &Context,
    store: &Store,
    name: &str,
    run: &Run,
    terminal: u64,
) -> Result<(), String> {
    let Some(status) = agent::status_file(context, terminal) else {
        return Ok(());
    };
    let answer = match Said::read(&status) {
        Some(Said::Reply(said)) => Some(said),
        _ => None,
    };
    let all = store.automations()?;
    let agent = all
        .iter()
        .find(|a| a.name == name)
        .map(|a| a.agent.as_str());
    let agent = agent.and_then(|agent| agent.split(':').next());
    let source = if agent == Some("codex") {
        Source::Codex
    } else {
        Source::Claude
    };
    let usage = fs::read_to_string(session_file(&status))
        .ok()
        .and_then(|session| {
            let of = if source == Source::Codex {
                "codex"
            } else {
                "claude"
            };
            let file = places(context)
                .iter()
                .find_map(|roots| session_file_of(roots, of, session.trim()))?;
            // A session that is reused holds earlier runs too.
            spent(source, &file, run.at - 1)
        })
        .map(|(tokens, cost)| RunUsage {
            tokens,
            cost: cost.map(money),
        });
    store.report(name, &run.id, answer, usage)
}

/// An amount as Orca says it: four places when it is less than a cent.
fn money(dollars: f64) -> String {
    let places = if dollars > 0.0 && dollars < 0.01 {
        4
    } else {
        2
    };
    format!("${dollars:.places$}")
}

/// The automation as it is run again for `run`: with what that was given, and a word on the time it was for, so that
/// "today" in the instructions is read from then. A slash command is left as it is.
pub(super) fn retried(mut automation: Automation, run: &Run, zone: &TimeZone) -> Automation {
    let given = run.prompt.clone();
    let event = given.is_some();
    automation.prompt = given.unwrap_or(automation.prompt);
    if !event && automation.prompt.trim_start().starts_with('/') {
        return automation;
    }
    let due = Timestamp::from_second(run.at)
        .map_or_default(|at| zone.to_datetime(at).strftime("%F %R").to_string());
    let zone = zone.iana_name().unwrap_or("local time");
    automation.prompt = format!(
        "{}\n\n[orcxide: this retries run {}, which was for {due}. The time zone is {zone}. Read dates such as \
         \"today\" or \"yesterday\" in the instructions from that time, not from now.]",
        automation.prompt, run.id
    );
    automation
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::{Cause, Outcome};

    #[test]
    fn a_run_is_run_again_with_what_it_was_given_and_its_time() {
        let automation: Automation = serde_json::from_str(
            r#"{"name":"a","schedule":"0 3 * * *","agent":"claude","directory":"/x","prompt":"tidy",
                "precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        let mut run = Run::new(0, Outcome::Missed, Cause::Scheduled);
        run.id = "7".to_owned();
        let again = retried(automation.clone(), &run, &TimeZone::UTC);
        assert!(
            again.prompt.starts_with(
                "tidy\n\n[orcxide: this retries run 7, which was for 1970-01-01 00:00."
            )
        );
        run.prompt = Some("tidy\n\nhttps://example.com/1".to_owned());
        let event = retried(automation.clone(), &run, &TimeZone::UTC);
        assert!(
            event
                .prompt
                .starts_with("tidy\n\nhttps://example.com/1\n\n[orcxide:")
        );
        let slash = Automation {
            prompt: "/review".to_owned(),
            ..automation
        };
        run.prompt = None;
        assert_eq!(retried(slash, &run, &TimeZone::UTC).prompt, "/review");
    }
}
