//! What is written to GitHub. Each is made first and shown to the user as it will be sent, and only then sent.
//!
//! The ways to write follow Orca (<https://github.com/stablyai/orca>, commit 5958ef38fc61):
//! src/main/github/issues/issue-comment.ts, issue-create.ts and issue-update.ts, and src/main/github/client/update/
//! and create/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use serde_json::json;

use super::Gh;
use super::hosted::{self, NewReview, Provider};
use super::item::Target;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    RequestChanges,
}

/// Why an issue is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Completed,
    NotPlanned,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Comment {
        target: Target,
        body: String,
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
    pub fn arguments(&self) -> Vec<String> {
        let on = |target: &Target, words: &[&str], rest: &[&str]| {
            let number = target.number.to_string();
            let repository = target.repository();
            let kind = if target.pull { "pr" } else { "issue" };
            std::iter::once(kind)
                .chain(words.iter().copied())
                .chain([number.as_str(), "--repo", &repository])
                .chain(rest.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        match self {
            Self::Comment { target, .. } => on(target, &["comment"], &["--body-file", "-"]),
            Self::Reply { target, thread, .. } => replying(target, *thread),
            Self::ResolveThread {
                target,
                thread,
                resolve,
            } => resolving(target, thread, *resolve),
            Self::Close { target, reason } => {
                let reason: &[&str] = match reason {
                    Some(Reason::Completed) => &["--reason", "completed"],
                    Some(Reason::NotPlanned) => &["--reason", "not planned"],
                    None => &[],
                };
                on(target, &["close"], reason)
            }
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
            } => {
                let method = match method.as_str() {
                    "SQUASH" => "--squash",
                    "REBASE" => "--rebase",
                    _ => "--merge",
                };
                let held = format!("--match-head-commit={head}");
                let mut rest = vec![method];
                if !head.is_empty() {
                    rest.push(&held);
                }
                if *auto {
                    rest.push("--auto");
                }
                on(target, &["merge"], &rest)
            }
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
            Self::Reply { body, .. } => Some(json!({ "body": body }).to_string()),
            Self::Close { .. }
            | Self::Reopen { .. }
            | Self::Ready { .. }
            | Self::Merge { .. }
            | Self::ResolveThread { .. } => None,
        }
    }

    /// The text of the user that goes with it, as it is written.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Comment { body, .. }
            | Self::Reply { body, .. }
            | Self::Review { body, .. }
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
            _ => "gh",
        };
        let mut arguments = self.arguments();
        // The description is shown in full above the command.
        for word in &mut arguments {
            if word.starts_with("--description=") {
                "--description=…".clone_into(word);
            }
        }
        let words = arguments.into_iter().map(|word| {
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:?".contains(c);
            if word.chars().all(plain) {
                word
            } else {
                format!("'{}'", word.replace('\'', "'\\''"))
            }
        });
        format!("{program} {}", words.collect::<Vec<_>>().join(" "))
    }

    /// Send it. What `gh` answers is given back: for something new, its address.
    pub fn send(&self, gh: &Gh) -> Result<String, String> {
        let arguments = self.arguments();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let answer = gh.run(&arguments, self.input().as_deref())?;
        Ok(String::from_utf8_lossy(&answer).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            provider: Provider::GitHub,
            repository: "github.com/o/n".to_owned(),
            base: "main".to_owned(),
            head: "topic".to_owned(),
            title: "it's --draft".to_owned(),
            body: "b".to_owned(),
            draft: false,
        };
        assert!(new.command().contains("'--title=it'\\''s --draft'"));
    }
}
