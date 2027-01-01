//! `automation show`, `edit` and `cancel-run`.
//!
//! What they do and say follows Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/cli/specs/automations.ts`, where the command is `automations`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::io::Write;
use std::path::Path;

use jiff::Timestamp;
use serde_json::json;

use super::{Automation, checked, workspace};
use crate::automations::{Ended, Outcome, ResultsTo, RunsIn, Store};
use crate::automations::{RunOptions, SETUP_WITHOUT_A_WORKTREE};
use crate::cli::usage;
use crate::github::Trigger;
use crate::i18n::tr;
use crate::launch::bots_of_user;

fn found(store: &Store, name: &str) -> Result<Automation, String> {
    store
        .automations()?
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("there is no automation {name:?}"))
}

pub(super) fn run(
    store: &Store,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    match words {
        ["show", name] => show(&found(store, name)?, as_json, out),
        ["edit", name, options @ ..] => edit(store, here, name, options),
        ["cancel-run", name, "--run", id, rest @ ..] if matches!(rest, [] | ["--force"]) => {
            cancel(store, name, id, !rest.is_empty())
        }
        _ => Err(usage()),
    }
}

fn show(automation: &Automation, as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let mut shown = automation.clone();
    // Shown once, when it is made.
    shown.token = None;
    if as_json {
        return writeln!(out, "{}", json!(shown)).map_err(|error| error.to_string());
    }
    let when = match (shown.once, shown.on) {
        (Some(_), _) => format!("wait: {}", super::described_start(&shown)),
        (None, Some(on)) => format!("on: {}", on.name()),
        (None, None) => format!("schedule: {}", shown.schedule),
    };
    let lines = [
        format!("name: {}", shown.name),
        when,
        format!("agent: {}", shown.agent),
        format!("directory: {}", shown.directory.display()),
        format!("prompt: {}", shown.prompt),
        format!("precheck: {}", shown.precheck.as_deref().unwrap_or("-")),
        format!("grace: {} minutes", shown.grace_minutes),
        format!("reuse session: {}", shown.reuse),
        format!(
            "workspace mode: {}",
            if shown.options.new_workspace {
                "new_per_run"
            } else {
                "existing"
            }
        ),
        format!(
            "setup: {}",
            if shown.options.setup { "run" } else { "skip" }
        ),
        format!(
            "base branch: {}",
            shown.options.base_branch.as_deref().unwrap_or("-")
        ),
        format!("enabled: {}", !shown.paused),
        format!(
            "runs in: {}",
            value_of(&shown, "--runs-in").unwrap_or_else(|| "new".to_owned())
        ),
        format!(
            "results to: {}{}",
            match shown.results_to {
                ResultsTo::Chat => "chat",
                ResultsTo::React => "chat, and the bot reacts",
                ResultsTo::None => "none",
                ResultsTo::Thread => "thread",
                ResultsTo::Owner => "owner",
                ResultsTo::Channel => "channel",
                ResultsTo::Linear => "linear",
            },
            shown.send_to.as_ref().map_or_default(|to| format!(":{to}"))
        ),
    ];
    writeln!(out, "{}", lines.join("\n")).map_err(|error| error.to_string())
}

/// What the options of `edit` ask for, apart from those that only switch something.
#[derive(Default)]
struct Wanted<'a> {
    name: Option<&'a str>,
    values: Vec<(&'a str, &'a str)>,
    /// What says how a run is started.
    run: Vec<(&'a str, &'a str)>,
    paused: Option<bool>,
    reuse: Option<bool>,
    anyone: bool,
    /// It waits for one run from now on.
    once: bool,
    /// The deadline of a wait.
    by: Option<&'a str>,
    let_react: Option<bool>,
    force: bool,
}

fn wanted<'a>(options: &[&'a str]) -> Result<Wanted<'a>, String> {
    let mut wanted = Wanted::default();
    let mut words = options.iter();
    while let Some(&option) = words.next() {
        match option {
            "--force" => wanted.force = true,
            "--enabled" => wanted.paused = Some(false),
            "--disabled" => wanted.paused = Some(true),
            "--reuse" => wanted.reuse = Some(true),
            "--fresh" => wanted.reuse = Some(false),
            "--anyone" => wanted.anyone = true,
            "--once" => wanted.once = true,
            "--by" => wanted.by = Some(words.next().ok_or_else(usage)?),
            "--let-react" => wanted.let_react = Some(true),
            "--no-let-react" => wanted.let_react = Some(false),
            "--name" => wanted.name = Some(words.next().ok_or_else(usage)?),
            "--schedule" | "--on" | "--contains" | "--label" | "--subject" | "--from"
            | "--except-from" | "--in" | "--project" | "--to" | "--minutes" | "--agent"
            | "--cwd" | "--prompt" | "--precheck" | "--grace" | "--runs-in" | "--results-to" => {
                let value = words.next().ok_or_else(usage)?;
                wanted.values.push((option, value));
            }
            "--workspace-mode" | "--base-branch" | "--setup" | "--model" | "--effort"
            | "--bot-agent" | "--extra-agent-args" | "--timezone" | "--precheck-timeout" => {
                let value = words.next().ok_or_else(usage)?;
                wanted.run.push((option, value));
            }
            _ => return Err(usage()),
        }
    }
    Ok(wanted)
}

