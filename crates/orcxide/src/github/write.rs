//! What is written to GitHub. Each is made first and shown to the user as it will be sent, and only then sent.
//!
//! The ways to write follow Orca (<https://github.com/stablyai/orca>, commit 5958ef38fc61):
//! src/main/github/issues/issue-comment.ts, issue-create.ts and issue-update.ts, and src/main/github/client/update/
//! and create/. Running checks again follows src/main/github/client/check/rerun-pr-checks.ts (commit 9e2ada721b08).
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use serde_json::json;

use super::Gh;
use super::hosted::{self, NewReview, Provider};
use super::item::Target;
use super::stack;
use crate::i18n::{tr, trf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    RequestChanges,
}

/// What is given to an item by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    Labels,
    Assignees,
    Reviewers,
}

impl Given {
    const fn option(self) -> &'static str {
        match self {
            Self::Labels => "label",
            Self::Assignees => "assignee",
            Self::Reviewers => "reviewer",
        }
    }
}

/// Why an issue is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Completed,
    NotPlanned,
    /// Of the issue with this number in the same repository.
    Duplicate(u64),
}

/// What is done about merging a pull request once it can be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auto {
    /// Have GitHub merge it, with `method`, once what the branch asks for is met.
    Enable {
        /// What GraphQL names the pull request by.
        subject: String,
        method: String,
        head: String,
    },
    /// Add it to the merge queue of the branch.
    Enqueue {
        subject: String,
        head: String,
    },
    Disable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Comment {
        target: Target,
        body: String,
    },
    /// The new words of a comment on the whole of a pull request.
    EditComment {
        target: Target,
        id: u64,
        body: String,
    },
    /// Take such a comment away; `was` is what it said.
    DeleteComment {
        target: Target,
        id: u64,
        was: String,
    },
    /// An answer to the thread of a comment on a line.
    Reply {
        target: Target,
        thread: u64,
        body: String,
    },
    /// Resolve the conversation of a thread of comments on a line, or open it again.
    ResolveThread {
        target: Target,
        thread: String,
        resolve: bool,
    },
    /// The reason is of issues only.
    Close {
        target: Target,
        reason: Option<Reason>,
    },
    Reopen {
        target: Target,
    },
    /// Ready for review, or back to a draft.
    Ready {
        target: Target,
        draft: bool,
    },
    Review {
        target: Target,
        verdict: Verdict,
        body: String,
    },
    Merge {
        target: Target,
        /// How the repository merges, as it says it: `MERGE`, `SQUASH` or `REBASE`.
        method: String,
        auto: bool,
        /// The commit that was seen: nothing that was pushed since is merged.
        head: String,
    },
    AutoMerge {
        target: Target,
        how: Auto,
    },
    /// Run checks of a pull request again: runs of Actions, and check runs that are of no run.
    Rerun {
        target: Target,
        runs: Vec<u64>,
        checks: Vec<u64>,
        /// Only what did not pass.
        failed: bool,
    },
    /// Put a new title or description in the place of the old; each is what was there and what is to be.
    Edit {
        target: Target,
        title: Option<(String, String)>,
        body: Option<(String, String)>,
    },
    /// Which of labels, assignees or reviewers to give to an item and which to take away.
    Assign {
        target: Target,
        what: Given,
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// Give a reaction to a text, or take the one of the user back.
    React {
        target: Target,
        subject: String,
        content: &'static str,
        on: bool,
    },
    /// A comment on a line of the change, as it was at `commit`.
    LineComment {
        target: Target,
        commit: String,
        path: String,
        line: u32,
        /// Of the lines before the change, not of those after it.
        old: bool,
        /// The first line of a range that ends with `line`, and whether that is of the lines before the change.
        start: Option<(u32, bool)>,
        body: String,
    },
    NewIssue {
        repository: String,
        title: String,
        body: String,
    },
    /// Of a merge or pull request on `provider`.
    NewPull {
        provider: Provider,
        repository: String,
        base: String,
        head: String,
        title: String,
        body: String,
        draft: bool,
        /// Push the branch first.
        push: bool,
        /// Put it on the stack above this pull request, which its base is the branch of.
        stack: Option<u64>,
    },
    /// Merge a pull request of a stack together with those below it.
    StackMerge {
        target: Target,
        method: String,
        /// By the merge queue, which chooses the method itself.
        queue: bool,
        head: String,
        /// How many pull requests land, and which, when all of them were told.
        count: u64,
        numbers: Vec<u64>,
    },
}

