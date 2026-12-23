//! `orcxide github ...`.

use std::io::Write;
use std::path::Path;

use serde_json::json;

use super::usage;
use crate::github::items::{feedback, list};

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            let items = list(here)?;
            if as_json {
                let list: Vec<_> = items
                    .iter()
                    .map(|i| {
                        json!({"number": i.number, "title": i.title, "url": i.url, "pull": i.pull, "checks": i.checks.name()})
                    })
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            items
                .iter()
                .try_for_each(|i| {
                    let kind = if i.pull { "pr" } else { "issue" };
                    writeln!(
                        out,
                        "{kind}\t{}\t{}\t{}",
                        i.number,
                        i.checks.name(),
                        i.title
                    )
                })
                .map_err(|error| error.to_string())
        }
        ["feedback", number] => {
            let number = number.parse().map_err(|_| usage())?;
            write!(out, "{}", feedback(here, number)?).map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}