/// The value that an automation has for an option, as it would be typed.
fn value_of(automation: &Automation, option: &str) -> Option<String> {
    let text = match option {
        "--schedule" => automation.schedule.clone(),
        "--on" => automation.on.map(Trigger::name)?.to_owned(),
        "--contains" => automation.contains.clone()?,
        "--label" => automation.label.clone()?,
        "--subject" => automation.subject.clone()?,
        "--from" => automation.from.join(","),
        "--in" => automation.places.within.join(","),
        "--project" => automation.places.projects.join(","),
        "--to" => automation.places.to.join(","),
        "--minutes" => automation.places.minutes?.to_string(),
        "--except-from" => automation.except_from.join(","),
        "--agent" => automation.agent.clone(),
        "--cwd" => automation.directory.display().to_string(),
        "--prompt" => automation.prompt.clone(),
        "--precheck" => automation.precheck.clone()?,
        "--runs-in" => match automation.runs_in {
            RunsIn::New => return None,
            RunsIn::Chat => "chat".to_owned(),
        },
        "--results-to" => match automation.results_to {
            // `--let-react` says which of the two.
            ResultsTo::Chat | ResultsTo::React => return None,
            ResultsTo::None => "none".to_owned(),
            ResultsTo::Thread => "thread".to_owned(),
            ResultsTo::Owner => "owner".to_owned(),
            ResultsTo::Channel => format!("channel:{}", automation.send_to.as_deref()?),
            ResultsTo::Linear => format!("linear:{}", automation.send_to.as_deref()?),
        },
        _ => automation.grace_minutes.to_string(),
    };
    Some(text).filter(|text| !text.is_empty())
}

/// The automation that `was` becomes with what is wanted.
fn edited(here: &Path, was: &Automation, wanted: &Wanted) -> Result<Automation, String> {
    let waiting = wanted.once || was.once.is_some();
    let given = |option| wanted.values.iter().any(|(name, _)| *name == option);
    let mut options: Vec<String> = Vec::new();
    for option in [
        "--schedule",
        "--on",
        "--contains",
        "--label",
        "--subject",
        "--from",
        "--except-from",
        "--in",
        "--project",
        "--to",
        "--minutes",
        "--agent",
        "--cwd",
        "--prompt",
        "--precheck",
        "--grace",
        "--runs-in",
        "--results-to",
    ] {
        // A new way of starting takes the place of the old one.
        let filter = matches!(
            option,
            "--contains" | "--label" | "--subject" | "--in" | "--project" | "--to" | "--minutes"
        );
        let replaced = (option == "--schedule" && given("--on"))
            || (option == "--on" && given("--schedule"))
            // The filters belong to the event they were written for.
            || (filter && (given("--on") || given("--schedule")))
            // A wait has no schedule.
            || (option == "--schedule" && waiting);
        if !given(option) && !replaced {
            options.extend(
                value_of(was, option)
                    .map(|value| [option.to_owned(), value])
                    .into_iter()
                    .flatten(),
            );
        }
    }
    for (option, value) in &wanted.values {
        // An empty precheck takes it away.
        if !(*option == "--precheck" && value.is_empty()) {
            options.extend([(*option).to_owned(), (*value).to_owned()]);
        }
    }
    if waiting {
        options.push("--once".to_owned());
    }
    // `--once` says anew what is waited for; without it the wait keeps its deadline.
    let kept = was.once.filter(|_| !wanted.once);
    let kept = kept
        .and_then(|once| once.by)
        .and_then(|by| Timestamp::from_second(by).ok())
        .map(|by| by.to_string());
    if let Some(by) = wanted.by.map(str::to_owned).or(kept) {
        options.extend(["--by".to_owned(), by]);
    }
    if wanted.anyone || was.anyone {
        options.push("--anyone".to_owned());
    }
    if wanted
        .let_react
        .unwrap_or(was.results_to == ResultsTo::React)
    {
        options.push("--let-react".to_owned());
    }
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let new = checked(here, wanted.name.unwrap_or(&was.name), &options)?;
    let new = super::kept_hook(was, new);
    let reuse = wanted.reuse.unwrap_or(was.reuse);
    let kind = new.agent.split(':').next().unwrap_or_default();
    let mut run = was.options.clone();
    for (option, value) in &wanted.run {
        run.take(option, value)?;
    }
    if wanted.run.iter().any(|(option, _)| *option == "--setup") && !run.new_workspace {
        return Err(tr(SETUP_WITHOUT_A_WORKTREE).to_owned());
    }
    run.checked(kind, reuse)?;
    // The past is not run when the schedule or its zone changes.
    let same = new.schedule == was.schedule && run.timezone == was.options.timezone;
    Ok(Automation {
        options: run,
        reuse,
        paused: wanted.paused.unwrap_or(was.paused),
        since: if same { was.since } else { new.since },
        ..new
    })
}

