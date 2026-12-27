// Linking `#123` and `owner/repo#123` in a message to GitHub follows Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7:
//   src/shared/github/markdown/github-reference-links.ts
//   src/renderer/src/components/native-chat/links/previews/native-chat-github-repo.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The issues and pull requests that a message names, as links to them.

use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:(?-u:\b)([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+))?#([1-9][0-9]*)(?-u:\b)")
        .expect("a pattern")
});

/// The repository on github.com whose issues a bare `#123` means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Repository {
    pub owner: String,
    pub name: String,
    /// Whether a number alone is linked too, as the setting says.
    pub bare: bool,
}

impl Repository {
    fn of_remote(address: &str) -> Option<Self> {
        let (host, path) = orcxide_core::remote_parts(address)?;
        let github = ["github.com", "ssh.github.com"];
        if !github.iter().any(|one| host.eq_ignore_ascii_case(one)) {
            return None;
        }
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, name) = path.split_once('/')?;
        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            bare: true,
        })
        .filter(|repo| !repo.owner.is_empty() && !repo.name.is_empty() && !repo.name.contains('/'))
    }

    /// The one of the work tree at `directory`: that of `upstream`, where a fork takes its issues from, else that of
    /// `origin`, which must be on GitHub either way.
    pub(super) fn at(directory: &Path) -> Option<Self> {
        let of = |remote| Self::of_remote(&orcxide_core::remote_address(directory, remote)?);
        let origin = of("origin")?;
        Some(of("upstream").unwrap_or(origin))
    }
}

/// Whether the `#123` at `found` is a part of something else: a range, a fraction, a decimal, `##12`, or an address.
fn embedded(words: &str, found: &Range<usize>) -> bool {
    let before = words[..found.start].chars().next_back();
    if before.is_some_and(|c| c.is_ascii_alphanumeric() || "_./#&-".contains(c)) {
        return true;
    }
    // Within an address that stands in the words as it is.
    let start = words[..found.start]
        .rfind(char::is_whitespace)
        .map_or(0, |at| at + 1);
    if words[start..found.start].contains("://") {
        return true;
    }
    let mut after = words[found.end..].chars();
    match after.next() {
        Some('#') => true,
        Some('.') => after
            .find(|&c| c != '.')
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '#'),
        Some('/') => after.next().is_some_and(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// The issues named in words that are not code and no link, each with where it stands and where it leads.
pub(super) fn mentioned(words: &str, repository: &Repository) -> Vec<(Range<usize>, String)> {
    let found = REFERENCE.captures_iter(words).filter_map(|found| {
        let whole = found.get(0)?.range();
        if embedded(words, &whole) || (!repository.bare && found.get(1).is_none()) {
            return None;
        }
        let owner = found.get(1).map_or(&*repository.owner, |m| m.as_str());
        let name = found.get(2).map_or(&*repository.name, |m| m.as_str());
        let number = found.get(3)?.as_str();
        let address = format!("https://github.com/{owner}/{name}/issues/{number}");
        Some((whole, address))
    });
    found.collect()
}

#[cfg(test)]
mod tests {
    use super::{Repository, mentioned};

    #[test]
    fn numbers_become_links_unless_they_are_a_part_of_something_else() {
        let repository = Repository::of_remote("git@github.com:o/r.git").expect("github");
        let of = |words: &str| {
            mentioned(words, &repository)
                .into_iter()
                .map(|(at, to)| format!("{} {to}", &words[at]))
                .collect::<Vec<_>>()
        };
        let issue = |repo: &str, n: u32| format!("https://github.com/{repo}/issues/{n}");
        assert_eq!(of("see #42."), [format!("#42 {}", issue("o/r", 42))]);
        assert_eq!(of("(a/b.c#7)"), [format!("a/b.c#7 {}", issue("a/b.c", 7))]);
        // As in Orca, the one after the stroke is taken for a part of the path.
        assert_eq!(of("#42/#43 and #42-related").len(), 2);
        assert_eq!(of("done #42...").len(), 1);
        // With the setting off only what names its repository is linked.
        let qualified = Repository {
            bare: false,
            ..repository.clone()
        };
        assert_eq!(mentioned("#1 and a/b#2", &qualified).len(), 1);
        for words in [
            "#316..#320",
            "#1/2",
            "#1.5",
            "##12",
            "&#39;",
            "#012",
            "a#1",
            "#12ab",
            "https://e.example/?a=#5",
        ] {
            assert_eq!(of(words), Vec::<String>::new(), "{words}");
        }
        for remote in [
            "git@gitlab.com:o/r.git",
            "/srv/o/r.git",
            "https://github.com/only",
        ] {
            assert_eq!(Repository::of_remote(remote), None, "{remote}");
        }
    }
}
