// The pages of a remote on the web are ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/git/remotes/hosted-remote-url.ts
//   src/shared/git/remotes/git-remote-host-alias.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where on the web a commit of a repository is, by the address of its `origin`.

use std::fmt::Write as _;
use std::path::Path;

use crate::git;
use crate::history::CommitId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Github,
    Gitlab,
    Bitbucket,
}

/// A host that is known to have pages for commits, with what its ssh over port 443 is called.
fn provider(host: &str) -> Option<(&'static str, Provider)> {
    let host = host.trim().to_ascii_lowercase();
    match host.as_str() {
        "github.com" | "ssh.github.com" => Some(("github.com", Provider::Github)),
        "gitlab.com" | "altssh.gitlab.com" => Some(("gitlab.com", Provider::Gitlab)),
        "bitbucket.org" | "ssh.bitbucket.org" | "altssh.bitbucket.org" => {
            Some(("bitbucket.org", Provider::Bitbucket))
        }
        _ => None,
    }
}

fn decoded(part: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(part.len());
    let mut rest = part.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digit = |b: Option<u8>| char::from(b?).to_digit(16);
        let value = digit(rest.next())? * 16 + digit(rest.next())?;
        bytes.push(u8::try_from(value).ok()?);
    }
    String::from_utf8(bytes).ok()
}

fn encoded(part: &str) -> String {
    let mut said = String::new();
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            said.push(char::from(byte));
        } else {
            // Writing into a `String` cannot fail.
            let _ = write!(said, "%{byte:02X}");
        }
    }
    said
}

/// The path of a repository on its host, as it goes into an address.
fn repository(path: &str) -> Option<String> {
    let path = path.trim_matches('/');
    let path = match path
        .len()
        .checked_sub(4)
        .and_then(|at| path.split_at_checked(at))
    {
        Some((before, end)) if end.eq_ignore_ascii_case(".git") => before,
        _ => path,
    };
    let parts: Vec<String> = path
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| encoded(&decoded(part).unwrap_or_else(|| part.to_owned())))
        .collect();
    (parts.len() >= 2).then(|| parts.join("/"))
}

