//! `orcxide skill ...`.

use std::io::Write;
use std::path::Path;

use orcxide_core::{Reader, Skill, SkillRoots, add_skill, remove_skill, skills};
use serde_json::json;

use super::{bundled, usage};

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

/// Write the skill of this program where `reader` looks; one that is there is brought up to date.
fn install(roots: &SkillRoots, reader: Reader) -> std::io::Result<std::path::PathBuf> {
    let skill = [&bundled::BUNDLED[0]];
    let places = bundled::plan(&skill, &[roots.of(reader).to_path_buf()]);
    for place in &places {
        if let Some(kept) = bundled::write(place, &bundled::backups(roots))? {
            eprintln!("Old copy moved to: {}", kept.display());
        }
    }
    Ok(roots.of(reader).join(bundled::BUNDLED[0].name))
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
        ["install-cli", options @ ..] => {
            // Claude Code reads its own directory; Codex and others the shared one.
            let readers = reader(options)?.map_or_else(
                || vec![Reader::Claude, Reader::Shared],
                |reader| vec![reader],
            );
            for reader in readers {
                let written = install(roots, reader).map_err(|error| error.to_string())?;
                writeln!(out, "{}", written.display()).map_err(|error| error.to_string())?;
            }
            Ok(())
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
                // And only in the folders that skills are installed into.
                .filter(|s| s.path.parent() == Some(roots.of(s.reader)))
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

#[cfg(test)]
mod tests {
    use super::*;

    const OF_THIS_PROGRAM: &str = include_str!("SKILL.md");

    #[test]
    fn the_skill_of_this_program_is_installed_and_names_only_its_commands() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-skill-{}", std::process::id()));
        let roots = SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        };
        let mut out = Vec::new();
        act(&roots, &root, &["install-cli"], false, &mut out).expect("install");
        act(&roots, &root, &["install-cli"], false, &mut out).expect("again");
        let found = skills(&roots, None);
        let names: Vec<_> = found.iter().map(|s| (s.name.as_str(), s.reader)).collect();
        assert_eq!(
            names,
            // By the name of the folder they are in, as in Orca.
            [
                ("orcxide-cli", Reader::Shared),
                ("orcxide-cli", Reader::Claude)
            ]
        );
        assert!(
            found[0]
                .description
                .starts_with("Operate orcxide-managed worktrees")
        );
        for line in OF_THIS_PROGRAM.lines() {
            let Some((_, command)) = line.split_once("ORCXIDE ") else {
                continue;
            };
            let word = command
                .split([' ', '`', ')', '|'])
                .next()
                .unwrap_or_default();
            if line.starts_with("ORCXIDE ") || line.starts_with("id=$(ORCXIDE ") {
                assert!(crate::cli::COMMANDS.contains(&word), "{line}");
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
