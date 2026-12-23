//! `orcxide github ...`.

use std::io::Write;
use std::path::Path;

use serde_json::json;

use super::usage;
use crate::github::items::{Act, act, feedback, list};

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
                        json!({"number": i.number, "title": i.title, "url": i.url, "kind": i.kind.name(), "checks": i.checks.name()})
                    })
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            items
                .iter()
                .try_for_each(|i| {
                    let (kind, checks) = (i.kind.name(), i.checks.name());
                    writeln!(out, "{kind}\t{}\t{checks}\t{}", i.number, i.title)
                })
                .map_err(|error| error.to_string())
        }
        ["approve", number] => {
            let number = number.parse().map_err(|_| usage())?;
            act(here, number, Act::Approve)
        }
        ["merge", number, ref options @ ..] => {
            let how = match options {
                [] => Act::Merge,
                ["--auto"] => Act::AutoMerge,
                _ => return Err(usage()),
            };
            let number = number.parse().map_err(|_| usage())?;
            act(here, number, how)
        }
        ["feedback", number] => {
            let number = number.parse().map_err(|_| usage())?;
            write!(out, "{}", feedback(here, number)?).map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}
