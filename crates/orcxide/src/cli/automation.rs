//! `orcxide automation ...`, and the starting of what is due.

mod edit;
pub mod orca;
mod report;
mod results;
mod watch;
pub(super) mod workspace;
pub use results::RUN_KEY;

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{AGENTS, Bots, CardKind, ChatResults, Places, effort_arguments};
use serde_json::json;

use super::agent::{self, Context};
use super::orca::older;
use super::orchestration::model_arguments;
use super::{bot, terminal, usage};
use crate::automations::SETUP_WITHOUT_A_WORKTREE;
use crate::automations::{
    Automation, CallState, Cause, Ended, GRACE, ListenedIn, Once, Outcome, ResultsTo, Run,
    RunOptions, RunsIn, Schedule, Store, WAIT_MAX, check,
};
use crate::config::{AgentsConfig, Config};
use crate::github::{self, Gh, Trigger, trackers};
use crate::google;
use crate::i18n::tr;
use crate::launch::bots_of_user;
use crate::result_places;
use crate::webhook::{self, Call, Where};

/// How often the daemon looks for what is due.
const TICK: Duration = Duration::from_secs(20);
/// How many lines of a terminal are kept of a run, as Orca reads them.
const OUTPUT_LINES: usize = 2000;
/// Every this many ticks GitHub is asked, so as not to use up what it allows.
const ASK_EVERY: u32 = 9;

/// The automations of the user, beside the list of repositories.
pub fn store() -> Result<Store, String> {
    let places = Places::of_user().ok_or("there is no home directory")?;
    let directory = places.registry.parent().map(Path::to_path_buf);
    directory
        .map(Store::new)
        .ok_or_else(|| "there is no place for the automations".to_owned())
}

/// What a thread of the daemon does for as long as the daemon lives.
pub fn schedule() {
    let mut listening = false;
    let mut tick = 0;
    loop {
        thread::sleep(TICK);
        listening = listening || listen();
        tick = (tick + 1) % ASK_EVERY;
        let done = store().and_then(|store| {
            // Before new runs, whose agents have not taken their prompts yet.
            collect(&store)?;
            run_due(&store)?;
            if tick == 0 {
                run_events(&store, &Gh::program(), project_of, |automation, url| {
                    run_now(&store, automation, Cause::Event, Some(url))
                })?;
                ask_bots()?;
            }
            Ok(())
        });
        if let Err(error) = done {
            complain(&error);
        }
    }
}

/// Start the bots that comments on GitHub ask.
fn ask_bots() -> Result<(), String> {
    let Some(bots) = bots_of_user() else {
        return Ok(());
    };
    bot::github::poll(&Gh::program(), &bots, |owner, prompt| {
        let context = Context::of_user()?;
        let directory = owner.settings.directory.as_ref().unwrap_or(&owner.home);
        bot::start_as(
            &context,
            &bots,
            owner,
            directory,
            Some(prompt),
            &mut Vec::new(),
        )
    })
}

/// Wait for webhooks, once there is an automation that takes them. Whether it does now.
fn listen() -> bool {
    let wanted = store()
        .and_then(|store| store.automations())
        .is_ok_and(|all| all.iter().any(|a| a.on == Some(Trigger::Webhook)));
    if !wanted {
        return false;
    }
    let listener = match TcpListener::bind(("127.0.0.1", webhook::port())) {
        Ok(listener) => listener,
        Err(error) => {
            complain(&format!("webhooks: {error}"));
            return false;
        }
    };
    thread::spawn(move || {
        let admit = |call: &Call| {
            let admitted = store().and_then(|store| admit(&store, call, now()));
            admitted.unwrap_or_else(|error| {
                complain(&error);
                false
            })
        };
        webhook::serve(&listener, &admit, &mut |call| {
            let done = store().and_then(|store| {
                called(&store, &call, now(), |automation| {
                    run_now(&store, automation, Cause::Event, None)
                })
            });
            if let Err(error) = done {
                complain(&format!("{}: {error}", call.name));
            }
        });
    });
    true
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

/// The webhook automation called `name`.
fn hook_of(store: &Store, name: &str) -> Result<Option<Automation>, String> {
    let all = store.automations()?;
    Ok(all
        .into_iter()
        .find(|a| a.name == name && a.on == Some(Trigger::Webhook)))
}

/// Whether a call has the key and the signature of its hook. One that does not is counted.
fn admit(store: &Store, call: &Call, now: i64) -> Result<bool, String> {
    let Some(hook) = hook_of(store, &call.name)? else {
        return Ok(false);
    };
    let good = hook.takes_key(&call.key, now)
        && hook
            .signature
            .as_ref()
            .is_none_or(|signature| webhook::signed(signature, call, now));
    if !good {
        store.take_call(&call.name, now, CallState::Refused, None, false, None)?;
    }
    Ok(good)
}

/// What an admitted call does: it is written down, and `run` when it is to start the automation.
fn called(
    store: &Store,
    call: &Call,
    now: i64,
    run: impl FnOnce(&Automation) -> Result<(), String>,
) -> Result<(), String> {
    let Some(hook) = hook_of(store, &call.name)? else {
        return Ok(());
    };
    let wanted = if hook.paused {
        CallState::Paused
    } else if webhook::passes(&hook.filters, hook.contains.as_deref(), call) {
        CallState::Started
    } else {
        CallState::Ignored
    };
    let taken = store.take_call(&call.name, now, wanted, call.delivery(), false, Some(call))?;
    if taken == CallState::Started {
        run(&hook)?;
    }
    Ok(())
}

fn complain(error: &str) {
    // Nothing can be done when standard error is gone.
    let _ = writeln!(std::io::stderr(), "orcxide: automations: {error}");
}

/// Run one, for the event at `url` when one started it.
fn run_now(
    store: &Store,
    automation: &Automation,
    cause: Cause,
    url: Option<&str>,
) -> Result<(), String> {
    run_attempt(store, automation, cause, url, None)
}

/// As [`run_now`]; `retry_of` is the first attempt at the occurrence that is tried again.
fn run_attempt(
    store: &Store,
    automation: &Automation,
    cause: Cause,
    url: Option<&str>,
    retry_of: Option<String>,
) -> Result<(), String> {
    if automation.once.is_some() {
        let bots = bots_of_user().ok_or("there is no directory of bots")?;
        return wake(store, &bots, automation, cause);
    }
    let context = Context::of_user();
    let mut made = workspace::Made {
        retry_of,
        ..workspace::Made::default()
    };
    let outcome = context
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|context| start(context, store, automation, &mut made))
        .unwrap_or_else(Outcome::Failed);
    if let Outcome::Failed(why) = &outcome
        && let Some(bots) = bots_of_user()
    {
        let ended = results::How::CouldNotStart(why);
        results::deliver(&bots, automation, &Run::id(), ended);
    }
    let context = context.ok();
    record(
        store,
        context.as_ref(),
        automation,
        outcome,
        cause,
        url,
        made,
    )
}

/// Write down a run; one that started in a terminal is followed until its agent is done.
fn record(
    store: &Store,
    context: Option<&Context>,
    automation: &Automation,
    outcome: Outcome,
    cause: Cause,
    url: Option<&str>,
    made: workspace::Made,
) -> Result<(), String> {
    let at = Timestamp::now().as_second();
    let mut run = Run::new(at, outcome, cause);
    run.event = url.map(str::to_owned);
    if let Outcome::Started(id) = run.outcome {
        run.workspace = Some(automation.directory.clone());
        run.status_file = context.and_then(|context| context.status_file(id));
    }
    // The terminals are of one daemon; its successor numbers its own anew.
    if matches!(run.outcome, Outcome::Started(_)) || !made.tabs.is_empty() {
        run.daemon = context.map(|context| context.daemon().to_string());
    }
    run.tabs = made.tabs;
    run.why = made.why;
    run.checked = made.checked;
    run.retryable = made.retryable && cause == Cause::Scheduled;
    run.retry_of = made.retry_of;
    // A worktree that was made is told of also when its agent could not be started.
    run.made_workspace = made.workspace.is_some();
    run.workspace = made.workspace.or(run.workspace);
    // An event is part of what was given, and a later "Rerun" needs it.
    let kept = |a: &&Automation| a.name == automation.name && a.prompt != automation.prompt;
    if store.automations()?.iter().any(|a| kept(&a)) {
        run.prompt = Some(automation.prompt.clone());
    }
    store.record(&automation.name, run)
}

/// Keep what the terminals of the runs that go on show now, and how those that are over ended.
fn collect(store: &Store) -> Result<(), String> {
    if store.unfinished()?.is_empty() && !store.holds_finished_terminals()? {
        return Ok(());
    }
    collect_with(&Context::of_user()?, store, bots_of_user().as_ref())
}

fn collect_with(context: &Context, store: &Store, bots: Option<&Bots>) -> Result<(), String> {
    let sessions = context
        .client
        .sessions()
        .map_err(|error| error.to_string())?;
    let daemon = context.daemon().to_string();
    for (name, run) in store.unfinished()? {
        let Outcome::Started(id) = run.outcome else {
            continue;
        };
        // The numbers of another daemon are of other terminals.
        if run.daemon.as_ref() != Some(&daemon) {
            store.finish(&name, &run.id, Ended::Closed)?;
            results::finished(bots, store, context, &name, &run.id, None, Ended::Closed)?;
            continue;
        }
        let state = agent::state_of(context, id);
        let alive = sessions.contains(&id);
        if alive && let Ok((session, _events)) = context.client.attach(id, terminal::SIZE) {
            store.keep_output(&name, &run.id, &last_lines(session.lines()))?;
        }
        let ended = match state.as_deref() {
            Some("done") => Ended::Completed,
            Some("failed") => Ended::Failed,
            _ if !alive => Ended::Closed,
            _ => continue,
        };
        report::keep(context, store, &name, &run, id)?;
        store.finish(&name, &run.id, ended)?;
        results::finished(bots, store, context, &name, &run.id, Some(id), ended)?;
    }
    let now = Timestamp::now().as_second();
    for (name, run, terminal) in store.retired_terminals(&daemon, &sessions, now)? {
        if let Some(id) = terminal {
            older::close_terminal(&context.client, Path::new("/"), true, id)?;
        }
        store.released(&name, &run)?;
    }
    Ok(())
}

