//! `orcxide skill ...`.

use std::io::{BufRead, IsTerminal as _, Write};
use std::path::{Path, PathBuf};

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
    act(&roots, here, &words, as_json, out, &mut at_the_terminal)
}

/// Ask a person at the terminal; none where nobody is there to answer.
fn at_the_terminal(question: &str) -> Option<bool> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !std::io::stderr().is_terminal() {
        return None;
    }
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer).ok()?;
    Some(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// Write the skill of this program where `reader` looks; one that is there is brought up to date.
fn install(roots: &SkillRoots, places: &[bundled::Place]) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for place in places {
        let backups = bundled::backups(roots);
        if let Some(kept) = bundled::write(place, &backups).map_err(|error| error.to_string())? {
            eprintln!("Old copy moved to: {}", kept.display());
        }
        written.push(place.directory.clone());
    }
    Ok(written)
}

/// Go on only if nothing that was changed by hand is replaced, or the caller agrees to it.
fn agreed(
    roots: &SkillRoots,
    places: &[bundled::Place],
    force: bool,
    ask: &mut dyn FnMut(&str) -> Option<bool>,
) -> Result<(), String> {
    let changed: Vec<String> = places
        .iter()
        .filter(|place| place.action == bundled::Action::Modified)
        .map(|place| place.directory.join("SKILL.md").display().to_string())
        .collect();
    if force || changed.is_empty() {
        return Ok(());
    }
    let lost = format!(
        "This replaces the changes made by hand to {}. Each changed copy is moved to {} first.",
        changed.join(", "),
        bundled::backups(roots).display()
    );
    match ask(&format!("{lost}\nReplace them?")) {
        Some(true) => Ok(()),
        Some(false) => Err("Nothing was done.".to_owned()),
        None => Err(format!(
            "Nothing was done. {lost} Pass --force to do it anyway."
        )),
    }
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
    ask: &mut dyn FnMut(&str) -> Option<bool>,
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
            let force = options.contains(&"--force");
            let options: Vec<&str> = options
                .iter()
                .copied()
                .filter(|o| *o != "--force")
                .collect();
            // Claude Code reads its own directory; Codex and others the shared one.
            let directories: Vec<PathBuf> = reader(&options)?
                .map_or_else(
                    || vec![Reader::Claude, Reader::Shared],
                    |reader| vec![reader],
                )
                .into_iter()
                .map(|reader| roots.of(reader).to_path_buf())
                .collect();
            let places = bundled::plan(&[&bundled::BUNDLED[0]], &directories);
            // Asked once for all of them, before any is written.
            agreed(roots, &places, force, ask)?;
            for written in install(roots, &places)? {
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
    fn a_skill_changed_by_hand_is_replaced_only_when_agreed_to() {
        let root =
            std::env::temp_dir().join(format!("orcxide-cli-skill-hand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let roots = SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        };
        let mut out = Vec::new();
        let mut run = |words: &[&str], answer: Option<bool>| {
            let mut asked = Vec::new();
            let done = act(&roots, &root, words, false, &mut out, &mut |question| {
                asked.push(question.to_owned());
                answer
            });
            (done, asked)
        };
        let (done, asked) = run(&["install-cli"], None);
        assert!(done.is_ok() && asked.is_empty(), "nothing to lose");
        let mine = roots.claude.join("orcxide-cli/SKILL.md");
        std::fs::write(&mine, "mine").expect("written");
        let other = roots.shared.join("orcxide-cli/SKILL.md");
        std::fs::remove_file(&other).expect("removed");
        let (done, asked) = run(&["install-cli"], None);
        let refusal = done.expect_err("nobody to ask");
        assert!(refusal.contains("--force") && refusal.contains(&mine.display().to_string()));
        assert_eq!(asked.len(), 1);
        assert!(run(&["install-cli"], Some(false)).0.is_err());
        assert_eq!(std::fs::read_to_string(&mine).expect("read"), "mine");
        assert!(!other.exists(), "nothing at all was written");
        assert!(run(&["install-cli"], Some(true)).0.is_ok());
        assert_ne!(std::fs::read_to_string(&mine).expect("read"), "mine");
        std::fs::write(&mine, "mine").expect("written");
        let (done, asked) = run(&["install-cli", "--force", "--for", "claude"], None);
        assert!(done.is_ok() && asked.is_empty());
        assert_ne!(std::fs::read_to_string(&mine).expect("read"), "mine");
        let _ = std::fs::remove_dir_all(&root);
    }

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
        act(
            &roots,
            &root,
            &["install-cli"],
            false,
            &mut out,
            &mut |_| None,
        )
        .expect("install");
        act(
            &roots,
            &root,
            &["install-cli"],
            false,
            &mut out,
            &mut |_| None,
        )
        .expect("again");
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
