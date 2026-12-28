//! Which files of a pull request the viewer has marked as viewed, which GitHub keeps.
//!
//! The query and the two mutations follow Orca (<https://github.com/stablyai/orca>, commit ac959917bc5a):
//! src/main/github/pull-requests/files/pull-request-detail-query.ts and
//! src/main/github/client/update/pr-file-viewed.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::collections::BTreeMap;

use serde_json::Value;

use super::Gh;
use super::item::{Target, clean};

/// As many pages of a hundred files as Orca reads.
const PAGES: usize = 3;

const QUERY: &str = "query($owner: String!, $repo: String!, $number: Int!, $after: String) { \
     repository(owner: $owner, name: $repo) { viewedPullRequest: pullRequest(number: $number) { \
     files(first: 100, after: $after) { pageInfo { hasNextPage endCursor } \
     nodes { path viewerViewedState } } } } }";

/// A changed file that can be marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The path as GitHub has it, which is what is sent back.
    pub path: String,
    /// A file that changed since it was marked counts as not viewed.
    pub viewed: bool,
}

/// The marks by the path as it is shown; none when GitHub does not say.
pub fn read(gh: &Gh, target: &Target) -> BTreeMap<String, Mark> {
    let mut marks = BTreeMap::new();
    let mut after: Option<String> = None;
    let query = format!("query={QUERY}");
    let owner = format!("owner={}", target.owner);
    let name = format!("repo={}", target.name);
    let number = format!("number={}", target.number);
    for _ in 0..PAGES {
        let mut asked = vec!["api", "--hostname", &target.host, "graphql", "-f", &query];
        asked.extend(["-f", &owner, "-f", &name, "-F", &number]);
        let cursor = after.as_ref().map(|after| format!("after={after}"));
        if let Some(cursor) = &cursor {
            asked.extend(["-f", cursor]);
        }
        let Ok(answer) = gh.json(&asked) else {
            break;
        };
        let files = &answer["data"]["repository"]["viewedPullRequest"]["files"];
        marks.extend(page(files));
        let info = &files["pageInfo"];
        let next = info["endCursor"].as_str().map(str::to_owned);
        if info["hasNextPage"] != true || next.is_none() || next == after {
            break;
        }
        after = next;
    }
    marks
}

fn page(files: &Value) -> impl Iterator<Item = (String, Mark)> {
    files["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let path = file["path"].as_str()?.to_owned();
            let viewed = file["viewerViewedState"] == "VIEWED";
            Some((clean(&path), Mark { path, viewed }))
        })
}

/// Mark the file at `path` of the pull request that GitHub knows as `subject`, or take the mark away.
///
/// # Errors
///
/// What `gh` said.
pub fn set(
    gh: &Gh,
    target: &Target,
    subject: &str,
    path: &str,
    viewed: bool,
) -> Result<(), String> {
    let mutation = if viewed {
        "markFileAsViewed"
    } else {
        "unmarkFileAsViewed"
    };
    let query = format!(
        "query=mutation($pullRequestId: ID!, $path: String!) {{ {mutation}(input: {{ pullRequestId: \
         $pullRequestId, path: $path }}) {{ pullRequest {{ id }} }} }}"
    );
    let subject = format!("pullRequestId={subject}");
    let path = format!("path={path}");
    let asked = [
        "api",
        "--hostname",
        &target.host,
        "graphql",
        "-f",
        &query,
        "-f",
        &subject,
        "-f",
        &path,
    ];
    gh.run(&asked, None).map(drop)
}
