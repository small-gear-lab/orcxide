//! One issue or pull request of GitHub: what it says, what was said about it and, of a pull request, what it changes.
//!
//! All of it is written by whoever can write on GitHub, so it is only shown: control characters and the marks that
//! turn the direction of text are taken out.
//!
//! The fields that are asked for and the parts that are shown follow Orca (<https://github.com/stablyai/orca>, commit
//! 5958ef38fc61): src/main/github/project-view/work-item-details.ts, src/main/github/issues/issue-work-item-details.ts
//! and src/renderer/src/components/github-item-dialog/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use orcxide_core::{DiffLine, patch_files};
use serde_json::Value;

use super::Gh;
use super::items::Checks;
use crate::i18n::trf;

/// How many review comments on lines are asked for at once, the most GitHub gives.
const LINE_COMMENTS: usize = 100;

/// Where an issue or a pull request is. Read from its address, so that what is shown is what is written to, whatever
/// the remotes of the repository say.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub owner: String,
    pub name: String,
    pub number: u64,
    pub pull: bool,
}

impl Target {
    /// `https://host/owner/name/pull/7` or `…/issues/7`; nothing for other addresses.
    pub fn of(url: &str) -> Option<Self> {
        let parts: Vec<&str> = url.strip_prefix("https://")?.split('/').collect();
        let [host, owner, name, kind, number] = parts.as_slice() else {
            return None;
        };
        let plain = |part: &&str| {
            !part.starts_with(['-', '.'])
                && !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        let pull = match *kind {
            "pull" => true,
            "issues" => false,
            _ => return None,
        };
        // `.github` is a repository that an organization may well have.
        let named = |part: &str| plain(&part.strip_prefix('.').unwrap_or(part));
        (plain(host) && plain(owner) && named(name)).then_some(Self {
            host: (*host).to_owned(),
            owner: (*owner).to_owned(),
            name: (*name).to_owned(),
            number: number.parse().ok()?,
            pull,
        })
    }

    /// What `--repo` of `gh` takes.
    pub fn repository(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.name)
    }

    /// The path of the API under this repository.
    pub fn api(&self, rest: &str) -> String {
        format!("repos/{}/{}/{rest}", self.owner, self.name)
    }
}

/// `text` of another person, without what would act on the terminal or turn around what is read.
pub fn clean(text: &str) -> String {
    let turns = |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.replace("\r\n", "\n")
        .chars()
        .filter(|&c| (!c.is_control() || c == '\n' || c == '\t') && !turns(c))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Comment,
    /// A review, with what it decided.
    Review(String),
    /// A comment on a line of the change; `thread` is what a reply answers.
    Line {
        path: String,
        line: u64,
        thread: u64,
    },
}

/// Something that was said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub author: String,
    /// As GitHub writes it, which sorts by time.
    pub when: String,
    pub kind: EntryKind,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: Checks,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub title: String,
    pub body: String,
    pub author: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    pub draft: bool,
    pub url: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    /// The branch it goes into and the one it comes from.
    pub base: String,
    pub head: String,
    /// The commit that was read, which a merge is held to.
    pub head_commit: String,
    /// What the reviews come to.
    pub decision: String,
    pub entries: Vec<Entry>,
    pub checks: Vec<Check>,
    /// The changed files, or why they are not there.
    pub files: Vec<(String, Vec<DiffLine>)>,
    pub files_problem: Option<String>,
    /// What else could not be read.
    pub problems: Vec<String>,
}

fn text(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default())
}