/// The words that make something new. Each text is joined to its option, so that none is taken for one.
fn creation(kind: &str, repository: &str, title: &str, rest: &[String]) -> Vec<String> {
    let mut words = vec![
        kind.to_owned(),
        "create".to_owned(),
        format!("--repo={repository}"),
        format!("--title={title}"),
        "--body-file".to_owned(),
        "-".to_owned(),
    ];
    words.extend_from_slice(rest);
    words
}

/// The words that answer a thread of comments on a line.
fn replying(target: &Target, thread: u64) -> Vec<String> {
    let path = target.api(&format!(
        "pulls/{}/comments/{thread}/replies",
        target.number
    ));
    [
        "api",
        "--hostname",
        &target.host,
        "--method",
        "POST",
        &path,
        "--input",
        "-",
    ]
    .map(str::to_owned)
    .into()
}

/// The words that resolve a conversation, or open it again.
fn resolving(target: &Target, thread: &str, resolve: bool) -> Vec<String> {
    let mutation = if resolve {
        "resolveReviewThread"
    } else {
        "unresolveReviewThread"
    };
    let query = format!(
        "query=mutation($threadId: ID!) {{ {mutation}(input: {{ threadId: $threadId }}) \
         {{ thread {{ isResolved }} }} }}"
    );
    [
        "api",
        "--hostname",
        &target.host,
        "graphql",
        "-f",
        &query,
        "-f",
        &format!("threadId={thread}"),
    ]
    .map(str::to_owned)
    .into()
}

fn api(target: &Target, method: &str, path: &str) -> Vec<String> {
    let path = target.api(path);
    ["api", "--hostname", &target.host, "--method", method, &path]
        .map(str::to_owned)
        .into()
}

/// The words that run checks again, one command for each run and check run.
fn rerunning(target: &Target, runs: &[u64], checks: &[u64], failed: bool) -> Vec<Vec<String>> {
    let what = if failed { "rerun-failed-jobs" } else { "rerun" };
    runs.iter()
        .map(|run| api(target, "POST", &format!("actions/runs/{run}/{what}")))
        .chain(
            checks
                .iter()
                .map(|check| api(target, "POST", &format!("check-runs/{check}/rerequest"))),
        )
        .collect()
}

/// The words of `gh pr` or `gh issue` about one item.
fn on(target: &Target, words: &[&str], rest: &[&str]) -> Vec<String> {
    let number = target.number.to_string();
    let repository = target.repository();
    let kind = if target.pull { "pr" } else { "issue" };
    std::iter::once(kind)
        .chain(words.iter().copied())
        .chain([number.as_str(), "--repo", &repository])
        .chain(rest.iter().copied())
        .map(str::to_owned)
        .collect()
}

/// The words that give and take by name. `gh` reads each value as a row of commas, so one with a comma is quoted.
fn assigning(target: &Target, what: Given, add: &[String], remove: &[String]) -> Vec<String> {
    let field = |name: &String| {
        if name.contains([',', '"']) {
            format!("\"{}\"", name.replace('"', "\"\""))
        } else {
            name.clone()
        }
    };
    let option = what.option();
    let words: Vec<String> = add
        .iter()
        .map(|name| format!("--add-{option}={}", field(name)))
        .chain(
            remove
                .iter()
                .map(|name| format!("--remove-{option}={}", field(name))),
        )
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    on(target, &["edit"], &words)
}

fn reacting(target: &Target, subject: &str, content: &str, given: bool) -> Vec<String> {
    let mutation = if given {
        "addReaction"
    } else {
        "removeReaction"
    };
    let query = format!(
        "query=mutation($subjectId: ID!, $content: ReactionContent!) {{ {mutation}(input: {{ \
         subjectId: $subjectId, content: $content }}) {{ subject {{ id }} }} }}"
    );
    [
        "api",
        "--hostname",
        &target.host,
        "graphql",
        "-f",
        &query,
        "-f",
        &format!("subjectId={subject}"),
        "-f",
        &format!("content={content}"),
    ]
    .map(str::to_owned)
    .into()
}

/// The words that merge.
fn merging(target: &Target, method: &str, auto: bool, head: &str) -> Vec<String> {
    let method = match method {
        "SQUASH" => "--squash",
        "REBASE" => "--rebase",
        _ => "--merge",
    };
    let matched = format!("--match-head-commit={head}");
    let mut rest = vec![method];
    if !head.is_empty() {
        rest.push(&matched);
    }
    if auto {
        rest.push("--auto");
    }
    on(target, &["merge"], &rest)
}

