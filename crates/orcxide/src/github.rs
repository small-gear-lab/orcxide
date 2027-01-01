//! Events of a repository on GitHub, asked for with the `gh` of the user.
//!
//! Only the address of what happened is handed on. Titles and texts are written by whoever can open an issue, and
//! are not put into a prompt.

pub mod accounts;
pub mod branch;
pub mod check_log;
pub mod contents;
pub mod events;
pub mod forges;
pub mod hosted;
pub mod images;
pub mod issue_source;
pub mod item;
pub mod items;
pub mod jira_markup;
pub mod jira_search;
pub mod linear_browse;
pub mod merge_request;
pub mod merge_state;
pub mod new_ticket;
pub mod project_layout;
pub mod projects;
pub mod query;
pub mod stack;
pub mod ticket_text;
pub mod tickets;
pub mod timeline;
pub mod trackers;
pub mod viewed;
pub mod write;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The `gh` of the user, run at a repository.
#[derive(Debug, Clone)]
pub struct Gh {
    /// The program and what comes before the arguments; tests put a script in its place.
    program: Vec<String>,
    pub directory: PathBuf,
    /// `owner/repo` asked about in place of the one of the directory.
    pub repository: Option<String>,
    /// When a program that still runs is killed; never without one.
    deadline: Option<Instant>,
    /// Signed in as the login bound to the project it is run at; not so for `glab`.
    signs_in: bool,
}

impl Gh {
    pub fn new(program: &[String], directory: PathBuf) -> Self {
        Self {
            program: program.to_vec(),
            directory,
            repository: None,
            deadline: None,
            signs_in: true,
        }
    }

