//! A merge request or issue of GitLab: what there is to read of it, and what is done to it, with `glab`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit 482c3f7633df): src/main/gitlab/work-items/,
//! src/main/gitlab/merge-requests/ (merge-request-state-mutations.ts, merge-request-update.ts,
//! merge-request-review-mutations.ts, mr-discussion-notes.ts, mr-file-diffs.ts, mr-reviewers-and-approvals.ts),
//! src/main/gitlab/issues/issue-update.ts and src/main/gitlab/pipelines/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use orcxide_core::{DiffLine, patch_files};
use serde_json::{Value, json};

use super::gitlab::{encoded, get, range_start, repository, state_of};
use super::{Place, line, web};
use crate::github::branch::State;
use crate::github::item::clean;
use crate::github::items::{Item, Kind};
use crate::github::query::{self, Filter, Whose};

/// Which merge request or issue of the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub merge_request: bool,
    pub number: u64,
}

impl Reference {
    /// The path of it under the project.
    fn path(self) -> String {
        let kind = if self.merge_request {
            "merge_requests"
        } else {
            "issues"
        };
        format!("/{kind}/{}", self.number)
    }

    pub const fn mark(self) -> char {
        if self.merge_request { '!' } else { '#' }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub author: String,
    /// Where the picture of the author is; empty when they have none.
    pub avatar: String,
    pub when: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discussion {
    /// What GitLab answers and resolves it by.
    pub id: String,
    pub resolvable: bool,
    pub resolved: bool,
    /// The file and line it is on.
    pub place: Option<String>,
    /// The oldest first.
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub stage: String,
    pub name: String,
    /// As GitLab says it.
    pub status: String,
    pub state: State,
    pub allowed_to_fail: bool,
    pub url: String,
}

/// The reactions of GitLab that are offered, with what stands for each.
pub const AWARDS: [(&str, &str); 8] = [
    ("thumbsup", "👍"),
    ("thumbsdown", "👎"),
    ("laughing", "😄"),
    ("tada", "🎉"),
    ("confused", "😕"),
    ("heart", "❤️"),
    ("rocket", "🚀"),
    ("eyes", "👀"),
];

/// One reaction of one user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Award {
    pub id: u64,
    pub name: String,
    pub user: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refs {
    pub base: String,
    pub start: String,
    pub head: String,
}

/// A line of the change: its number before, after, or both when it did not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineAt {
    pub path: String,
    pub old_path: String,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Approvals {
    pub approved_by: Vec<String>,
    pub required: u64,
    pub left: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub title: String,
    pub body: String,
    /// `opened`, `closed`, `locked` or `merged`.
    pub state: String,
    pub draft: bool,
    pub author: String,
    pub url: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub reviewers: Vec<String>,
    /// The branch it is of and the one it goes into.
    pub source: String,
    pub target: String,
    /// The commit that was read; nothing pushed since is merged.
    pub head: String,
    pub pipeline: Option<(u64, String, String)>,
    pub jobs: Vec<Job>,
    pub discussions: Vec<Discussion>,
    pub files: Vec<(String, Vec<DiffLine>)>,
    pub approvals: Option<Approvals>,
    /// The numbers of the assignees and reviewers, in the order of their names.
    pub assignee_ids: Vec<u64>,
    pub reviewer_ids: Vec<u64>,
    /// Who can be assigned or asked to review.
    pub members: Vec<(u64, String)>,
    pub awards: Vec<Award>,
    /// The name of the user, to tell which reactions are theirs; empty when not read.
    pub viewer: String,
    /// The commits a comment on a line is placed by.
    pub refs: Option<Refs>,
    /// The names that renamed files had before, by the name they have now.
    pub renamed: std::collections::HashMap<String, String>,
    /// What could not be read.
    pub problems: Vec<String>,
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default())
}

fn names(value: &Value) -> Vec<String> {
    list(value).map(|one| line(&one["username"])).collect()
}

fn discussion(value: &Value) -> Option<Discussion> {
    let raw: Vec<&Value> = list(&value["notes"])
        .filter(|note| note["system"] != true)
        .collect();
    let first = raw.first()?;
    let position = &first["position"];
    let path = line(&position["new_path"]);
    let at = position["new_line"]
        .as_u64()
        .or_else(|| position["old_line"].as_u64());
    let resolvable: Vec<&&Value> = raw.iter().filter(|n| n["resolvable"] == true).collect();
    Some(Discussion {
        id: value["id"]
            .as_str()
            // It goes into a path, so it is to be what it says it is.
            .filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric()))?
            .to_owned(),
        resolvable: !resolvable.is_empty(),
        resolved: !resolvable.is_empty() && resolvable.iter().all(|n| n["resolved"] == true),
        place: (!path.is_empty()).then(|| match at {
            Some(at) => range_start(position).map_or_else(
                || format!("{path}:{at}"),
                |start| format!("{path}:{start}-{at}"),
            ),
            None => path,
        }),
        notes: raw
            .iter()
            .map(|note| Note {
                author: line(&note["author"]["username"]),
                avatar: line(&note["author"]["avatar_url"]),
                when: line(&note["created_at"]),
                body: text(&note["body"]),
            })
            .collect(),
    })
}

