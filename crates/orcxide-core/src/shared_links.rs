// The paths a project shares with its new worktrees and the exclude rules that keep the links out of commits follow
// Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/workspaces/linked-paths/worktree-symlinks.ts
//   src/main/git/worktrees/content-paths/shared-link-excludes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Links from a new worktree into the primary checkout.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::git;

const START: &str = "# >>> orcxide shared directory links >>>";
const END: &str = "# <<< orcxide shared directory links <<<";

/// Link each of `paths`, relative to the checkout, from `primary` into `worktree`. Gives the directories that were
/// linked and what failed. What is missing in the primary checkout or there already is left.
pub fn link(primary: &Path, worktree: &Path, paths: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut directories, mut problems) = (Vec::new(), Vec::new());
    for path in paths {
        let Some(relative) = crate::config::inside(path) else {
            problems.push(format!("{path}: not a path inside the project"));
            continue;
        };
        let (source, target) = (primary.join(&relative), worktree.join(&relative));
        // A link to what is not there would dangle.
        let Ok(found) = fs::metadata(&source) else {
            continue;
        };
        if target.symlink_metadata().is_ok() || !contained(worktree, &target) {
            continue;
        }
        let made = target
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| std::os::unix::fs::symlink(&source, &target));
        match made {
            Ok(()) if found.is_dir() => {
                directories.extend(relative.to_str().map(str::to_owned));
            }
            Ok(()) => {}
            Err(error) => problems.push(format!("{}: {error}", target.display())),
        }
    }
    (directories, problems)
}

/// Whether writing at `target` stays in `worktree`: a link of the checkout must not lead out of it.
pub fn contained(worktree: &Path, target: &Path) -> bool {
    let inside = || {
        let existing = target.parent()?.ancestors().find(|a| a.exists())?;
        let root = worktree.canonicalize().ok()?;
        Some(existing.canonicalize().ok()?.starts_with(root))
    };
    inside() == Some(true)
}

fn ignored(checkout: &Path, path: &str) -> bool {
    git::run(checkout, &["check-ignore", "--quiet", "--", path]).is_ok()
}

/// Whether what ignores `path` is not a `.gitignore` of the checkout: a rule of the user's own.
fn ignored_by_the_user(primary: &Path, path: &str) -> bool {
    git::run(primary, &["check-ignore", "--verbose", "--", path]).is_ok_and(|said| {
        let source = said.split(':').next().unwrap_or_default();
        !source.ends_with(".gitignore")
    })
}

fn exclude_file(checkout: &Path) -> Option<PathBuf> {
    let common = git::run(
        checkout,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()?;
    let file = PathBuf::from(common.trim_end_matches('\n'))
        .join("info")
        .join("exclude");
    // Replace what a linked exclude points at, not the link.
    Some(file.canonicalize().unwrap_or(file))
}

/// The text of the file, and the rules of the block of orcxide in it.
fn read(file: &Path) -> io::Result<(String, Vec<String>)> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let rules = block(&text).map_or_else(Vec::new, |(start, end)| {
        let lines = text[start..end].lines();
        let rules = lines.filter(|line| line.starts_with('/') || line.starts_with("!/"));
        rules.map(str::to_owned).collect()
    });
    Ok((text, rules))
}

/// Where the block is, its markers and the line break after it with it. Only rules may be between them, so that a
/// damaged block never takes lines of the user with it.
fn block(text: &str) -> Option<(usize, usize)> {
    let start = text.find(START)?;
    let mut at = start;
    for (number, line) in text[start..].split_inclusive('\n').enumerate() {
        at += line.len();
        let line = line.trim_end_matches(['\n', '\r']);
        if number > 0 && line == END {
            return Some((start, at));
        }
        if number > 0 && !line.starts_with('/') && !line.starts_with("!/") {
            return None;
        }
    }
    None
}

fn write(file: &Path, text: &str, rules: &[String]) -> io::Result<()> {
    let mut made = String::new();
    if !rules.is_empty() {
        made.push_str(START);
        for rule in rules {
            let _ = write!(made, "\n{rule}");
        }
        let _ = writeln!(made, "\n{END}");
    }
    let next = if let Some((start, end)) = block(text) {
        format!("{}{made}{}", &text[..start], &text[end..])
    } else {
        let separator = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{text}{separator}{made}")
    };
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let beside = file.with_extension("orcxide-new");
    fs::write(&beside, next)?;
    if let Ok(metadata) = fs::metadata(file) {
        fs::set_permissions(&beside, metadata.permissions())?;
    }
    fs::rename(&beside, file)
}

fn escaped(path: &str) -> String {
    let mut escaped = String::new();
    for c in path.chars() {
        if ['\\', '*', '?', '[', ']', ' '].contains(&c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// The path that a rule of the block is about.
fn path_of(rule: &str) -> String {
    let rule = rule.trim_start_matches('!');
    let rule = rule.strip_prefix('/').unwrap_or(rule);
    let mut chars = rule.strip_suffix('/').unwrap_or(rule).chars();
    let mut path = String::new();
    while let Some(c) = chars.next() {
        path.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    path
}

/// A rule `name/` of `.gitignore` leaves a link of that name to be added by `git add -A`: exclude the links to
/// directories that the primary checkout ignores.
pub fn exclude(primary: &Path, worktree: &Path, links: &[String]) -> io::Result<()> {
    let shared: Vec<&String> = links
        .iter()
        .filter(|link| !link.contains(['\n', '\r']))
        .filter(|link| !ignored(worktree, link) && ignored(primary, link))
        .collect();
    let Some(file) = exclude_file(worktree).filter(|_| !shared.is_empty()) else {
        return Ok(());
    };
    // Negating a rule of the user's own would show the directory again.
    let added: Vec<String> = shared
        .iter()
        .flat_map(|link| {
            let rule = format!("/{}", escaped(link));
            let negated = (!ignored_by_the_user(primary, link)).then(|| format!("!{rule}/"));
            [Some(rule), negated]
        })
        .flatten()
        .collect();
    let (text, mut rules) = read(&file)?;
    for rule in added {
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    write(&file, &text, &rules)
}

/// Drop the rules that no linked worktree holds the link of any more.
pub fn drop_unused(repository: &Path) -> io::Result<()> {
    let Some(file) = exclude_file(repository) else {
        return Ok(());
    };
    let (text, rules) = read(&file)?;
    if rules.is_empty() {
        return Ok(());
    }
    let worktrees = crate::worktree::list(repository).map_err(io::Error::other)?;
    let held = |rule: &String| {
        let path = path_of(rule);
        worktrees.iter().skip(1).any(|worktree| {
            let found = worktree.path.join(&path).symlink_metadata();
            found.is_ok_and(|found| found.is_symlink())
        })
    };
    let kept: Vec<String> = rules.iter().filter(|rule| held(rule)).cloned().collect();
    if kept.len() < rules.len() {
        write(&file, &text, &kept)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_replaced_and_a_damaged_one_left_alone() {
        let text = format!("a\n{START}\n/x\n!/x/\n{END}\nb\n");
        assert_eq!(
            block(&text).map(|(s, e)| (&text[..s], &text[e..])),
            Some(("a\n", "b\n"))
        );
        assert_eq!(block(&format!("{START}\nmine\n{END}\n")), None);
        assert_eq!(block(&format!("{START}\n/x\n")), None);
        assert_eq!(path_of(&format!("!/{}/", escaped("a b[1]"))), "a b[1]");
    }
}