/// A line of one row: a title or a name, which is not to break the layout.
fn line(value: &Value) -> String {
    text(value).replace(['\n', '\t'], " ")
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn names(value: &Value, key: &str) -> Vec<String> {
    list(value).map(|one| line(&one[key])).collect()
}

/// The detail in what `gh pr view` or `gh issue view` answered.
pub(super) fn viewed(view: &Value) -> Detail {
    let comments = list(&view["comments"]).map(|said| Entry {
        author: line(&said["author"]["login"]),
        when: line(&said["createdAt"]),
        kind: EntryKind::Comment,
        body: text(&said["body"]),
    });
    let reviews = list(&view["reviews"]).map(|said| Entry {
        author: line(&said["author"]["login"]),
        when: line(&said["submittedAt"]),
        kind: EntryKind::Review(line(&said["state"])),
        body: text(&said["body"]),
    });
    // A review that only comments, with nothing of its own, holds nothing but its comments on lines.
    let reviews = reviews.filter(|entry| {
        !(entry.body.trim().is_empty() && entry.kind == EntryKind::Review("COMMENTED".to_owned()))
    });
    let checks = list(&view["statusCheckRollup"]).map(|check| Check {
        name: line(if check["name"].is_string() {
            &check["name"]
        } else {
            &check["context"]
        }),
        state: Checks::of_one(check),
        url: line(if check["detailsUrl"].is_string() {
            &check["detailsUrl"]
        } else {
            &check["targetUrl"]
        }),
    });
    Detail {
        title: line(&view["title"]),
        body: text(&view["body"]),
        author: line(&view["author"]["login"]),
        state: line(&view["state"]),
        draft: view["isDraft"] == true,
        url: line(&view["url"]),
        labels: names(&view["labels"], "name"),
        assignees: names(&view["assignees"], "login"),
        base: line(&view["baseRefName"]),
        head: line(&view["headRefName"]),
        head_commit: line(&view["headRefOid"]),
        decision: line(&view["reviewDecision"]),
        entries: comments.chain(reviews).collect(),
        checks: checks.collect(),
        ..Detail::default()
    }
}

/// The comments on lines in what the API answered.
fn on_lines(answer: &Value) -> impl Iterator<Item = Entry> {
    list(answer).filter_map(|said| {
        let id = said["id"].as_u64()?;
        Some(Entry {
            author: line(&said["user"]["login"]),
            when: line(&said["created_at"]),
            kind: EntryKind::Line {
                path: line(&said["path"]),
                // The line it was made on, when a later commit moved it away.
                line: said["line"]
                    .as_u64()
                    .or_else(|| said["original_line"].as_u64())
                    .unwrap_or_default(),
                thread: said["in_reply_to_id"].as_u64().unwrap_or(id),
            },
            body: text(&said["body"]),
        })
    })
}

/// The ways to merge that the repository allows, the default first; empty when GitHub does not say.
pub fn merge_methods(gh: &Gh, target: &Target) -> Vec<&'static str> {
    let repository = target.repository();
    let fields =
        "viewerDefaultMergeMethod,mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed";
    let Ok(view) = gh.json(&["repo", "view", &repository, "--json", fields]) else {
        return Vec::new();
    };
    methods_of(&view)
}

fn methods_of(view: &Value) -> Vec<&'static str> {
    let mut allowed: Vec<&'static str> = [
        ("MERGE", "mergeCommitAllowed"),
        ("SQUASH", "squashMergeAllowed"),
        ("REBASE", "rebaseMergeAllowed"),
    ]
    .into_iter()
    .filter(|(_, key)| view[*key] == true)
    .map(|(method, _)| method)
    .collect();
    let default = view["viewerDefaultMergeMethod"].as_str();
    allowed.sort_by_key(|method| Some(*method) != default);
    allowed
}

