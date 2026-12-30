// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/right-sidebar/source-control/sync/use-base-refs.ts
//   src/renderer/src/components/right-sidebar/source-control/panel/panel-dialogs.tsx
// and the base of a pull request (commit ff0a65441):
//   src/shared/source-control/decisions/source-control-base-ref-resolution.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The base that was chosen for one workspace, in place of the one that is worked out. It is kept in the configuration
//! of the repository, under the branch of the workspace, so that everything that compares reads the same.

use std::path::Path;

use crate::git::{self, Error, Git};

const KEY: &str = "orcxidecomparebase";
/// The branch that the open pull request of the branch goes into.
const REVIEW: &str = "orcxidereviewbase";

/// The key of the branch that is checked out in `top`; none when none is.
fn key(git: &dyn Git, top: &Path) -> Option<String> {
    key_of(git, top, KEY)
}

fn key_of(git: &dyn Git, top: &Path, name: &str) -> Option<String> {
    let branch = git
        .run(top, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()?;
    Some(format!("branch.{}.{name}", branch.trim()))
}

/// What was chosen for the workspace of `top`, whether or not it is still there.
fn kept(git: &dyn Git, top: &Path) -> Option<String> {
    let key = key(git, top)?;
    let value = git.run(top, &["config", "--get", &key]).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// The chosen base, when it names a commit.
pub fn chosen(git: &dyn Git, top: &Path) -> Option<String> {
    let base = kept(git, top).filter(|base| !base.starts_with('-'))?;
    let commit = format!("{base}^{{commit}}");
    git.run(top, &["rev-parse", "--verify", "--quiet", &commit])
        .ok()
        .map(|_| base)
}

/// The base that was chosen for the workspace of `directory`.
#[must_use]
pub fn chosen_base(directory: &Path) -> Option<String> {
    chosen(&git::Local, directory)
}

/// The base of the pull request of the branch of `top`, when it is known here, the remote one first.
pub fn reviewed(git: &dyn Git, top: &Path) -> Option<String> {
    let key = key_of(git, top, REVIEW)?;
    let base = git.run(top, &["config", "--get", &key]).ok()?;
    let base = base.trim();
    if base.is_empty() || base.starts_with('-') {
        return None;
    }
    [format!("origin/{base}"), base.to_owned()]
        .into_iter()
        .find(|name| {
            let commit = format!("{name}^{{commit}}");
            git.run(top, &["rev-parse", "--verify", "--quiet", &commit])
                .is_ok()
        })
}

/// Keep the base that the pull request of the branch of `directory` goes into, or that it has none.
///
/// Whether that changed what is kept.
///
/// # Errors
///
/// When `git` fails.
pub fn set_review_base(directory: &Path, base: Option<&str>) -> Result<bool, Error> {
    let git = git::Local;
    let Some(key) = key_of(&git, directory, REVIEW) else {
        return Ok(false);
    };
    let kept = git.run(directory, &["config", "--get", &key]).ok();
    let kept = kept.as_deref().map(str::trim);
    if kept == base {
        return Ok(false);
    }
    match base {
        Some(base) => git.run(directory, &["config", &key, base])?,
        None => git.run(directory, &["config", "--unset", &key])?,
    };
    Ok(true)
}

/// Compare the workspace of `directory` with `base` from now on, or with the one that is worked out.
///
/// # Errors
///
/// When no branch is checked out, `base` names no commit, or `git` fails.
pub fn choose_base(directory: &Path, base: Option<&str>) -> Result<(), Error> {
    let git = git::Local;
    let Some(key) = key(&git, directory) else {
        return Err(Error::Invalid(crate::words::said(
            "no branch is checked out",
            &[],
        )));
    };
    let Some(base) = base else {
        // There is nothing to take away where nothing was chosen.
        if kept(&git, directory).is_none() {
            return Ok(());
        }
        return git.run(directory, &["config", "--unset", &key]).map(drop);
    };
    let commit = format!("{base}^{{commit}}");
    let known = !base.starts_with('-')
        && git
            .run(directory, &["rev-parse", "--verify", "--quiet", &commit])
            .is_ok();
    if !known {
        return Err(Error::Invalid(crate::words::said(
            "{} is not a branch",
            &[base],
        )));
    }
    git.run(directory, &["config", &key, base]).map(drop)
}

/// The branches that can be chosen: those here and those of the remotes.
///
/// # Errors
///
/// When `git` fails.
pub fn base_choices(directory: &Path) -> Result<Vec<String>, Error> {
    let git = git::Local;
    let refs = git.run(
        directory,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let current = git
        .run(directory, &["symbolic-ref", "--quiet", "HEAD"])
        .unwrap_or_default();
    Ok(refs
        .lines()
        .filter(|name| *name != current.trim() && !name.ends_with("/HEAD"))
        .filter_map(|name| {
            name.strip_prefix("refs/heads/")
                .or_else(|| name.strip_prefix("refs/remotes/"))
        })
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_base_stands_until_it_is_taken_back_or_gone() {
        let top = std::env::temp_dir().join(format!("orcxide-compare-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(&top).expect("directory");
        let run = |words: &[&str]| git::run(&top, words).expect("git");
        run(&["init", "-q", "-b", "main"]);
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "one",
        ];
        run(&commit);
        run(&["branch", "release/1"]);
        run(&["checkout", "-q", "-b", "topic"]);
        assert_eq!(base_choices(&top).expect("list"), ["main", "release/1"]);
        choose_base(&top, None).expect("nothing to take back");
        choose_base(&top, Some("release/1")).expect("chosen");
        assert_eq!(crate::comparison_base(&top).expect("base"), "release/1");
        assert!(choose_base(&top, Some("--all")).is_err());
        run(&["branch", "-q", "-D", "release/1"]);
        assert_eq!(chosen_base(&top), None);
        // The base of a pull request stands before the one that is worked out, and under one that was chosen.
        run(&["branch", "release/2"]);
        assert!(set_review_base(&top, Some("release/2")).expect("kept"));
        assert!(!set_review_base(&top, Some("release/2")).expect("kept"));
        choose_base(&top, None).expect("taken back");
        assert_eq!(crate::comparison_base(&top).expect("base"), "release/2");
        choose_base(&top, Some("main")).expect("chosen");
        assert_eq!(crate::comparison_base(&top).expect("base"), "main");
        choose_base(&top, None).expect("taken back");
        assert!(set_review_base(&top, None).expect("forgotten"));
        let worked_out = crate::comparison_base(&top).expect("base");
        assert_eq!(worked_out, "refs/heads/main");
        assert_eq!(chosen_base(&top), None);
        let _ = std::fs::remove_dir_all(&top);
    }
}
