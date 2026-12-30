// The pages of a remote on the web are ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/git/remotes/hosted-remote-url.ts
//   src/shared/git/remotes/git-remote-host-alias.ts
// Codeberg and Azure DevOps at commit ac959917b:
//   src/shared/git/remotes/public-forge-host.ts
//   src/main/azure-devops/repository-ref.ts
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
    Gitea,
    Azure,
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
        "codeberg.org" => Some(("codeberg.org", Provider::Gitea)),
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

/// The page of the repository at `remote` on the web, and what kind of host has it.
fn web_base(remote: &str) -> Option<(String, Provider)> {
    if let Some(base) = azure_base(remote) {
        return Some((base, Provider::Azure));
    }
    let (host, path) = parts(remote)?;
    let (host, provider) = provider(host)?;
    let path = repository(path)?;
    Some((format!("https://{host}/{path}"), provider))
}

/// The page of a repository on Azure DevOps: in the cloud, or on a server of one's own, which is told by the `_git`
/// of its path.
fn azure_base(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let (host, path) = parts(remote)?;
    let host = host.to_ascii_lowercase();
    let mut segments: Vec<String> = path
        .trim_end_matches('/')
        .split('/')
        .map(str::to_owned)
        .collect();
    segments.retain(|part| !part.is_empty());
    if let Some(last) = segments.last_mut()
        && let Some(at) = last.len().checked_sub(4)
        && last
            .get(at..)
            .is_some_and(|end| end.eq_ignore_ascii_case(".git"))
    {
        last.truncate(at);
    }
    let segments: Vec<String> = segments
        .iter()
        .map(|part| decoded(part).unwrap_or_else(|| part.clone()))
        .collect();
    let joined = |origin: &str, parts: &[&str]| {
        let path: Vec<String> = parts.iter().map(|part| encoded(part)).collect();
        format!("{origin}/{}", path.join("/"))
    };
    // Over ssh the cloud names a repository `v3/organization/project/repository`.
    if host == "ssh.dev.azure.com" || host == "vs-ssh.visualstudio.com" {
        let [version, organization, project, repository] = segments.as_slice() else {
            return None;
        };
        if !version.eq_ignore_ascii_case("v3") {
            return None;
        }
        return Some(if host == "ssh.dev.azure.com" {
            let parts = [organization, project, "_git", repository];
            joined("https://dev.azure.com", &parts)
        } else {
            let origin = format!(
                "https://{}.visualstudio.com",
                organization.to_ascii_lowercase()
            );
            joined(&origin, &[project, "_git", repository])
        });
    }
    let (scheme, rest) = remote.split_once("://")?;
    let web = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
    let cloud = host == "dev.azure.com";
    let old_cloud = host.ends_with(".visualstudio.com");
    // The host and port of ssh serve no pages.
    if !web && !cloud && !old_cloud {
        return None;
    }
    let mut segments = segments;
    // The cloud leaves the project out when the repository has its name.
    let project_at = if cloud {
        Some(1)
    } else if old_cloud {
        let collection = segments
            .first()
            .is_some_and(|s| s.eq_ignore_ascii_case("DefaultCollection"));
        Some(usize::from(collection))
    } else {
        None
    };
    if let Some(at) = project_at
        && segments
            .get(at)
            .is_some_and(|s| s.eq_ignore_ascii_case("_git"))
        && let Some(name) = segments.get(at + 1).cloned()
    {
        segments.insert(at, name);
    }
    let git = segments
        .iter()
        .position(|s| s.eq_ignore_ascii_case("_git"))?;
    if git == 0 || git + 1 >= segments.len() {
        return None;
    }
    let project = &segments[git - 1];
    let repository = &segments[git + 1];
    if cloud {
        let organization = segments[..git - 1].first()?;
        let parts = [organization, project, "_git", repository];
        return Some(joined("https://dev.azure.com", &parts));
    }
    let authority = rest.split('/').next()?.rsplit('@').next()?;
    // The port of an ssh address is not that of the pages.
    let authority = if web {
        authority
    } else {
        authority.split(':').next()?
    };
    let authority = authority.to_ascii_lowercase();
    let origin = if web {
        format!("{}://{authority}", scheme.to_ascii_lowercase())
    } else {
        format!("https://{authority}")
    };
    let mut parts: Vec<&str> = segments[..git - 1].iter().map(String::as_str).collect();
    parts.extend([project.as_str(), "_git", repository.as_str()]);
    Some(joined(&origin, &parts))
}

/// Where the remote `name` of the work tree at `directory` is; none without it.
#[must_use]
pub fn address_of(directory: &Path, name: &str) -> Option<String> {
    git::run(directory, &["remote", "get-url", name]).ok()
}

/// The page of the commit `id` of the repository at `remote`; none for a host that is not known.
fn page_of_commit(remote: &str, id: &str) -> Option<String> {
    let (base, provider) = web_base(remote)?;
    let commits = match provider {
        Provider::Github | Provider::Gitea | Provider::Azure => "commit",
        Provider::Gitlab => "-/commit",
        Provider::Bitbucket => "commits",
    };
    Some(format!("{base}/{commits}/{id}"))
}

/// The page of a commit on the host of `origin`; none when there is no `origin` or its host has no page that is known.
#[must_use]
pub fn commit_url(directory: &Path, id: CommitId) -> Option<String> {
    let remote = git::run(directory, &["remote", "get-url", "origin"]).ok()?;
    page_of_commit(&remote, id.as_str())
}

