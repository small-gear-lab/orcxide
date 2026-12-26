//! The pull request that `automations watch-pr` waits for. What it says is read by a bot, not shown.

use std::path::Path;

use serde_json::Value;

use crate::github::{Event, Gh};

/// `owner/repo` and the number, from `owner/repo#n` or a link to the pull request or to a page under it.
pub fn pr_ref(text: &str) -> Option<(String, u64)> {
    let text = text.trim();
    let (repository, number) = text
        .split_once('#')
        .filter(|_| !text.contains("://"))
        .or_else(|| {
            let path = text.split_once("github.com/")?.1;
            let (repository, rest) = path.split_once("/pull/")?;
            Some((repository, rest.split(['/', '?', '#']).next()?))
        })?;
    let (owner, name) = repository.split_once('/')?;
    let word = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    };
    let number = number.parse().ok().filter(|&n| n > 0)?;
    (word(owner) && word(name)).then(|| (repository.to_owned(), number))
}

/// What has happened to a pull request, in what `gh pr view` answered: the results of its checks, a conflict, a merge,
/// its closing, and each review and comment. The text of an event says what it is.
///
/// The events are those of `automations watch-pr` of Orca (<https://github.com/stablyai/orca>) at commit
/// 1809e79ac12c: `src/cli/automations/automation-watch-pr.ts`. Copyright (c) 2026 Lovecast Inc., MIT License: see
/// `licenses/orca-MIT.txt`.
pub fn pr_events(answer: &str) -> Result<Vec<Event>, String> {
    let pr: Value = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    let url = pr["url"]
        .as_str()
        .ok_or("gh did not say which pull request")?;
    let head = pr["headRefOid"].as_str().unwrap_or_default();
    let mut found = Vec::new();
    let mut add = |key: String, what: String| {
        found.push(Event {
            key,
            url: what,
            ..Event::default()
        });
    };
    match pr["state"].as_str() {
        Some("MERGED") => add("merged".to_owned(), format!("{url} was merged")),
        Some("CLOSED") => add("closed".to_owned(), format!("{url} was closed")),
        _ => {}
    }
    if pr["mergeable"] == "CONFLICTING" {
        add(format!("conflicted@{head}"), format!("{url} has conflicts"));
    }
    let checks = pr["statusCheckRollup"].as_array();
    let checks = checks.map_or(&[][..], Vec::as_slice);
    // A check run has a status and a conclusion, the status of a commit a state.
    let running = |check: &Value| {
        check["status"].as_str().is_some_and(|s| s != "COMPLETED")
            || matches!(check["state"].as_str(), Some("PENDING" | "EXPECTED"))
    };
    if !checks.is_empty() && !checks.iter().any(running) {
        let failed = checks.iter().any(|check| {
            matches!(
                check["conclusion"]
                    .as_str()
                    .or_else(|| check["state"].as_str()),
                Some(
                    "FAILURE"
                        | "ERROR"
                        | "TIMED_OUT"
                        | "CANCELLED"
                        | "ACTION_REQUIRED"
                        | "STARTUP_FAILURE"
                )
            )
        });
        let how = if failed { "failed" } else { "passed" };
        add(format!("ci@{head}@{how}"), format!("CI {how} on {url}"));
    }
    for (kind, did) in [("reviews", "reviewed"), ("comments", "commented on")] {
        for one in pr[kind].as_array().into_iter().flatten() {
            let author = one["author"]["login"].as_str().unwrap_or("someone");
            let key = one["id"]
                .as_str()
                .or_else(|| one["url"].as_str())
                .or_else(|| one["submittedAt"].as_str());
            if let Some(key) = key {
                add(format!("{kind}@{key}"), format!("{author} {did} {url}"));
            }
        }
    }
    Ok(found)
}

/// Ask `gh`, run as `program`, about the pull request `subject`.
pub fn ask_pr(program: &[String], subject: &str, directory: &Path) -> Result<Vec<Event>, String> {
    let (repository, number) =
        pr_ref(subject).ok_or_else(|| format!("{subject:?} is not a pull request"))?;
    let number = number.to_string();
    let gh = Gh::new(program, directory.to_path_buf());
    let fields = "url,state,mergeable,headRefOid,statusCheckRollup,reviews,comments";
    let words = [
        "pr",
        "view",
        &number,
        "--repo",
        &repository,
        "--json",
        fields,
    ];
    pr_events(&String::from_utf8_lossy(&gh.run(&words, None)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watched_pull_request_says_what_happened_to_it() {
        assert_eq!(
            pr_ref("https://github.com/o/r/pull/7/files"),
            Some(("o/r".to_owned(), 7))
        );
        assert_eq!(pr_ref("o/r#7"), Some(("o/r".to_owned(), 7)));
        for bad in ["o/r", "o#7", "-o/r#7", "o/r#0", "o/r x#1"] {
            assert_eq!(pr_ref(bad), None, "{bad}");
        }
        let open = r#"{"url":"p","state":"OPEN","headRefOid":"a","statusCheckRollup":
            [{"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"IN_PROGRESS","conclusion":""}]}"#;
        assert_eq!(pr_events(open).expect("json"), []);
        let done = r#"{"url":"p","state":"MERGED","mergeable":"CONFLICTING","headRefOid":"a",
            "statusCheckRollup":[{"status":"COMPLETED","conclusion":"SUCCESS"},{"state":"FAILURE"}],
            "reviews":[{"id":"r1","author":{"login":"kim"}}],"comments":[{"url":"c1"}]}"#;
        let keys: Vec<String> = pr_events(done)
            .expect("json")
            .into_iter()
            .map(|event| event.key)
            .collect();
        assert_eq!(
            keys,
            [
                "merged",
                "conflicted@a",
                "ci@a@failed",
                "reviews@r1",
                "comments@c1"
            ]
        );
    }
}