/// The words that turn auto-merge on or off, or queue. `gh pr merge --auto` merges at once when nothing is in the
/// way, so auto-merge is asked of GraphQL.
fn automatically(target: &Target, how: &Auto) -> Vec<String> {
    let (query, subject, head, method) = match how {
        Auto::Disable => return on(target, &["merge"], &["--disable-auto"]),
        Auto::Enable {
            subject,
            method,
            head,
        } => (
            "query=mutation($pullRequestId: ID!, $mergeMethod: PullRequestMergeMethod!, \
             $expectedHeadOid: GitObjectID) { enablePullRequestAutoMerge(input: { pullRequestId: $pullRequestId, \
             mergeMethod: $mergeMethod, expectedHeadOid: $expectedHeadOid }) { pullRequest { id } } }",
            subject,
            head,
            Some(method),
        ),
        Auto::Enqueue { subject, head } => (
            "query=mutation($pullRequestId: ID!, $expectedHeadOid: GitObjectID) { enqueuePullRequest(input: { \
             pullRequestId: $pullRequestId, expectedHeadOid: $expectedHeadOid }) { mergeQueueEntry { id } } }",
            subject,
            head,
            None,
        ),
    };
    let mut words = vec![
        "api".to_owned(),
        "--hostname".to_owned(),
        target.host.clone(),
        "graphql".to_owned(),
        "-f".to_owned(),
        query.to_owned(),
        "-f".to_owned(),
        format!("pullRequestId={subject}"),
    ];
    let method = method.map(|method| format!("mergeMethod={method}"));
    let head = (!head.is_empty()).then(|| format!("expectedHeadOid={head}"));
    for given in [method, head].into_iter().flatten() {
        words.extend(["-f".to_owned(), given]);
    }
    words
}