/// The text of the newest lines of a terminal, without the empty ones at its end.
fn last_lines(mut lines: Vec<String>) -> String {
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let first = lines.len().saturating_sub(OUTPUT_LINES);
    lines[first..].join("\n")
}

/// A wait is over: its prompt goes to the Home Chat of its bot, and it is gone. A paused bot's waits on.
fn wake(store: &Store, bots: &Bots, automation: &Automation, cause: Cause) -> Result<(), String> {
    let bot = bots.of_home(&automation.directory);
    if bot.as_ref().is_some_and(|bot| bot.settings.paused) {
        return Ok(());
    }
    // Whoever claims it first runs it, and a cancelled one is not run.
    if !store.claim(&automation.name)? {
        return Ok(());
    }
    let Some(bot) = bot else {
        return Ok(());
    };
    let why = match (cause, automation.on) {
        (Cause::Event, _) => "what it waited for happened",
        (_, None) => "the time it was set for came",
        (_, Some(_)) => "its deadline came first, and no event",
    };
    let words = format!(
        "{}\n\n[orcxide: This is your wait \"{}\": {why}. The wait is over and gone.]",
        automation.prompt, automation.name
    );
    let key = format!("wait:{}", automation.name);
    ChatResults::new(&bot.home)
        .owe(&key, &words)
        .map_err(|error| {
            // It waits on rather than be lost.
            let back = store.change(|all| {
                all.push(automation.clone());
                Ok(())
            });
            back.err().unwrap_or_else(|| error.to_string())
        })
}

fn run_due(store: &Store) -> Result<(), String> {
    let now = Timestamp::now().as_second();
    for automation in store.due_waits(now)? {
        run_now(store, &automation, Cause::Scheduled, None)?;
    }
    for automation in store.take_due(now, &TimeZone::system())? {
        run_now(store, &automation, Cause::Scheduled, None)?;
    }
    for (automation, first) in store.retries_due(now)? {
        run_attempt(store, &automation, Cause::Scheduled, None, Some(first))?;
    }
    Ok(())
}

/// A bot's home is no repository: its events are those of the project it is bound to.
fn project_of(automation: &Automation) -> PathBuf {
    bots_of_user()
        .and_then(|bots| bots.of_home(&automation.directory))
        .and_then(|bot| bot.settings.project)
        .unwrap_or_else(|| automation.directory.clone())
}

/// Who `gh` is signed in as.
fn own_login(gh: &[String], repository: &Path) -> Result<String, String> {
    let gh = Gh::new(gh, repository.to_path_buf());
    let user = gh.json(&["api", "user"])?;
    let login = user["login"].as_str().ok_or("gh did not say who it is")?;
    Ok(login.to_owned())
}

/// New mail or a coming meeting, of the account that the bot of `automation` uses.
fn google_events(trigger: Trigger, automation: &Automation) -> Result<Vec<github::Event>, String> {
    let bot = bots_of_user()
        .and_then(|bots| bots.of_home(&automation.directory))
        .ok_or("Gmail and Calendar events start the automations of bots only")?;
    let host = google::Host::of_user()?;
    let access = host
        .bot_access(&bot.folder)?
        .ok_or_else(|| google::off_for(&bot.name))?;
    let computer = host.store.default_account()?;
    let account = match &access.accounts {
        Some(_) => access.default_among(computer.as_deref()),
        None => computer,
    };
    let account = account
        .ok_or("No Google account is connected on this computer: `orcxide google connect`")?;
    let api = google::api::Api::new(&host, Some(&account))?;
    let places = &automation.places;
    if trigger == Trigger::MeetingSoon {
        let calendar = places.within.first().map_or("primary", String::as_str);
        let now = Timestamp::now().as_second();
        return api.coming(calendar, places.minutes.unwrap_or(10), now);
    }
    api.new_mail(&google::triggers::Mail {
        from: &automation.from,
        to: &places.to,
        label: automation.label.as_deref(),
    })
}

/// Whether a Linear event is of a team and a project that are listened in. The repositories of GitHub are
/// chosen by what is asked.
fn placed(trigger: Trigger, places: &ListenedIn, event: &github::Event) -> bool {
    let same = |a: &String, b: &str| a.eq_ignore_ascii_case(b);
    let team = || {
        // .../issue/ENG-12/a-title
        let key = event.url.split("/issue/").nth(1).unwrap_or_default();
        key.split('-').next().unwrap_or_default()
    };
    !trigger.is_linear()
        || (places.within.is_empty() || places.within.iter().any(|one| same(one, team())))
            && (places.projects.is_empty()
                || places
                    .projects
                    .iter()
                    .any(|one| event.projects.iter().any(|of| same(of, one))))
}

/// Ask `gh` what happened, and `run` each automation for what is new to it.
fn run_events(
    store: &Store,
    gh: &[String],
    repository_of: impl Fn(&Automation) -> PathBuf,
    mut run: impl FnMut(&Automation, &str) -> Result<(), String>,
) -> Result<(), String> {
    for automation in store.automations()? {
        let Some(trigger) = automation.on else {
            continue;
        };
        let repository = repository_of(&automation);
        // One repository that cannot be asked about does not stop the others.
        if trigger == Trigger::Webhook {
            continue;
        }
        // Asked only where it matters; without an answer nothing is left out, so nothing runs.
        let own = if trigger.leaves_own_out() {
            match own_login(gh, &repository) {
                Ok(login) => Some(login),
                Err(error) => {
                    complain(&format!("{}: {error}", automation.name));
                    continue;
                }
            }
        } else {
            None
        };
        let askers = github::Askers {
            anyone: automation.anyone,
            from: &automation.from,
            except_from: &automation.except_from,
            own: own.as_deref(),
        };
        let asked_of = match (&automation.subject, trigger) {
            (Some(subject), Trigger::Pr) => watch::ask_pr(gh, subject, &repository),
            _ if trigger.is_linear() => trackers::events(trigger, &crate::cli::orca::environment),
            _ if trigger.is_google() => google_events(trigger, &automation),
            _ => github::ask(gh, trigger, &repository, &automation.places.within, askers),
        };
        let events = match asked_of {
            Ok(events) => events,
            Err(error) => {
                complain(&format!("{}: {error}", automation.name));
                continue;
            }
        };
        // What happens while it is paused is remembered, and not run later.
        let anyone = automation.anyone;
        let mut asked = format!("{} {anyone} {}", trigger.name(), repository.display());
        if let Some(subject) = &automation.subject {
            asked = format!("{asked} {subject}");
        }
        if automation.contains.is_some() || automation.label.is_some() {
            let filters = format!(" {:?} {:?}", automation.contains, automation.label);
            asked.push_str(&filters);
        }
        // Other people who count are a new question: what is open now is past.
        if !automation.from.is_empty() || !automation.except_from.is_empty() {
            let lists = format!(" {:?} {:?}", automation.from, automation.except_from);
            asked.push_str(&lists);
        }
        if !automation.places.is_empty() {
            let places = format!(" {:?}", automation.places);
            asked.push_str(&places);
        }
        let new = store.take_new(&automation.name, &asked, events)?;
        let only = github::Only {
            contains: automation.contains.as_deref(),
            label: automation.label.as_deref(),
            // A watched pull request is what was asked about, and its events are in words.
            subject: automation
                .subject
                .as_deref()
                .filter(|_| trigger != Trigger::Pr),
        };
        let wanted = new
            .into_iter()
            .filter(|event| only.passes(event) && placed(trigger, &automation.places, event));
        for event in wanted.filter(|_| !automation.paused) {
            let mut told = automation.clone();
            told.prompt = format!("{}\n\n{}", told.prompt, event.url);
            run(&told, &event.url)?;
        }
    }
    Ok(())
}

/// Run a past run of `name` again, for what it was given and the time it was for.
pub fn rerun(store: &Store, name: &str, id: &str) -> Result<(), String> {
    let all = store.automations()?;
    let automation = all.into_iter().find(|a| a.name == name);
    let automation = automation.ok_or_else(|| format!("there is no automation {name:?}"))?;
    let runs = store.history()?.runs.remove(name).unwrap_or_default();
    let run = runs.iter().find(|run| run.id == id && !id.is_empty());
    let run = run.ok_or_else(|| format!("{name:?} has no run {id:?}"))?;
    let again = report::retried(automation, run, &TimeZone::system());
    run_now(store, &again, Cause::Manual, run.event.as_deref())
}