fn job(value: &Value) -> Option<Job> {
    let status = line(&value["status"]);
    let allowed = value["allow_failure"] == true;
    Some(Job {
        id: value["id"].as_u64()?,
        stage: line(&value["stage"]),
        name: line(&value["name"]),
        state: if status == "failed" && allowed {
            State::Neutral
        } else {
            state_of(&status)
        },
        allowed_to_fail: allowed,
        url: web(&line(&value["web_url"])),
        status,
    })
}

/// The changes of the files of a merge request, as the lines of one patch.
fn files(value: &Value) -> Vec<(String, Vec<DiffLine>)> {
    use std::fmt::Write as _;
    let mut patch = String::new();
    for file in list(value) {
        let (old, new) = (line(&file["old_path"]), line(&file["new_path"]));
        let _ = writeln!(patch, "diff --git a/{old} b/{new}");
        if file["new_file"] == true {
            let _ = writeln!(patch, "new file mode 100644\n--- /dev/null\n+++ b/{new}");
        } else if file["deleted_file"] == true {
            let _ = writeln!(
                patch,
                "deleted file mode 100644\n--- a/{old}\n+++ /dev/null"
            );
        } else {
            if file["renamed_file"] == true {
                let _ = writeln!(patch, "rename from {old}\nrename to {new}");
            }
            let _ = writeln!(patch, "--- a/{old}\n+++ b/{new}");
        }
        let diff = text(&file["diff"]);
        patch.push_str(&diff);
        if !diff.ends_with('\n') {
            patch.push('\n');
        }
    }
    patch_files(&patch)
}

/// Keep what was read, or say why it could not be.
fn kept<T: Default>(problems: &mut Vec<String>, read: Result<T, String>) -> T {
    read.unwrap_or_else(|problem| {
        problems.push(clean(&problem));
        T::default()
    })
}

fn numbers(value: &Value) -> Vec<u64> {
    list(value).filter_map(|one| one["id"].as_u64()).collect()
}

/// Read what can be chosen, and the reactions. What is not told is only not offered.
fn offered(place: &Place, at: &str, detail: &mut Detail) {
    if let Ok(found) = get(place, "/members/all?per_page=100") {
        detail.members = list(&found)
            .filter_map(|one| Some((one["id"].as_u64()?, line(&one["username"]))))
            .collect();
    }
    if let Ok(found) = get(place, &format!("{at}/award_emoji?per_page=100")) {
        detail.awards = list(&found)
            .filter_map(|one| {
                Some(Award {
                    id: one["id"].as_u64()?,
                    name: line(&one["name"]),
                    user: line(&one["user"]["username"]),
                })
            })
            .collect();
    }
    if !detail.awards.is_empty()
        && let Ok(user) = place.glab.json(&["api", "--hostname", &place.host, "user"])
    {
        detail.viewer = line(&user["username"]);
    }
}