/// The host and the path of the address of a remote, in any of the forms of git.
pub fn parts(remote: &str) -> Option<(&str, &str)> {
    let remote = remote.trim();
    let remote = remote.strip_prefix("git+").unwrap_or(remote);
    let Some((scheme, rest)) = remote.split_once("://") else {
        // `github:owner/name`, or `user@host:owner/name`.
        let (host, path) = remote.split_once(':')?;
        if host.contains('/') || path.contains(char::is_whitespace) {
            return None;
        }
        let host = match host {
            "github" => "github.com",
            "gitlab" => "gitlab.com",
            "bitbucket" => "bitbucket.org",
            _ => host.rsplit('@').next()?,
        };
        return Some((host, path));
    };
    let known = ["git", "http", "https", "ssh"];
    if !known.iter().any(|one| scheme.eq_ignore_ascii_case(one)) {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let path = path.split(['?', '#']).next()?;
    Some((host, path))
}

/// Where the remote `name` of the work tree at `directory` is; none without it.
#[must_use]
pub fn address_of(directory: &Path, name: &str) -> Option<String> {
    git::run(directory, &["remote", "get-url", name]).ok()
}

/// The page of the commit `id` of the repository at `remote`; none for a host that is not known.
fn page_of_commit(remote: &str, id: &str) -> Option<String> {
    let (host, path) = parts(remote)?;
    let (host, provider) = provider(host)?;
    let path = repository(path)?;
    let commits = match provider {
        Provider::Github => "commit",
        Provider::Gitlab => "-/commit",
        Provider::Bitbucket => "commits",
    };
    Some(format!("https://{host}/{path}/{commits}/{id}"))
}

/// The page of a commit on the host of `origin`; none when there is no `origin` or its host has no page that is known.
#[must_use]
pub fn commit_url(directory: &Path, id: CommitId) -> Option<String> {
    let remote = git::run(directory, &["remote", "get-url", "origin"]).ok()?;
    page_of_commit(&remote, id.as_str())
}

/// The page of the lines `line` to `end` of the file `path` of the repository at `remote`, as the commit or branch
/// `at` has it; none for a host that is not known.
fn page_of_lines(remote: &str, path: &str, at: &str, line: usize, end: usize) -> Option<String> {
    let (host, repository_path) = parts(remote)?;
    let (host, provider) = provider(host)?;
    let base = format!("https://{host}/{}", repository(repository_path)?);
    let at = encoded(at);
    let file: Vec<String> = path.split('/').map(encoded).collect();
    let file = file.join("/");
    let ranged = end > line;
    Some(match provider {
        Provider::Github => {
            // GitHub has no anchor for a line of a document that it draws, unless the source is asked for.
            let drawn = [
                "md",
                "markdown",
                "mdown",
                "mkdn",
                "mkd",
                "mdwn",
                "mdx",
                "livemd",
                "ronn",
                "rst",
                "adoc",
                "asciidoc",
                "asc",
                "org",
                "textile",
                "rdoc",
                "pod",
                "creole",
                "mediawiki",
                "wiki",
            ];
            let kind = path
                .rsplit_once('.')
                .map(|(_, kind)| kind.to_ascii_lowercase());
            let plain = if kind.is_some_and(|k| drawn.contains(&k.as_str())) {
                "?plain=1"
            } else {
                ""
            };
            let range = if ranged {
                format!("-L{end}")
            } else {
                String::new()
            };
            format!("{base}/blob/{at}/{file}{plain}#L{line}{range}")
        }
        Provider::Gitlab => {
            let range = if ranged {
                format!("-{end}")
            } else {
                String::new()
            };
            format!("{base}/-/blob/{at}/{file}#L{line}{range}")
        }
        Provider::Bitbucket => {
            let range = if ranged {
                format!(":{end}")
            } else {
                String::new()
            };
            format!("{base}/src/{at}/{file}#lines-{line}{range}")
        }
    })
}

/// The page on the web of some lines of the file `path`, given from the root of the work tree at `directory`: on the
/// branch that is checked out where the remote has it, else at the commit.
#[must_use]
pub fn file_url(directory: &Path, path: &str, line: usize, end: usize) -> Option<String> {
    let said = |arguments: &[&str]| {
        let answer = git::run(directory, arguments).ok()?;
        let answer = answer.trim().to_owned();
        (!answer.is_empty()).then_some(answer)
    };
    let branch = said(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let of_branch = |key: &str| {
        let branch = branch.as_deref()?;
        said(&["config", "--get", &format!("branch.{branch}.{key}")])
    };
    let remote = of_branch("remote").filter(|r| r != ".");
    let remote = remote.unwrap_or_else(|| "origin".to_owned());
    let followed = of_branch("merge").map(|m| m.trim_start_matches("refs/heads/").to_owned());
    let published = |name: &String| {
        let there = format!("refs/remotes/{remote}/{name}");
        said(&["rev-parse", "--verify", "--quiet", &there]).is_some()
    };
    let at = followed
        .filter(published)
        .or_else(|| branch.clone().filter(published))
        .or_else(|| said(&["rev-parse", "HEAD"]))?;
    let address = said(&["remote", "get-url", &remote])?;
    page_of_lines(&address, path, &at, line, end)
}

/// The host and the path of `origin`; none without one or for an address of another kind.
#[must_use]
pub fn origin_remote(directory: &Path) -> Option<(String, String)> {
    let remote = git::run(directory, &["remote", "get-url", "origin"]).ok()?;
    let (host, path) = parts(&remote)?;
    Some((host.to_owned(), path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::page_of_commit;

    #[test]
    fn every_form_of_an_address_gives_the_page_of_a_commit() {
        let page = |remote| page_of_commit(remote, "abc");
        let github = Some("https://github.com/o/r/commit/abc".to_owned());
        for remote in [
            "git@github.com:o/r.git\n",
            "https://github.com/o/r",
            "https://user:secret@github.com/o/r.git/",
            "ssh://git@ssh.github.com:443/o/r.GIT",
            "git+ssh://git@github.com/o/r.git",
            "github:o/r",
        ] {
            assert_eq!(page(remote), github, "{remote}");
        }
        assert_eq!(
            page("git@gitlab.com:group/sub/r.git"),
            Some("https://gitlab.com/group/sub/r/-/commit/abc".to_owned())
        );
        assert_eq!(
            page("https://bitbucket.org/o/a%20b.git"),
            Some("https://bitbucket.org/o/a%20b/commits/abc".to_owned())
        );
        for remote in [
            "git@example.com:o/r.git",
            "https://github.com/only",
            "/srv/git/r.git",
            "file:///srv/o/r.git",
        ] {
            assert_eq!(page(remote), None, "{remote}");
        }
    }

    #[test]
    fn lines_of_a_file_have_a_page() {
        let page = |remote| super::page_of_lines(remote, "a b/c.md", "feat/x", 3, 5);
        assert_eq!(
            page("git@github.com:o/n.git").as_deref(),
            Some("https://github.com/o/n/blob/feat%2Fx/a%20b/c.md?plain=1#L3-L5")
        );
        assert_eq!(
            page("https://gitlab.com/g/n").as_deref(),
            Some("https://gitlab.com/g/n/-/blob/feat%2Fx/a%20b/c.md#L3-5")
        );
        assert_eq!(page("git@example.com:o/n"), None);
    }
}
