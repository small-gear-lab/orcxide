// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/source-control/ai/recipes/source-control-ai-actions.ts
//   src/shared/source-control/ai/recipes/source-control-ai-action-variables.ts
//   src/shared/source-control/ai/source-control-launch-agent-selection.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The recipe of each AI action of source control: which agent, with what, and the template of what it is asked.

mod command;
mod conversation_name;
mod failures;
mod generate;
mod prompt_suggestion;
mod review;

use serde::{Deserialize, Serialize};

use crate::Permissions;
pub use command::{PROMPT_PLACEHOLDER, Planned, plan_custom, words};
pub use conversation_name::{generated_name, name_prompt, name_seed};
pub use failures::{
    Failed, FailedEntry, commit_failure_prompt, details as failure_details, has_details,
    is_push_hook_failure, kind_label, push_failure_prompt, summarize,
};
pub use generate::{
    GENERATORS, Since, Staged, cleaned, commit_message, commit_prompt, headless,
    pull_request_details, pull_request_prompt, since, staged,
};
pub use prompt_suggestion::{suggestion, suggestion_prompt};
pub use review::{
    BrokenCheck, CHECKS_WITH_LOGS, CommentThread, Review, Said, broken_checks_prompt,
    review_comments_prompt,
};

/// `text` as a JSON string, so that what a repository says stays data of a prompt.
fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// What is done with an agent in source control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActionId {
    CommitMessage,
    PullRequest,
    BranchName,
    ConversationName,
    FixCommitFailure,
    FixPushFailure,
    FixChecks,
    ResolveConflicts,
    ResolveComments,
    DictationCleanup,
}

impl ActionId {
    pub const ALL: [Self; 10] = [
        Self::CommitMessage,
        Self::PullRequest,
        Self::BranchName,
        Self::ConversationName,
        Self::FixCommitFailure,
        Self::FixPushFailure,
        Self::FixChecks,
        Self::ResolveConflicts,
        Self::ResolveComments,
        Self::DictationCleanup,
    ];

    /// The name of its table in the settings file.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::CommitMessage => "commit_message",
            Self::PullRequest => "pull_request",
            Self::BranchName => "branch_name",
            Self::ConversationName => "conversation_name",
            Self::FixCommitFailure => "fix_commit_failure",
            Self::FixPushFailure => "fix_push_failure",
            Self::FixChecks => "fix_checks",
            Self::ResolveConflicts => "resolve_conflicts",
            Self::ResolveComments => "resolve_comments",
            Self::DictationCleanup => "dictation_cleanup",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CommitMessage => "Commit message",
            Self::PullRequest => "Pull request details",
            Self::BranchName => "Branch name",
            Self::ConversationName => "Chat name",
            Self::FixCommitFailure => "Commit failure fixes",
            Self::FixPushFailure => "Push failure fixes",
            Self::FixChecks => "Broken checks fixes",
            Self::ResolveConflicts => "Conflict resolution",
            Self::ResolveComments => "Review comment resolution",
            Self::DictationCleanup => "Dictation cleanup",
        }
    }

    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::CommitMessage => "Generate the commit message from staged changes.",
            Self::PullRequest => "Generate the hosted review title and description.",
            Self::BranchName => "Rename Orca-created branches from the initial agent task.",
            Self::ConversationName => "Generate a short name from the first message in a new chat.",
            Self::FixCommitFailure => "Start an agent when a commit hook or git commit fails.",
            Self::FixPushFailure => "Start an agent when a pre-push hook or git push fails.",
            Self::FixChecks => "Start an agent from failed hosted-review checks.",
            Self::ResolveConflicts => "Start an agent for local or hosted-review merge conflicts.",
            Self::ResolveComments => "Start an agent from selected unresolved PR or MR comments.",
            Self::DictationCleanup => "Tidy up dictated text before it is inserted.",
        }
    }

    /// Whether an agent writes text without a terminal, rather than being started in one.
    #[must_use]
    pub const fn is_text(self) -> bool {
        matches!(
            self,
            Self::CommitMessage
                | Self::PullRequest
                | Self::BranchName
                | Self::ConversationName
                | Self::DictationCleanup
        )
    }

    /// What can be named in the template.
    #[must_use]
    pub const fn variables(self) -> &'static [&'static str] {
        match self {
            Self::CommitMessage => &[
                "basePrompt",
                "branch",
                "stagedFiles",
                "stagedPatch",
                "linkedIssue",
            ],
            Self::PullRequest => &[
                "basePrompt",
                "branch",
                "baseBranch",
                "currentTitle",
                "currentBody",
                "commitSummary",
                "changedFiles",
                "patch",
                "linkedIssue",
            ],
            Self::BranchName => &["basePrompt", "firstPrompt", "assistantMessage"],
            Self::ConversationName => &["basePrompt", "firstPrompt"],
            _ => &["basePrompt"],
        }
    }
}

/// What a variable of a template stands for.
#[must_use]
pub fn variable_description(variable: &str) -> &'static str {
    match variable {
        "basePrompt" => {
            "Orca’s built-in prompt for this action, including the context Orca knows how to gather safely."
        }
        "branch" => "The current source-control branch name.",
        "stagedFiles" => "A newline-separated list of staged files for commit-message generation.",
        "stagedPatch" => "The staged git patch used for commit-message generation.",
        "baseBranch" => "The target branch selected in the Create PR composer.",
        "currentTitle" => "The PR title currently typed in the composer before generation starts.",
        "currentBody" => {
            "The PR description currently typed in the composer before generation starts."
        }
        "commitSummary" => {
            "A newline-separated list of commits on the branch compared to the base."
        }
        "changedFiles" => "A summary of files changed between the branch and the base branch.",
        "patch" => "The branch diff against the base branch used for PR-details generation.",
        "firstPrompt" => "The first user request for this workspace or chat.",
        "assistantMessage" => "The initial agent response, when Orca has one available.",
        "linkedIssue" => {
            "The GitHub issue number linked to this workspace. Empty when no GitHub issue is linked (including GitLab-linked workspaces). Prefer instructional templates: a bare \"Fixes #{linkedIssue}\" becomes \"Fixes #\" when unlinked."
        }
        _ => "",
    }
}

