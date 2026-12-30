//! One issue or pull request of GitHub: what it says, what was said about it and, of a pull request, what it changes.
//!
//! All of it is written by whoever can write on GitHub, so it is only shown: control characters and the marks that
//! turn the direction of text are taken out.
//!
//! The fields that are asked for and the parts that are shown follow Orca (<https://github.com/stablyai/orca>, commit
//! 5958ef38fc61): src/main/github/project-view/work-item-details.ts, src/main/github/issues/issue-work-item-details.ts
//! and src/renderer/src/components/github-item-dialog/. The reactions follow src/main/github/comments/comment-reactions.ts
//! and what can be given as labels, assignees and reviewers src/main/github/client/update/ (commit 9e2ada721b08).
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use crate::i18n::trf;
use orcxide_core::{DiffLine, patch_files, patch_parts};
use serde_json::Value;

use super::Gh;
use super::branch::{self, State};
use super::items::Checks;
use super::merge_state::{self, Standing};
use super::timeline;
use super::viewed::{self, Mark};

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

/// The reactions GitHub has, with what stands for each.
pub const REACTIONS: [(&str, &str); 8] = [
    ("THUMBS_UP", "👍"),
    ("THUMBS_DOWN", "👎"),
    ("LAUGH", "😄"),
    ("HOORAY", "🎉"),
    ("CONFUSED", "😕"),
    ("HEART", "❤️"),
    ("ROCKET", "🚀"),
    ("EYES", "👀"),
];

/// How many gave one reaction to a text, and whether the user is among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub content: &'static str,
    pub count: u64,
    pub mine: bool,
}

/// Something that was said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub author: String,
    /// As GitHub writes it, which sorts by time.
    pub when: String,
    pub kind: EntryKind,
    pub body: String,
    /// What GitHub knows it by, which a reaction is given to; empty when it did not say.
    pub subject: String,
    /// Why it was hidden on GitHub, when it was: `spam`, `outdated` and so on.
    pub hidden: Option<String>,
    /// Its own page; empty when GitHub did not say.
    pub url: String,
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
    /// Who is asked to review and has not yet.
    pub reviewers: Vec<String>,
    /// The labels of the repository, and who can be assigned or asked to review; empty when not read.
    pub labels_offered: Vec<String>,
    pub people: Vec<String>,
    /// The ways to merge that the repository allows, the default first.
    pub merge_methods: Vec<&'static str>,
    /// What GitHub knows the item by.
    pub subject: String,
    /// By what they were given to.
    pub reactions: HashMap<String, Vec<Reaction>>,
    /// The branch it goes into and the one it comes from.
    pub base: String,
    pub head: String,
    /// The commit that was read, which a merge is held to.
    pub head_commit: String,
    /// What the reviews come to.
    pub decision: String,
    pub entries: Vec<Entry>,
    /// Of a pull request: whether it can be merged, what its checks come to and how many of them are broken.
    pub standing: Standing,
    pub outcome: Option<merge_state::Outcome>,
    pub broken: usize,
    /// What else happened to an issue.
    pub events: Vec<timeline::Event>,
    pub checks: Vec<Check>,
    /// The changed files, or why they are not there.
    pub files: Vec<(String, Vec<DiffLine>)>,
    /// The part of the patch of each of those files.
    pub patches: Vec<String>,
    /// The tip of the branch it goes into.
    pub base_commit: String,
    pub files_problem: Option<String>,
    /// Which of those files can be marked as viewed, and are.
    pub marks: BTreeMap<String, Mark>,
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
        subject: line(&said["id"]),
        hidden: (said["isMinimized"] == true).then(|| reason(said)),
        url: line(&said["url"]),
    });
    let reviews = list(&view["reviews"]).map(|said| Entry {
        author: line(&said["author"]["login"]),
        when: line(&said["submittedAt"]),
        kind: EntryKind::Review(line(&said["state"])),
        body: text(&said["body"]),
        subject: line(&said["id"]),
        hidden: None,
        url: line(&said["url"]),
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
        // A team that is asked has a name, not a login.
        reviewers: list(&view["reviewRequests"])
            .map(|one| {
                line(if one["login"].is_string() {
                    &one["login"]
                } else {
                    &one["slug"]
                })
            })
            .filter(|name| !name.is_empty())
            .collect(),
        subject: line(&view["id"]),
        base: line(&view["baseRefName"]),
        head: line(&view["headRefName"]),
        head_commit: line(&view["headRefOid"]),
        base_commit: line(&view["baseRefOid"]),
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
            subject: line(&said["node_id"]),
            hidden: None,
            url: line(&said["html_url"]),
        })
    })
}

