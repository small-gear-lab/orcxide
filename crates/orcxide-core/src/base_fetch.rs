//! Fetching the base of new work, and what is said when it could not be had.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at ac959917b:
//! `src/main/runtime/repositories/runtime-remote-tracking-base-fetch.ts`,
//! `src/main/workspaces/creation/local/local-create-base.ts`, `.../local-create-settlement.ts`,
//! `src/main/git/worktrees/creation/fast-forward-workspace-to-base.ts` and `gitFetchFailureReason` of
//! `src/shared/git/remotes/git-remote-error.ts` (shortened).
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::{Error, Git, Local};

/// The longest line of what `git` said that is shown.
const SHOWN: usize = 300;

/// Why a fetch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cause {
    Auth,
    Network,
    MissingBranch,
    Other,
}

/// What is to be said of the base of a worktree that was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BaseNotice {
    /// It could not be fetched, so the work starts from what was fetched before.
    Stale {
        /// `origin/main`
        base: String,
        remote: String,
        cause: Cause,
        /// The one line of `git` that says why, without credentials.
        reason: Option<String>,
    },
    /// There is no remote-tracking ref, so the work starts from the local branch `local`.
    Local { requested: String, local: String },
    /// The local branch could not be brought up to date, as only part of the history is here.
    Shallow { branch: String },
    /// The local branch was left as it is, as it has commits of its own.
    LocalOnly(crate::local_base::Ahead),
}

impl BaseNotice {
    /// One English sentence, for the command line.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::Stale {
                base,
                remote,
                cause,
                reason,
            } => {
                if *cause == Cause::MissingBranch {
                    return format!(
                        "{base} no longer exists on the remote, so this workspace may be out of date. Choose \
                         another base branch next time."
                    );
                }
                let advice = match (cause, reason) {
                    (Cause::Auth, _) => format!("Check your Git credentials for {remote}."),
                    (Cause::Network, _) => "Check your network connection.".to_owned(),
                    (_, Some(reason)) => format!("Git said: {reason}"),
                    _ => format!("Check your network connection and Git credentials for {remote}."),
                };
                format!("Couldn't fetch {base}, so this workspace may be out of date. {advice}")
            }
            Self::Shallow { branch } => format!(
                "only part of the history is here, so local \"{branch}\" was not updated; run \"git fetch \
                 --unshallow origin\" to get the rest"
            ),
            Self::LocalOnly(ahead) => format!(
                "local \"{}\" was not updated: commits only on it: {}",
                ahead.branch, ahead.commits
            ),
            Self::Local { requested, local } => format!(
                "The remote-tracking ref \"{requested}\" was unavailable, so orcxide used local \"{local}\" \
                 instead. This workspace may not include the latest remote changes."
            ),
        }
    }
}

/// A line of `git` without the user and password of an address.
fn without_credentials(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c == '/' || c == '\'' || c.is_whitespace())
            .unwrap_or(after.len());
        let (authority, after) = after.split_at(end);
        out.push_str(authority.rsplit('@').next().unwrap_or_default());
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Why the fetch of `base` that said `said` failed.
fn stale(base: &str, remote: &str, said: &str) -> BaseNotice {
    let lower = said.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let cause = if any(&["couldn't find remote ref"]) {
        Cause::MissingBranch
    } else if any(&[
        "could not read username",
        "could not read password",
        "authentication failed",
        "unable to get password from user",
        "permission denied (",
        "host key verification failed",
    ]) {
        Cause::Auth
    } else if any(&[
        "could not resolve host",
        "could not resolve proxy",
        "network is unreachable",
        "no route to host",
        "failed to connect",
        "couldn't connect to server",
        "connection timed out",
        "connection refused",
        "connection reset",
        "operation timed out",
    ]) {
        Cause::Network
    } else {
        Cause::Other
    };
    let lines = || said.lines().map(str::trim).filter(|line| !line.is_empty());
    let reason = lines()
        .find(|line| {
            [
                "remote: ",
                "fatal: ",
                "error: ",
                "git: fatal: ",
                "git: error: ",
            ]
            .iter()
            .any(|start| line.starts_with(start))
        })
        .or_else(|| lines().next())
        .map(|line| {
            let line = line.strip_prefix("git: ").unwrap_or(line);
            without_credentials(line).chars().take(SHOWN).collect()
        });
    BaseNotice::Stale {
        base: base.to_owned(),
        remote: remote.to_owned(),
        cause,
        reason,
    }
}

