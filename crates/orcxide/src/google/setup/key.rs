// The Google app key, taken as it lands in the Downloads directory, ported from Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/main/google/google-key-download-watch.ts
//   src/main/google/google-setup-engine-key-watch.ts
//   src/main/google/google-setup-engine-key-target.ts
//   src/renderer/src/components/bots/google/use-capture-google-key.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A key downloaded in a tab of the setup is imported and removed; one downloaded in the person's own browser is
//! imported and stays. orcxide's browser saves into the Downloads directory, so that one place is looked at.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::super::client_file;
use super::{Mode, Run, Status, Step};
use crate::google::store::Client;
use crate::google::{Host, now};
use crate::i18n::tr;

/// A file older than the run by more than this is a key of an earlier setup.
const CLOCK_SLACK_MS: i64 = 2_000;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The key is this computer's Google app now.
    Arrived,
    /// A download of the setup's own tab that isn't the key: the run records it and the bot is told.
    Refused(String),
    /// A file of the person's own browser that isn't the key: said on the card.
    Shown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The folder of the bot.
    pub bot: String,
    pub run: String,
    pub outcome: Outcome,
}

impl Event {
    fn of(run: &Run, outcome: Outcome) -> Self {
        Self {
            bot: run.bot.clone(),
            run: run.id.clone(),
            outcome,
        }
    }
}

/// A file named as Google names a key.
#[derive(Debug)]
struct Found {
    path: PathBuf,
    size: u64,
    modified: i64,
}

impl Found {
    const fn is_of(&self, run: &Run) -> bool {
        self.modified >= run.started_at - CLOCK_SLACK_MS
    }

    fn text(&self) -> Option<String> {
        fs::read_to_string(&self.path).ok()
    }
}

/// `client_secret_<id>.json`; a repeat download adds " (1)" before `.json`.
fn key_name(name: &str) -> bool {
    name.strip_prefix("client_secret_")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|id| !id.is_empty())
}

/// The files of `dir` that are named as keys, the newest first.
fn found(dir: &Path) -> std::io::Result<Vec<Found>> {
    let mut found: Vec<Found> = fs::read_dir(dir)?
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(key_name))
        .filter_map(|entry| {
            let info = fs::metadata(entry.path())
                .ok()
                .filter(fs::Metadata::is_file)?;
            let since = info.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(Found {
                path: entry.path(),
                size: info.len(),
                modified: i64::try_from(since.as_millis()).ok()?,
            })
        })
        .collect();
    found.sort_by_key(|file| std::cmp::Reverse(file.modified));
    Ok(found)
}

/// Whether the run's key comes from a tab that the bot drives.
fn of_a_tab(run: &Run) -> bool {
    run.awaits_key() && run.mode != Mode::GuideBrowser && run.browser_page_id.is_some()
}

/// Whether the person downloads the run's key in their own browser.
fn of_the_person(run: &Run) -> bool {
    run.awaits_key() && run.mode == Mode::GuideBrowser
}

fn on_client_step(run: &Run) -> bool {
    matches!(run.status(Step::Client), Status::Active | Status::NeedsUser)
}

/// What to say to the run that is on the key step, when only one is.
fn to_the_sole(runs: &[&Run], reason: &str) -> Vec<Event> {
    let mut on_step = runs.iter().filter(|run| on_client_step(run));
    match (on_step.next(), on_step.next()) {
        (Some(run), None) => vec![Event::of(run, Outcome::Refused(reason.to_owned()))],
        _ => Vec::new(),
    }
}

/// The run that a key of `project` is for, or what to say and to whom.
fn target<'a>(runs: &[&'a Run], project: Option<&str>) -> Result<&'a Run, Vec<Event>> {
    let Some(project) = project else {
        let reason = "the downloaded key doesn't name a Google Cloud project.";
        return Err(to_the_sole(runs, reason));
    };
    let exact: Vec<&Run> = runs
        .iter()
        .copied()
        .filter(|run| run.project_id.as_deref() == Some(project))
        .collect();
    match exact.as_slice() {
        [only] => Ok(only),
        [] => {
            let mut on_step = runs.iter().filter(|run| on_client_step(run));
            let (Some(only), None) = (on_step.next(), on_step.next()) else {
                return Err(Vec::new());
            };
            let reason = only.project_id.as_deref().map_or_else(
                || "this setup hasn't recorded a Google Cloud project ID yet.".to_owned(),
                |own| format!("the key is for project {project}, not {own}."),
            );
            Err(vec![Event::of(only, Outcome::Refused(reason))])
        }
        several => {
            let reason = format!("more than one setup is waiting on project {project}.");
            Err(several
                .iter()
                .filter(|run| on_client_step(run))
                .map(|run| Event::of(run, Outcome::Refused(reason.clone())))
                .collect())
        }
    }
}