    /// `glab`, run at a repository.
    pub fn glab(program: &[String], directory: PathBuf) -> Self {
        Self {
            signs_in: false,
            ..Self::new(program, directory)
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

    /// The same program, whose runs are all over by `limit` from now.
    #[must_use]
    pub fn within(&self, limit: Duration) -> Self {
        Self {
            program: self.program.clone(),
            directory: self.directory.clone(),
            repository: self.repository.clone(),
            deadline: Instant::now().checked_add(limit),
            signs_in: self.signs_in,
        }
    }

    /// Whether the time of [`Self::within`] is up.
    #[must_use]
    pub fn is_late(&self) -> bool {
        self.deadline.is_some_and(|at| Instant::now() >= at)
    }

    /// What it answered. `input` is given on its standard input, for texts that are not to be taken for options.
    pub fn run(&self, arguments: &[&str], input: Option<&str>) -> Result<Vec<u8>, String> {
        self.run_bytes(arguments, input.map(str::as_bytes))
    }

    /// [`Self::run`] with an input that need not be text.
    ///
    /// # Errors
    ///
    /// What the program says.
    pub fn run_bytes(&self, arguments: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let (program, before) = self.program.split_first().ok_or("gh")?;
        let failed = |error: std::io::Error| format!("{program}: {error}");
        let mut command = Command::new(program);
        if self.signs_in {
            accounts::apply(&mut command, &self.program, &self.directory)?;
        }
        let mut child = command
            .args(before)
            .args(arguments)
            .current_dir(&self.directory)
            .envs(self.repository.iter().map(|named| ("GH_REPO", named)))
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
                scope.spawn(move || stdin.write_all(input));
            }
            if self.deadline.is_some() {
                while child.try_wait()?.is_none() {
                    if self.is_late() {
                        child.kill()?;
                        break;
                    }
                    // What it says is small, and waits in the pipes meanwhile.
                    std::thread::sleep(Duration::from_millis(50));
                }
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
    Merged,
    PrClosed,
    IssueClosed,
    Review,
    ReviewComment,
    Comment,
    ChecksPassed,
    Labeled,
    /// The owner is named in a comment.
    Mentioned,
    ReviewRequested,
    Assigned,
    PrReady,
    Conflicted,
    ChecksFinished,
    DeployFinished,
    SecurityAlert,
    /// Not of GitHub: of the Linear that `ORCXIDE_LINEAR_API_KEY` opens.
    LinearAssigned,
    LinearCreated,
    LinearMoved,
    /// New commits on an open pull request.
    PrPushed,
    /// A run of GitHub Actions is over.
    WorkflowFinished,
    /// The owner is named in a comment or a description in Linear.
    LinearMentioned,
    /// Not of GitHub: of the Gmail and Calendar that the bot is signed in to.
    MailReceived,
    MeetingSoon,
}

impl Trigger {
    /// Every one, with orcxide's name, Orca's name, and Orca's words for it.
    pub const ALL: [(Self, &'static str, &'static str, &'static str); 29] = [
        (
            Self::Issue,
            "github:issue",
            "github.issue_opened",
            "When an issue is opened",
        ),
        (
            Self::PullRequest,
            "github:pr",
            "github.pr_opened",
            "When a pull request is opened",
        ),
        (
            Self::Merged,
            "github:pr-merged",
            "github.pr_merged",
            "When a pull request merges",
        ),
        (
            Self::PrClosed,
            "github:pr-closed",
            "github.pr_closed",
            "When a pull request is closed",
        ),
        (
            Self::IssueClosed,
            "github:issue-closed",
            "github.issue_closed",
            "When an issue is closed",
        ),
        (
            Self::Comment,
            "github:comment",
            "github.comment",
            "On a GitHub comment",
        ),
        (
            Self::ReviewComment,
            "github:review-comment",
            "github.review_comment",
            "On a review comment",
        ),
        (
            Self::Review,
            "github:review",
            "github.review",
            "On a pull request review",
        ),
        (
            Self::ChecksFailed,
            "github:checks-failed",
            "github.ci_failed",
            "When CI fails",
        ),
        (
            Self::ChecksPassed,
            "github:checks-passed",
            "github.ci_passed",
            "When CI passes",
        ),
        (
            Self::Labeled,
            "github:labeled",
            "github.labeled",
            "When a label is added",
        ),
        (
            Self::Mentioned,
            "github:mentioned",
            "github.mentioned",
            "When you are mentioned on GitHub",
        ),
        (
            Self::ReviewRequested,
            "github:review-requested",
            "github.review_requested",
            "When your review is requested",
        ),
        (
            Self::Assigned,
            "github:assigned",
            "github.assigned",
            "When you are assigned on GitHub",
        ),
        (
            Self::PrReady,
            "github:pr-ready",
            "github.pr_ready",
            "When a pull request is ready for review",
        ),
        (
            Self::Conflicted,
            "github:pr-conflicted",
            "github.pr_conflicted",
            "When a pull request has conflicts",
        ),
        (
            Self::ChecksFinished,
            "github:checks-finished",
            "github.ci_finished",
            "When CI finishes",
        ),
        (
            Self::DeployFinished,
            "github:deploy-finished",
            "github.deploy_finished",
            "When a deployment finishes",
        ),
        (
            Self::SecurityAlert,
            "github:security-alert",
            "github.security_alert",
            "On a security alert",
        ),
        (
            Self::LinearAssigned,
            "linear:assigned",
            "linear.assigned",
            "When assigned in Linear",
        ),
        (
            Self::LinearCreated,
            "linear:issue-created",
            "linear.issue_created",
            "When a Linear issue is created",
        ),
        (
            Self::LinearMoved,
            "linear:issue-moved",
            "linear.issue_moved",
            "When a Linear issue moves",
        ),
        (
            Self::PrPushed,
            "github:pr-pushed",
            "github.pr_pushed",
            "When a pull request gets new commits",
        ),
        (
            Self::WorkflowFinished,
            "github:workflow-finished",
            "github.workflow_finished",
            "When a workflow run finishes",
        ),
        (
            Self::LinearMentioned,
            "linear:mentioned",
            "linear.mentioned",
            "When mentioned in Linear",
        ),
        (
            Self::MailReceived,
            "gmail:new-email",
            "gmail.new_email",
            "When an email arrives",
        ),
        (
            Self::MeetingSoon,
            "calendar:starting-soon",
            "calendar.starting_soon",
            "Before a calendar event",
        ),
        (
            Self::Webhook,
            "webhook",
            "webhook.call",
            "When its webhook is called",
        ),
        (
            Self::Pr,
            "github:pr-watch",
            "github:pr-watch",
            "On a pull request review",
        ),
    ];

    /// By orcxide's name or Orca's.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, ours, orca, _)| *ours == name || *orca == name)
            .map(|one| one.0)
    }

    fn entry(self) -> (Self, &'static str, &'static str, &'static str) {
        let found = Self::ALL.iter().find(|one| one.0 == self);
        // Every variant is in the list; a test holds it so.
        found.copied().unwrap_or(Self::ALL[0])
    }

    pub fn name(self) -> &'static str {
        self.entry().1
    }

    /// In words, the English of the window.
    pub fn words(self) -> &'static str {
        self.entry().3
    }

    pub const fn is_linear(self) -> bool {
        matches!(
            self,
            Self::LinearAssigned | Self::LinearCreated | Self::LinearMoved | Self::LinearMentioned
        )
    }

    /// Of the repository of a project.
    pub const fn is_github(self) -> bool {
        !self.is_linear() && !self.is_google() && !matches!(self, Self::Webhook)
    }

    pub const fn is_google(self) -> bool {
        matches!(self, Self::MailReceived | Self::MeetingSoon)
    }

    /// Whether its events happen on an issue or pull request that can be answered on.
    pub const fn has_thread(self) -> bool {
        self.is_github()
            && !matches!(
                self,
                Self::DeployFinished | Self::SecurityAlert | Self::WorkflowFinished | Self::Pr
            )
    }

    /// Whether what the owner's own account does is left out: the bot and its workers act as the owner.
    pub const fn leaves_own_out(self) -> bool {
        matches!(
            self,
            Self::Comment
                | Self::ReviewComment
                | Self::Review
                | Self::Labeled
                | Self::ReviewRequested
                | Self::Assigned
                | Self::PrReady
                | Self::PrPushed
        ) || self.is_about_the_owner()
    }

    /// Of what is asked of the owner, whom `gh` is signed in as.
    pub const fn is_about_the_owner(self) -> bool {
        matches!(
            self,
            Self::Mentioned | Self::ReviewRequested | Self::Assigned
        )
    }

    /// What `gh` is asked; nothing for what is not of GitHub.
    const fn question(self) -> &'static [&'static str] {
        match self {
            // The pull request is named in the question; see `ask_pr`.
            Self::Webhook
            | Self::Pr
            | Self::LinearAssigned
            | Self::LinearCreated
            | Self::LinearMoved
            | Self::LinearMentioned
            | Self::MailReceived
            | Self::MeetingSoon
            | Self::SecurityAlert => &[],
            Self::PrPushed => &[
                "api",
                "graphql",
                "-F",
                "owner={owner}",
                "-F",
                "name={repo}",
                "-f",
                events::PUSHES,
            ],
            Self::WorkflowFinished => &[
                "api",
                "repos/{owner}/{repo}/actions/runs?status=completed&per_page=50",
            ],
            // Pull requests are among the issues here, and each says who its author is to the repository.
            Self::Issue | Self::PullRequest => &[
                "api",
                "repos/{owner}/{repo}/issues?state=open&sort=created&direction=desc&per_page=50",
            ],
            Self::Merged | Self::PrClosed => &[
                "api",
                "repos/{owner}/{repo}/pulls?state=closed&sort=updated&direction=desc&per_page=50",
            ],
            Self::IssueClosed => &[
                "api",
                "repos/{owner}/{repo}/issues?state=closed&sort=updated&direction=desc&per_page=50",
            ],
            Self::Mentioned | Self::Comment => &[
                "api",
                "repos/{owner}/{repo}/issues/comments?sort=created&direction=desc&per_page=50",
            ],
            Self::ReviewComment => &[
                "api",
                "repos/{owner}/{repo}/pulls/comments?sort=created&direction=desc&per_page=50",
            ],
            Self::Labeled | Self::ReviewRequested | Self::Assigned | Self::PrReady => {
                &["api", "repos/{owner}/{repo}/issues/events?per_page=100"]
            }
            Self::DeployFinished => &[
                "api",
                "graphql",
                "-F",
                "owner={owner}",
                "-F",
                "name={repo}",
                "-f",
                events::DEPLOYMENTS,
            ],
            Self::Review => &[
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "30",
                "--json",
                "url,title,latestReviews",
            ],
            Self::Conflicted => &[
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "50",
                "--json",
                "url,title,headRefOid,isCrossRepository,mergeable,author",
            ],
            Self::ChecksFailed | Self::ChecksPassed | Self::ChecksFinished => &[
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "50",
                "--json",
                "url,title,headRefOid,isCrossRepository,statusCheckRollup,author",
            ],
        }
    }
}