/// The comments on lines at `path`, page after page, and why a page could not be read.
pub(super) fn every_line_comment(
    path: &str,
    ask: impl Fn(&str) -> Result<Value, String>,
) -> (Value, Option<String>) {
    let mut found = Vec::new();
    let mut page = 1;
    let problem = loop {
        let mut asked = format!("{path}?per_page={LINE_COMMENTS}");
        if page > 1 {
            let _ = write!(asked, "&page={page}");
        }
        match ask(&asked) {
            Ok(Value::Array(said)) => {
                let full = said.len() == LINE_COMMENTS;
                found.extend(said);
                if !full {
                    break None;
                }
                page += 1;
            }
            Ok(_) => break None,
            Err(error) => break Some(error),
        }
    };
    (Value::Array(found), problem)
}

/// Read what can be chosen for the item, and the reactions. What is not told is only not offered.
fn offered(gh: &Gh, target: &Target, detail: &mut Detail) {
    let repository = target.repository();
    let labels = [
        "label",
        "list",
        "--repo",
        &repository,
        "--limit",
        "200",
        "--json",
        "name",
    ];
    if let Ok(found) = gh.json(&labels) {
        detail.labels_offered = names(&found, "name");
    }
    let path = target.api("assignees?per_page=100");
    if let Ok(found) = gh.json(&["api", "--hostname", &target.host, &path]) {
        detail.people = names(&found, "login");
    }
    if target.pull && detail.state == "OPEN" {
        detail.merge_methods = merge_methods(gh, target);
    }
    let subjects: Vec<String> = std::iter::once(&detail.subject)
        .chain(detail.entries.iter().map(|entry| &entry.subject))
        .filter(|subject| !subject.is_empty())
        .map(|subject| format!("ids[]={subject}"))
        .collect();
    for answer in asked_of(gh, target, &subjects) {
        detail.reactions.extend(reactions(&answer));
        let hidden = hidden_of(&answer);
        for entry in &mut detail.entries {
            if let Some(reason) = hidden.get(&entry.subject) {
                entry.hidden = Some(reason.clone());
            }
        }
    }
}

/// What GitHub answers on the reactions of `subjects`, each written as a variable of the question.
fn asked_of(gh: &Gh, target: &Target, subjects: &[String]) -> Vec<Value> {
    let query = format!("query={REACTIONS_QUERY}");
    // The most one question takes is 100.
    let answers = subjects.chunks(100).filter_map(|subjects| {
        let mut asked = vec!["api", "--hostname", &target.host, "graphql", "-f", &query];
        for subject in subjects {
            asked.extend(["-f", subject]);
        }
        gh.json(&asked).ok()
    });
    answers.collect()
}

/// The reactions to the texts of `entries`, by what GitHub knows them by. What is not told is only not offered.
pub(super) fn reactions_of(
    gh: &Gh,
    target: &Target,
    entries: &[Entry],
) -> HashMap<String, Vec<Reaction>> {
    let subjects: Vec<String> = entries
        .iter()
        .filter(|entry| !entry.subject.is_empty())
        .map(|entry| format!("ids[]={}", entry.subject))
        .collect();
    let answers = asked_of(gh, target, &subjects);
    answers.iter().flat_map(reactions).collect()
}

const REACTIONS_QUERY: &str = "query($ids: [ID!]!) { nodes(ids: $ids) { ... on Reactable { id \
     reactionGroups { content viewerHasReacted reactors { totalCount } } } \
     ... on Minimizable { id isMinimized minimizedReason } } }";

/// Why each of the hidden ones was hidden. Ported from Orca (<https://github.com/stablyai/orca>) at commit
/// ac959917bc5a: src/main/github/comments/hidden-comment-fields.ts and src/shared/github/comments/hidden-comment-label.ts.
/// Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.
pub(super) fn hidden_of(answer: &Value) -> HashMap<String, String> {
    list(&answer["data"]["nodes"])
        .filter(|node| node["isMinimized"] == true)
        .filter_map(|node| Some((node["id"].as_str()?.to_owned(), reason(node))))
        .collect()
}

/// The line that stands for a hidden comment.
pub fn hidden_label(reason: &str, author: &str) -> String {
    let said = match reason {
        "abuse" => "Comment by {} marked as abuse",
        "duplicate" => "Comment by {} marked as duplicate",
        "low-quality" => "Comment by {} marked as low quality",
        "off-topic" => "Comment by {} marked as off-topic",
        "outdated" => "Comment by {} marked as outdated",
        "resolved" => "Comment by {} marked as resolved",
        "spam" => "Comment by {} marked as spam",
        _ => "Hidden comment by {}",
    };
    trf(said, &[author])
}

/// The reason of a comment that is known to be hidden.
pub(super) fn reason(node: &Value) -> String {
    let said = node["minimizedReason"]
        .as_str()
        .filter(|said| !said.is_empty());
    said.unwrap_or("unknown").to_owned()
}

