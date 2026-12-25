//! Events of a repository on GitHub, asked for with the `gh` of the user.
//!
//! Only the address of what happened is handed on. Titles and texts are written by whoever can open an issue, and
//! are not put into a prompt.

pub mod branch;
pub mod check_log;
pub mod forges;
pub mod hosted;
pub mod item;
pub mod items;
pub mod new_ticket;
pub mod projects;
pub mod query;
pub mod tickets;
pub mod trackers;
pub mod write;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The `gh` of the user, run at a repository.
#[derive(Debug, Clone)]
pub struct Gh {
    /// The program and what comes before the arguments; tests put a script in its place.
    program: Vec<String>,
    pub directory: PathBuf,
}

impl Gh {
    pub fn new(program: &[String], directory: PathBuf) -> Self {
        Self {
            program: program.to_vec(),
            directory,
        }
    }

    /// The `glab` that is run unless told otherwise. A test never reaches the one of whoever runs it.
    pub fn glab_program() -> Vec<String> {
        let name = if cfg!(test) {
            "/nonexistent/glab"
        } else {
            "glab"
        };
        vec![name.to_owned()]
    }

    /// The `gh` that is run unless told otherwise. A test never reaches the one of whoever runs it.
    pub fn program() -> Vec<String> {
        let name = if cfg!(test) { "/nonexistent/gh" } else { "gh" };
        vec![name.to_owned()]
    }

    /// What it answered. `input` is given on its standard input, for texts that are not to be taken for options.
    pub fn run(&self, arguments: &[&str], input: Option<&str>) -> Result<Vec<u8>, String> {
        let (program, before) = self.program.split_first().ok_or("gh")?;
        let failed = |error: std::io::Error| format!("{program}: {error}");
        let mut child = Command::new(program)
            .args(before)
            .args(arguments)
            .current_dir(&self.directory)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let stdin = child.stdin.take();
        // Written while the answer is read, so that neither side waits for the other.
        let output = std::thread::scope(|scope| {
            if let (Some(mut stdin), Some(input)) = (stdin, input) {
                // A program may end without reading all of it.
                scope.spawn(move || stdin.write_all(input.as_bytes()));
            }
            child.wait_with_output()
        })
        .map_err(failed)?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if said.is_empty() {
            format!("{program}: {}", output.status)
        } else {
            said
        })
    }

    pub fn json(&self, arguments: &[&str]) -> Result<Value, String> {
        let answer = self.run(arguments, None)?;
        serde_json::from_slice(&answer).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Trigger {
    Issue,
    PullRequest,
    ChecksFailed,
    /// Not of GitHub: something on this machine asks for it.
    Webhook,
    /// What happens to one pull request, which a wait watches.
    #[serde(rename = "pr-watch")]
    Pr,
}

impl Trigger {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "github:issue" => Some(Self::Issue),
            "github:pr" => Some(Self::PullRequest),
            "github:checks-failed" => Some(Self::ChecksFailed),
            "webhook" => Some(Self::Webhook),
            "github:pr-watch" => Some(Self::Pr),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Issue => "github:issue",
            Self::PullRequest => "github:pr",
            Self::ChecksFailed => "github:checks-failed",
            Self::Webhook => "webhook",
            Self::Pr => "github:pr-watch",
        }
    }

    /// What `gh` is asked; nothing for what is not of GitHub.
    const fn question(self) -> &'static [&'static str] {
        match self {
            // The pull request is named in the question; see `ask_pr`.
            Self::Webhook | Self::Pr => &[],
            // Pull requests are among the issues here, and each says who its author is to the repository.
            Self::Issue | Self::PullRequest => &[
                "api",
                "repos/{owner}/{repo}/issues?state=open&sort=created&direction=desc&per_page=50",
            ],
            Self::ChecksFailed => &[
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "50",
                "--json",
                "url,headRefOid,isCrossRepository,statusCheckRollup,author",
            ],
        }
    }
}

/// One thing that happened; `key` is the same each time it is seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub key: String,
    pub url: String,
}

/// Whose events count.
#[derive(Debug, Clone, Copy, Default)]
pub struct Askers<'a> {
    /// People who cannot write to the repository count too.
    pub anyone: bool,
    /// Only these logins, when there are any; they count whether or not they can write.
    pub from: &'a [String],
    /// Never these.
    pub except_from: &'a [String],
}

impl Askers<'_> {
    /// Whether an event of `author` counts; `trusted` when they can write to the repository.
    fn counts(&self, author: Option<&str>, trusted: bool) -> bool {
        let listed = |list: &[String]| {
            author.is_some_and(|author| list.iter().any(|one| one.eq_ignore_ascii_case(author)))
        };
        if listed(self.except_from) {
            return false;
        }
        // Who it is by has to be known to be let past a list.
        if !self.except_from.is_empty() && author.is_none() {
            return false;
        }
        if self.from.is_empty() {
            self.anyone || trusted
        } else {
            listed(self.from)
        }
    }
}

