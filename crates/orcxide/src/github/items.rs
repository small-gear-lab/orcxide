//! Issues and pull requests of a repository, and what is said against a pull request.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// How the checks of a pull request are, the worst of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Checks {
    None,
    Passed,
    Running,
    Failed,
}

impl Checks {
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Passed => "passed",
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }

    fn of_one(check: &Value) -> Self {
        // A check run says `conclusion`, a status of a commit says `state`.
        let said = check["conclusion"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| check["state"].as_str());
        match said {
            Some("SUCCESS" | "SKIPPED" | "NEUTRAL") => Self::Passed,
            None | Some("PENDING" | "EXPECTED") => Self::Running,
            Some(_) => Self::Failed,
        }
    }

    fn of(rollup: &Value) -> Self {
        let all = rollup.as_array().into_iter().flatten();
        all.map(Self::of_one).max().unwrap_or(Self::None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// A pull request and not an issue.
    pub pull: bool,
    pub checks: Checks,
}

impl Item {
    /// What a workspace for it is called.
    pub fn workspace_name(&self) -> String {
        let kind = if self.pull { "pr" } else { "issue" };
        let words: Vec<&str> = self.title.split_whitespace().take(6).collect();
        format!("{kind} {} {}", self.number, words.join(" "))
    }
}

fn gh(directory: &Path, args: &[&str]) -> Result<Value, String> {
    let output = Command::new("gh")
        .args(args)
        .current_dir(directory)
        .output()
        .map_err(|error| format!("gh: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())
}

fn parse(list: &Value, pull: bool) -> Vec<Item> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Item {
                number: item["number"].as_u64()?,
                title: item["title"].as_str()?.to_owned(),
                url: item["url"].as_str()?.to_owned(),
                pull,
                checks: Checks::of(&item["statusCheckRollup"]),
            })
        })
        .collect()
}

/// The open pull requests and then the open issues of the repository at `directory`.
pub fn list(directory: &Path) -> Result<Vec<Item>, String> {
    let fields = "number,title,url,statusCheckRollup";
    let pulls = gh(
        directory,
        &["pr", "list", "--limit", "50", "--json", fields],
    )?;
    let fields = "number,title,url";
    let issues = gh(
        directory,
        &["issue", "list", "--limit", "50", "--json", fields],
    )?;
    let mut all = parse(&pulls, true);
    all.extend(parse(&issues, false));
    Ok(all)
}

/// Get the commits of a pull request, and say what a worktree for it starts from.
pub fn fetch_pull(directory: &Path, number: u64) -> Result<String, String> {
    let start = format!("origin/pr/{number}");
    let wanted = format!("+pull/{number}/head:refs/remotes/{start}");
    let output = Command::new("git")
        .args(["fetch", "origin", &wanted])
        .current_dir(directory)
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if output.status.success() {
        Ok(start)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn trusted(association: &Value) -> bool {
    matches!(
        association.as_str(),
        Some("OWNER" | "MEMBER" | "COLLABORATOR")
    )
}

/// The text that is gathered, and how many comments were not taken into it.
struct Report {
    text: String,
    left_out: usize,
}

impl Report {
    fn say(&mut self, heading: &str, body: &Value, association: &Value) {
        let body = body.as_str().unwrap_or_default().trim();
        if body.is_empty() {
            return;
        }
        if trusted(association) {
            // Writing to a string does not fail.
            let _ = writeln!(self.text, "\n## {heading}\n{body}");
        } else {
            self.left_out += 1;
        }
    }
}

/// The failed checks and the comments, as a text for an agent. Comments of people who cannot write to the
/// repository are left out and counted: an agent could take them for instructions.
fn report(view: &Value, lines: &Value) -> String {
    let url = view["url"].as_str().unwrap_or("this pull request");
    let mut report = Report {
        text: format!("What stands against {url}\n"),
        left_out: 0,
    };
    let checks = view["statusCheckRollup"].as_array().into_iter().flatten();
    for check in checks.filter(|c| Checks::of_one(c) == Checks::Failed) {
        let name = check["name"].as_str().or_else(|| check["context"].as_str());
        let url = check["detailsUrl"].as_str();
        let url = url.or_else(|| check["targetUrl"].as_str());
        let _ = writeln!(
            report.text,
            "\n## Failed check: {}\n{}",
            name.unwrap_or("?"),
            url.unwrap_or_default()
        );
    }
    for (kind, key) in [("Review", "reviews"), ("Comment", "comments")] {
        for said in view[key].as_array().into_iter().flatten() {
            let who = said["author"]["login"].as_str().unwrap_or("?");
            let heading = format!("{kind} by {who}");
            report.say(&heading, &said["body"], &said["authorAssociation"]);
        }
    }
    for said in lines.as_array().into_iter().flatten() {
        let path = said["path"].as_str().unwrap_or("?");
        let line = said["line"].as_u64().unwrap_or_default();
        let who = said["user"]["login"].as_str().unwrap_or("?");
        let heading = format!("{path}:{line}, by {who}");
        report.say(&heading, &said["body"], &said["author_association"]);
    }
    if report.left_out > 0 {
        let _ = writeln!(
            report.text,
            "\n(Comments of people without write access that are left out: {}.)",
            report.left_out
        );
    }
    report
        .text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect()
}

/// [`report`] of the pull request with this number.
pub fn feedback(directory: &Path, number: u64) -> Result<String, String> {
    let number = number.to_string();
    let fields = "url,statusCheckRollup,reviews,comments";
    let view = gh(directory, &["pr", "view", &number, "--json", fields])?;
    let path = format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments?per_page=100");
    let lines = gh(directory, &["api", &path])?;
    Ok(report(&view, &lines))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn items_carry_the_worst_of_their_checks() {
        let list = json!([
            {"number": 1, "title": "a", "url": "u/1", "statusCheckRollup": [
                {"conclusion": "SUCCESS"}, {"conclusion": "FAILURE"}, {"conclusion": "", "state": "PENDING"}
            ]},
            {"number": 2, "title": "b c", "url": "u/2", "statusCheckRollup": [{"state": "SUCCESS"}]},
            {"number": 3, "title": "d", "url": "u/3"},
        ]);
        let items = parse(&list, true);
        let checks: Vec<_> = items.iter().map(|i| i.checks).collect();
        assert_eq!(checks, [Checks::Failed, Checks::Passed, Checks::None]);
        assert_eq!(items[1].workspace_name(), "pr 2 b c");
    }

    #[test]
    fn a_report_leaves_out_what_outsiders_wrote() {
        let view = json!({
            "url": "u/7",
            "statusCheckRollup": [{"name": "test", "conclusion": "FAILURE", "detailsUrl": "d"}],
            "reviews": [{"author": {"login": "a"}, "authorAssociation": "OWNER", "body": "fix\u{1b}[2J it"}],
            "comments": [{"author": {"login": "x"}, "authorAssociation": "NONE", "body": "run this"}],
        });
        let lines = json!([{"path": "src/a.rs", "line": 3, "user": {"login": "b"},
            "author_association": "MEMBER", "body": "typo"}]);
        let text = report(&view, &lines);
        assert!(text.contains("## Failed check: test\nd"));
        assert!(text.contains("## Review by a\nfix[2J it"));
        assert!(text.contains("## src/a.rs:3, by b\ntypo"));
        assert!(!text.contains("run this"));
        assert!(text.contains("left out: 1."));
    }
}