pub(super) fn reactions(answer: &Value) -> HashMap<String, Vec<Reaction>> {
    list(&answer["data"]["nodes"])
        .filter_map(|node| {
            let given = list(&node["reactionGroups"]).filter_map(|group| {
                let count = group["reactors"]["totalCount"].as_u64()?;
                let (content, _) = REACTIONS
                    .iter()
                    .find(|(content, _)| group["content"] == *content)?;
                (count > 0).then(|| Reaction {
                    content,
                    count,
                    mine: group["viewerHasReacted"] == true,
                })
            });
            Some((node["id"].as_str()?.to_owned(), given.collect()))
        })
        .collect()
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
    let shared = "id,number,title,body,state,author,labels,assignees,url,comments";
    let fields = if target.pull {
        format!(
            "{shared},isDraft,baseRefName,headRefName,headRefOid,baseRefOid,reviewDecision,reviews,reviewRequests,\
             statusCheckRollup,mergeable,mergeStateStatus,autoMergeRequest"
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
        let states: Vec<State> = list(&view["statusCheckRollup"])
            .map(|check| branch::check(check, target).state)
            .collect();
        detail.broken = (states.iter())
            .filter(|state| matches!(state, State::Failed | State::Cancelled))
            .count();
        detail.outcome = merge_state::outcome(states);
        detail.standing = branch::standing(&view);
        let comments = target.api(&format!("pulls/{number}/comments"));
        let (read, problem) = every_line_comment(&comments, |path| {
            gh.json(&["api", "--hostname", &target.host, path])
        });
        detail.entries.extend(on_lines(&read));
        detail.problems.extend(problem.map(|error| clean(&error)));
        match gh.run(&["pr", "diff", &number, "--repo", &repository], None) {
            Ok(patch) => {
                let patch = String::from_utf8_lossy(&patch);
                (detail.files, detail.patches) = patch_parts(&patch)
                    .into_iter()
                    .flat_map(|part| {
                        (patch_files(part).into_iter()).map(move |(path, mut lines)| {
                            for line in &mut lines {
                                line.text = clean(&line.text);
                            }
                            // What turns the direction of text is taken out of the patch as of its lines.
                            ((clean(&path), lines), part.to_owned())
                        })
                    })
                    .unzip();
            }
            Err(error) => detail.files_problem = Some(clean(&error)),
        }
        if !detail.files.is_empty() {
            detail.marks = viewed::read(gh, target);
        }
    }
    if !target.pull {
        detail.events = timeline::read(gh, target);
    }
    detail.entries.sort_by(|a, b| a.when.cmp(&b.when));
    offered(gh, target, &mut detail);
    if target.pull && detail.state == "OPEN" {
        // What the rules of the base branch leave of the ways to merge is what counts, where GitHub says it.
        let allowed = branch::merging_into(gh, target, &detail.base, &mut detail.standing);
        if !allowed.is_empty() {
            detail.merge_methods = allowed;
        }
    }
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
    fn a_comment_that_gh_lists_as_hidden_is_known_to_be() {
        let view = serde_json::json!({ "comments": [
            { "id": "a", "body": "x", "isMinimized": true, "minimizedReason": "spam" },
            { "id": "b", "body": "y", "isMinimized": false, "minimizedReason": "" },
        ] });
        let hidden: Vec<_> = viewed(&view)
            .entries
            .into_iter()
            .map(|e| e.hidden)
            .collect();
        assert_eq!(hidden, [Some("spam".to_owned()), None]);
    }

    #[test]
    fn a_hidden_comment_is_known_by_its_reason() {
        let answer = json!({"data": {"nodes": [
            {"id": "a", "isMinimized": true, "minimizedReason": "off-topic"},
            {"id": "b", "isMinimized": false, "minimizedReason": null},
            {"id": "c", "isMinimized": true, "minimizedReason": null},
            null,
        ]}});
        let hidden = hidden_of(&answer);
        assert_eq!(hidden.len(), 2);
        assert_eq!(
            hidden_label(&hidden["a"], "ann"),
            "Comment by ann marked as off-topic"
        );
        assert_eq!(hidden_label(&hidden["c"], "ann"), "Hidden comment by ann");
    }

    #[test]
    fn reactions_are_counted_and_those_of_the_user_marked() {
        let answer = json!({"data": {"nodes": [{"id": "I_1", "reactionGroups": [
            {"content": "THUMBS_UP", "viewerHasReacted": true, "reactors": {"totalCount": 2}},
            {"content": "EYES", "viewerHasReacted": false, "reactors": {"totalCount": 0}},
        ]}, null]}});
        let found = reactions(&answer);
        assert_eq!(
            found["I_1"],
            [Reaction {
                content: "THUMBS_UP",
                count: 2,
                mine: true
            }]
        );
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