fn read_merge_request(place: &Place, at: &str, raw: &Value, detail: &mut Detail) {
    let pipeline = if raw["head_pipeline"].is_object() {
        &raw["head_pipeline"]
    } else {
        &raw["pipeline"]
    };
    if let Some(id) = pipeline["id"].as_u64() {
        detail.pipeline = Some((
            id,
            line(&pipeline["status"]),
            web(&line(&pipeline["web_url"])),
        ));
        let jobs = get(place, &format!("/pipelines/{id}/jobs?per_page=100"));
        let jobs = kept(&mut detail.problems, jobs);
        detail.jobs = list(&jobs).filter_map(job).collect();
    }
    let changed = get(place, &format!("{at}/diffs?per_page=100"));
    let changed = kept(&mut detail.problems, changed);
    detail.files = files(&changed);
    detail.renamed = list(&changed)
        .filter(|file| file["renamed_file"] == true)
        .map(|file| (line(&file["new_path"]), line(&file["old_path"])))
        .collect();
    let refs = &raw["diff_refs"];
    let commit = |name: &str| refs[name].as_str().map(str::to_owned);
    detail.refs = commit("base_sha")
        .zip(commit("start_sha"))
        .zip(commit("head_sha"))
        .map(|((base, start), head)| Refs { base, start, head });
    // Some tiers have no approvals; that is not a fault of the page.
    if let Ok(said) = get(place, &format!("{at}/approvals")) {
        detail.approvals = Some(Approvals {
            approved_by: list(&said["approved_by"])
                .map(|one| line(&one["user"]["username"]))
                .collect(),
            required: said["approvals_required"].as_u64().unwrap_or_default(),
            left: said["approvals_left"].as_u64().unwrap_or_default(),
        });
    }
}

pub fn read(place: &Place, reference: Reference) -> Result<Detail, String> {
    let at = reference.path();
    let raw = get(place, &at).map_err(|error| clean(&error))?;
    let mut detail = Detail {
        title: line(&raw["title"]),
        body: text(&raw["description"]),
        state: line(&raw["state"]),
        draft: raw["draft"] == true || raw["work_in_progress"] == true,
        author: line(&raw["author"]["username"]),
        url: web(&line(&raw["web_url"])),
        labels: list(&raw["labels"]).map(line).collect(),
        assignees: names(&raw["assignees"]),
        reviewers: names(&raw["reviewers"]),
        source: line(&raw["source_branch"]),
        target: line(&raw["target_branch"]),
        head: line(&raw["sha"]),
        assignee_ids: numbers(&raw["assignees"]),
        reviewer_ids: numbers(&raw["reviewers"]),
        ..Detail::default()
    };
    let talk = get(place, &format!("{at}/discussions?per_page=100"));
    let talk = kept(&mut detail.problems, talk);
    detail.discussions = list(&talk).filter_map(discussion).collect();
    if reference.merge_request {
        read_merge_request(place, &at, &raw, &mut detail);
    }
    offered(place, &at, &mut detail);
    Ok(detail)
}