/// A word as a shell would have it.
fn quoted(word: String) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:?".contains(c);
    if word.chars().all(plain) {
        word
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

fn shell(program: &str, words: Vec<String>) -> String {
    let words: Vec<String> = words.into_iter().map(quoted).collect();
    format!("{program} {}", words.join(" "))
}

/// The words that make a pull or merge request; the forges that are asked over HTTP are told none.
fn proposing(provider: Provider, repository: &str, new: NewReview) -> Vec<String> {
    match provider {
        Provider::GitHub => {
            let mut rest = vec![
                format!("--base={}", new.base),
                format!("--head={}", new.head),
            ];
            if new.draft {
                rest.push("--draft".to_owned());
            }
            creation("pr", repository, new.title, &rest)
        }
        Provider::GitLab => hosted::gitlab::creation(&format!("https://{repository}"), new),
        Provider::Bitbucket | Provider::Gitea | Provider::Azure => Vec::new(),
    }
}

impl Write {
    /// What `gh` is told. Texts that may be long go on its standard input, see [`Self::input`].
    // One arm for each kind of writing.
    #[allow(clippy::too_many_lines)]
    pub fn arguments(&self) -> Vec<String> {
        match self {
            Self::Comment { target, .. } => on(target, &["comment"], &["--body-file", "-"]),
            Self::Reply { target, thread, .. } => replying(target, *thread),
            Self::EditComment { target, id, .. } => {
                let mut words = api(target, "PATCH", &format!("issues/comments/{id}"));
                words.extend(["--input".to_owned(), "-".to_owned()]);
                words
            }
            Self::DeleteComment { target, id, .. } => {
                api(target, "DELETE", &format!("issues/comments/{id}"))
            }
            Self::ResolveThread {
                target,
                thread,
                resolve,
            } => resolving(target, thread, *resolve),
            Self::Close { target, reason } => closing(target, *reason),
            Self::Reopen { target } => on(target, &["reopen"], &[]),
            Self::Ready { target, draft } => {
                on(target, &["ready"], if *draft { &["--undo"] } else { &[] })
            }
            Self::Review {
                target,
                verdict,
                body,
            } => {
                let verdict = match verdict {
                    Verdict::Approve => "--approve",
                    Verdict::RequestChanges => "--request-changes",
                };
                let mut rest = vec![verdict];
                if !body.is_empty() {
                    rest.extend(["--body-file", "-"]);
                }
                on(target, &["review"], &rest)
            }
            Self::Merge {
                target,
                method,
                auto,
                head,
            } => merging(target, method, *auto, head),
            Self::AutoMerge { target, how } => automatically(target, how),
            Self::Rerun {
                target,
                runs,
                checks,
                failed,
            } => rerunning(target, runs, checks, *failed)
                .into_iter()
                .next()
                .unwrap_or_default(),
            Self::Edit { target, .. } => {
                let kind = if target.pull { "pulls" } else { "issues" };
                let mut words = api(target, "PATCH", &format!("{kind}/{}", target.number));
                words.extend(["--input".to_owned(), "-".to_owned()]);
                words
            }
            Self::Assign {
                target,
                what,
                add,
                remove,
            } => assigning(target, *what, add, remove),
            Self::React {
                target,
                subject,
                content,
                on: given,
            } => reacting(target, subject, content, *given),
            Self::LineComment { target, .. } => {
                let path = format!("pulls/{}/comments", target.number);
                let mut words = api(target, "POST", &path);
                words.extend(["--input".to_owned(), "-".to_owned()]);
                words
            }
            Self::StackMerge {
                target,
                method,
                queue,
                head,
                ..
            } => stack::merging(target, method, *queue, head),
            Self::NewIssue {
                repository, title, ..
            } => creation("issue", repository, title, &[]),
            Self::NewPull {
                provider,
                repository,
                base,
                head,
                title,
                body,
                draft,
                ..
            } => proposing(
                *provider,
                repository,
                NewReview {
                    base,
                    head,
                    title,
                    body,
                    draft: *draft,
                },
            ),
        }
    }

    /// What is written on the standard input of `gh`.
    pub fn input(&self) -> Option<String> {
        match self {
            Self::Comment { body, .. }
            | Self::NewIssue { body, .. }
            | Self::NewPull { body, .. } => Some(body.clone()),
            Self::Review { body, .. } => (!body.is_empty()).then(|| body.clone()),
            Self::Reply { body, .. } | Self::EditComment { body, .. } => {
                Some(json!({ "body": body }).to_string())
            }
            Self::LineComment {
                commit,
                path,
                line,
                old,
                start,
                body,
                ..
            } => {
                let side = |old: bool| if old { "LEFT" } else { "RIGHT" };
                let mut said = serde_json::json!({
                    "body": body,
                    "commit_id": commit,
                    "path": path,
                    "line": line,
                    "side": side(*old),
                });
                if let &Some((start, old)) = start {
                    said["start_line"] = start.into();
                    said["start_side"] = side(old).into();
                }
                Some(said.to_string())
            }
            Self::Edit { title, body, .. } => {
                let mut changed = serde_json::Map::new();
                for (key, value) in [("title", title), ("body", body)] {
                    if let Some((_, now)) = value {
                        changed.insert(key.to_owned(), json!(now));
                    }
                }
                Some(serde_json::Value::Object(changed).to_string())
            }
            Self::Close { .. }
            | Self::Reopen { .. }
            | Self::Ready { .. }
            | Self::Merge { .. }
            | Self::StackMerge { .. }
            | Self::AutoMerge { .. }
            | Self::Rerun { .. }
            | Self::Assign { .. }
            | Self::React { .. }
            | Self::ResolveThread { .. }
            | Self::DeleteComment { .. } => None,
        }
    }

    /// The text of the user that goes with it, as it is written.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Comment { body, .. }
            | Self::Reply { body, .. }
            | Self::Review { body, .. }
            | Self::EditComment { body, .. }
            | Self::LineComment { body, .. }
            | Self::NewIssue { body, .. }
            | Self::NewPull { body, .. } => Some(body),
            _ => None,
        }
    }

    /// The command as a shell would have it, to be read before it is run.
    pub fn command(&self) -> String {
        let program = match self {
            Self::NewPull {
                provider: Provider::GitLab,
                ..
            } => "glab",
            Self::NewPull { provider, .. } if *provider != Provider::GitHub => {
                return format!("{} API: POST pull request", provider.name());
            }
            Self::Rerun {
                target,
                runs,
                checks,
                failed,
            } => {
                let commands = rerunning(target, runs, checks, *failed);
                let commands: Vec<String> = commands
                    .into_iter()
                    .map(|words| shell("gh", words))
                    .collect();
                return commands.join("\n");
            }
            _ => "gh",
        };
        let mut arguments = self.arguments();
        // The description is shown in full above the command.
        for word in &mut arguments {
            if word.starts_with("--description=") {
                "--description=…".clone_into(word);
            }
        }
        shell(program, arguments)
    }

    /// Make the pull request, unless the branch has one already, and put it on the stack. Its address is answered.
    fn stacked(&self, gh: &Gh, repository: &str, base: &str, head: &str) -> Result<String, String> {
        let place = stack::Place::of(repository)
            .ok_or_else(|| tr("GitHub stacked pull requests are available only on GitHub.com."))?;
        let plan = stack::prepare(gh, &place, base, head)?;
        let current = if let Some(current) = plan.current {
            current
        } else {
            let words = self.arguments();
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let answer = gh.run(&words, self.input().as_deref())?;
            let answer = String::from_utf8_lossy(&answer);
            let made = answer
                .lines()
                .rev()
                .find_map(|line| Target::of(line.trim()));
            made.map(|made| made.number).ok_or_else(|| {
                tr("Pull request creation may have completed. Retry to finish stack registration.")
            })?
        };
        stack::register(gh, &place, plan.parent, current)?;
        Ok(format!("https://{repository}/pull/{current}"))
    }

    /// Send it. What `gh` answers is given back: for something new, its address.
    pub fn send(&self, gh: &Gh) -> Result<String, String> {
        let run = |arguments: Vec<String>, input: Option<String>| {
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            let answer = gh.run(&arguments, input.as_deref())?;
            Ok::<_, String>(String::from_utf8_lossy(&answer).trim().to_owned())
        };
        match self {
            Self::StackMerge {
                target,
                method,
                queue,
                head,
                ..
            } => {
                stack::merge(gh, target, method, *queue, head)?;
                return Ok(String::new());
            }
            Self::NewPull {
                stack: Some(_),
                repository,
                base,
                head,
                ..
            } => return self.stacked(gh, repository, base, head),
            _ => {}
        }
        let Self::Rerun {
            target,
            runs,
            checks,
            failed,
        } = self
        else {
            let answer = run(self.arguments(), self.input());
            return match (self, answer) {
                // `gh` before 2.88 has no `--duplicate-of`; the mutation it would run is run, as Orca does.
                (
                    Self::Close {
                        target,
                        reason: Some(Reason::Duplicate(number)),
                    },
                    Err(error),
                ) if error.contains("unknown flag: --duplicate-of") => {
                    close_as_duplicate(gh, target, *number)
                }
                (_, answer) => answer,
            };
        };
        // Running again cannot be taken back, so what was started is said when a later one is refused.
        for (started, words) in rerunning(target, runs, checks, *failed)
            .into_iter()
            .enumerate()
        {
            if let Err(error) = run(words, None) {
                return Err(if started == 0 {
                    error
                } else {
                    trf(
                        "{} ({} reruns already started)",
                        &[&error, &started.to_string()],
                    )
                });
            }
        }
        Ok(String::new())
    }
}

