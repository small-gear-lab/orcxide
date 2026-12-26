//! `orcxide tracker ...`.

use std::io::Write;

use serde_json::json;

use super::usage;
use crate::github::trackers::{Change, Tracker, change, list, states};

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

pub fn run(words: &[String], as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let failed = |error: std::io::Error| error.to_string();
    match words[..] {
        ["list"] => {
            let (tickets, errors) = list(&environment, crate::github::trackers::Preset::Assigned);
            if as_json {
                let found: Vec<_> = tickets
                    .iter()
                    .map(|t| {
                        json!({"tracker": t.tracker.name(), "key": t.key, "title": t.title, "url": t.url, "state": t.state})
                    })
                    .collect();
                writeln!(out, "{}", json!(found)).map_err(failed)?;
            } else {
                for t in &tickets {
                    let name = t.tracker.name();
                    writeln!(
                        out,
                        "{name}\t{}\t{}\t{}\t{}",
                        t.key, t.state, t.title, t.url
                    )
                    .map_err(failed)?;
                }
            }
            errors
                .is_empty()
                .then_some(())
                .ok_or_else(|| errors.join("\n"))
        }
        ["states", tracker, key] => states(Tracker::of(tracker)?, key, &environment)?
            .iter()
            .try_for_each(|state| writeln!(out, "{state}").map_err(failed)),
        [what @ ("move" | "comment" | "title"), tracker, key, said] => {
            let wanted = match what {
                "move" => Change::State(said),
                "comment" => Change::Comment(said),
                _ => Change::Title(said),
            };
            change(Tracker::of(tracker)?, key, wanted, &environment)
        }
        _ => Err(usage()),
    }
}