/// Run one now; what was made for it besides its agent is put into `made`.
fn start(
    context: &Context,
    store: &Store,
    automation: &Automation,
    made: &mut workspace::Made,
) -> Result<Outcome, String> {
    let directory = &automation.directory;
    // One that runs in the home of a bot is the bot's.
    let owner = bots_of_user().and_then(|bots| Some((bots.of_home(directory)?, bots)));
    // A bot that is off runs none of them.
    if owner.as_ref().is_some_and(|(bot, _)| bot.settings.paused) {
        made.why = Some(tr("The bot is paused.").to_owned());
        return Ok(Outcome::Skipped);
    }
    // Looked at before the check: one that passes once would not pass again at the next attempt.
    let existing = owner.is_none() && !automation.options.new_workspace;
    if existing && index_stays_locked(directory) {
        let busy = "Git is busy in this workspace (.git/index.lock is held). Wait for the other Git operation to finish and try again.";
        made.why = Some(tr(busy).to_owned());
        made.retryable = true;
        return Ok(Outcome::Skipped);
    }
    let precheck = automation.precheck.as_deref();
    let seconds = automation.options.precheck_seconds();
    if let Some(line) = precheck {
        let checked = check(line, &automation.directory, seconds);
        if !checked.passed() {
            made.why = Some(checked.failure(seconds));
            made.checked = Some(checked);
            return Ok(Outcome::Skipped);
        }
    }
    // The window types it into the Home Chat.
    if let Some((owner, _)) = &owner
        && automation.runs_in == RunsIn::Chat
    {
        let key = format!("{}{}", results::RUN_KEY, automation.name);
        ChatResults::new(&owner.home)
            .owe(&key, &automation.prompt)
            .map_err(|error| error.to_string())?;
        return Ok(Outcome::Asked);
    }
    if automation.reuse {
        let last = store
            .history()?
            .runs
            .get(&automation.name)
            .and_then(|runs| {
                runs.iter().rev().find_map(|run| match run.outcome {
                    Outcome::Started(id) => Some(id),
                    _ => None,
                })
            });
        // One whose agent no longer reads is started anew.
        if let Some(id) =
            last.filter(|&id| agent::is_done(context, id) && agent::is_read(context, id))
        {
            agent::give(context, id, &automation.prompt)?;
            return Ok(Outcome::Started(id));
        }
    }
    let mut out = Vec::new();
    // With the agent and model, the soul and the memory of its bot.
    if let Some((mut owner, bots)) = owner {
        let task = Some(automation.prompt.clone());
        let options = &automation.options;
        // An agent of its own starts on its own defaults, not on the bot's model.
        if let Some(agent) = &options.agent
            && *agent != owner.settings.agent
        {
            owner.settings.agent.clone_from(agent);
            owner.settings.model = None;
            owner.settings.effort = None;
        }
        let kind = owner.settings.agent.split(':').next().unwrap_or_default();
        let chosen = match (&options.model, &options.effort) {
            (Some(model), effort) => model_arguments(kind, model, effort.as_deref())
                .map_err(|failure| failure.message)?,
            (None, Some(effort)) => effort_arguments(kind, effort),
            (None, None) => Vec::new(),
        };
        bot::start_with(context, &bots, &owner, directory, task, chosen, &mut out)?;
    } else {
        workspace::start_agent(context, automation, made, &mut out)?;
    }
    let id = String::from_utf8_lossy(&out);
    id.trim()
        .parse()
        .map(Outcome::Started)
        .map_err(|_| "the terminal has no number".to_owned())
}