/// What of `was` is written over in `new`, to say before it is.
fn overwritten(was: &Automation, new: &Automation) -> Vec<String> {
    let mut lost = Vec::new();
    if was.name != new.name {
        lost.push(format!("the name {:?}", was.name));
    }
    for option in [
        "--schedule",
        "--on",
        "--contains",
        "--label",
        "--subject",
        "--from",
        "--except-from",
        "--in",
        "--project",
        "--to",
        "--minutes",
        "--agent",
        "--cwd",
        "--prompt",
        "--precheck",
        "--grace",
        "--runs-in",
        "--results-to",
    ] {
        let before = value_of(was, option);
        if before != value_of(new, option)
            && let Some(before) = before
        {
            lost.push(format!("the {} {before:?}", &option[2..]));
        }
    }
    let (old, run) = (&was.options, &new.options);
    let timeout = |options: &RunOptions| options.precheck_timeout.map(|s| s.to_string());
    let said = [
        ("agent of its own", old.agent.clone(), run.agent.clone()),
        (
            "base branch",
            old.base_branch.clone(),
            run.base_branch.clone(),
        ),
        ("model", old.model.clone(), run.model.clone()),
        ("effort", old.effort.clone(), run.effort.clone()),
        (
            "extra agent arguments",
            old.arguments.clone(),
            run.arguments.clone(),
        ),
        ("time zone", old.timezone.clone(), run.timezone.clone()),
        ("precheck timeout", timeout(old), timeout(run)),
    ];
    for (what, before, after) in said {
        if before != after
            && let Some(before) = before
        {
            lost.push(format!("the {what} {before:?}"));
        }
    }
    let deadline = was.once.and_then(|once| once.by);
    if deadline != new.once.and_then(|once| once.by)
        && let Some(by) = deadline.and_then(|by| Timestamp::from_second(by).ok())
    {
        lost.push(format!("the deadline \"{by}\""));
    }
    if was.once.is_none() && new.once.is_some() {
        lost.push("that it runs again: a wait is removed after its one run".to_owned());
    }
    lost
}

fn edit(store: &Store, here: &Path, name: &str, options: &[&str]) -> Result<(), String> {
    let wanted = wanted(options)?;
    let was = found(store, name)?;
    let new = edited(here, &was, &wanted)?;
    if new.once.is_some()
        && was.once.is_none()
        && !cfg!(test)
        && bots_of_user().is_none_or(|bots| bots.of_home(&new.directory).is_none())
    {
        return Err("--once goes with a bot automation".to_owned());
    }
    // A bot runs in its home, with its own model. In tests the bots are not those of whoever runs them.
    if new.options != was.options
        && !cfg!(test)
        && bots_of_user().is_some_and(|bots| bots.of_home(&new.directory).is_some())
    {
        workspace::not_of_a_bot(&new.options)?;
    }
    let lost = overwritten(&was, &new);
    if !wanted.force && !lost.is_empty() {
        return Err(format!(
            "nothing was done. This would be lost: {}. Pass --force to do it anyway.",
            lost.join(", ")
        ));
    }
    store.replace(name, new)
}

/// Mark a run that still counts as running as failed.
fn cancel(store: &Store, name: &str, id: &str, force: bool) -> Result<(), String> {
    found(store, name)?;
    let runs = store.history()?.runs.remove(name).unwrap_or_default();
    let run = runs
        .iter()
        .find(|run| run.id == id && !id.is_empty())
        .ok_or_else(|| format!("{name:?} has no run {id:?}; `automation runs` lists them"))?;
    // One that is over is left as it is.
    if !matches!(run.outcome, Outcome::Started(_)) || run.ended.is_some() {
        return Ok(());
    }
    if !force {
        return Err(format!(
            "nothing was done. This would be lost: that the run {id} is still running; it is marked \
             failed, and its agent is not stopped. Pass --force to do it anyway."
        ));
    }
    store.finish(name, id, Ended::Failed)
}
