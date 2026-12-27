// Naming a workspace after the first request follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/source-control/ai/naming/branch-name-from-work.ts
//   src/main/agent-hooks/first-work/first-work-branch-rename.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A workspace that was made without a name is called after a creature of the sea, and its branch is renamed after
//! the first request an agent gets in it.

mod creatures;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use creatures::CREATURES;

use crate::Error;
use crate::git::run;

/// How many words of a proposed name are kept.
const WORDS: usize = 4;

/// A name for a new workspace that `taken` does not know.
#[must_use]
pub fn creature_name(taken: impl Fn(&str) -> bool) -> String {
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.subsec_nanos() ^ now.subsec_micros());
    let start = usize::try_from(start).unwrap_or_default();
    let mut numbers = std::iter::once(None).chain((2..).map(Some));
    loop {
        let number = numbers.next().flatten();
        let names = (0..CREATURES.len()).map(|at| {
            let name = CREATURES[(start % CREATURES.len() + at) % CREATURES.len()];
            number.map_or_else(|| name.to_owned(), |n: usize| format!("{name}-{n}"))
        });
        if let Some(name) = names.into_iter().find(|name| !taken(name)) {
            return name;
        }
    }
}

/// Whether a branch is still one of [`creature_name`].
fn is_creature(branch: &str) -> bool {
    let leaf = branch.rsplit('/').next().unwrap_or(branch);
    let base = leaf
        .rsplit_once('-')
        .filter(|(_, number)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map_or(leaf, |(base, _)| base);
    CREATURES.iter().any(|c| c.eq_ignore_ascii_case(base))
}

/// The request for a name of the work that `first` asks for.
#[must_use]
pub fn branch_name_request(first: &str) -> String {
    format!(
        "Generate a short git branch name that summarizes the coding task described below.\n\
         Output ONLY the branch name on a single line, nothing else.\n\nUser request:\n{}",
        first.trim()
    )
}

/// What a model answered, as a short name in kebab case; empty when nothing of it can be used.
#[must_use]
pub fn branch_slug(answer: &str) -> String {
    let lower = answer.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(WORDS)
        .collect::<Vec<_>>()
        .join("-")
}

/// The name a workspace is shown by, for the branch `branch`.
#[must_use]
pub fn humanized(branch: &str) -> String {
    let leaf = branch.rsplit('/').next().unwrap_or(branch);
    let joined = leaf
        .split('-')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut letters = joined.chars();
    letters
        .next()
        .map_or_default(|first| first.to_uppercase().chain(letters).collect())
}

/// The branch of `worktree` when it may still be renamed: it has the name it was made with, and was not published.
///
/// # Errors
///
/// When `git` cannot tell.
pub fn renameable_branch(worktree: &Path) -> Result<Option<String>, Error> {
    let current = run(worktree, &["branch", "--show-current"])?;
    let current = current.trim();
    if current.is_empty() || !is_creature(current) {
        return Ok(None);
    }
    let local = format!("refs/heads/{current}");
    let upstream = run(worktree, &["for-each-ref", "--format=%(upstream)", &local])?;
    // Pushed without following it.
    let remote = format!("refs/remotes/*/{current}");
    let pushed = run(worktree, &["for-each-ref", "--format=%(refname)", &remote])?;
    let published = !upstream.trim().is_empty() || !pushed.trim().is_empty();
    Ok((!published).then(|| current.to_owned()))
}

/// Rename the branch of `worktree` to `slug`, or to `slug` with a number when that is taken. The new name, or
/// nothing when the branch may no longer be renamed.
///
/// # Errors
///
/// When `git` refuses.
pub fn rename_branch(worktree: &Path, slug: &str) -> Result<Option<String>, Error> {
    let Some(current) = renameable_branch(worktree)? else {
        return Ok(None);
    };
    let free = |name: &str| {
        let local = format!("refs/heads/{name}");
        run(worktree, &["for-each-ref", "--format=%(refname)", &local])
            .map(|found| found.trim().is_empty())
    };
    let prefix = current.rsplit_once('/').map(|(prefix, _)| prefix);
    for number in 1..=20 {
        let leaf = if number == 1 {
            slug.to_owned()
        } else {
            format!("{slug}-{number}")
        };
        let name = prefix.map_or_else(|| leaf.clone(), |prefix| format!("{prefix}/{leaf}"));
        if free(&name)? {
            run(worktree, &["branch", "-m", &current, &name])?;
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Give the branch of another repository of a task folder the name `to` that the workspace got, when it still has
/// the one the workspace had, was not published and `to` is free. Whether it was renamed.
///
/// # Errors
///
/// When `git` refuses.
pub fn rename_along(checkout: &Path, from: &str, to: &str) -> Result<bool, Error> {
    let found = run(
        checkout,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/heads/{to}"),
        ],
    )?;
    if renameable_branch(checkout)?.as_deref() != Some(from) || !found.trim().is_empty() {
        return Ok(false);
    }
    run(checkout, &["branch", "-m", from, to])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_becomes_a_short_name() {
        assert_eq!(
            branch_slug("`Fix the Login bug, please`\n"),
            "fix-the-login-bug"
        );
        assert_eq!(branch_slug("修正"), "");
        assert_eq!(humanized("me/fix-login-bug"), "Fix login bug");
        assert!(is_creature("Nautilus") && is_creature("me/nautilus-3"));
        assert!(!is_creature("fix-nautilus") && !is_creature("main"));
        let first = creature_name(|_| false);
        assert!(CREATURES.contains(&first.as_str()));
        let numbered = creature_name(|name| !name.contains('-'));
        assert!(numbered.ends_with("-2"), "{numbered}");
    }

    #[test]
    fn only_an_unpublished_branch_with_its_first_name_is_renamed() {
        let root = std::env::temp_dir().join(format!("orcxide-first-work-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let git = |arguments: &[&str]| run(&root, arguments).expect("git");
        git(&["init", "--quiet", "--initial-branch=Nautilus"]);
        git(&["config", "user.email", "demo@example.com"]);
        git(&["config", "user.name", "Demo"]);
        git(&["commit", "--quiet", "--allow-empty", "-m", "Start"]);
        git(&["branch", "fix-login"]);
        let renamed = rename_branch(&root, "fix-login").expect("renamed");
        assert_eq!(renamed.as_deref(), Some("fix-login-2"));
        // It has a name of its own now.
        assert_eq!(rename_branch(&root, "other").expect("kept"), None);
        git(&["checkout", "--quiet", "-b", "Coral"]);
        git(&["update-ref", "refs/remotes/origin/Coral", "HEAD"]);
        assert_eq!(rename_branch(&root, "other").expect("published"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