/// Ask GitHub about it. What can be read is given even when a part of it cannot.
pub fn read(gh: &Gh, target: &Target) -> Result<Detail, String> {
    let number = target.number.to_string();
    let repository = target.repository();
    let kind = if target.pull { "pr" } else { "issue" };
    let shared = "number,title,body,state,author,labels,assignees,url,comments";
    let fields = if target.pull {
        format!(
            "{shared},isDraft,baseRefName,headRefName,headRefOid,reviewDecision,reviews,statusCheckRollup"
        )
    } else {
        shared.to_owned()
    };
    let view = gh.json(&[
        kind,
        "view",
        &number,
        "--repo",
        &repository,
        "--json",
        &fields,
    ])?;
    let mut detail = viewed(&view);
    if target.pull {
        let comments = target.api(&format!("pulls/{number}/comments?per_page={LINE_COMMENTS}"));
        match gh.json(&["api", "--hostname", &target.host, &comments]) {
            Ok(answer) => {
                if list(&answer).count() == LINE_COMMENTS {
                    detail.problems.push(trf(
                        "Only the first {} comments on lines are shown",
                        &[&LINE_COMMENTS.to_string()],
                    ));
                }
                detail.entries.extend(on_lines(&answer));
            }
            Err(error) => detail.problems.push(clean(&error)),
        }
        match gh.run(&["pr", "diff", &number, "--repo", &repository], None) {
            Ok(patch) => {
                detail.files = patch_files(&String::from_utf8_lossy(&patch))
                    .into_iter()
                    .map(|(path, mut lines)| {
                        for line in &mut lines {
                            line.text = clean(&line.text);
                        }
                        (clean(&path), lines)
                    })
                    .collect();
            }
            Err(error) => detail.files_problem = Some(clean(&error)),
        }
    }
    detail.entries.sort_by(|a, b| a.when.cmp(&b.when));
    Ok(detail)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_target_is_read_from_the_address_of_github() {
        let target = Target::of("https://github.com/o/.github/pull/7").expect("a pull request");
        assert_eq!(target.repository(), "github.com/o/.github");
        assert_eq!((target.number, target.pull), (7, true));
        assert!(
            !Target::of("https://ghe.test/o/n/issues/3")
                .expect("an issue")
                .pull
        );
        for other in [
            "http://github.com/o/n/pull/7",
            "https://gitlab.com/a/b/-/issues/1",
            "https://github.com/o/n/pulls/7",
            "https://github.com/../n/pull/7",
            "https://github.com/o/n?x=1/pull/7",
            "https://github.com/o/n/pull/x",
        ] {
            assert_eq!(Target::of(other), None, "{other}");
        }
    }

    #[test]
    fn the_allowed_ways_to_merge_are_read_the_default_first() {
        let view = json!({"viewerDefaultMergeMethod": "SQUASH", "mergeCommitAllowed": true,
                          "squashMergeAllowed": true, "rebaseMergeAllowed": false});
        assert_eq!(methods_of(&view), ["SQUASH", "MERGE"]);
        assert_eq!(methods_of(&json!({})), [] as [&str; 0]);
    }

    #[test]
    fn what_others_wrote_is_cleaned_and_put_in_order() {
        let view = json!({
            "title": "a\u{1b}[2J\nb", "body": "one\r\ntwo\u{202e}", "state": "OPEN", "isDraft": true,
            "author": {"login": "x"}, "labels": [{"name": "bug"}], "assignees": [{"login": "y"}],
            "comments": [{"author": {"login": "c"}, "createdAt": "2026-01-02T00:00:00Z", "body": "second"}],
            "reviews": [
                {"author": {"login": "r"}, "submittedAt": "2026-01-01T00:00:00Z", "state": "APPROVED", "body": ""},
                {"author": {"login": "r"}, "submittedAt": "2026-01-01T00:00:00Z", "state": "COMMENTED", "body": " "},
            ],
            "statusCheckRollup": [{"context": "ci", "state": "FAILURE", "targetUrl": "u"}],
        });
        let detail = viewed(&view);
        assert_eq!(detail.title, "a[2J b");
        assert_eq!(detail.body, "one\ntwo");
        assert!(detail.draft);
        assert_eq!(
            (detail.labels, detail.assignees),
            (vec!["bug".to_owned()], vec!["y".to_owned()])
        );
        assert_eq!(detail.entries.len(), 2);
        assert_eq!(detail.checks[0].name, "ci");
        assert_eq!(detail.checks[0].state, Checks::Failed);
        let lines = json!([
            {"id": 5, "user": {"login": "a"}, "path": "f", "line": 3, "body": "x"},
            {"id": 6, "in_reply_to_id": 5, "user": {"login": "b"}, "path": "f", "original_line": 2, "body": "y"},
        ]);
        let threads: Vec<_> = on_lines(&lines).map(|entry| entry.kind).collect();
        let line = |line| EntryKind::Line {
            path: "f".to_owned(),
            line,
            thread: 5,
        };
        assert_eq!(threads, [line(3), line(2)]);
    }
}