/// The events in what `gh` answered, of those who count.
pub fn events(trigger: Trigger, answer: &str, askers: Askers) -> Result<Vec<Event>, String> {
    let list: Vec<Value> = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    Ok(list
        .iter()
        .filter_map(|item| {
            if trigger == Trigger::ChecksFailed {
                let failed = item["statusCheckRollup"]
                    .as_array()?
                    .iter()
                    .any(|check| check["conclusion"] == "FAILURE" || check["state"] == "FAILURE");
                // A branch of this repository was pushed by someone who can write to it.
                let ours = item["isCrossRepository"] == false;
                let url = item["url"].as_str()?;
                let head = item["headRefOid"].as_str()?;
                (failed && askers.counts(item["author"]["login"].as_str(), ours)).then(|| Event {
                    key: format!("{url}@{head}"),
                    url: url.to_owned(),
                })
            } else {
                let is_pull = !item["pull_request"].is_null();
                let trusted = matches!(
                    item["author_association"].as_str(),
                    Some("OWNER" | "MEMBER" | "COLLABORATOR")
                );
                let url = item["html_url"].as_str()?;
                let author = item["user"]["login"].as_str();
                let kind = is_pull == (trigger == Trigger::PullRequest);
                (kind && askers.counts(author, trusted)).then(|| Event {
                    key: url.to_owned(),
                    url: url.to_owned(),
                })
            }
        })
        .collect())
}

/// Ask `gh`, run as `program`, about the repository at `directory`.
pub fn ask(
    program: &[String],
    trigger: Trigger,
    directory: &Path,
    askers: Askers,
) -> Result<Vec<Event>, String> {
    if trigger.question().is_empty() {
        return Ok(Vec::new());
    }
    let gh = Gh::new(program, directory.to_path_buf());
    let answer = gh.run(trigger.question(), None)?;
    events(trigger, &String::from_utf8_lossy(&answer), askers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_events_of_those_who_can_write_count() {
        let issues = r#"[
            {"html_url":"u/1","author_association":"OWNER"},
            {"html_url":"u/2","author_association":"NONE"},
            {"html_url":"u/3","author_association":"MEMBER","pull_request":{}}
        ]"#;
        let urls = |trigger, answer, anyone| -> Vec<String> {
            let askers = Askers {
                anyone,
                ..Askers::default()
            };
            events(trigger, answer, askers)
                .expect("json")
                .into_iter()
                .map(|e| e.url)
                .collect()
        };
        assert_eq!(urls(Trigger::Issue, issues, false), ["u/1"]);
        assert_eq!(urls(Trigger::Issue, issues, true), ["u/1", "u/2"]);
        assert_eq!(urls(Trigger::PullRequest, issues, false), ["u/3"]);
        let pulls = r#"[
            {"url":"p/1","headRefOid":"a","isCrossRepository":false,"statusCheckRollup":[{"conclusion":"FAILURE"}]},
            {"url":"p/2","headRefOid":"b","isCrossRepository":true,"statusCheckRollup":[{"state":"FAILURE"}]},
            {"url":"p/3","headRefOid":"c","isCrossRepository":false,"statusCheckRollup":[{"conclusion":"SUCCESS"}]}
        ]"#;
        assert_eq!(urls(Trigger::ChecksFailed, pulls, false), ["p/1"]);
        assert!(events(Trigger::Issue, "not json", Askers::default()).is_err());
    }

    #[test]
    fn listed_people_alone_count_and_excepted_ones_never_do() {
        let issues = r#"[
            {"html_url":"u/1","author_association":"OWNER","user":{"login":"me"}},
            {"html_url":"u/2","author_association":"NONE","user":{"login":"Kim"}},
            {"html_url":"u/3","author_association":"MEMBER","user":{"login":"bot"}},
            {"html_url":"u/4","author_association":"MEMBER"}
        ]"#;
        let urls = |from: &[&str], except: &[&str]| -> Vec<String> {
            let owned = |list: &[&str]| list.iter().map(|&w| w.to_owned()).collect::<Vec<_>>();
            let (from, except_from) = (owned(from), owned(except));
            let askers = Askers {
                anyone: false,
                from: &from,
                except_from: &except_from,
            };
            let found = events(Trigger::Issue, issues, askers).expect("json");
            found.into_iter().map(|e| e.url).collect()
        };
        assert_eq!(urls(&["kim"], &[]), ["u/2"]);
        assert_eq!(urls(&[], &["bot"]), ["u/1"]);
        assert_eq!(urls(&["kim", "bot"], &["kim"]), ["u/3"]);
    }
}