/// Whether the checkout that `directory` is in has a lock on its index that does not go away. A commit or a staging
/// releases it well within the wait; one of a Git that crashed stays.
///
/// Ported from Orca's `src/main/automations/dispatch/existing-workspace-index-lock.ts` and
/// `src/main/git/source-control/status/status-index-lock-wait.ts` at commit f1b33602821c.
/// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
fn index_stays_locked(directory: &Path) -> bool {
    let asked = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "index.lock"])
        .current_dir(directory)
        .output();
    // A folder that is no checkout has none.
    let Some(told) = asked.ok().filter(|told| told.status.success()) else {
        return false;
    };
    let path = String::from_utf8_lossy(&told.stdout);
    let lock = directory.join(path.trim_end());
    for _ in 0..20 {
        if !lock.exists() {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    lock.exists()
}

/// The key, the signature and the filters of a hook stay with it while it stays one.
fn kept_hook(was: &Automation, mut new: Automation) -> Automation {
    if was.on == Some(Trigger::Webhook) && new.on == was.on {
        new.token.clone_from(&was.token);
        new.old_key.clone_from(&was.old_key);
        new.signature.clone_from(&was.signature);
        if new.filters.is_empty() {
            new.filters.clone_from(&was.filters);
        }
    }
    new
}

/// Change the automation `old` to what the options describe; what they cannot say stays.
pub fn change(
    store: &Store,
    here: &Path,
    old: &str,
    name: &str,
    options: &[&str],
) -> Result<(), String> {
    let was = store.automations()?.into_iter().find(|a| a.name == old);
    let was = was.ok_or_else(|| format!("there is no automation {old:?}"))?;
    let new = checked(here, name, options)?;
    let new = kept_hook(&was, new);
    let new = Automation {
        precheck: was.precheck.clone(),
        grace_minutes: was.grace_minutes,
        reuse: was.reuse,
        paused: was.paused,
        options: was.options,
        ..new
    };
    store.replace(old, new)
}

/// Change `old` into what `options` say, for the editor of the page, which says everything that it can change. What
/// it cannot, who may start it by an event, what of the event counts and where its results go, stays, and so does
/// whether it is paused.
pub fn rewrite(store: &Store, old: &str, name: &str, options: &[&str]) -> Result<(), String> {
    let was = store.automations()?.into_iter().find(|a| a.name == old);
    let was = was.ok_or_else(|| format!("there is no automation {old:?}"))?;
    let new = checked(Path::new("/"), name, options)?;
    let mut new = kept_hook(&was, new);
    if was.on.is_some() && was.on == new.on {
        new.contains.clone_from(&was.contains);
        new.label.clone_from(&was.label);
        new.subject.clone_from(&was.subject);
    }
    let new = Automation {
        paused: was.paused,
        anyone: was.anyone,
        from: was.from,
        except_from: was.except_from,
        runs_in: was.runs_in,
        results_to: was.results_to,
        ..new
    };
    store.replace(old, new)
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    act(&store()?, Context::of_user, here, words, as_json, out)
}

/// The GitHub logins of a list with commas or spaces between them.
pub fn logins(list: &str) -> Result<Vec<String>, String> {
    list.split([',', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            orcxide_core::github_login(word).ok_or_else(|| format!("{word:?} is no GitHub login"))
        })
        .collect()
}

/// The entries of a list with commas or spaces between them.
fn split_list(list: &str) -> Vec<String> {
    let entries = list.split([',', ' ']).filter(|word| !word.is_empty());
    entries.map(str::to_owned).collect()
}

/// The automation that the options of `add` describe.
fn described(here: &Path, name: &str, options: &[&str]) -> Result<Automation, String> {
    let mut automation = Automation {
        name: name.to_owned(),
        schedule: String::new(),
        agent: "claude".to_owned(),
        directory: here.to_path_buf(),
        prompt: String::new(),
        precheck: None,
        grace_minutes: GRACE,
        reuse: false,
        paused: false,
        since: Timestamp::now().as_second(),
        on: None,
        anyone: false,
        from: Vec::new(),
        except_from: Vec::new(),
        token: None,
        once: None,
        subject: None,
        places: ListenedIn::default(),
        contains: None,
        label: None,
        filters: Vec::new(),
        signature: None,
        old_key: None,
        runs_in: RunsIn::New,
        results_to: ResultsTo::Chat,
        options: RunOptions::default(),
        send_to: None,
    };
    let mut react = false;
    let (mut once, mut by) = (false, None);
    let mut words = options.iter();
    while let Some(&option) = words.next() {
        match option {
            "--reuse" => automation.reuse = true,
            "--anyone" => automation.anyone = true,
            "--disabled" => automation.paused = true,
            "--let-react" => react = true,
            "--once" => once = true,
            _ => {
                let value = (*words.next().ok_or_else(usage)?).to_owned();
                match option {
                    "--schedule" => automation.schedule = value,
                    "--on" => on_spec(&mut automation, &value)?,
                    "--contains" => automation.contains = Some(value),
                    "--label" => automation.label = Some(value),
                    "--from" => automation.from = split_list(&value),
                    "--except-from" => automation.except_from = split_list(&value),
                    "--agent" => automation.agent = value,
                    "--runs-in" => {
                        automation.runs_in = match value.as_str() {
                            "new" => RunsIn::New,
                            "chat" => RunsIn::Chat,
                            _ => return Err("--runs-in must be new or chat".to_owned()),
                        };
                    }
                    "--results-to" => results_to(&mut automation, &value)?,
                    "--by" => {
                        let at: Timestamp = value.parse().map_err(|_| {
                            "--by takes a time with its offset, such as 2026-05-01T09:00:00+09:00"
                        })?;
                        by = Some(at.as_second());
                    }
                    "--subject" => automation.subject = Some(value),
                    "--in" => automation.places.within = listed(&value),
                    "--project" => automation.places.projects = listed(&value),
                    "--to" => automation.places.to = listed(&value),
                    "--minutes" => automation.places.minutes = Some(minutes(&value)?),
                    "--cwd" => automation.directory = here.join(value),
                    "--prompt" => automation.prompt = value,
                    "--precheck" => automation.precheck = Some(value),
                    "--grace" => automation.grace_minutes = value.parse().map_err(|_| usage())?,
                    _ if automation.options.take(option, &value)? => {}
                    _ => return Err(usage()),
                }
            }
        }
    }
    // Those of Gmail are addresses; all others are logins of GitHub.
    if automation.on != Some(Trigger::MailReceived) {
        automation.from = logins(&automation.from.join(","))?;
        automation.except_from = logins(&automation.except_from.join(","))?;
    }
    // Results that go nowhere start nothing.
    if react && automation.results_to == ResultsTo::Chat {
        automation.results_to = ResultsTo::React;
    }
    if options.contains(&"--setup") && !automation.options.new_workspace {
        return Err(tr(SETUP_WITHOUT_A_WORKTREE).to_owned());
    }
    if once {
        automation.once = Some(Once { by });
    } else if by.is_some() {
        return Err("--by goes with --once".to_owned());
    }
    Ok(automation)
}

/// What a wait cannot be. Without an event it is a reminder for its deadline.
fn waits(automation: &Automation, once: Once, options: &[&str]) -> Result<(), String> {
    if !automation.schedule.is_empty() {
        return Err("a wait runs once: give --on or --by, not --schedule".to_owned());
    }
    if automation.on.is_none() && once.by.is_none() {
        return Err("a wait needs --on <event> or --by <time>".to_owned());
    }
    if automation.precheck.is_some() || automation.reuse {
        return Err("a wait takes no --precheck or --reuse".to_owned());
    }
    if options.windows(2).any(|pair| pair == ["--runs-in", "new"]) {
        return Err("a wait runs in the bot's Home Chat".to_owned());
    }
    let now = automation.since;
    if once.by.is_some_and(|by| by <= now || by > now + WAIT_MAX) {
        return Err("--by must be a time to come, within a year".to_owned());
    }
    Ok(())
}

/// The length of `--for`, in seconds: `45m`, `2h` or `1h30m`.
fn length(text: &str) -> Option<i64> {
    let (hours, rest) = text
        .split_once('h')
        .map_or(("0", text), |(h, rest)| (h, rest));
    let minutes = match rest {
        "" => "0",
        rest => rest.strip_suffix('m')?,
    };
    let seconds = hours
        .parse::<u32>()
        .ok()
        .zip(minutes.parse::<u32>().ok())
        .map(|(h, m)| i64::from(h) * 3600 + i64::from(m) * 60)?;
    (seconds > 0 && seconds <= WAIT_MAX).then_some(seconds)
}

/// Without `--by` or `--for`, a watch wakes this long after it is made, whatever has happened.
const WATCH_FOR: i64 = 2 * 3600;

/// `watch-pr`: one wait on everything that can need a pull request's next step, as the options of `add` it stands for.
/// Ported from Orca (<https://github.com/stablyai/orca>) at commit 1809e79ac12c:
/// `src/cli/automations/automation-watch-pr.ts`. Copyright (c) 2026 Lovecast Inc., MIT License: see
/// `licenses/orca-MIT.txt`.
fn watch_pr(pr: &str, options: &[&str], now: i64) -> Result<(String, Vec<String>), String> {
    let (repository, number) = watch::pr_ref(pr).ok_or(
        "watch-pr takes one pull request: owner/repo#123 or its https://github.com/owner/repo/pull/123 link",
    )?;
    let pr = format!("{repository}#{number}");
    let (mut name, mut prompt, mut by, mut lasts) = (None, None, None, None);
    let mut others = Vec::new();
    let mut words = options.iter();
    while let Some(&option) = words.next() {
        let value = *words.next().ok_or_else(usage)?;
        match option {
            "--name" => name = Some(value.to_owned()),
            "--prompt" => prompt = Some(value),
            "--by" => by = Some(value.to_owned()),
            "--for" => {
                let seconds = length(value)
                    .ok_or("--for takes a length like 45m, 2h or 1h30m, up to a year")?;
                lasts = Some(seconds);
            }
            _ => others.extend([option.to_owned(), value.to_owned()]),
        }
    }
    if by.is_some() && lasts.is_some() {
        return Err("Use --by or --for, not both".to_owned());
    }
    let by = match by {
        Some(by) => by,
        None => Timestamp::from_second(now + lasts.unwrap_or(WATCH_FOR))
            .map_err(|error| error.to_string())?
            .to_string(),
    };
    let prompt = prompt.map_or_else(
        || {
            format!(
                "Pull request {pr}: whether an event or the deadline woke you, read it fresh with gh (state, \
                 mergeable, checks, unresolved review threads), then say what it needs next."
            )
        },
        |asked| {
            format!(
                "{asked}\n\nIf orcxide says the deadline came first, no event came in time: read {pr} fresh with gh \
                 (state, mergeable, checks) before acting."
            )
        },
    );
    let name = name.unwrap_or_else(|| format!("PR {pr}"));
    let mut added: Vec<String> = [
        "--once",
        "--on",
        "github:pr-watch",
        "--subject",
        &pr,
        "--by",
        &by,
        "--prompt",
        &prompt,
    ]
    .map(str::to_owned)
    .to_vec();
    added.extend(others);
    Ok((name, added))
}

/// Add a wait; only a bot has a chat that it can wake.
fn add_for_bot(
    store: &Store,
    bots: Option<&Bots>,
    here: &Path,
    name: &str,
    options: &[&str],
) -> Result<(), String> {
    // A bot's wait is made in its home, wherever the bot asks from.
    let own = std::env::var(crate::launch::BOT_VARIABLE)
        .ok()
        .and_then(|folder| bots?.get(&folder).ok())
        .filter(|_| options.contains(&"--once"));
    let here = own.as_ref().map_or(here, |bot| bot.home.as_path());
    let automation = checked(here, name, options)?;
    // A bot runs in its home, with its own model.
    if automation.options != RunOptions::default()
        && let Some(bot) = bots.and_then(|b| b.of_home(&automation.directory))
    {
        workspace::not_of_a_bot(&automation.options)
            .map_err(|why| format!("{why} ({})", bot.name))?;
    }
    if automation.once.is_some()
        && bots
            .and_then(|b| b.of_home(&automation.directory))
            .is_none()
    {
        return Err("a wait is of a bot: make it from the bot's home, or give --cwd".to_owned());
    }
    add(store, here, name, options)
}

/// `--on`: the event, and after it Orca's `key=value` filters, a value with blanks in double quotes.
pub(super) fn on_spec(automation: &mut Automation, spec: &str) -> Result<(), String> {
    let (event, mut rest) = spec.split_once(' ').unwrap_or((spec, ""));
    let unknown = || {
        format!(
            "Unknown event {event:?}: one of {}",
            Trigger::ALL.map(|one| one.1).join(", ")
        )
    };
    automation.on = Some(Trigger::named(event).ok_or_else(unknown)?);
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Ok(());
        }
        let wrong = || format!("--on {spec:?}: filters are written key=value");
        let (key, after) = rest.split_once('=').ok_or_else(wrong)?;
        let (value, left) = match after.strip_prefix('"') {
            Some(quoted) => quoted
                .split_once('"')
                .ok_or_else(|| format!("--on {spec:?} needs a closing double quote"))?,
            None => after.split_once(' ').unwrap_or((after, "")),
        };
        // A blank filter would silently widen what starts it.
        if value.trim().is_empty() {
            return Err(format!("--on {spec:?} needs one value for {key}="));
        }
        match key {
            "where" => automation.filters.push(Where::parse(value)?),
            "contains" => automation.contains = Some(value.to_owned()),
            "label" => automation.label = Some(value.to_owned()),
            "subject" => automation.subject = Some(value.to_owned()),
            "in" => automation.places.within = listed(value),
            "project" => automation.places.projects = listed(value),
            "to" => automation.places.to = listed(value),
            "minutes" => automation.places.minutes = Some(minutes(value)?),
            "from" => automation.from = split_list(value),
            "except" => automation.except_from = split_list(value),
            _ => {
                return Err(format!(
                    "--on {spec:?}: use contains=, subject=, from=, except=, label=, in=, project=, to=, minutes= or where="
                ));
            }
        }
        rest = left;
    }
}

/// `--results-to`, with what it names after a colon.
fn results_to(automation: &mut Automation, value: &str) -> Result<(), String> {
    let (to, named) = value
        .split_once(':')
        .map_or((value, None), |(to, named)| (to, Some(named.trim())));
    automation.results_to = match (to, named) {
        ("chat", None) => ResultsTo::Chat,
        ("none", None) => ResultsTo::None,
        ("thread", None) => ResultsTo::Thread,
        ("owner", None) => ResultsTo::Owner,
        ("channel", Some(name)) if !name.is_empty() => ResultsTo::Channel,
        ("linear", Some(key)) if !key.is_empty() => ResultsTo::Linear,
        _ => {
            return Err(
                "--results-to must be chat, thread, owner, none, channel:<name> or linear:<issue>"
                    .to_owned(),
            );
        }
    };
    automation.send_to = named.map(str::to_owned);
    Ok(())
}

/// Whether what the results are to go to is there, and can be given them.
fn fits_sending(automation: &Automation) -> Result<(), String> {
    let name = match automation.results_to {
        ResultsTo::Owner => Some(result_places::OWNER),
        ResultsTo::Channel | ResultsTo::Linear => automation.send_to.as_deref(),
        _ => None,
    };
    let Some(name) = name else {
        return Ok(());
    };
    if automation.runs_in != RunsIn::New || automation.once.is_some() {
        return Err("sending results elsewhere needs --runs-in new, and no --once".to_owned());
    }
    if automation.results_to == ResultsTo::Linear {
        let issue = name.split_once('-').is_some_and(|(team, number)| {
            !team.is_empty()
                && team.chars().all(|c| c.is_ascii_alphanumeric())
                && number.parse::<u64>().is_ok()
        });
        return issue
            .then_some(())
            .ok_or_else(|| format!("{name:?} is not a Linear issue, such as ENG-1"));
    }
    let kept = result_places::Channels::of_user(&automation.directory).names();
    kept.iter()
        .any(|one| one == name)
        .then_some(())
        .ok_or_else(|| {
            format!(
                "the bot has no channel {name:?}: add one with `orcxide bot channel add --bot <bot> {name}`"
            )
        })
}