fn there(git: &dyn Git, repository: &Path, full_ref: &str) -> bool {
    git.run(repository, &["show-ref", "--verify", "--quiet", full_ref])
        .is_ok()
}

fn fetch(git: &dyn Git, repository: &Path, name: &str) -> Result<(), Error> {
    let arguments = [
        "fetch",
        "--quiet",
        "--no-recurse-submodules",
        "origin",
        "--",
        name,
    ];
    git.run(repository, &arguments).map(drop)
}

/// Fetch the branch `name` of `origin` before work starts from it.
///
/// # Errors
///
/// When the branch was never fetched, there is no local one of the name, and it cannot be had now.
pub fn before_start(
    git: &dyn Git,
    repository: &Path,
    name: &str,
) -> Result<Option<BaseNotice>, Error> {
    let base = format!("origin/{name}");
    let tracked = format!("refs/remotes/{base}");
    // Without such a remote the name is not of a remote branch.
    if git
        .run(repository, &["config", "--get", "remote.origin.url"])
        .is_err()
    {
        return Ok(None);
    }
    let had = there(git, repository, &tracked);
    if !had && there(git, repository, &format!("refs/heads/{name}")) {
        return Ok(Some(BaseNotice::Local {
            requested: base,
            local: name.to_owned(),
        }));
    }
    let fetched = fetch(git, repository, name);
    if had {
        // `origin/HEAD` names no branch of the remote, so fetching it by that name says nothing.
        return Ok(match fetched {
            Err(error) if name != "HEAD" => Some(stale(&base, "origin", &error.to_string())),
            _ => None,
        });
    }
    if fetched.is_err() {
        return Err(Error::Invalid(format!(
            "Could not refresh base ref \"{base}\" from \"origin\". Check your network and try again."
        )));
    }
    if !there(git, repository, &tracked) {
        return Err(Error::Invalid(format!(
            "Base ref \"{base}\" was not found after fetching."
        )));
    }
    Ok(None)
}

/// What "Try again" came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retried {
    /// The workspace has the latest of its base.
    Updated,
    /// The fetch worked; the workspace has work of its own, and was left as it is.
    NotMoved,
    Failed(BaseNotice),
}