/// A key is looked at once, until the runs that wait for it change.
fn stamp(file: &Found, runs: &[&Run]) -> String {
    let mut of: Vec<String> = runs
        .iter()
        .map(|run| {
            format!(
                "{}:{}",
                run.id,
                run.project_id.as_deref().unwrap_or_default()
            )
        })
        .collect();
    of.sort();
    let path = file.path.display();
    format!("{path}:{}:{}:{}", file.size, file.modified, of.join(","))
}

fn too_large() -> String {
    tr("This file is too large to be your team's Google app file.").to_owned()
}

/// A key that a tab of a setup downloaded: imported for its run and removed.
fn take_of_a_tab(host: &Host, file: &Found, runs: &[&Run]) -> Vec<Event> {
    if file.size > MAX_BYTES {
        return to_the_sole(runs, &too_large());
    }
    // Gone or being replaced: the next look reads it.
    let Some(text) = file.text() else {
        return Vec::new();
    };
    let client = match client_file::parse(&text, now()) {
        Ok(client) => client,
        Err(why) => return to_the_sole(runs, &why),
    };
    let run = match target(runs, client.project_id.as_deref()) {
        Ok(run) => run,
        Err(said) => return said,
    };
    if let Err(why) = host.import_client(&text) {
        return vec![Event::of(run, Outcome::Refused(why))];
    }
    if let Err(error) = fs::remove_file(&file.path) {
        eprintln!("orcxide: could not delete the imported key download: {error}");
    }
    vec![Event::of(run, Outcome::Arrived)]
}

/// A key that the person downloaded themselves: it stays where it is.
fn take_of_the_person(host: &Host, file: &Found, runs: &[&Run]) -> Option<Event> {
    let text = (file.size <= MAX_BYTES).then(|| file.text()).flatten();
    let project = text
        .as_deref()
        .and_then(|text| client_file::parse(text, now()).ok())
        .and_then(|client: Client| client.project_id);
    let exact: Vec<&Run> = runs
        .iter()
        .copied()
        .filter(|run| project.is_some() && run.project_id == project)
        .collect();
    let run = match (exact.as_slice(), runs) {
        ([only], _) | ([], [only]) => *only,
        _ => return None,
    };
    let outcome = match text {
        None if file.size > MAX_BYTES => Outcome::Shown(too_large()),
        None => return None,
        Some(text) => match host.import_client(&text) {
            Ok(_) => Outcome::Arrived,
            Err(why) => Outcome::Shown(why),
        },
    };
    Some(Event::of(run, outcome))
}

/// Look in `dir` for the keys that `runs` wait for. `seen` keeps what was looked at.
pub fn take(host: &Host, dir: &Path, runs: &[Run], seen: &mut BTreeSet<String>) -> Vec<Event> {
    let tabs: Vec<&Run> = runs.iter().filter(|run| of_a_tab(run)).collect();
    let own: Vec<&Run> = runs.iter().filter(|run| of_the_person(run)).collect();
    if tabs.is_empty() && own.is_empty() {
        return Vec::new();
    }
    let files = match found(dir) {
        Ok(files) => files,
        // Nothing has been downloaded yet.
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(_) => return unwatchable(&tabs, &own, seen),
    };
    let mut events = Vec::new();
    // The oldest first, as they landed.
    for file in files.iter().rev() {
        for (waiting, of_a_tab) in [(&tabs, true), (&own, false)] {
            let waiting: Vec<&Run> = waiting
                .iter()
                .copied()
                .filter(|run| file.is_of(run))
                // A run whose key just arrived takes no other.
                .filter(|run| {
                    !events.iter().any(|event: &Event| {
                        event.run == run.id && event.outcome == Outcome::Arrived
                    })
                })
                .collect();
            if waiting.is_empty() || !file.path.exists() || !seen.insert(stamp(file, &waiting)) {
                continue;
            }
            if of_a_tab {
                events.extend(take_of_a_tab(host, file, &waiting));
            } else {
                events.extend(take_of_the_person(host, file, &waiting));
            }
        }
    }
    events
}