fn minutes(value: &str) -> Result<u32, String> {
    value
        .parse()
        .map_err(|_| "minutes= takes a number".to_owned())
}

/// The entries of a list written with commas.
fn listed(value: &str) -> Vec<String> {
    let entries = value.split(',').map(str::trim);
    entries
        .filter(|one| !one.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What the filters of Gmail and Calendar need of the event.
fn fits_google(automation: &Automation) -> Result<(), String> {
    let (on, places) = (automation.on, &automation.places);
    let mail = on == Some(Trigger::MailReceived);
    let meeting = on == Some(Trigger::MeetingSoon);
    if !places.to.is_empty() && !mail {
        return Err("to= is for gmail.new_email only".to_owned());
    }
    if places.minutes.is_some() && !meeting {
        return Err("minutes= is for calendar.starting_soon only".to_owned());
    }
    if places
        .minutes
        .is_some_and(|minutes| minutes > google::triggers::MOST_MINUTES)
    {
        return Err("minutes= is at most a day".to_owned());
    }
    if meeting && places.within.len() > 1 {
        return Err("calendar.starting_soon listens on one calendar".to_owned());
    }
    if meeting && !automation.from.is_empty()
        || !automation.except_from.is_empty() && (mail || meeting)
    {
        return Err("from= is for Gmail and GitHub, except= for GitHub only".to_owned());
    }
    // Addresses go into what Gmail is searched with.
    let address = |one: &String| {
        !one.is_empty()
            && one
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "@.-_+".contains(c))
    };
    if mail && !automation.from.iter().chain(&places.to).all(address) {
        return Err("from= and to= name addresses or domains".to_owned());
    }
    if mail
        && automation
            .label
            .as_deref()
            .is_some_and(|label| label.contains('"'))
    {
        return Err("label= names a Gmail label".to_owned());
    }
    Ok(())
}

/// What `in=` and `project=` need of the event.
fn fits_places(automation: &Automation) -> Result<(), String> {
    let (on, places) = (automation.on, &automation.places);
    if !places.projects.is_empty() && !on.is_some_and(Trigger::is_linear) {
        return Err("project= is for Linear events only".to_owned());
    }
    // The one calendar of `calendar.starting_soon` is checked with what else it takes.
    if places.within.is_empty() || on.is_some_and(Trigger::is_google) {
        return Ok(());
    }
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['-', '.'])
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    match on {
        Some(on) if on.is_linear() && places.within.iter().all(|key| plain(key)) => Ok(()),
        Some(on) if on.is_github() && on != Trigger::Pr => {
            let repository = |named: &String| {
                named
                    .split_once('/')
                    .is_some_and(|(owner, repo)| plain(owner) && plain(repo))
            };
            if places.within.iter().all(repository) {
                Ok(())
            } else {
                Err("in= names repositories, as owner/repo".to_owned())
            }
        }
        _ => Err("in= is for events of GitHub (owner/repo) or Linear (team keys)".to_owned()),
    }
}

/// What the filters and the destination of the results need of the event.
fn fits(automation: &Automation) -> Result<(), String> {
    let own = &automation.options;
    if automation.runs_in == RunsIn::Chat
        && (own.agent.is_some() || own.model.is_some() || own.effort.is_some())
        && automation.once.is_none()
        && bots_of_user().is_some_and(|bots| bots.of_home(&automation.directory).is_some())
    {
        return Err("--agent, --model and --effort go with --runs-in new".to_owned());
    }
    let on = automation.on;
    let filtered = automation.contains.is_some() || automation.label.is_some();
    if filtered && on.is_none() {
        return Err("contains= and label= narrow events".to_owned());
    }
    if !automation.filters.is_empty() && on != Some(Trigger::Webhook) {
        return Err("where= is for webhook.call only".to_owned());
    }
    if automation.filters.len() > webhook::MOST_WHERE {
        return Err("a webhook takes at most 8 where= clauses".to_owned());
    }
    let labelled = matches!(on, Some(Trigger::Labeled | Trigger::MailReceived));
    if automation.label.is_some() && !labelled {
        return Err("label= is for github.labeled and gmail.new_email only".to_owned());
    }
    if on.is_some_and(Trigger::is_linear)
        && !(automation.from.is_empty() && automation.except_from.is_empty())
    {
        return Err("from= and except= name GitHub logins: Linear events take none".to_owned());
    }
    fits_google(automation)?;
    fits_places(automation)?;
    fits_sending(automation)?;
    if let Some(subject) = &automation.subject {
        if on == Some(Trigger::WorkflowFinished) {
            return Err("subject= is not for github.workflow_finished".to_owned());
        }
        let fits = match on {
            Some(on) if on.is_linear() => !subject.contains(['#', '/', ' ']),
            Some(on) if on.is_github() => watch::pr_ref(subject).is_some(),
            _ => false,
        };
        if !fits {
            return Err(format!(
                "subject={subject:?} names one issue or pull request (owner/repo#n) or Linear issue (ENG-1)"
            ));
        }
    }
    if automation.results_to == ResultsTo::Thread {
        if !on.is_some_and(Trigger::has_thread) {
            return Err(
                "--results-to thread answers on the event's issue or pull request, so only such an event can start it"
                    .to_owned(),
            );
        }
        if automation.runs_in != RunsIn::New || automation.once.is_some() {
            return Err("--results-to thread needs --runs-in new, and no --once".to_owned());
        }
    }
    Ok(())
}

/// Whether runs can use `agent`: any agent of the catalog or of the user that is not turned off.
fn runnable(agent: &str) -> Result<(), String> {
    // In tests the settings are not those of whoever runs them.
    let agents = if cfg!(test) {
        AgentsConfig::default()
    } else {
        Config::load()?.agents
    };
    let id = agent.split(':').next().unwrap_or(agent);
    if !agents.enabled(agent) {
        return Err(crate::config::disabled_agent(agent));
    }
    let known = AGENTS.iter().any(|one| one.id == id)
        || agents.custom.iter().any(|custom| custom.name == agent);
    if known {
        Ok(())
    } else {
        Err(format!(
            "{agent:?} is not an agent: see `orcxide agent installed`"
        ))
    }
}

/// The automation that the options describe, when it is one that can run.
fn checked(here: &Path, name: &str, options: &[&str]) -> Result<Automation, String> {
    let mut automation = described(here, name, options)?;
    let watches = automation.on == Some(Trigger::Pr);
    if watches && (automation.subject.is_none() || automation.once.is_none()) {
        return Err(
            "github:pr-watch is a wait, with --once and --subject <owner/repo#n>".to_owned(),
        );
    }
    if let Some(subject) = &automation.subject
        && watch::pr_ref(subject).is_none()
    {
        return Err(format!(
            "{subject:?} is not a pull request: owner/repo#n or its link"
        ));
    }
    if let Some(once) = automation.once {
        waits(&automation, once, options)?;
        automation.runs_in = RunsIn::Chat;
    } else if automation.on.is_none() {
        Schedule::parse(&automation.schedule)?;
    } else if !automation.schedule.is_empty() {
        return Err("give --schedule or --on, not both".to_owned());
    }
    fits(&automation)?;
    // It is an argument of the agent: with a `-` in front it would be taken for an option.
    if automation.prompt.trim().is_empty() || automation.prompt.starts_with('-') {
        return Err("give --prompt, a text that does not start with `-`".to_owned());
    }
    let kind = automation.agent.split(':').next().unwrap_or_default();
    automation.options.checked(kind, automation.reuse)?;
    runnable(&automation.agent)?;
    if automation.on == Some(Trigger::Webhook) {
        // It is part of an address.
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("the name of a webhook is letters, digits, `-` and `_`".to_owned());
        }
        automation.token = Some(webhook::token().map_err(|error| error.to_string())?);
    }
    Ok(automation)
}

pub fn add(store: &Store, here: &Path, name: &str, options: &[&str]) -> Result<(), String> {
    let automation = checked(here, name, options)?;
    store.change(|all| {
        if all.iter().any(|a| a.name == automation.name) {
            return Err(format!("there is an automation {name:?} already"));
        }
        all.push(automation);
        Ok(())
    })
}

/// What starts an automation, as `list` says it.
fn described_start(a: &Automation) -> String {
    let started: &str = match a.on {
        Some(on) => on.name(),
        None => &a.schedule,
    };
    let Some(once) = a.once else {
        return started.to_owned();
    };
    let mut words = vec!["once".to_owned()];
    words.extend(Some(started).filter(|s| !s.is_empty()).map(str::to_owned));
    words.extend(a.subject.clone());
    let by = once.by.and_then(|by| Timestamp::from_second(by).ok());
    words.extend(by.map(|by| format!("by {by}")));
    words.join(" ")
}