/// Fetch `base` (`origin/main`) again, and move a clean workspace that has no commits of its own to it.
///
/// # Errors
///
/// When `base` is not a branch of `origin`.
pub fn retry_base(worktree: &Path, base: &str) -> Result<Retried, Error> {
    let git = &Local;
    let Some(name) = base.strip_prefix("origin/") else {
        return Err(Error::Invalid(format!(
            "Base ref \"{base}\" is not a remote branch."
        )));
    };
    if let Err(error) = fetch(git, worktree, name) {
        return Ok(Retried::Failed(stale(base, "origin", &error.to_string())));
    }
    let tracked = format!("refs/remotes/{base}");
    let contains = || {
        git.run(worktree, &["merge-base", "--is-ancestor", &tracked, "HEAD"])
            .is_ok()
    };
    if contains() {
        return Ok(Retried::Updated);
    }
    let Ok(head) = git.run(worktree, &["symbolic-ref", "-q", "HEAD"]) else {
        return Ok(Retried::NotMoved);
    };
    let Some(branch) = head.trim().strip_prefix("refs/heads/") else {
        return Ok(Retried::NotMoved);
    };
    // The checkout may have switched branches since it was made.
    let key = format!("branch.{branch}.base");
    let from = git.run(worktree, &["config", "--get", &key]);
    let clean = git
        .run(
            worktree,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain",
                "--untracked-files=normal",
            ],
        )
        .is_ok_and(|status| status.trim().is_empty());
    let own = git.run(worktree, &["merge-base", "--is-ancestor", "HEAD", &tracked]);
    if from.is_ok_and(|from| from.trim() == tracked) && clean && own.is_ok() {
        // An ignored file is not to be written over either.
        let merge = [
            "merge",
            "--quiet",
            "--ff-only",
            "--no-overwrite-ignore",
            &tracked,
        ];
        let _ = git.run(worktree, &merge);
    }
    Ok(if contains() {
        Retried::Updated
    } else {
        Retried::NotMoved
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{NewWorktree, git::run, worktree::create_in_noting};

    fn commit(at: &Path, name: &str) {
        std::fs::write(at.join(name), name).expect("write");
        run(at, &["add", "."]).expect("add");
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        let commit = [&identity[..], &["commit", "-qm", name]].concat();
        run(at, &commit).expect("commit");
    }

    /// A clone of a repository with one commit on `main`, and where both are.
    fn cloned(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let origin = root.join("origin");
        std::fs::create_dir_all(&origin).expect("directory");
        run(&origin, &["init", "-qb", "main"]).expect("init");
        commit(&origin, "one");
        run(&root, &["clone", "-q", "origin", "clone"]).expect("clone");
        (root.clone(), origin, root.join("clone"))
    }

    fn wanted(name: &str) -> NewWorktree {
        NewWorktree {
            name: name.to_owned(),
            start: Some("origin/main".to_owned()),
            ..NewWorktree::default()
        }
    }

    #[test]
    fn a_local_base_that_cannot_be_updated_for_want_of_history_is_said() {
        let (root, origin, _) = cloned("base-shallow");
        commit(&origin, "two");
        let address = format!("file://{}", origin.display());
        let part = ["clone", "-q", "--depth=1", &address, "part"];
        run(&root, &part).expect("clone");
        let clone = root.join("part");
        commit(&origin, "three");
        run(&clone, &["fetch", "-q", "--depth=1", "origin"]).expect("fetch");
        let mut work = wanted("work");
        work.update_base = true;
        let (_, notice) = create_in_noting(&clone, &work, &root.join("trees"), &[]).expect("made");
        let want = BaseNotice::Shallow {
            branch: "main".to_owned(),
        };
        assert_eq!(notice, Some(want));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn work_on_a_base_that_could_not_be_fetched_says_so_and_catches_up_later() {
        let (root, origin, clone) = cloned("base-stale");
        commit(&origin, "two");
        let away = root.join("away");
        std::fs::rename(&origin, &away).expect("away");
        let (made, notice) =
            create_in_noting(&clone, &wanted("work"), &root.join("trees"), &[]).expect("made");
        assert!(
            matches!(notice, Some(BaseNotice::Stale { .. })),
            "{notice:?}"
        );
        assert!(!made.path.join("two").exists());
        assert!(matches!(
            retry_base(&made.path, "origin/main"),
            Ok(Retried::Failed(_))
        ));
        std::fs::rename(&away, &origin).expect("back");
        // What is not committed is not moved over.
        std::fs::write(made.path.join("mine"), "mine").expect("write");
        assert_eq!(
            retry_base(&made.path, "origin/main").expect("tried"),
            Retried::NotMoved
        );
        std::fs::remove_file(made.path.join("mine")).expect("remove");
        assert_eq!(
            retry_base(&made.path, "origin/main").expect("tried"),
            Retried::Updated
        );
        assert!(made.path.join("two").exists());
        // Nor are commits of its own.
        commit(&made.path, "own");
        commit(&origin, "three");
        assert_eq!(
            retry_base(&made.path, "origin/main").expect("tried"),
            Retried::NotMoved
        );
        assert!(made.path.join("own").exists() && !made.path.join("three").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_local_branch_stands_in_for_a_ref_that_was_never_fetched() {
        let (root, _, clone) = cloned("base-local");
        run(&clone, &["update-ref", "-d", "refs/remotes/origin/main"]).expect("delete");
        let (_, notice) =
            create_in_noting(&clone, &wanted("work"), &root.join("trees"), &[]).expect("made");
        assert_eq!(
            notice,
            Some(BaseNotice::Local {
                requested: "origin/main".to_owned(),
                local: "main".to_owned(),
            })
        );
        // With neither, and nothing to fetch it from, nothing is made.
        let mut other = wanted("other");
        other.start = Some("origin/gone".to_owned());
        assert!(create_in_noting(&clone, &other, &root.join("trees"), &[]).is_err());
        assert!(!root.join("trees/other").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn why_a_fetch_failed_is_told_without_the_password() {
        let said = "git: fatal: unable to access 'https://me:secret@example.com/r.git/': Could not resolve host: x";
        let BaseNotice::Stale { cause, reason, .. } = stale("origin/main", "origin", said) else {
            panic!("stale");
        };
        assert_eq!(cause, Cause::Network);
        let reason = reason.expect("a reason");
        assert!(
            reason.starts_with("fatal: unable to access 'https://example.com/r.git/'"),
            "{reason}"
        );
        let said = "git: fatal: Authentication failed for 'https://example.com/'";
        assert!(matches!(
            stale("origin/main", "origin", said),
            BaseNotice::Stale {
                cause: Cause::Auth,
                ..
            }
        ));
        let said = "git: fatal: couldn't find remote ref gone";
        assert!(matches!(
            stale("origin/gone", "origin", said),
            BaseNotice::Stale {
                cause: Cause::MissingBranch,
                ..
            }
        ));
    }
}