/// One thing that happened; `key` is the same each time it is seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Event {
    pub key: String,
    pub url: String,
    /// What was written there. Only filters read it: it is not put into a prompt.
    pub text: String,
    /// The label that was added.
    pub label: Option<String>,
    /// The project of a Linear issue: its name and its id.
    pub projects: Vec<String>,
}

/// What an event has to have to start anything.
#[derive(Debug, Clone, Copy, Default)]
pub struct Only<'a> {
    /// In its text, in any case.
    pub contains: Option<&'a str>,
    /// The label that was added, in any case.
    pub label: Option<&'a str>,
    /// One issue or pull request, as `owner/repo#n`, or one Linear issue, as `ENG-1`.
    pub subject: Option<&'a str>,
}

impl Only<'_> {
    pub fn passes(&self, event: &Event) -> bool {
        let lower = str::to_lowercase;
        self.contains
            .is_none_or(|words| lower(&event.text).contains(&lower(words)))
            && self.label.is_none_or(|label| {
                event
                    .label
                    .as_deref()
                    .is_some_and(|added| lower(added) == lower(label))
            })
            && self.subject.is_none_or(|subject| on(&event.url, subject))
    }
}

/// Whether the address of an event is of `subject`.
fn on(url: &str, subject: &str) -> bool {
    let url = url.to_ascii_lowercase();
    let subject = subject.to_ascii_lowercase();
    let Some((repository, number)) = subject.split_once('#') else {
        // A Linear issue.
        return url.split('/').any(|part| part == subject);
    };
    ["issues", "pull"].iter().any(|kind| {
        let path = format!("/{repository}/{kind}/{number}");
        url.split(['#', '?'])
            .next()
            .is_some_and(|page| page.ends_with(&path))
    })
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
    /// The login of the owner, whose own events are left out unless `from` names it.
    pub own: Option<&'a str>,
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
            let own = self
                .own
                .is_some_and(|own| author.is_some_and(|a| a.eq_ignore_ascii_case(own)));
            !own && (self.anyone || trusted)
        } else {
            listed(self.from)
        }
    }
}

