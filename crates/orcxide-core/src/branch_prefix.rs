// What is put before the name of a new branch follows Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/shared/git/branches/branch-prefix.ts
//   src/main/ipc/worktrees/creation/worktree-branch-name.ts
//   src/main/git/repositories/git-username.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is put before the name of a new branch: the git user name, a text of the user's, or nothing.

use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::git::{Error, Git};

/// Where the prefix of a new branch comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BranchPrefix {
    #[default]
    None,
    GitUsername,
    Custom(String),
}

/// A prefix without blanks around it and without empty parts, or nothing.
#[must_use]
pub fn normalize_branch_prefix(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw.trim().split('/').filter(|p| !p.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Whether `git` would refuse a branch that starts with this.
#[must_use]
pub fn branch_prefix_is_invalid(raw: &str) -> bool {
    let Some(prefix) = normalize_branch_prefix(raw) else {
        return false;
    };
    prefix
        .chars()
        .any(|c| c <= ' ' || c == '\u{7f}' || "~^:?*[\\".contains(c))
        || prefix.contains("..")
        || prefix.contains("@{")
        || prefix.starts_with('-')
        || prefix.split('/').any(|part| {
            part.starts_with('.') || Path::new(part).extension() == Some("lock".as_ref())
        })
}

/// The login of a configured value: without the domain of an address and the number GitHub puts before it.
fn login(value: &str) -> Option<String> {
    let name = value.trim().split('@').next().unwrap_or_default();
    let name = match name.split_once('+') {
        Some((number, rest)) if number.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => name,
    };
    branch_safe(name).then(|| name.to_owned())
}

fn branch_safe(name: &str) -> bool {
    name.len() <= 255
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && !branch_prefix_is_invalid(name)
}

/// The account that `gh auth status` says is in use.
fn gh_account(output: &str) -> Option<String> {
    let (mut current, mut first) = (None, None);
    for line in output.lines() {
        if let Some((_, rest)) = line.split_once("Logged in to github.com account ") {
            current = rest.split_whitespace().next().and_then(login);
            first = first.or_else(|| current.clone());
        } else if line.contains("Active account: true") && current.is_some() {
            return current;
        }
    }
    first
}

fn asked_of_gh() -> Option<String> {
    let done = Command::new("timeout")
        .args(["5", "gh", "auth", "status", "--hostname", "github.com"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let said = [done.stdout, done.stderr].concat();
    gh_account(&String::from_utf8_lossy(&said))
}

/// The user name of this repository: `github.user` or `user.username`, the account of `gh` for a repository of
/// GitHub, or `user.name` when it can be part of a branch.
fn username(git: &dyn Git, repository: &Path, local: bool) -> Option<String> {
    let value = |arguments: &[&str]| {
        let found = git.run(repository, arguments).ok()?;
        Some(found.trim().to_owned()).filter(|v| !v.is_empty())
    };
    let explicit = ["github.user", "user.username"]
        .iter()
        .find_map(|key| login(&value(&["config", "--get", key])?));
    explicit
        .or_else(|| {
            let origin = value(&["remote", "get-url", "origin"])?;
            (local && origin.contains("github.com")).then(asked_of_gh)?
        })
        .or_else(|| value(&["config", "--get", "user.name"]).filter(|name| branch_safe(name)))
}

/// `name` behind the prefix.
///
/// # Errors
///
/// When the text of the user cannot be part of a branch.
pub fn prefixed(
    git: &dyn Git,
    repository: &Path,
    prefix: &BranchPrefix,
    local: bool,
    name: &str,
) -> Result<String, Error> {
    let raw = match prefix {
        BranchPrefix::None => None,
        BranchPrefix::GitUsername => username(git, repository, local),
        BranchPrefix::Custom(custom) if branch_prefix_is_invalid(custom) => {
            return Err(Error::Invalid(crate::words::said(
                "the branch prefix {} contains characters git rejects",
                &[&format!("{custom:?}")],
            )));
        }
        BranchPrefix::Custom(custom) => Some(custom.clone()),
    };
    Ok(raw
        .and_then(|raw| normalize_branch_prefix(&raw))
        .map_or_else(|| name.to_owned(), |prefix| format!("{prefix}/{name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_is_tidied_and_checked() {
        assert_eq!(normalize_branch_prefix(" /a//b/ ").as_deref(), Some("a/b"));
        assert_eq!(normalize_branch_prefix(" / "), None);
        for bad in ["a b", "a..b", "-a", ".a", "a.lock", "a~", "a@{0}"] {
            assert!(branch_prefix_is_invalid(bad), "{bad}");
        }
        assert!(!branch_prefix_is_invalid("team/me") && !branch_prefix_is_invalid(""));
        assert_eq!(login("123+demo@example.com").as_deref(), Some("demo"));
        assert_eq!(login("Demo Person"), None);
    }

    #[test]
    fn the_account_in_use_is_read_from_gh() {
        let said = "github.com\n  ✓ Logged in to github.com account one (keyring)\n  - Active account: false\n  ✓ Logged in to github.com account two (keyring)\n  - Active account: true\n";
        assert_eq!(gh_account(said).as_deref(), Some("two"));
        assert_eq!(gh_account("not logged in"), None);
    }
}