/// The template of every action without one of its own.
pub const DEFAULT_TEMPLATE: &str = "{basePrompt}";

/// What is set for one action; what is absent follows the settings above it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipe {
    /// The id of an agent, `custom` for the custom command, `default` for the preferred agent.
    pub agent: Option<String>,
    pub template: Option<String>,
    /// Added to the arguments of the agent, as typed.
    pub arguments: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// What the agent may do without asking; only for one that is started in a terminal.
    pub permissions: Option<Permissions>,
}

/// An agent of a recipe that says to take the preferred one.
pub const PREFERRED: &str = "default";
/// The agent of a recipe that says to run the custom command.
pub const CUSTOM: &str = "custom";

impl Recipe {
    /// This recipe with `over` laid over it, field by field.
    #[must_use]
    pub fn under(&self, over: Option<&Self>) -> Self {
        let Some(over) = over else {
            return self.clone();
        };
        // A model, an effort and a permission are choices of one agent; none survives a change of it.
        let same = over.agent.is_none() || over.agent == self.agent;
        let kept = |value: &Option<String>| value.clone().filter(|_| same);
        Self {
            agent: over.agent.clone().or_else(|| self.agent.clone()),
            template: over.template.clone().or_else(|| self.template.clone()),
            arguments: over.arguments.clone().or_else(|| self.arguments.clone()),
            model: over.model.clone().or_else(|| kept(&self.model)),
            effort: over.effort.clone().or_else(|| kept(&self.effort)),
            permissions: over
                .permissions
                .or_else(|| self.permissions.filter(|_| same)),
        }
    }

    /// The agent that is named, if one is.
    #[must_use]
    pub fn named_agent(&self) -> Option<&str> {
        self.agent.as_deref().filter(|a| *a != PREFERRED)
    }

    #[must_use]
    pub fn template(&self) -> &str {
        self.template.as_deref().map_or(DEFAULT_TEMPLATE, str::trim)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// `template` with each `{name}` or `{{name}}` of `variables` replaced; other braces stay.
#[must_use]
pub fn render(template: &str, variables: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some((name, length)) = placeholder(rest) else {
            out.push('{');
            rest = &rest[1..];
            continue;
        };
        let value = variables.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        out.push_str(value.unwrap_or(&rest[..length]));
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}

/// The name and the length of the placeholder at the start of `text`.
fn placeholder(text: &str) -> Option<(&str, usize)> {
    let braces = if text.starts_with("{{") { 2 } else { 1 };
    let inner = &text[braces..];
    let trimmed = inner.trim_start();
    let end = trimmed
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(trimmed.len());
    let name = &trimmed[..end];
    if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    let after = trimmed[end..].trim_start();
    let close = if braces == 2 { "}}" } else { "}" };
    after
        .starts_with(close)
        .then(|| (name, text.len() - after.len() + braces))
}

/// The order in which an agent is taken when none is chosen.
const AUTO_PICK: [&str; 6] = ["claude", "codex", "grok", "copilot", "opencode", "gemini"];

/// The agent that an action starts: the saved one, else the preferred one, else the first installed one.
#[must_use]
pub fn pick_agent<'a>(
    saved: Option<&str>,
    preferred: Option<&str>,
    installed: &[&'a str],
) -> Option<&'a str> {
    let find = |id: &str| installed.iter().copied().find(|one| *one == id);
    saved
        .and_then(find)
        .or_else(|| preferred.and_then(find))
        .or_else(|| AUTO_PICK.into_iter().find_map(find))
        .or_else(|| installed.first().copied())
}

#[cfg(test)]
mod tests {
    use super::{Recipe, pick_agent, render};

    #[test]
    fn a_template_is_filled_and_other_braces_stay() {
        let filled = render(
            "{basePrompt} {{ branch }} {constructor} {} { x",
            &[("basePrompt", "{branch}"), ("branch", "main")],
        );
        assert_eq!(filled, "{branch} main {constructor} {} { x");
    }

    #[test]
    fn a_recipe_of_a_project_is_laid_over_the_general_one() {
        let general = Recipe {
            agent: Some("claude".to_owned()),
            template: Some("T".to_owned()),
            model: Some("opus".to_owned()),
            ..Recipe::default()
        };
        let other = Recipe {
            agent: Some("codex".to_owned()),
            ..Recipe::default()
        };
        let both = general.under(Some(&other));
        assert_eq!(both.template(), "T");
        assert_eq!(both.named_agent(), Some("codex"));
        assert_eq!(both.model, None);
        let words = Recipe {
            template: Some("U".to_owned()),
            ..Recipe::default()
        };
        assert_eq!(general.under(Some(&words)).model.as_deref(), Some("opus"));
    }

    #[test]
    fn the_saved_agent_comes_before_the_preferred_one() {
        let installed = ["codex", "claude", "pi"];
        assert_eq!(
            pick_agent(Some("pi"), Some("codex"), &installed),
            Some("pi")
        );
        assert_eq!(
            pick_agent(Some("gone"), Some("codex"), &installed),
            Some("codex")
        );
        assert_eq!(pick_agent(None, Some("blank"), &installed), Some("claude"));
        assert_eq!(pick_agent(None, None, &[]), None);
    }
}