fn act(
    store: &Store,
    context: impl FnOnce() -> Result<Context, String>,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let find = |name: &str| {
        store
            .automations()?
            .into_iter()
            .find(|a| a.name == name)
            .ok_or_else(|| format!("there is no automation {name:?}"))
    };
    match words[..] {
        ["watch-pr", pr, ref options @ ..] => {
            let (name, options) = watch_pr(pr, options, Timestamp::now().as_second())?;
            let options: Vec<&str> = options.iter().map(String::as_str).collect();
            add_for_bot(store, bots_of_user().as_ref(), here, &name, &options)?;
            writeln!(out, "{name}").map_err(|error| error.to_string())
        }
        ["add", name, ref options @ ..] => {
            add_for_bot(store, bots_of_user().as_ref(), here, name, options)?;
            // A wait is no automation of its own to look after.
            if let Some(bots) = bots_of_user().filter(|_| !options.contains(&"--once")) {
                saved_card(&bots, here, name, false);
            }
            let Some(token) = find(name)?.token else {
                return Ok(());
            };
            let port = webhook::port();
            writeln!(
                out,
                "curl -X POST -H 'Authorization: Bearer {token}' http://127.0.0.1:{port}/hooks/{name}"
            )
            .map_err(|error| error.to_string())
        }
        ["list"] => {
            let mut all = store.automations()?;
            // Shown once, when it is made.
            for automation in &mut all {
                automation.token = None;
                automation.old_key = None;
                if let Some(signature) = &mut automation.signature {
                    signature.secret.clear();
                }
            }
            if as_json {
                return writeln!(out, "{}", json!(all)).map_err(|error| error.to_string());
            }
            all.iter()
                .try_for_each(|a| {
                    let when = described_start(a);
                    let directory = a.directory.display();
                    writeln!(out, "{}\t{when}\t{}\t{directory}", a.name, a.agent)
                })
                .map_err(|error| error.to_string())
        }
        ["remove", name] => {
            find(name)?;
            store.change(|all| {
                all.retain(|a| a.name != name);
                Ok(())
            })
        }
        ["pause" | "resume", name] => {
            store.pause(name, words[0] == "pause", Timestamp::now().as_second())
        }
        ["run", name] => {
            let automation = find(name)?;
            let context = context()?;
            let mut made = workspace::Made::default();
            let outcome = start(&context, store, &automation, &mut made)?;
            writeln!(out, "{}", json!(outcome)).map_err(|error| error.to_string())?;
            record(
                store,
                Some(&context),
                &automation,
                outcome,
                Cause::Manual,
                None,
                made,
            )
        }
        ["runs", name] => {
            find(name)?;
            let runs = store.history()?.runs.remove(name).unwrap_or_default();
            if as_json {
                return writeln!(out, "{}", json!(runs)).map_err(|error| error.to_string());
            }
            runs.iter()
                .try_for_each(|run| {
                    let at = Timestamp::from_second(run.at).map_or_default(|at| {
                        TimeZone::system()
                            .to_datetime(at)
                            .strftime("%F %R")
                            .to_string()
                    });
                    writeln!(out, "{at}\t{}\t{}", json!(run.outcome), run.id)
                })
                .map_err(|error| error.to_string())
        }
        _ => {
            edit::run(store, here, &words, as_json, out)?;
            edited_card(store, here, &words);
            Ok(())
        }
    }
}

/// Say in the chat of a bot that asked for it that an automation was created or edited.
fn saved_card(bots: &Bots, here: &Path, name: &str, updated: bool) {
    let name = name.to_owned();
    bot::card_for_chat(bots, here, CardKind::Automation { name, updated });
}

