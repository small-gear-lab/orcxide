// Which repository the issues of a fork are read from, and its default, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/github/IssueSourceSelector.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The issues of a fork: of the repository it was forked from (the remote `upstream`), or of its own (`origin`).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// What was chosen for a repository; without a choice it is `upstream`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IssueSource {
    Upstream,
    Origin,
}

impl IssueSource {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Upstream => "upstream",
            Self::Origin => "origin",
        }
    }
}

/// The two repositories of a fork, as `--repo` of `gh` takes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sources {
    pub origin: String,
    pub upstream: String,
}

impl Sources {
    /// The repository whose issues are shown.
    pub fn chosen(&self, choice: Option<IssueSource>) -> &str {
        match choice {
            Some(IssueSource::Origin) => &self.origin,
            _ => &self.upstream,
        }
    }
}

/// `host/owner/name` of the address of a remote.
fn repository(address: &str) -> Option<String> {
    let (host, path) = orcxide_core::remote_parts(address)?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let whole = !owner.is_empty() && !name.is_empty() && !name.contains('/');
    whole.then(|| format!("{host}/{owner}/{name}"))
}

/// The two of the repository at `directory`, when it is a fork: both remotes, and not of one repository.
pub fn of(directory: &Path) -> Option<Sources> {
    let of = |name| repository(&orcxide_core::remote_address(directory, name)?);
    let sources = Sources {
        origin: of("origin")?,
        upstream: of("upstream")?,
    };
    (!sources.origin.eq_ignore_ascii_case(&sources.upstream)).then_some(sources)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_upstream_is_read_unless_origin_was_chosen() {
        let sources = Sources {
            origin: "github.com/me/n".into(),
            upstream: "github.com/o/n".into(),
        };
        assert_eq!(sources.chosen(None), "github.com/o/n");
        assert_eq!(
            sources.chosen(Some(IssueSource::Upstream)),
            "github.com/o/n"
        );
        assert_eq!(sources.chosen(Some(IssueSource::Origin)), "github.com/me/n");
        assert_eq!(
            repository("git@github.com:o/n.git").as_deref(),
            Some("github.com/o/n")
        );
        assert_eq!(repository("/srv/git/n.git"), None);
    }
}
