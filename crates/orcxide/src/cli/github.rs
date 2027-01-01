//! `orcxide github ...`.

use std::io::Write;
use std::path::Path;

use serde_json::json;

use super::usage;
use crate::github::Gh;
use crate::github::items::{Act, act, feedback, list};
use crate::github::query::Filter;

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let gh = &Gh::new(&Gh::program(), here.to_path_buf());
    match words[..] {
        ["list"] => {
            // More at once than a page of the window holds.
            let filter = Filter {
                per_page: 50,
                ..Filter::default()
            };
            let items = list(gh, &filter, None)?.items;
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
            act(gh, number, Act::Approve)
        }
        ["merge", number, ref options @ ..] => {
            let how = match options {
                [] => Act::Merge(None),
                ["--auto"] => Act::AutoMerge,
                _ => return Err(usage()),
            };
            let number = number.parse().map_err(|_| usage())?;
            act(gh, number, how)
        }
        ["feedback", number] => {
            let number = number.parse().map_err(|_| usage())?;
            write!(out, "{}", feedback(gh, number)?).map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}