/// The same after `edit`, under the name the automation has now.
fn edited_card(store: &Store, here: &Path, words: &[&str]) {
    let ["edit", name, ref options @ ..] = *words else {
        return;
    };
    let renamed = options.windows(2).find(|pair| pair[0] == "--name");
    let name = renamed.map_or(name, |pair| pair[1]);
    let all = store.automations().unwrap_or_default();
    if let Some(bots) = bots_of_user()
        && all.iter().any(|a| a.name == name && a.once.is_none())
    {
        saved_card(&bots, here, name, true);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_lock_on_the_index_that_stays_is_seen_from_a_folder_of_the_checkout() {
        let root = std::env::temp_dir().join(format!("orcxide-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("inner")).expect("directory");
        assert!(!super::index_stays_locked(&root));
        let made = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .status();
        assert!(made.expect("git").success());
        assert!(!super::index_stays_locked(&root.join("inner")));
        std::fs::write(root.join(".git/index.lock"), "").expect("locked");
        assert!(super::index_stays_locked(&root.join("inner")));
        let _ = std::fs::remove_dir_all(&root);
    }

    use crate::automations::OldKey;
    use std::time::Instant;

    use orcxide_protocol::{ClientMessage, ConnectError, Frame, RuntimeDirectory, write_frame};

    use super::*;
    use crate::backend::Client;
    use crate::config::AgentsConfig;
    use crate::launch::Launch;

    #[test]
    fn an_automation_is_added_listed_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-auto-cli-{}", std::process::id()));
        let store = Store::new(root.clone());
        let ask = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            let no_daemon = || Err("no daemon here".to_owned());
            act(
                &store,
                no_daemon,
                Path::new("/work"),
                &words,
                false,
                &mut out,
            )
            .map(|()| String::from_utf8(out).expect("text"))
        };
        let add = [
            "add",
            "nightly",
            "--schedule",
            "0 3 * * *",
            "--prompt",
            "tidy up",
        ];
        ask(&add).expect("add");
        assert!(ask(&add).is_err());
        assert!(ask(&["add", "bad", "--schedule", "hourly", "--prompt", "x"]).is_err());
        assert!(ask(&["add", "bad", "--schedule", "0 3 * * *", "--prompt", "-x"]).is_err());
        assert_eq!(
            ask(&["list"]).expect("list"),
            "nightly\t0 3 * * *\tclaude\t/work\n"
        );
        assert_eq!(ask(&["runs", "nightly"]).expect("runs"), "");
        assert!(ask(&["run", "nightly"]).is_err());
        ask(&["add", "triage", "--on", "github:issue", "--prompt", "look"]).expect("event");
        assert!(ask(&["add", "bad", "--on", "github:star", "--prompt", "x"]).is_err());
        assert!(
            ask(&["list"])
                .expect("list")
                .contains("triage\tgithub:issue\t")
        );
        ask(&["remove", "triage"]).expect("remove");
        let shown = ask(&["add", "build", "--on", "webhook", "--prompt", "build"]).expect("hook");
        assert!(shown.contains("/hooks/build"));
        let mut out = Vec::new();
        let none = || Err("no daemon here".to_owned());
        let list = ["list".to_owned()];
        act(&store, none, Path::new("/"), &list, true, &mut out).expect("json");
        assert!(
            String::from_utf8(out)
                .expect("text")
                .contains("\"token\":null")
        );
        ask(&["remove", "build"]).expect("remove");
        ask(&["remove", "nightly"]).expect("remove");
        assert_eq!(ask(&["list"]).expect("list"), "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_automation_is_shown_and_edited_and_a_run_cancelled() {
        let root = std::env::temp_dir().join(format!("orcxide-auto-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let ask = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            let no_daemon = || Err("no daemon here".to_owned());
            let here = Path::new("/work");
            act(&store, no_daemon, here, &words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        let precheck = [
            "add",
            "a",
            "--schedule",
            "0 3 * * *",
            "--prompt",
            "tidy",
            "--precheck",
            "true",
        ];
        ask(&precheck).expect("add");
        assert!(
            ask(&["show", "a"])
                .expect("show")
                .contains("prompt: tidy\nprecheck: true\n")
        );

        let refused = ask(&["edit", "a", "--prompt", "sweep"]).expect_err("refused");
        assert!(refused.contains("the prompt \"tidy\""), "{refused}");
        assert!(
            ask(&["show", "a"])
                .expect("show")
                .contains("prompt: tidy\n")
        );
        ask(&["edit", "a", "--prompt", "sweep", "--force"]).expect("edited");
        // Switching it off writes over nothing.
        ask(&["edit", "a", "--disabled"]).expect("disabled");
        let shown = ask(&["show", "a"]).expect("show");
        assert!(shown.contains("schedule: 0 3 * * *\n") && shown.contains("enabled: false"));
        assert!(shown.contains("precheck: true\n"), "{shown}");
        ask(&[
            "edit",
            "a",
            "--on",
            "github:issue",
            "--name",
            "b",
            "--precheck",
            "",
            "--force",
        ])
        .expect("moved");
        let shown = ask(&["show", "b"]).expect("show");
        assert!(
            shown.contains("on: github:issue") && shown.contains("precheck: -"),
            "{shown}"
        );
        assert!(ask(&["show", "a"]).is_err());

        let run = Run::new(1, Outcome::Started(4), Cause::Manual);
        let id = run.id.clone();
        store.record("b", run).expect("recorded");
        assert!(
            ask(&["runs", "b"])
                .expect("runs")
                .ends_with(&format!("\t{id}\n"))
        );
        let cancel = ["cancel-run", "b", "--run", id.as_str()];
        assert!(ask(&cancel).expect_err("refused").contains("still running"));
        let forced = ["cancel-run", "b", "--run", id.as_str(), "--force"];
        ask(&forced).expect("cancelled");
        let ended = store.history().expect("history").runs["b"][0].ended;
        assert_eq!(ended, Some(Ended::Failed));
        // What is over is left as it is.
        ask(&cancel).expect("left");
        assert!(ask(&["cancel-run", "b", "--run", "0"]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn events_on_github_start_a_run_for_those_who_may_ask() {
        let root = std::env::temp_dir().join(format!("orcxide-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        // A stand-in for `gh`, which answers from a file.
        let script = root.join("gh");
        let body = format!(
            "cd '{}'\ncase \"$1\" in api) cat issues;; pr) cat pulls;; esac\n",
            root.display()
        );
        std::fs::write(&script, body).expect("script");
        let gh = vec!["sh".to_owned(), script.display().to_string()];
        let store = Store::new(root.join("store"));
        for (name, on) in [("triage", "github:issue"), ("fix", "github:checks-failed")] {
            add(&store, &root, name, &["--on", on, "--prompt", "look"]).expect("added");
        }
        let issue =
            |n, who: &str| format!(r#"{{"html_url":"i/{n}","author_association":"{who}"}}"#);
        let pull = |n, fork: bool| {
            format!(
                r#"{{"url":"p/{n}","headRefOid":"a","isCrossRepository":{fork},"statusCheckRollup":[{{"conclusion":"FAILURE"}}]}}"#
            )
        };
        let look = |issues: &[String], pulls: &[String]| {
            std::fs::write(root.join("issues"), format!("[{}]", issues.join(","))).expect("issues");
            std::fs::write(root.join("pulls"), format!("[{}]", pulls.join(","))).expect("pulls");
            let mut started = Vec::new();
            run_events(
                &store,
                &gh,
                |a| a.directory.clone(),
                |a, _| {
                    started.push(format!("{}: {}", a.name, a.prompt));
                    Ok(())
                },
            )
            .expect("looked");
            started
        };
        // What is there at the first look is past.
        let old = issue(1, "OWNER");
        assert_eq!(look(std::slice::from_ref(&old), &[]), Vec::<String>::new());
        // A stranger's issue and a fork's failed checks start nothing.
        let issues = [old, issue(2, "NONE"), issue(3, "COLLABORATOR")];
        assert_eq!(
            look(&issues, &[pull(4, true), pull(5, false)]),
            ["triage: look\n\ni/3", "fix: look\n\np/5"]
        );
        assert_eq!(look(&issues, &[pull(5, false)]), Vec::<String>::new());
        // Nor what happened while it was paused, when it is resumed.
        store.pause("triage", true, 0).expect("paused");
        let more = [issue(6, "MEMBER")];
        assert_eq!(look(&more, &[]), Vec::<String>::new());
        store.pause("triage", false, 0).expect("resumed");
        assert_eq!(look(&more, &[]), Vec::<String>::new());
        // A `gh` that fails for one does not stop the others.
        let failing = format!(
            "cd '{}'\ncase \"$1\" in api) cat issues;; *) exit 1;; esac\n",
            root.display()
        );
        std::fs::write(&script, failing).expect("script");
        std::fs::write(root.join("issues"), format!("[{}]", issue(7, "OWNER"))).expect("issues");
        let mut started = 0;
        run_events(
            &store,
            &gh,
            |a| a.directory.clone(),
            |_, _| {
                started += 1;
                Ok(())
            },
        )
        .expect("looked");
        assert_eq!(started, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Where the agents keep their sessions, with one answer of a model in the session `s1` of Claude Code.
    fn one_answer_kept_in(path: &Path) -> orcxide_core::Roots {
        let mut roots = orcxide_core::Roots::under(&path.join("none"));
        roots.claude = path.join("claude");
        std::fs::create_dir_all(roots.claude.join("projects/p")).expect("directory");
        let answered = json!({"type": "assistant", "timestamp": Timestamp::now().to_string(),
            "requestId": "r", "message": {"id": "m", "model": "claude-sonnet-4-6",
                "usage": {"input_tokens": 100, "output_tokens": 20}}});
        std::fs::write(
            roots.claude.join("projects/p/s1.jsonl"),
            answered.to_string(),
        )
        .expect("transcript");
        roots
    }

    /// What was kept of the run that the test below follows.
    fn reported(run: &Run) {
        assert_eq!(run.answer.as_deref(), Some("All tidy."));
        let usage = run.usage.clone().expect("usage");
        assert_eq!(usage.tokens, 120);
        assert!(usage.cost.is_some_and(|cost| cost.starts_with("$0.00")));
        assert_eq!(run.workspace, Some(PathBuf::from("/")));
    }

    #[test]
    fn the_editor_keeps_what_of_an_event_it_does_not_show() {
        let root = std::env::temp_dir().join(format!("orcxide-rewrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.join("store"));
        let cwd = root.to_string_lossy().into_owned();
        for (name, on) in [
            ("merged", "github.pr_merged contains=fix from=kim"),
            ("hook", "webhook.call where=\"body.action = opened\""),
        ] {
            add(&store, &root, name, &["--prompt", "look", "--on", on]).expect("added");
            let read = || {
                let all = store.automations().expect("read");
                all.into_iter().find(|a| a.name == name).expect("there")
            };
            let was = read();
            let event = was.on.expect("an event").name();
            let words = ["--prompt", "look again", "--cwd", &cwd, "--on", event];
            rewrite(&store, name, name, &words).expect("changed");
            let kept = Automation {
                prompt: "look again".to_owned(),
                since: read().since,
                ..was
            };
            assert_eq!(read(), kept);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_event_automation_takes_orcas_words_and_only_what_passes_starts_it() {
        let root = std::env::temp_dir().join(format!("orcxide-only-when-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.join("store"));
        let add_one = |options: &[&str]| {
            let mut all = vec!["--prompt", "look"];
            all.extend(options);
            add(&store, &root, "merged", &all)
        };
        for wrong in [
            &["--on", "github.pr_merged label=bug"][..],
            &["--on", "github.pr_merged contains="],
            &["--on", "github.pr_merged subject=3"],
            &["--on", "linear.issue_created from=kim"],
            &["--schedule", "0 3 * * *", "--contains", "x"],
            &["--on", "github.pr_merged where=\"body.a = b\""],
            &["--on", "webhook where=\"query.a = b\""],
            &["--on", "github.deploy_finished", "--results-to", "thread"],
            &["--schedule", "0 3 * * *", "--results-to", "thread"],
            &[
                "--on",
                "github.pr_merged",
                "--results-to",
                "thread",
                "--runs-in",
                "chat",
            ],
        ] {
            assert!(add_one(wrong).is_err(), "{wrong:?}");
        }
        add_one(&[
            "--on",
            "github.pr_merged contains=\"fix the build\" from=kim",
        ])
        .expect("added");
        let script = root.join("gh.sh");
        std::fs::write(&script, format!("cat '{}'\n", root.join("pulls").display()))
            .expect("script");
        let gh = vec!["sh".to_owned(), script.display().to_string()];
        let pull = |number: u32, title: &str| {
            format!(
                r#"{{"html_url":"https://github.com/o/r/pull/{number}","merged_at":"x","title":"{title}","user":{{"login":"kim"}}}}"#
            )
        };
        let look = |pulls: &[String]| {
            std::fs::write(root.join("pulls"), format!("[{}]", pulls.join(","))).expect("pulls");
            let mut started = Vec::new();
            run_events(
                &store,
                &gh,
                |a| a.directory.clone(),
                |_, url| {
                    started.push(url.to_owned());
                    Ok(())
                },
            )
            .expect("looked");
            started
        };
        assert_eq!(look(&[pull(1, "Fix the build")]), Vec::<String>::new());
        assert_eq!(
            look(&[pull(2, "Fix the Build again"), pull(3, "Docs")]),
            ["https://github.com/o/r/pull/2"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_call_starts_only_with_its_key_signature_and_filters() {
        let root = std::env::temp_dir().join(format!("orcxide-hook-calls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.join("store"));
        let options = [
            "--prompt",
            "look",
            "--on",
            "webhook.call where=\"body.action = opened\"",
        ];
        add(&store, &root, "hook", &options).expect("added");
        let key = store.automations().expect("read")[0]
            .token
            .clone()
            .expect("a key");
        let call = |key: &str, body: &str| Call {
            name: "hook".to_owned(),
            key: key.to_owned(),
            body: body.as_bytes().to_vec(),
            ..Call::default()
        };
        let mut started = 0;
        let mut send = |call: Call| {
            let admitted = admit(&store, &call, 100).expect("read");
            if admitted {
                called(&store, &call, 100, |_| {
                    started += 1;
                    Ok(())
                })
                .expect("taken");
            }
            (admitted, started)
        };
        let opened = "{\"action\":\"opened\"}";
        assert_eq!(send(call("wrong", opened)), (false, 0));
        assert_eq!(send(call(&key, "{}")), (true, 0));
        assert_eq!(send(call(&key, opened)), (true, 1));
        store.pause("hook", true, 0).expect("paused");
        assert_eq!(send(call(&key, opened)), (true, 1));
        let states: Vec<CallState> = store
            .calls("hook")
            .expect("read")
            .iter()
            .map(|line| line.state)
            .collect();
        assert_eq!(
            states,
            [
                CallState::Refused,
                CallState::Ignored,
                CallState::Started,
                CallState::Paused
            ]
        );
        // A rotated key works only while it was asked to.
        let mut rotated = store.automations().expect("read").remove(0);
        rotated.token = Some("new".to_owned());
        rotated.old_key = Some(OldKey {
            key: key.clone(),
            until: 200,
        });
        assert!(rotated.takes_key(&key, 199) && rotated.takes_key("new", 500));
        assert!(!rotated.takes_key(&key, 200));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_a_run_prints_is_kept_until_its_agent_is_done() {
        let path = std::env::temp_dir().join(format!("orcxide-collect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let directory = RuntimeDirectory::new(path.clone());
        let places = Places {
            registry: path.join("registry.json"),
            worktrees: path.join("worktrees"),
        };
        let served = directory.clone();
        let daemon = thread::spawn(move || orcxide_daemon::serve(&served, places));
        let deadline = Instant::now() + Duration::from_secs(10);
        let client = loop {
            match Client::connect(&directory) {
                Ok(client) => break client,
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        let roots = one_answer_kept_in(&path);
        let context = Context {
            client,
            directory: directory.clone(),
            trusting: None,
            agents: AgentsConfig::default(),
            launches: vec![Launch {
                directory: None,
                id: None,
                key: None,
                name: "talker".to_owned(),
                program: PathBuf::from("sh"),
                arguments: vec!["-c".to_owned(), "echo said this; sleep 60".to_owned()],
                head: 0,
                environment: Vec::new(),
                mcp_servers: Vec::new(),
                prompt: None,
                host: None,
                custom: None,
            }],
            program: "true".to_owned(),
            roots: Some(roots),
        };
        let store = Store::new(path.join("store"));
        let mut out = Vec::new();
        agent::start_in(&context, Path::new("/"), &["talker"], |_| Ok(()), &mut out)
            .expect("started");
        let id: u64 = String::from_utf8_lossy(&out)
            .trim()
            .parse()
            .expect("number");
        let automation: Automation = serde_json::from_str(
            r#"{"name":"a","schedule":"* * * * *","agent":"claude","directory":"/","prompt":"p",
                "precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        record(
            &store,
            Some(&context),
            &automation,
            Outcome::Started(id),
            Cause::Manual,
            None,
            workspace::Made::default(),
        )
        .expect("recorded");
        let run = || store.history().expect("history").runs["a"][0].clone();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !store
            .output(&run().id)
            .is_some_and(|said| said.contains("said this"))
        {
            assert!(Instant::now() < deadline, "nothing was kept");
            thread::sleep(Duration::from_millis(20));
            collect_with(&context, &store, None).expect("collected");
        }
        assert_eq!(run().ended, None);
        let status = agent::status_file(&context, id).expect("status");
        std::fs::write(crate::status::session_file(&status), "s1").expect("session");
        std::fs::write(status.with_extension("said"), r#"{"Reply":"All tidy."}"#).expect("said");
        // The terminal is closed before the agent says it is done: what it printed stays.
        let (mut session, _events) = context.client.attach(id, terminal::SIZE).expect("attached");
        session.close();
        while context.client.sessions().expect("sessions").contains(&id) {
            assert!(Instant::now() < deadline, "not closed");
            thread::sleep(Duration::from_millis(20));
        }
        collect_with(&context, &store, None).expect("collected");
        assert_eq!(run().ended, Some(Ended::Closed));
        assert!(store.output(&run().id).expect("kept").contains("said this"));
        reported(&run());
        assert_eq!(store.unfinished().expect("runs"), []);

        let mut stream = orcxide_protocol::connect(&directory).expect("connect");
        write_frame(&mut stream, &Frame::message(&ClientMessage::Stop)).expect("stop");
        daemon.join().expect("thread").expect("serve");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_deadline_can_be_moved_and_an_automation_become_a_wait() {
        let root = std::env::temp_dir().join(format!("orcxide-rewait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.join("automations"));
        let soon = |seconds| {
            Timestamp::from_second(Timestamp::now().as_second() + seconds)
                .expect("time")
                .to_string()
        };
        add(
            &store,
            &root,
            "again",
            &["--schedule", "0 9 * * *", "--prompt", "p"],
        )
        .expect("added");
        let edit = |name: &str, options: &[&str]| {
            let mut words = vec!["edit", name];
            words.extend(options);
            edit::run(&store, &root, &words, false, &mut Vec::new())
        };
        let later = soon(600);
        let refused = edit("again", &["--once", "--by", &later]).expect_err("lost");
        assert!(refused.contains("removed after its one run"), "{refused}");
        edit("again", &["--once", "--by", &later, "--force"]).expect("a wait");
        let refused = edit("again", &["--once", "--by", &soon(900)]).expect_err("lost");
        assert!(refused.contains("the deadline"), "{refused}");
        edit("again", &["--prompt", "q", "--force"]).expect("kept its deadline");
        assert!(edit("again", &["--by", &soon(900), "--force"]).is_ok());
        assert!(edit("again", &["--schedule", "0 9 * * *", "--force"]).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_wait_runs_once_on_its_time_or_event_and_is_gone() {
        let root = std::env::temp_dir().join(format!("orcxide-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bots = Bots::new(root.join("bots"));
        let settings = orcxide_core::BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let scout = bots.create("Scout", settings).expect("made");
        let store = Store::new(root.join("automations"));
        let add = |name: &str, options: &[&str]| {
            add_for_bot(&store, Some(&bots), &scout.home, name, options)
        };
        let soon = |seconds| {
            Timestamp::from_second(Timestamp::now().as_second() + seconds)
                .expect("time")
                .to_string()
        };
        // What is not a wait, or is of no bot.
        assert!(add("x", &["--once", "--prompt", "p"]).is_err());
        assert!(add("x", &["--by", &soon(60), "--prompt", "p"]).is_err());
        assert!(add("x", &["--once", "--by", &soon(-60), "--prompt", "p"]).is_err());
        assert!(
            add(
                "x",
                &[
                    "--once",
                    "--by",
                    &soon(60),
                    "--runs-in",
                    "new",
                    "--prompt",
                    "p"
                ]
            )
            .is_err()
        );
        assert!(
            add(
                "x",
                &[
                    "--on",
                    "github:pr-watch",
                    "--subject",
                    "o/r#1",
                    "--prompt",
                    "p"
                ]
            )
            .is_err()
        );
        let there = [
            "--once",
            "--by",
            &soon(60),
            "--prompt",
            "p",
            "--cwd",
            "/tmp",
        ];
        assert!(add("x", &there).is_err());

        add(
            "stretch",
            &["--once", "--by", &soon(60), "--prompt", "Remind me."],
        )
        .expect("added");
        let (name, options) =
            watch_pr("https://github.com/o/r/pull/3", &["--for", "45m"], 1_000).expect("watch");
        assert_eq!(name, "PR o/r#3");
        assert!(options.contains(&"1970-01-01T01:01:40Z".to_owned()));
        assert!(watch_pr("o/r#3", &["--for", "0m"], 0).is_err());
        assert!(watch_pr("o/r#3", &["--for", "1h", "--by", "x"], 0).is_err());

        let now = Timestamp::now().as_second();
        assert_eq!(store.due_waits(now).expect("read"), []);
        let due = store.due_waits(now + 61).expect("read");
        assert_eq!(due.len(), 1);
        let results = ChatResults::new(&scout.home);
        wake(&store, &bots, &due[0], Cause::Scheduled).expect("woken");
        // A second claim, as of a deadline and an event at once, finds nothing.
        wake(&store, &bots, &due[0], Cause::Event).expect("claimed already");
        let owed = results.owed();
        assert_eq!(owed.len(), 1);
        assert_eq!(
            owed[0].words,
            "Remind me.\n\n[orcxide: This is your wait \"stretch\": the time it was set for came. The wait is over and \
             gone.]"
        );
        assert_eq!(store.automations().expect("read"), []);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_event_is_listened_for_where_in_and_project_say() {
        let root = std::env::temp_dir().join(format!("orcxide-places-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let made = |spec: &str| checked(&root, "a", &["--on", spec, "--prompt", "look"]);
        let github = made("github.pr_pushed in=o/a,o/b").expect("repositories");
        assert_eq!(github.places.within, ["o/a", "o/b"]);
        let linear = made("linear.mentioned in=EN project=\"Apollo 2\"").expect("teams");
        let event = |team: &str, project: &str| github::Event {
            url: format!("https://linear.app/a/issue/{team}-1/t"),
            projects: vec![project.to_owned()],
            ..github::Event::default()
        };
        let passes = |team, project| {
            placed(
                Trigger::LinearMentioned,
                &linear.places,
                &event(team, project),
            )
        };
        assert!(passes("en", "apollo 2"));
        assert!(!passes("OPS", "Apollo 2"));
        assert!(!passes("EN", "Gemini"));
        for wrong in [
            "github.pr_pushed in=EN",
            "github.pr_pushed in=-o/r",
            "github.pr_pushed project=Apollo",
            "linear.mentioned in=o/r",
            "webhook.call in=o/r",
        ] {
            assert!(made(wrong).is_err(), "{wrong}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_rule_of_gmail_or_calendar_takes_its_own_filters_only() {
        let root = std::env::temp_dir().join(format!("orcxide-rules-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let made = |spec: &str| checked(&root, "a", &["--on", spec, "--prompt", "look"]);
        let mail =
            made("gmail.new_email from=a@example.com,example.org to=me@example.net label=Bills")
                .expect("mail");
        assert_eq!(mail.from, ["a@example.com", "example.org"]);
        assert_eq!(mail.places.to, ["me@example.net"]);
        let meeting =
            made("calendar.starting_soon minutes=15 in=team@example.com").expect("meeting");
        assert_eq!(meeting.places.minutes, Some(15));
        for wrong in [
            "gmail.new_email minutes=5",
            "gmail.new_email from=a(b)",
            "gmail.new_email except=a@example.com",
            "calendar.starting_soon minutes=1441",
            "calendar.starting_soon to=a@example.com",
            "calendar.starting_soon in=a,b",
            "github.pr_opened minutes=5",
            "github.pr_opened from=a@example.com",
        ] {
            assert!(made(wrong).is_err(), "{wrong}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_run_can_use_any_agent_of_the_catalog() {
        assert!(runnable("gemini").is_ok());
        assert!(runnable("claude:work").is_ok());
        assert!(runnable("nobody").is_err());
    }
}