/// What `gh` is told to close an item with.
fn closing(target: &Target, reason: Option<Reason>) -> Vec<String> {
    let other;
    let reason: &[&str] = match reason {
        Some(Reason::Completed) => &["--reason", "completed"],
        Some(Reason::NotPlanned) => &["--reason", "not planned"],
        Some(Reason::Duplicate(number)) => {
            other = number.to_string();
            &["--duplicate-of", &other]
        }
        None => &[],
    };
    on(target, &["close"], reason)
}

/// Close the issue of `target` as a duplicate of the one numbered `other`, through GraphQL, as Orca's
/// `src/main/github/issues/issue-update.ts` does. Copyright (c) 2026 Lovecast Inc. MIT License: see
/// licenses/orca-MIT.txt.
fn close_as_duplicate(gh: &Gh, target: &Target, other: u64) -> Result<String, String> {
    let ids = format!(
        "query={}",
        "query($owner: String!, $name: String!, $number: Int!, $other: Int!) { repository(owner: $owner, \
         name: $name) { issue(number: $number) { id } duplicate: issue(number: $other) { id } } }"
    );
    let answer = gh.json(&[
        "api",
        "--hostname",
        &target.host,
        "graphql",
        "-f",
        &ids,
        "-f",
        &format!("owner={}", target.owner),
        "-f",
        &format!("name={}", target.name),
        "-F",
        &format!("number={}", target.number),
        "-F",
        &format!("other={other}"),
    ])?;
    let repository = &answer["data"]["repository"];
    let (Some(issue), Some(duplicate)) = (
        repository["issue"]["id"].as_str(),
        repository["duplicate"]["id"].as_str(),
    ) else {
        return Err(trf(
            "Could not resolve issue #{} to change its close reason",
            &[&target.number.to_string()],
        ));
    };
    let close = "query=mutation($issueId: ID!, $duplicateIssueId: ID) { closeIssue(input: { issueId: $issueId, \
                 stateReason: DUPLICATE, duplicateIssueId: $duplicateIssueId }) { issue { id } } }";
    gh.run(
        &[
            "api",
            "--hostname",
            &target.host,
            "graphql",
            "-f",
            close,
            "-f",
            &format!("issueId={issue}"),
            "-f",
            &format!("duplicateIssueId={duplicate}"),
        ],
        None,
    )
    .map(|_| String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_are_run_again_and_texts_replaced() {
        let pull = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        let rerun = Write::Rerun {
            target: pull.clone(),
            runs: vec![1],
            checks: vec![9],
            failed: true,
        };
        assert_eq!(
            rerun.command(),
            "gh api --hostname github.com --method POST repos/o/n/actions/runs/1/rerun-failed-jobs\n\
             gh api --hostname github.com --method POST repos/o/n/check-runs/9/rerequest"
        );
        let edit = Write::Edit {
            target: pull,
            title: Some(("old".to_owned(), "new".to_owned())),
            body: None,
        };
        assert_eq!(
            edit.command(),
            "gh api --hostname github.com --method PATCH repos/o/n/pulls/7 --input -"
        );
        assert_eq!(edit.input().as_deref(), Some(r#"{"title":"new"}"#));
    }

    #[test]
    fn names_reactions_and_line_comments_are_told_to_gh() {
        let pull = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        let labels = Write::Assign {
            target: pull.clone(),
            what: Given::Labels,
            add: vec!["a,b".to_owned()],
            remove: vec!["old".to_owned()],
        };
        assert_eq!(
            labels.arguments(),
            [
                "pr",
                "edit",
                "7",
                "--repo",
                "github.com/o/n",
                "--add-label=\"a,b\"",
                "--remove-label=old"
            ]
        );
        let react = Write::React {
            target: pull.clone(),
            subject: "IC_1".to_owned(),
            content: "HEART",
            on: false,
        };
        assert!(react.command().contains("removeReaction"));
        let line = Write::LineComment {
            target: pull,
            commit: "abc".to_owned(),
            path: "src/a.rs".to_owned(),
            line: 3,
            old: true,
            start: None,
            body: "@x".to_owned(),
        };
        assert_eq!(
            line.command(),
            "gh api --hostname github.com --method POST repos/o/n/pulls/7/comments --input -"
        );
        assert_eq!(
            line.input().as_deref(),
            Some(r#"{"body":"@x","commit_id":"abc","path":"src/a.rs","line":3,"side":"LEFT"}"#)
        );
    }

    #[test]
    fn what_is_written_names_its_repository_and_keeps_texts_off_the_command_line() {
        let pull = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        let issue = Target::of("https://github.com/o/n/issues/3").expect("an issue");
        let comment = Write::Comment {
            target: issue.clone(),
            body: "--help".to_owned(),
        };
        assert_eq!(
            comment.command(),
            "gh issue comment 3 --repo github.com/o/n --body-file -"
        );
        assert_eq!(comment.input().as_deref(), Some("--help"));
        let close = Write::Close {
            target: issue,
            reason: Some(Reason::NotPlanned),
        };
        assert_eq!(
            close.command(),
            "gh issue close 3 --repo github.com/o/n --reason 'not planned'"
        );
        let approve = Write::Review {
            target: pull.clone(),
            verdict: Verdict::Approve,
            body: String::new(),
        };
        assert_eq!(
            approve.command(),
            "gh pr review 7 --repo github.com/o/n --approve"
        );
        assert_eq!(approve.input(), None);
        let merge = Write::Merge {
            target: pull.clone(),
            method: "SQUASH".to_owned(),
            auto: true,
            head: "abc".to_owned(),
        };
        assert_eq!(
            merge.command(),
            "gh pr merge 7 --repo github.com/o/n --squash --match-head-commit=abc --auto"
        );
        let reply = Write::Reply {
            target: pull,
            thread: 11,
            body: "@x".to_owned(),
        };
        assert_eq!(
            reply.arguments()[5],
            "repos/o/n/pulls/7/comments/11/replies"
        );
        assert_eq!(reply.input().as_deref(), Some(r#"{"body":"@x"}"#));
        let new = Write::NewPull {
            stack: None,
            provider: Provider::GitHub,
            repository: "github.com/o/n".to_owned(),
            base: "main".to_owned(),
            head: "topic".to_owned(),
            title: "it's --draft".to_owned(),
            body: "b".to_owned(),
            draft: false,
            push: false,
        };
        assert!(new.command().contains("'--title=it'\\''s --draft'"));
    }
}