/// What is done on GitLab. Each is shown and agreed to before it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Comment(String),
    /// An answer in the discussion of this id.
    Reply(String, String),
    Resolve(String, bool),
    Close,
    Reopen,
    /// Mark a draft as ready for review.
    Ready,
    Approve,
    Revoke,
    /// Merge the commit that was seen.
    Merge(String),
    /// The same, as one commit.
    Squash(String),
    /// Rebase it and merge. That replaces the head, so it is not held to a commit.
    Rebase,
    /// Who is to be assigned, or asked to review, in place of who is now.
    Members {
        reviewers: bool,
        ids: Vec<u64>,
        added: Vec<String>,
        removed: Vec<String>,
    },
    /// Give this reaction.
    Award(&'static str),
    /// Take the reaction of this number back.
    Unaward(u64, &'static str),
    LineComment {
        body: String,
        refs: Refs,
        at: LineAt,
    },
    /// What of title and description changed, and the labels to add and to take away.
    Edit {
        title: Option<String>,
        body: Option<String>,
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// Run a job of a pipeline again.
    Retry(u64),
    NewIssue {
        title: String,
        body: String,
    },
}

/// The method, the path under the project and the body of a change of who an item is given to, of a reaction or of a
/// comment on a line.
fn given(path: &str, change: &Change) -> (&'static str, String, Value) {
    match change {
        Change::Members { reviewers, ids, .. } => {
            let key = if *reviewers {
                "reviewer_ids"
            } else {
                "assignee_ids"
            };
            // An empty list is not taken for one by every version; 0 takes everyone away.
            let ids = if ids.is_empty() { vec![0] } else { ids.clone() };
            ("PUT", path.to_owned(), json!({ key: ids }))
        }
        Change::Award(name) => ("POST", format!("{path}/award_emoji"), json!({"name": name})),
        Change::Unaward(award, _) => ("DELETE", format!("{path}/award_emoji/{award}"), json!({})),
        Change::LineComment { body, refs, at } => {
            let mut position = json!({
                "position_type": "text",
                "base_sha": refs.base,
                "start_sha": refs.start,
                "head_sha": refs.head,
                "old_path": at.old_path,
                "new_path": at.path,
            });
            if let Some(old) = at.old {
                position["old_line"] = old.into();
            }
            if let Some(new) = at.new {
                position["new_line"] = new.into();
            }
            (
                "POST",
                format!("{path}/discussions"),
                json!({"body": body, "position": position}),
            )
        }
        _ => unreachable!(),
    }
}

/// What runs `glab` for a change: the words, and what is written to its standard input.
pub fn command(place: &Place, at: Reference, change: &Change) -> (Vec<String>, Option<String>) {
    let own = |words: &[&str]| words.iter().map(|&w| w.to_owned()).collect::<Vec<_>>();
    let number = at.number.to_string();
    let repository = format!("--repo={}", repository(place));
    let project = format!("projects/{}", encoded(&place.path));
    // Texts go on the standard input, where none is taken for an option or a file.
    let api = |method: &str, rest: String, body: Value| {
        let mut words = own(&["api", "--hostname", &place.host, "--method", method]);
        words.push(format!("{project}{rest}"));
        words.extend(own(&[
            "--header",
            "Content-Type: application/json",
            "--input",
            "-",
        ]));
        (words, Some(body.to_string()))
    };
    let on = |words: &[&str]| {
        let kind = if at.merge_request { "mr" } else { "issue" };
        let mut all = own(&[kind]);
        all.extend(own(words));
        all.extend([number.clone(), repository.clone()]);
        all
    };
    let path = at.path();
    match change {
        Change::Comment(body) => api("POST", format!("{path}/notes"), json!({"body": body})),
        Change::Reply(discussion, body) => api(
            "POST",
            format!("{path}/discussions/{discussion}/notes"),
            json!({"body": body}),
        ),
        Change::Resolve(discussion, resolved) => api(
            "PUT",
            format!("{path}/discussions/{discussion}"),
            json!({"resolved": resolved}),
        ),
        Change::Close => (on(&["close"]), None),
        Change::Reopen => (on(&["reopen"]), None),
        Change::Ready => {
            let mut words = on(&["update"]);
            words.push("--ready".to_owned());
            (words, None)
        }
        Change::Approve => (on(&["approve"]), None),
        Change::Revoke => (on(&["revoke"]), None),
        Change::Merge(head) | Change::Squash(head) => {
            let mut words = on(&["merge"]);
            words.push("--yes".to_owned());
            if matches!(change, Change::Squash(_)) {
                words.push("--squash".to_owned());
            }
            // It goes on the command line, so it is to be what it says it is.
            if !head.is_empty() && head.chars().all(|c| c.is_ascii_hexdigit()) {
                words.push(format!("--sha={head}"));
            }
            (words, None)
        }
        Change::Rebase => {
            let mut words = on(&["merge"]);
            words.extend(["--yes".to_owned(), "--rebase".to_owned()]);
            (words, None)
        }
        Change::Edit {
            title,
            body,
            add,
            remove,
        } => {
            let mut fields = serde_json::Map::new();
            let mut set = |key: &str, value: Option<String>| {
                if let Some(value) = value {
                    fields.insert(key.to_owned(), value.into());
                }
            };
            set("title", title.clone());
            set("description", body.clone());
            set("add_labels", (!add.is_empty()).then(|| add.join(",")));
            set(
                "remove_labels",
                (!remove.is_empty()).then(|| remove.join(",")),
            );
            api("PUT", path, Value::Object(fields))
        }
        Change::Members { .. }
        | Change::Award(_)
        | Change::Unaward(..)
        | Change::LineComment { .. } => {
            let (method, rest, body) = given(&path, change);
            api(method, rest, body)
        }
        Change::Retry(job) => api("POST", format!("/jobs/{job}/retry"), json!({})),
        Change::NewIssue { title, body } => api(
            "POST",
            "/issues".to_owned(),
            json!({"title": title, "description": body}),
        ),
    }
}

/// Send it. What is new gives its address.
pub fn send(place: &Place, at: Reference, change: &Change) -> Result<String, String> {
    let (words, input) = command(place, at, change);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let answer = place
        .glab
        .run(&words, input.as_deref())
        .map_err(|error| clean(&error))?;
    let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
    Ok(web(answer["web_url"].as_str().unwrap_or_default()))
}

/// A thing that waits for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Todo {
    /// Why it is there, as GitLab says it.
    pub action: String,
    pub title: String,
    pub url: String,
    pub project: String,
    pub author: String,
    /// `MergeRequest`, `Issue` and so on, and its number there.
    pub kind: String,
    pub number: Option<u64>,
    /// The day it was last changed.
    pub updated: String,
}

/// The pending to-dos of the user, of every project.
pub fn todos(place: &Place) -> Result<Vec<Todo>, String> {
    let answer = place.glab.json(&[
        "api",
        "--hostname",
        &place.host,
        "todos?state=pending&per_page=50",
    ])?;
    Ok(list(&answer)
        .map(|todo| Todo {
            action: line(&todo["action_name"]).replace('_', " "),
            title: line(&todo["target"]["title"]),
            url: web(&line(&todo["target_url"])),
            project: line(&todo["project"]["path_with_namespace"]),
            author: line(&todo["author"]["username"]),
            kind: line(&todo["target_type"]),
            number: todo["target"]["iid"].as_u64(),
            updated: line(&todo["updated_at"]).chars().take(10).collect(),
        })
        .collect())
}

fn row(value: &Value, kind: Kind) -> Option<Item> {
    Some(Item {
        number: value["iid"].as_u64()?,
        title: line(&value["title"]),
        url: web(value["web_url"].as_str()?),
        kind,
        checks: crate::github::items::Checks::None,
        done: match value["state"].as_str() {
            Some("closed") => "closed",
            Some("merged") => "merged",
            _ => "",
        },
        about: crate::github::items::About::default(),
    })
}

/// What is asked of the list of merge requests or issues for `filter`. `viewer` is the number of the user, which
/// GitLab wants for what the user reviews.
fn asked(filter: &Filter, merge_requests: bool, viewer: u64) -> String {
    let kind = if merge_requests {
        "merge_requests"
    } else {
        "issues"
    };
    let mut asked = format!(
        "/{kind}?page={}&per_page={}&order_by=updated_at&sort=desc",
        filter.page + 1,
        filter.per_page
    );
    asked.push_str(match filter.state {
        query::State::Open => "&state=opened",
        query::State::Closed => "&state=closed",
        query::State::Merged => "&state=merged",
        query::State::Any => "",
    });
    match filter.whose {
        Whose::Anyone => {}
        Whose::Mine => asked.push_str("&scope=created_by_me"),
        Whose::AssignedToMe => asked.push_str("&scope=assigned_to_me"),
        Whose::ReviewRequested => {
            asked.push_str("&scope=all&reviewer_id=");
            asked.push_str(&viewer.to_string());
        }
    }
    if let Some(author) = &filter.author {
        // GitLab has no `@me`; what the user created is asked for by scope.
        if author == "@me" {
            asked.push_str("&scope=created_by_me");
        } else {
            asked.push_str("&author_username=");
            asked.push_str(&encoded(author));
        }
    }
    if !filter.labels.is_empty() {
        asked.push_str("&labels=");
        asked.push_str(&encoded(&filter.labels.join(",")));
    }
    if !filter.text.trim().is_empty() {
        asked.push_str("&search=");
        asked.push_str(&encoded(filter.text.trim()));
    }
    asked
}

/// A page of the merge requests and then of the issues that `filter` lets through, and whether another follows.
pub fn listing(place: &Place, filter: &Filter) -> Result<(Vec<Item>, bool), String> {
    let viewer = if filter.whose == Whose::ReviewRequested {
        let user = place
            .glab
            .json(&["api", "--hostname", &place.host, "user"])?;
        user["id"].as_u64().unwrap_or_default()
    } else {
        0
    };
    let mut items = Vec::new();
    let mut more = false;
    let kinds = [
        (filter.pulls(), true, Kind::MergeRequest),
        (filter.issues(), false, Kind::Issue),
    ];
    for (wanted, merge_requests, kind) in kinds {
        if !wanted {
            continue;
        }
        let answer = get(place, &asked(filter, merge_requests, viewer))?;
        more |= list(&answer).count() >= filter.per_page;
        items.extend(list(&answer).filter_map(|one| row(one, kind)));
    }
    Ok((items, more))
}
