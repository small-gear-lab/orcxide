//! `orcxide automation ...`, and the starting of what is due.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::Places;
use serde_json::json;

use super::agent::{self, Context};
use super::usage;
use crate::automations::{Automation, GRACE, Outcome, Run, Schedule, Store, passes};

/// How often the daemon looks for what is due.
const TICK: Duration = Duration::from_secs(20);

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
    loop {
        thread::sleep(TICK);
        let done = store().and_then(|store| {
            let now = Timestamp::now().as_second();
            for automation in store.take_due(now, &TimeZone::system())? {
                let outcome = Context::of_user()
                    .and_then(|context| start(&context, &store, &automation))
                    .unwrap_or_else(Outcome::Failed);
                store.record(&automation.name, Run { at: now, outcome })?;
            }
            Ok(())
        });
        if let Err(error) = done {
            // Nothing can be done when standard error is gone.
            let _ = writeln!(std::io::stderr(), "orcxide: automations: {error}");
        }
    }
}

/// Run one now.
fn start(context: &Context, store: &Store, automation: &Automation) -> Result<Outcome, String> {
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
    let words = [automation.agent.as_str(), "--", automation.prompt.as_str()];
    agent::start_in(context, &automation.directory, &words, &mut out)?;
    let id = String::from_utf8_lossy(&out);
    id.trim()
        .parse()
        .map(Outcome::Started)
        .map_err(|_| "the terminal has no number".to_owned())
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    act(&store()?, Context::of_user, here, words, as_json, out)
}

fn add(store: &Store, here: &Path, name: &str, options: &[&str]) -> Result<(), String> {
    let (pairs, rest) = options.as_chunks::<2>();
    let reuse = match rest {
        [] => false,
        ["--reuse"] => true,
        _ => return Err(usage()),
    };
    let mut automation = Automation {
        name: name.to_owned(),
        schedule: String::new(),
        agent: "claude".to_owned(),
        directory: here.to_path_buf(),
        prompt: String::new(),
        precheck: None,
        grace_minutes: GRACE,
        reuse,
        since: Timestamp::now().as_second(),
    };
    for [option, value] in pairs {
        let value = (*value).to_owned();
        match *option {
            "--schedule" => automation.schedule = value,
            "--agent" => automation.agent = value,
            "--cwd" => automation.directory = PathBuf::from(here).join(value),
            "--prompt" => automation.prompt = value,
            "--precheck" => automation.precheck = Some(value),
            "--grace" => automation.grace_minutes = value.parse().map_err(|_| usage())?,
            _ => return Err(usage()),
        }
    }
    Schedule::parse(&automation.schedule)?;
    // It is an argument of the agent: with a `-` in front it would be taken for an option.
    if automation.prompt.trim().is_empty() || automation.prompt.starts_with('-') {
        return Err("give --prompt, a text that does not start with `-`".to_owned());
    }
    // Other agents do not take a prompt as an argument.
    let agent = automation.agent.split(':').next();
    if !matches!(agent, Some("claude" | "codex")) {
        return Err("automations run claude or codex".to_owned());
    }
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
        ["add", name, ref options @ ..] => add(store, here, name, options),
        ["list"] => {
            let all = store.automations()?;
            if as_json {
                return writeln!(out, "{}", json!(all)).map_err(|error| error.to_string());
            }
            all.iter()
                .try_for_each(|a| {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{}",
                        a.name,
                        a.schedule,
                        a.agent,
                        a.directory.display()
                    )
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
        ask(&["remove", "nightly"]).expect("remove");
        assert_eq!(ask(&["list"]).expect("list"), "");
        let _ = std::fs::remove_dir_all(&root);
    }
}
