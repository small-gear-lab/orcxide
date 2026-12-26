// The icon of a project is ported from Orca (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/shared/repository/appearance/repo-icon.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What stands before the name of a project in place of its first letter.

use std::path::Path;

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::git;

/// The largest picture that is taken as an icon.
pub const MAX_PICTURE_BYTES: usize = 256 * 1024;

/// How many characters the letters of a mark have at most.
const LETTERS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectIcon {
    /// One of the offered symbols, by its name in Lucide.
    Symbol(String),
    Emoji(String),
    /// One or two letters or digits on the color of the project.
    Letters(String),
    /// A picture of a file or of the web, in base64.
    Picture(String),
}

/// Letters and digits only, at most two of them, so that the mark stays legible.
#[must_use]
pub fn monogram(text: &str) -> Option<String> {
    let letters: String = text
        .trim()
        .graphemes(true)
        .filter(|g| g.len() <= 16 && g.chars().next().is_some_and(char::is_alphanumeric))
        .take(LETTERS)
        .collect();
    (!letters.is_empty()).then_some(letters)
}

impl ProjectIcon {
    /// Without what cannot be shown; nothing for an icon with none of it left.
    pub(crate) fn tidied(self) -> Option<Self> {
        match self {
            Self::Symbol(name) => {
                let known = (1..=40).contains(&name.len())
                    && name.chars().all(|c| c.is_ascii_alphanumeric());
                known.then_some(Self::Symbol(name))
            }
            Self::Emoji(emoji) => {
                let short = !emoji.is_empty() && emoji.len() <= 64;
                short.then_some(Self::Emoji(emoji))
            }
            Self::Letters(text) => monogram(&text).map(Self::Letters),
            Self::Picture(data) => {
                let fits = !data.is_empty() && data.len() <= MAX_PICTURE_BYTES.div_ceil(3) * 4;
                fits.then_some(Self::Picture(data))
            }
        }
    }
}

/// Where the favicon of a website is asked for; nothing when what was typed is not the address of one.
#[must_use]
pub fn favicon_url(website: &str) -> Option<String> {
    let website = website.trim();
    let rest = match website.split_once("://") {
        Some((scheme, rest)) => {
            let web = ["http", "https"];
            if !web.iter().any(|one| scheme.eq_ignore_ascii_case(one)) {
                return None;
            }
            rest
        }
        None => website,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let shaped = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    let host = shaped.then(|| host.to_ascii_lowercase())?;
    Some(format!(
        "https://www.google.com/s2/favicons?domain={host}&sz=64"
    ))
}

/// The owner and the name of a repository of GitHub, by the address of a remote of it.
fn github_of(address: &str) -> Option<(String, String)> {
    let (host, path) = crate::remote_url::parts(address)?;
    let github = ["github.com", "ssh.github.com"];
    if !github.iter().any(|one| host.eq_ignore_ascii_case(one)) {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let plain = !owner.is_empty() && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| (owner.to_owned(), name.to_owned()))
}

/// The avatar of the owner of the repository on GitHub. A fork of the same name shows that of the one it was forked
/// from; a renamed one keeps its own.
fn avatar_of(origin: Option<&str>, upstream: Option<&str>) -> Option<String> {
    let origin = origin.and_then(github_of);
    let upstream = upstream.and_then(github_of);
    let renamed =
        matches!((&origin, &upstream), (Some(o), Some(u)) if !o.1.eq_ignore_ascii_case(&u.1));
    let (owner, _) = if renamed { origin } else { upstream.or(origin) }?;
    Some(format!("https://github.com/{owner}.png?size=64"))
}

/// Where the avatar of the repository at `directory` is; nothing without a remote on GitHub.
#[must_use]
pub fn github_avatar_url(directory: &Path) -> Option<String> {
    let of = |remote| git::run(directory, &["remote", "get-url", remote]).ok();
    avatar_of(of("origin").as_deref(), of("upstream").as_deref())
}

#[cfg(test)]
mod tests {
    use super::{avatar_of, favicon_url, monogram};

    #[test]
    fn letters_are_two_letters_or_digits() {
        assert_eq!(monogram(" abc "), Some("ab".to_owned()));
        assert_eq!(monogram("-9!é"), Some("9é".to_owned()));
        assert_eq!(monogram("🚀 "), None);
    }

    #[test]
    fn a_favicon_is_asked_for_by_the_host_of_a_website() {
        let wanted = "https://www.google.com/s2/favicons?domain=example.com&sz=64";
        for typed in [
            "example.com",
            "HTTPS://Example.com:8/a?b",
            "http://u@example.com",
        ] {
            assert_eq!(favicon_url(typed).as_deref(), Some(wanted), "{typed}");
        }
        for typed in ["", "file:///etc/passwd", "a b", "exa&mple.com"] {
            assert_eq!(favicon_url(typed), None, "{typed}");
        }
    }

    #[test]
    fn the_avatar_is_of_the_owner_and_of_the_parent_of_a_fork_of_the_same_name() {
        let me = "git@github.com:me/app.git";
        let them = "https://github.com/them/app";
        let avatar = |owner: &str| Some(format!("https://github.com/{owner}.png?size=64"));
        assert_eq!(avatar_of(Some(me), None), avatar("me"));
        assert_eq!(avatar_of(Some(me), Some(them)), avatar("them"));
        let renamed = "git@github.com:me/other.git";
        assert_eq!(avatar_of(Some(renamed), Some(them)), avatar("me"));
        assert_eq!(avatar_of(Some("git@gitlab.com:me/app.git"), None), None);
    }
}
