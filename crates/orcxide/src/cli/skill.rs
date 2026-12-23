//! `orcxide skill ...`.

use std::io::Write;
use std::path::Path;

use orcxide_core::{Reader, Skill, SkillRoots, add_skill, remove_skill, skills};
use serde_json::json;

use super::usage;

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let roots = SkillRoots::of_user().ok_or("there is no home directory")?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    act(&roots, here, &words, as_json, out)
}

/// The reader named by `--for`.
fn reader(options: &[&str]) -> Result<Option<Reader>, String> {
    match options {
        [] => Ok(None),
        ["--for", name] => Reader::named(name).map(Some).ok_or_else(usage),
        _ => Err(usage()),
    }
}

fn act(
    roots: &SkillRoots,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    match words {
        ["list"] => {
            let found = skills(roots, Some(here));
            if as_json {
                let list: Vec<_> = found
                    .iter()
                    .map(|s| {
                        json!({"name": s.name, "description": s.description, "path": s.path, "for": s.reader.name(), "project": s.of_project})
                    })
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            found
                .iter()
                .try_for_each(|s| {
                    writeln!(out, "{}\t{}\t{}", s.name, s.reader.name(), s.path.display())
                })
                .map_err(|error| error.to_string())
        }
        ["add", directory, options @ ..] => {
            let reader = reader(options)?.unwrap_or(Reader::Claude);
            let added = add_skill(roots, &here.join(directory), reader)
                .map_err(|error| error.to_string())?;
            writeln!(out, "{}", added.display()).map_err(|error| error.to_string())
        }
        ["remove", name, options @ ..] => {
            let wanted = reader(options)?;
            // Only those of the user: what a repository holds is changed with git.
            let found: Vec<Skill> = skills(roots, None)
                .into_iter()
                .filter(|s| s.name == *name && wanted.is_none_or(|r| r == s.reader))
                .collect();
            match found.as_slice() {
                [] => Err(format!("there is no skill {name:?} of yours")),
                [skill] => remove_skill(skill).map_err(|error| error.to_string()),
                _ => Err("there are several of this name: say which with --for".to_owned()),
            }
        }
        _ => Err(usage()),
    }
}
