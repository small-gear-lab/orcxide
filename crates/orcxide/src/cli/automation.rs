//! `orcxide automation ...`, and the starting of what is due.

use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::thread;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::Places;
use serde_json::json;

use super::agent::{self, Context};
use super::{bot, usage};
use crate::automations::{Automation, GRACE, Outcome, Run, Schedule, Store, passes};
use crate::github::{self, Trigger};
use crate::launch::bots_of_user;
use crate::webhook;

/// How often the daemon looks for what is due.
const TICK: Duration = Duration::from_secs(20);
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
            run_due(&store)?;
            if tick == 0 {
                run_events(&store)?;
            }
            Ok(())
        });
        if let Err(error) = done {
            complain(&error);
        }
    }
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
        let found = |name: &str| {
            let all = store().and_then(|store| store.automations()).ok()?;
            all.into_iter()
                .find(|a| a.name == name && a.on == Some(Trigger::Webhook) && !a.paused)
        };
        webhook::serve(&listener, &|name| found(name)?.token, &mut |name| {
            let done = found(name)
                .ok_or_else(|| "it is gone".to_owned())
                .and_then(|automation| run_now(&store()?, &automation));
            if let Err(error) = done {
                complain(&format!("{name}: {error}"));
            }
        });
    });
    true
}

fn complain(error: &str) {
    // Nothing can be done when standard error is gone.
    let _ = writeln!(std::io::stderr(), "orcxide: automations: {error}");
}

fn run_now(store: &Store, automation: &Automation) -> Result<(), String> {
    let outcome = Context::of_user()
        .and_then(|context| start(&context, store, automation))
        .unwrap_or_else(Outcome::Failed);
    let at = Timestamp::now().as_second();
    store.record(&automation.name, Run { at, outcome })
}

fn run_due(store: &Store) -> Result<(), String> {
    let now = Timestamp::now().as_second();
    for automation in store.take_due(now, &TimeZone::system())? {
        run_now(store, &automation)?;
    }
    Ok(())
}

fn run_events(store: &Store) -> Result<(), String> {
    for automation in store.automations()? {
        let Some(trigger) = automation.on else {
            continue;
        };
        // A bot's home is no repository: its events are those of the project it is bound to.
        let repository = bots_of_user()
            .and_then(|bots| bots.of_home(&automation.directory))
            .and_then(|bot| bot.settings.project)
            .unwrap_or_else(|| automation.directory.clone());
        // One repository that cannot be asked about does not stop the others.
        let events = match github::ask(trigger, &repository, automation.anyone) {
            Ok(events) => events,
            Err(error) => {
                complain(&format!("{}: {error}", automation.name));
                continue;
            }
        };
        // What happens while it is paused is remembered, and not run later.
        let new = store.take_new(&automation.name, events)?;
        for event in new.into_iter().filter(|_| !automation.paused) {
            let mut told = automation.clone();
            told.prompt = format!("{}\n\n{}", told.prompt, event.url);
            run_now(store, &told)?;
        }
    }
    Ok(())
}

/// Run one now.
fn start(context: &Context, store: &Store, automation: &Automation) -> Result<Outcome, String> {
    let directory = &automation.directory;
    // One that runs in the home of a bot is the bot's.
    let owner = bots_of_user().and_then(|bots| Some((bots.of_home(directory)?, bots)));
    // A bot that is off runs none of them.
    if owner.as_ref().is_some_and(|(bot, _)| bot.settings.paused) {
        return Ok(Outcome::Skipped);
    }
    let precheck = automation.precheck.as_deref();
    if precheck.is_some_and(|check| !passes(check, &automation.directory)) {
        return Ok(Outcome::Skipped);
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
        if let Some(id) = last.filter(|&id| agent::is_done(context, id)) {
            agent::give(context, id, &automation.prompt)?;
            return Ok(Outcome::Started(id));
        }
    }
    let mut out = Vec::new();
    // With the agent and model, the soul and the memory of its bot.
    if let Some((owner, bots)) = owner {
        let task = Some(automation.prompt.clone());
        bot::start_as(context, &bots, &owner, directory, task, &mut out)?;
    } else {
        let words = [automation.agent.as_str(), "--", automation.prompt.as_str()];
        agent::start_in(context, directory, &words, |_| Ok(()), &mut out)?;
    }
    let id = String::from_utf8_lossy(&out);
    id.trim()
        .parse()
        .map(Outcome::Started)
        .map_err(|_| "the terminal has no number".to_owned())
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
    let token = if new.on == Some(Trigger::Webhook) {
        was.token.clone().or_else(|| new.token.clone())
    } else {
        None
    };
    let new = Automation {
        precheck: was.precheck.clone(),
        grace_minutes: was.grace_minutes,
        reuse: was.reuse,
        paused: was.paused,
        token,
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
        token: None,
    };
    let mut words = options.iter();
    while let Some(&option) = words.next() {
        match option {
            "--reuse" => automation.reuse = true,
            "--anyone" => automation.anyone = true,
            _ => {
                let value = (*words.next().ok_or_else(usage)?).to_owned();
                match option {
                    "--schedule" => automation.schedule = value,
                    "--on" => {
                        let trigger = Trigger::named(&value);
                        automation.on = Some(trigger.ok_or_else(usage)?);
                    }
                    "--agent" => automation.agent = value,
                    "--cwd" => automation.directory = here.join(value),
                    "--prompt" => automation.prompt = value,
                    "--precheck" => automation.precheck = Some(value),
                    "--grace" => automation.grace_minutes = value.parse().map_err(|_| usage())?,
                    _ => return Err(usage()),
                }
            }
        }
    }
    Ok(automation)
}

/// The automation that the options describe, when it is one that can run.
fn checked(here: &Path, name: &str, options: &[&str]) -> Result<Automation, String> {
    let mut automation = described(here, name, options)?;
    if automation.on.is_none() {
        Schedule::parse(&automation.schedule)?;
    } else if !automation.schedule.is_empty() {
        return Err("give --schedule or --on, not both".to_owned());
    }
    // It is an argument of the agent: with a `-` in front it would be taken for an option.
    if automation.prompt.trim().is_empty() || automation.prompt.starts_with('-') {
        return Err("give --prompt, a text that does not start with `-`".to_owned());
    }
    // Other agents do not take a prompt as an argument.
    let agent = automation.agent.split(':').next();
    if !matches!(agent, Some("claude" | "codex")) {
        return Err("automations run claude or codex".to_owned());
    }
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
        ["add", name, ref options @ ..] => {
            add(store, here, name, options)?;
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
            }
            if as_json {
                return writeln!(out, "{}", json!(all)).map_err(|error| error.to_string());
            }
            all.iter()
                .try_for_each(|a| {
                    let when = a.on.map_or_else(|| a.schedule.as_str(), |on| on.name());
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
            let outcome = start(&context()?, store, &automation)?;
            let at = Timestamp::now().as_second();
            writeln!(out, "{}", json!(outcome)).map_err(|error| error.to_string())?;
            store.record(name, Run { at, outcome })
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
                    writeln!(out, "{at}\t{}", json!(run.outcome))
                })
                .map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