/// Whether GitHub and Gitea draw the document at `path`, so that its lines are shown only in its source.
fn rendered(path: &str) -> bool {
    const DRAWN: [&str; 20] = [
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
    path.rsplit_once('.')
        .is_some_and(|(_, kind)| DRAWN.contains(&kind.to_ascii_lowercase().as_str()))
}

/// The page of the lines `line` to `end` of the file `path` of the repository at `remote`, as the commit or branch
/// `at` has it; none for a host that is not known.
fn page_of_lines(remote: &str, path: &str, at: &str, line: usize, end: usize) -> Option<String> {
    let (base, provider) = web_base(remote)?;
    let commit = matches!(at.len(), 40 | 64) && at.bytes().all(|b| b.is_ascii_hexdigit());
    let segmented: Vec<String> = at.split('/').map(encoded).collect();
    let segmented = segmented.join("/");
    let name = path.rsplit('/').next().unwrap_or(path);
    let head = at == "HEAD";
    let at = encoded(at);
    let file: Vec<String> = path.split('/').map(encoded).collect();
    let file = file.join("/");
    let ranged = end > line;
    Some(match provider {
        Provider::Github => {
            // GitHub has no anchor for a line of a document that it draws, unless the source is asked for.
            let plain = if rendered(path) { "?plain=1" } else { "" };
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
            let anchor = encoded(&format!("{name}-{line}"));
            format!("{base}/src/{at}/{file}#{anchor}{range}")
        }
        Provider::Gitea => {
            let range = if ranged {
                format!("-L{end}")
            } else {
                String::new()
            };
            let kind = if commit { "commit" } else { "branch" };
            let source = if rendered(path) {
                "?display=source"
            } else {
                ""
            };
            format!("{base}/src/{kind}/{segmented}/{file}{source}#L{line}{range}")
        }
        Provider::Azure => {
            // Azure has no HEAD version; without one it opens the default branch.
            let version = if head {
                String::new()
            } else {
                let kind = if commit { "GC" } else { "GB" };
                format!("&version={kind}{at}")
            };
            // Azure marks a selection that ends before the first column of the line after it.
            let after = end.max(line) + 1;
            format!(
                "{base}?path=/{file}{version}&line={line}&lineEnd={after}&lineStartColumn=1&lineEndColumn=1&_a=contents"
            )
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

/// What two clones of one repository have in common, whatever form their address has: its host and path. `None` for
/// an address of a kind that is not known.
#[must_use]
pub fn identity(address: &str) -> Option<String> {
    let (host, path) = parts(address)?;
    let host = host.to_lowercase();
    let host = if host == "ssh.github.com" {
        "github.com".to_owned()
    } else {
        host
    };
    let path = path.trim_matches('/');
    let path = path
        .get(path.len().saturating_sub(4)..)
        .map_or(path, |end| {
            if end.eq_ignore_ascii_case(".git") {
                &path[..path.len() - 4]
            } else {
                path
            }
        });
    // GitHub does not tell names apart by their case.
    let path = if host == "github.com" {
        path.to_lowercase()
    } else {
        path.to_owned()
    };
    (!host.is_empty() && !path.is_empty()).then(|| format!("{host}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::{identity, page_of_commit};

    #[test]
    fn clones_of_one_repository_have_one_identity_whatever_the_form_of_their_address() {
        for address in [
            "git@github.com:Owner/Name.git\n",
            "https://github.com/owner/name",
            "ssh://git@ssh.github.com:443/owner/name.GIT",
        ] {
            assert_eq!(
                identity(address).as_deref(),
                Some("github.com/owner/name"),
                "{address}"
            );
        }
        assert_eq!(
            identity("git@example.org:a/B.git").as_deref(),
            Some("example.org/a/B")
        );
        assert_ne!(
            identity("https://example.org/a/b"),
            identity("https://example.org/a/c")
        );
        assert_eq!(identity("/srv/repositories/name.git"), None);
    }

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
        assert_eq!(
            page("https://codeberg.org/o/n").as_deref(),
            Some("https://codeberg.org/o/n/src/branch/feat/x/a%20b/c.md?display=source#L3-L5")
        );
        assert_eq!(
            page("git@bitbucket.org:o/n").as_deref(),
            Some("https://bitbucket.org/o/n/src/feat%2Fx/a%20b/c.md#c.md-3:5")
        );
    }

    #[test]
    fn azure_devops_has_pages_in_every_form_of_its_address() {
        let cloud = "https://dev.azure.com/o/My%20P/_git/r";
        for remote in [
            "https://o@dev.azure.com/o/My%20P/_git/r",
            "git@ssh.dev.azure.com:v3/o/My%20P/r",
            "ssh://git@ssh.dev.azure.com:22/v3/o/My%20P/r",
        ] {
            assert_eq!(
                super::azure_base(remote).as_deref(),
                Some(cloud),
                "{remote}"
            );
        }
        for (remote, base) in [
            (
                "https://O.visualstudio.com/DefaultCollection/_git/r",
                "https://o.visualstudio.com/DefaultCollection/r/_git/r",
            ),
            (
                "o@vs-ssh.visualstudio.com:v3/O/p/r",
                "https://o.visualstudio.com/p/_git/r",
            ),
            (
                "http://tfs.local:8080/tfs/c/p/_git/r.git",
                "http://tfs.local:8080/tfs/c/p/_git/r",
            ),
        ] {
            assert_eq!(super::azure_base(remote).as_deref(), Some(base), "{remote}");
        }
        assert_eq!(super::azure_base("ssh://git@tfs.local/c/p/_git/r"), None);
        assert_eq!(
            super::page_of_lines(cloud, "a/b.rs", "main", 2, 2),
            Some(format!(
                "{cloud}?path=/a/b.rs&version=GBmain&line=2&lineEnd=3&lineStartColumn=1&lineEndColumn=1&_a=contents"
            ))
        );
    }
}
