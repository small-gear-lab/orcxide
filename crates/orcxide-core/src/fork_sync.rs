// Ported from Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/git/remotes/git-fork-sync.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Fast-forwarding the default branch of a fork, `origin`, from the repository it was forked from, `upstream`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::{Error, run};

/// Whether a fork is kept up to date without being asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ForkSyncMode {
    #[default]
    Ask,
    SafeAuto,
    Off,
}

/// Why nothing was pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkBlocked {
    MissingOrigin,
    MissingUpstream,
    MissingUpstreamBranch,
    MissingOriginBranch,
    /// `origin` has commits that are not in `upstream`.
    Diverged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForkSync {
    Synced { branch: String, behind: u64 },
    UpToDate { branch: String },
    Blocked(ForkBlocked),
}

/// Whether the repository has both remotes of a fork.
#[must_use]
pub fn is_fork(repository: &Path) -> bool {
    run(repository, &["remote"]).is_ok_and(|remotes| {
        let has = |name| remotes.lines().any(|line| line == name);
        has("origin") && has("upstream")
    })
}

fn default_branch(repository: &Path) -> Option<String> {
    let asked = [
        "ls-remote",
        "--symref",
        "--end-of-options",
        "upstream",
        "HEAD",
    ];
    let named = run(repository, &asked).ok().and_then(|said| {
        said.lines().find_map(|line| {
            let name = line.strip_prefix("ref: refs/heads/")?;
            Some(name.strip_suffix("HEAD")?.trim().to_owned())
        })
    });
    named.or_else(|| {
        // Offline, the usual names that were fetched before still do.
        ["main", "master"]
            .into_iter()
            .find(|name| commit_of(repository, &format!("refs/remotes/upstream/{name}")).is_some())
            .map(str::to_owned)
    })
}

fn commit_of(repository: &Path, reference: &str) -> Option<String> {
    let of = format!("{reference}^{{commit}}");
    let said = run(repository, &["rev-parse", "--verify", &of]).ok()?;
    Some(said.trim().to_owned()).filter(|id| !id.is_empty())
}

fn fetch(repository: &Path, remote: &str, branch: &str) -> bool {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    let asked = [
        "fetch",
        "--no-tags",
        "--prune",
        "--end-of-options",
        remote,
        &refspec,
    ];
    run(repository, &asked).is_ok()
}

/// Bring the default branch of `origin` up to that of `upstream`, only where that is a fast-forward. No local branch
/// is moved.
///
/// # Errors
///
/// When `git` cannot be run, or the push is refused.
pub fn sync_fork(repository: &Path) -> Result<ForkSync, Error> {
    use ForkBlocked::{
        Diverged, MissingOrigin, MissingOriginBranch, MissingUpstream, MissingUpstreamBranch,
    };
    let remotes = run(repository, &["remote"])?;
    let has = |name| remotes.lines().any(|line| line == name);
    if !has("origin") {
        return Ok(ForkSync::Blocked(MissingOrigin));
    }
    if !has("upstream") {
        return Ok(ForkSync::Blocked(MissingUpstream));
    }
    let Some(branch) = default_branch(repository) else {
        return Ok(ForkSync::Blocked(MissingUpstreamBranch));
    };
    run(
        repository,
        &["check-ref-format", &format!("refs/heads/{branch}")],
    )?;
    if !fetch(repository, "upstream", &branch) {
        return Ok(ForkSync::Blocked(MissingUpstreamBranch));
    }
    if !fetch(repository, "origin", &branch) {
        return Ok(ForkSync::Blocked(MissingOriginBranch));
    }
    let Some(upstream) = commit_of(repository, &format!("refs/remotes/upstream/{branch}")) else {
        return Ok(ForkSync::Blocked(MissingUpstreamBranch));
    };
    let Some(origin) = commit_of(repository, &format!("refs/remotes/origin/{branch}")) else {
        return Ok(ForkSync::Blocked(MissingOriginBranch));
    };
    let range = format!("{origin}...{upstream}");
    let counted = run(repository, &["rev-list", "--left-right", "--count", &range])?;
    let mut counts = counted.split_whitespace().map(str::parse::<u64>);
    let (Some(Ok(ahead)), Some(Ok(behind))) = (counts.next(), counts.next()) else {
        return Err(Error::Git(counted));
    };
    if ahead > 0 {
        return Ok(ForkSync::Blocked(Diverged));
    }
    if behind == 0 {
        return Ok(ForkSync::UpToDate { branch });
    }
    // Not forced: what `origin` got meanwhile refuses it.
    let refspec = format!("{upstream}:refs/heads/{branch}");
    run(
        repository,
        &["push", "--end-of-options", "origin", &refspec],
    )?;
    fetch(repository, "origin", &branch);
    Ok(ForkSync::Synced { branch, behind })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(directory: &Path, arguments: &[&str]) -> String {
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let all: Vec<&str> = identity
            .into_iter()
            .chain(arguments.iter().copied())
            .collect();
        run(directory, &all).expect("git")
    }

    #[test]
    fn a_fork_is_fast_forwarded_and_left_alone_when_it_has_its_own_commits() {
        let root = std::env::temp_dir().join(format!("orcxide-fork-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        git(&root, &["init", "-q", "-b", "main", "upstream"]);
        let upstream = root.join("upstream");
        let commit = |directory: &Path, said: &str| {
            git(directory, &["commit", "-q", "--allow-empty", "-m", said]);
        };
        commit(&upstream, "first");
        git(&root, &["clone", "-q", "--bare", "upstream", "origin.git"]);
        git(&root, &["clone", "-q", "origin.git", "work"]);
        let work = root.join("work");
        assert!(!is_fork(&work));
        git(&work, &["remote", "add", "upstream", "../upstream"]);
        assert!(is_fork(&work));
        let up_to_date = ForkSync::UpToDate {
            branch: "main".to_owned(),
        };
        assert_eq!(sync_fork(&work).expect("synced"), up_to_date);

        commit(&upstream, "second");
        let synced = ForkSync::Synced {
            branch: "main".to_owned(),
            behind: 1,
        };
        assert_eq!(sync_fork(&work).expect("synced"), synced);
        let origin = root.join("origin.git");
        assert_eq!(
            git(&origin, &["rev-parse", "main"]),
            git(&upstream, &["rev-parse", "main"])
        );

        // A commit of the fork alone stays.
        git(&work, &["pull", "-q", "--ff-only"]);
        commit(&work, "own");
        git(&work, &["push", "-q", "origin", "main"]);
        commit(&upstream, "third");
        let own = git(&origin, &["rev-parse", "main"]);
        assert_eq!(
            sync_fork(&work).expect("synced"),
            ForkSync::Blocked(ForkBlocked::Diverged)
        );
        assert_eq!(git(&origin, &["rev-parse", "main"]), own);
        let _ = std::fs::remove_dir_all(&root);
    }
}