/// The events in what `gh` answered, of those who count.
pub fn events(trigger: Trigger, answer: &str, askers: Askers) -> Result<Vec<Event>, String> {
    if !matches!(
        trigger,
        Trigger::Issue | Trigger::PullRequest | Trigger::ChecksFailed
    ) {
        return events::of(trigger, answer, askers);
    }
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
                    text: events::text_of(item),
                    label: None,
                    projects: Vec::new(),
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
                    text: events::text_of(item),
                    label: None,
                    projects: Vec::new(),
                })
            }
        })
        .collect())
}

/// Ask `gh`, run as `program`, about the repository at `directory`.
/// What happened in the repository of `directory`, or in the repositories of `places` when there are any.
pub fn ask(
    program: &[String],
    trigger: Trigger,
    directory: &Path,
    places: &[String],
    askers: Askers,
) -> Result<Vec<Event>, String> {
    let mut gh = Gh::new(program, directory.to_path_buf());
    if places.is_empty() {
        return asked(&gh, trigger, askers);
    }
    let mut found = Vec::new();
    for place in places {
        gh.repository = Some(place.clone());
        // Part of an answer would make what is missing new the next time.
        found.extend(asked(&gh, trigger, askers).map_err(|error| format!("{place}: {error}"))?);
    }
    Ok(found)
}

fn asked(gh: &Gh, trigger: Trigger, askers: Askers) -> Result<Vec<Event>, String> {
    if trigger == Trigger::SecurityAlert {
        return events::alerts(gh);
    }
    if trigger.question().is_empty() {
        return Ok(Vec::new());
    }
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
                own: None,
            };
            let found = events(Trigger::Issue, issues, askers).expect("json");
            found.into_iter().map(|e| e.url).collect()
        };
        assert_eq!(urls(&["kim"], &[]), ["u/2"]);
        assert_eq!(urls(&[], &["bot"]), ["u/1"]);
        assert_eq!(urls(&["kim", "bot"], &["kim"]), ["u/3"]);
    }

    #[cfg(unix)]
    #[test]
    fn each_named_repository_is_asked_about() {
        let script = r#"printf '[{"html_url":"%s/1","author_association":"OWNER"}]' "$GH_REPO""#;
        let program = ["sh", "-c", script, "gh"].map(str::to_owned);
        let places = ["o/a".to_owned(), "o/b".to_owned()];
        let here = std::env::temp_dir();
        let found =
            ask(&program, Trigger::Issue, &here, &places, Askers::default()).expect("asked");
        let urls: Vec<&str> = found.iter().map(|event| event.url.as_str()).collect();
        assert_eq!(urls, ["o/a/1", "o/b/1"]);
    }
}