/// The directory can't be read: each run is told once.
fn unwatchable(tabs: &[&Run], own: &[&Run], seen: &mut BTreeSet<String>) -> Vec<Event> {
    let server = "orcxide can't watch this server's Downloads folder for the downloaded key. Use Import a key file \
                  instead.";
    let tabs = tabs
        .iter()
        .filter(|run| on_client_step(run))
        .map(|run| Event::of(run, Outcome::Refused(server.to_owned())));
    let here = tr("orcxide can't watch your Downloads folder. Add the file instead.");
    let own = own
        .iter()
        .map(|run| Event::of(run, Outcome::Shown(here.to_owned())));
    tabs.chain(own)
        .filter(|event| seen.insert(format!("unwatchable:{}", event.run)))
        .collect()
}

/// The newest key of `dir` that is newer than the one that is saved, for Done on the key step: the watch only
/// sees what lands while the card is there.
pub fn newer(host: &Host, dir: &Path, run: &Run) -> Option<String> {
    let saved = host
        .store
        .client()
        .ok()
        .flatten()
        .map(|client| client.saved_at);
    let files = found(dir).ok()?;
    files
        .into_iter()
        .filter(|file| file.is_of(run) && file.size <= MAX_BYTES)
        .filter(|file| saved.is_none_or(|saved| file.modified > saved))
        .find_map(|file| {
            let text = file.text()?;
            let client = client_file::parse(&text, now()).ok()?;
            let fits = run.project_id.is_none() || client.project_id == run.project_id;
            fits.then_some(text)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::tests::host;

    fn key(project: &str) -> String {
        format!(
            r#"{{"installed":{{"client_id":"c.apps.googleusercontent.com","client_secret":"s","project_id":"{project}"}}}}"#
        )
    }

    fn waiting(mode: Mode) -> Run {
        let mut run = Run {
            id: "r".to_owned(),
            bot: "scout".to_owned(),
            mode,
            project_id: Some("mine".to_owned()),
            browser_page_id: Some("page".to_owned()),
            ..Run::default()
        };
        run.steps.entry(Step::Client).or_default().status = Status::Active;
        run
    }

    #[test]
    fn a_tabs_key_is_taken_and_removed_and_the_persons_stays() {
        let (google, _) = host("google-key-watch", |_, _, _| {
            ("404 Not Found", serde_json::Value::Null)
        });
        let dir = std::env::temp_dir().join(format!("orcxide-keys-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("directory");
        let other = dir.join("client_secret_1.json");
        fs::write(&other, key("theirs")).expect("written");
        let mut seen = BTreeSet::new();
        let tab = [waiting(Mode::DoItForMe)];
        let said = take(&google, &dir, &tab, &mut seen);
        let reason = "the key is for project theirs, not mine.".to_owned();
        assert_eq!(said, [Event::of(&tab[0], Outcome::Refused(reason))]);
        assert_eq!(take(&google, &dir, &tab, &mut seen), []);
        assert!(newer(&google, &dir, &tab[0]).is_none());

        let mine = dir.join("client_secret_2 (1).json");
        fs::write(&mine, key("mine")).expect("written");
        let own = [waiting(Mode::GuideBrowser)];
        assert!(newer(&google, &dir, &own[0]).is_some());
        let said = take(&google, &dir, &own, &mut BTreeSet::new());
        assert_eq!(said.last(), Some(&Event::of(&own[0], Outcome::Arrived)));
        assert!(mine.exists());
        let said = take(&google, &dir, &tab, &mut seen);
        assert_eq!(said, [Event::of(&tab[0], Outcome::Arrived)]);
        assert!(!mine.exists() && other.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
