//! The links that the flags of `worktree create` and `worktree set` name.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b: `src/cli/specs/worktree-create.ts` and
//! `src/cli/specs/worktree-set.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;
use std::process::Command;

use orcxide_core::{Link, LinkSource, parse_reference};

use super::{Call, Failure};

/// The flags that each name one link, which a workspace has one of.
pub const FLAGS: [&str; 5] = ["issue", "pr", "linear-issue", "gitlab-issue", "gitlab-mr"];

/// The flag that a link is named by; nothing for one that no flag names.
pub fn flag_of(link: &Link) -> Option<&'static str> {
    match link.source {
        LinkSource::Pull if link.url.contains("/-/merge_requests/") => Some("gitlab-mr"),
        LinkSource::Pull => Some("pr"),
        LinkSource::Issue if link.url.contains("/-/issues/") => Some("gitlab-issue"),
        LinkSource::Issue => Some("issue"),
        LinkSource::Linear => Some("linear-issue"),
        LinkSource::Jira => None,
    }
}

/// The address of the project of `origin` of a repository, on the web.
fn web_of(repository: &Path) -> Result<String, Failure> {
    let missing = || {
        Failure::argument(
            "This repository has no origin to take a number of. Pass the full URL with --reference.",
        )
    };
    let done = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(["remote", "get-url", "origin"])
        .output()
        .map_err(Failure::runtime)?;
    let address = String::from_utf8_lossy(&done.stdout);
    let (host, path) = crate::github::forges::parts(address.trim()).ok_or_else(missing)?;
    Ok(format!("https://{host}/{}", path.join("/")))
}

fn read(input: &str) -> Result<Link, Failure> {
    parse_reference(input).map_err(Failure::argument)
}

/// What `--<flag> <value>` names, for a workspace of `repository`.
pub fn link_of(repository: &Path, flag: &str, value: &str) -> Result<Link, Failure> {
    let value = value.trim();
    let wrong = |wanted: &str| Failure::argument(format!("--{flag} takes {wanted}."));
    if flag == "linear-issue" {
        if value.contains("://") {
            let link = read(value)?;
            return (link.source == LinkSource::Linear)
                .then_some(link)
                .ok_or_else(|| wrong("a Linear issue identifier or URL"));
        }
        let identifier = value.split_once('-').is_some_and(|(team, number)| {
            !team.is_empty()
                && team.chars().all(|c| c.is_ascii_alphanumeric())
                && number.parse::<u64>().is_ok()
        });
        return identifier
            .then(|| Link {
                source: LinkSource::Linear,
                key: value.to_ascii_uppercase(),
                url: String::new(),
            })
            .ok_or_else(|| wrong("a Linear issue identifier or URL"));
    }
    let gitlab = flag.starts_with("gitlab-");
    let number = value.trim_start_matches(['#', '!']);
    let url = if number.parse::<u64>().is_ok_and(|number| number > 0) {
        let part = match flag {
            "pr" => "pull",
            "issue" => "issues",
            "gitlab-mr" => "-/merge_requests",
            _ => "-/issues",
        };
        format!("{}/{part}/{number}", web_of(repository)?)
    } else if gitlab {
        // A link cannot select a project other than that of the repository.
        let project = web_of(repository)?.to_lowercase();
        let of_it = value.to_lowercase().starts_with(&format!("{project}/-/"));
        if !of_it {
            return Err(wrong(
                "a number, or a URL of the project of this repository",
            ));
        }
        value.to_owned()
    } else {
        return Err(wrong("a number"));
    };
    let link = read(&url)?;
    (flag_of(&link) == Some(flag))
        .then_some(link)
        .ok_or_else(|| wrong("a number, or a URL of that kind"))
}

/// The links of a new workspace: those of `--reference`, or those of the single flags.
pub fn of_new(repository: &Path, call: &Call) -> Result<Vec<Link>, Failure> {
    let single: Vec<&str> = FLAGS.into_iter().filter(|flag| call.has(flag)).collect();
    let references = call.all("reference");
    if !references.is_empty() && !single.is_empty() {
        return Err(Failure::argument(
            "--reference cannot be combined with --issue, --pr, --linear-issue, --gitlab-issue or --gitlab-mr.",
        ));
    }
    if references.is_empty() {
        if call.has("reference-site") {
            return Err(Failure::argument("--reference-site requires --reference."));
        }
        return single
            .into_iter()
            .map(|flag| link_of(repository, flag, call.required(flag)?))
            .collect();
    }
    references
        .into_iter()
        .map(|value| {
            let value = value.trim();
            if orcxide_core::is_issue_key(value) {
                let key = value.to_ascii_uppercase();
                let env = &crate::cli::orca::environment;
                let url = super::jira::browse_url(env, &key, call.optional("reference-site"))?;
                let source = LinkSource::Jira;
                Ok(Link { source, key, url })
            } else {
                read(value)
            }
        })
        .collect()
}

/// `links` as `--<flag>` of `worktree set` leaves them, with what that takes away.
pub fn set(repository: &Path, call: &Call, links: &mut Vec<Link>) -> Result<Vec<String>, Failure> {
    let mut lost = Vec::new();
    for flag in FLAGS {
        let Some(value) = call.optional(flag) else {
            if call.has(flag) {
                return Err(Failure::argument(format!("Missing value for --{flag}")));
            }
            continue;
        };
        let wanted = (value != "null")
            .then(|| link_of(repository, flag, value))
            .transpose()?;
        links.retain(|link| {
            let goes =
                flag_of(link) == Some(flag) && wanted.as_ref().is_none_or(|w| w.key != link.key);
            if goes {
                lost.push(format!("the link {}", link.key));
            }
            !goes
        });
        if let Some(wanted) = wanted
            && !links.iter().any(|link| flag_of(link) == Some(flag))
        {
            links.push(wanted);
        }
    }
    Ok(lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_an_issue_of_the_origin() {
        let root = std::env::temp_dir().join(format!("orcxide-links-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        for words in [
            vec!["init", "-q"],
            vec!["remote", "add", "origin", "git@github.com:acme/api.git"],
        ] {
            let done = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(words)
                .env_remove("GIT_DIR")
                .status();
            assert!(done.is_ok_and(|status| status.success()));
        }
        let link = |flag, value| link_of(&root, flag, value);
        let issue = link("issue", "12").expect("issue");
        assert_eq!(issue.url, "https://github.com/acme/api/issues/12");
        assert_eq!(flag_of(&link("pr", "#7").expect("pr")), Some("pr"));
        assert_eq!(link("linear-issue", "eng-4").expect("linear").key, "ENG-4");
        assert!(link("issue", "soon").is_err());
        assert!(link("gitlab-mr", "https://gitlab.com/other/x/-/merge_requests/1").is_err());

        // A link that is replaced or cleared is named as lost; another kind stays.
        let mut links = vec![issue, link("pr", "7").expect("pr")];
        let call = super::super::test_call("worktree set", &root, &["--issue", "13"]);
        assert_eq!(
            set(&root, &call, &mut links),
            Ok(vec!["the link #12".to_owned()])
        );
        let call = super::super::test_call("worktree set", &root, &["--pr", "null"]);
        assert_eq!(
            set(&root, &call, &mut links),
            Ok(vec!["the link #7".to_owned()])
        );
        assert_eq!(links.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
