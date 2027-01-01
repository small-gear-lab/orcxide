//! Writing to GitHub from the window. What would be sent is shown and asked about first, one thing is sent at a time,
//! and the field a text was typed in keeps it until it has been sent.
//!
//! The actions follow Orca (<https://github.com/stablyai/orca>, commit 5958ef38fc61):
//! src/renderer/src/components/github-item-dialog/ and src/renderer/src/components/task-page/github/issue-creation/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use crate::config::SourceControlConfig;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::*;

use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::github_images::without_holders;
use super::review::Open;
use super::side::Side;
use super::{Overlay, Workbench};
use crate::github::Gh;
use crate::github::branch;
use crate::github::hosted::item::{Change, Reference};
use crate::github::hosted::{self, NewReview, Provider};
use crate::github::images::Repository;
use crate::github::issue_source;
use crate::github::item::{Detail, REACTIONS, Target, clean};
use crate::github::items::Act;
use crate::github::merge_state::Standing;
use crate::github::write::{Auto, Given, Reason, Verdict, Write};
use crate::i18n::{tr, trf};

/// The largest template of pull requests that is read, in bytes.
const TEMPLATE: u64 = 64 * 1024;

/// What a field is written for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Field {
    Comment(Target),
    Reply(Target, u64),
    /// The new words of a comment, by its number.
    CommentEdit(Target, u64),
    /// The title of an issue or pull request, which is being changed.
    PullTitle(Target),
    /// The description of an issue or pull request, which is being changed.
    EditBody(Target),
    /// A comment on a line of a change.
    LineComment(Target),
    /// The issue that one is closed as a duplicate of: its number, or words to find it by.
    Duplicate(Target),
    /// The number or address of a pull request to link to the workspace.
    LinkPull,
    /// Of a new issue, or of a new pull request of a branch, in a repository.
    Title(String, Option<String>),
    Body(String, Option<String>),
    Base(String, Option<String>),
    /// Of the page of an issue of Linear or Jira, by its key.
    TicketTitle(String),
    TicketLabels(String),
    TicketComment(String),
    TicketDescription(String),
    TicketEstimate(String),
    TicketSubIssue(String),
    /// Of a new issue of a tracker, by its name; a required field of Jira by its key.
    NewTicketTitle(&'static str),
    NewTicketBody(&'static str),
    NewTicketExtra(String),
    /// Of a new project of Linear, by what it is.
    NewProject(&'static str),
    /// Of the prompt made from a template: the template of one's own, and what is added to it.
    JiraTemplate,
    JiraTemplateOther,
    /// Of the page of a merge request or issue of GitLab, by what it is for.
    Gitlab(String),
}

/// A new issue or pull request that is being written.
#[derive(Debug, Clone)]
pub(super) struct Form {
    /// As `--repo` of `gh` takes it.
    pub(super) repository: String,
    pub(super) directory: PathBuf,
    pub(super) pull: Option<NewPull>,
}

#[derive(Debug, Clone)]
pub(super) struct NewPull {
    pub(super) provider: Provider,
    pub(super) head: String,
    /// How many commits are not pushed; nothing when the branch has no remote one to follow.
    pub(super) unpushed: Option<usize>,
    pub(super) draft: bool,
    /// The branch that pull requests go into unless another is named.
    pub(super) default_base: String,
    /// The pull request above which this one is to be stacked, when that was ticked.
    pub(super) stacked: Option<u64>,
}

impl Form {
    fn key(&self) -> (String, Option<String>) {
        let head = self.pull.as_ref().map(|pull| pull.head.clone());
        (self.repository.clone(), head)
    }

    pub(super) fn title_field(&self) -> Field {
        let (repository, head) = self.key();
        Field::Title(repository, head)
    }

    pub(super) fn body_field(&self) -> Field {
        let (repository, head) = self.key();
        Field::Body(repository, head)
    }

    pub(super) fn base_field(&self) -> Field {
        let (repository, head) = self.key();
        Field::Base(repository, head)
    }
}

/// The fields whose text goes with `write`.
fn fields_of(write: &Write) -> Vec<Field> {
    match write {
        Write::Comment { target, .. } => vec![Field::Comment(target.clone())],
        Write::Reply { target, thread, .. } => vec![Field::Reply(target.clone(), *thread)],
        Write::EditComment { target, id, .. } => vec![Field::CommentEdit(target.clone(), *id)],
        Write::Review { target, body, .. } if !body.is_empty() => {
            vec![Field::Comment(target.clone())]
        }
        Write::Edit { target, .. } => vec![
            Field::PullTitle(target.clone()),
            Field::EditBody(target.clone()),
        ],
        Write::LineComment { target, .. } => vec![Field::LineComment(target.clone())],
        Write::NewIssue { repository, .. } => vec![
            Field::Title(repository.clone(), None),
            Field::Body(repository.clone(), None),
        ],
        Write::NewPull {
            repository, head, ..
        } => {
            let head = Some(head.clone());
            vec![
                Field::Title(repository.clone(), head.clone()),
                Field::Body(repository.clone(), head.clone()),
                Field::Base(repository.clone(), head),
            ]
        }
        _ => Vec::new(),
    }
}

/// What the button that makes it says.
pub(super) fn create_label(form: &Form) -> &'static str {
    match &form.pull {
        Some(pull) if pull.stacked.is_some() && pull.unpushed != Some(0) => {
            tr("Push & Create PR in stack")
        }
        Some(pull) if pull.stacked.is_some() && pull.draft => tr("Create draft PR in stack"),
        Some(pull) if pull.stacked.is_some() => tr("Create PR in stack"),
        Some(pull) if pull.unpushed != Some(0) && pull.provider == Provider::GitLab => {
            tr("Push & Create MR")
        }
        Some(pull) if pull.unpushed != Some(0) => tr("Push & Create PR"),
        _ => tr("Create"),
    }
}

/// Push the branch that a new pull request is of, which is still to be the one that is checked out.
fn push_head(directory: &Path, head: &str) -> Result<(), String> {
    let now = git(directory, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    if now.as_deref() != Some(head) {
        return Err(tr("Check out a branch first").to_owned());
    }
    orcxide_core::push(directory).map_err(|error| error.to_string())
}

pub(super) fn git(directory: &Path, arguments: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .output()
        .ok()?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    output.status.success().then_some(said)
}

/// The template of pull or merge requests of the workspace. A link that leads out of it is not followed, as what
/// it holds would become public.
fn template(top: &Path, provider: Provider) -> Option<String> {
    let top = top.canonicalize().ok()?;
    hosted::templates(provider).find_map(|name| {
        let file = top.join(name).canonicalize().ok()?;
        let small = file.starts_with(&top) && file.metadata().ok()?.len() <= TEMPLATE;
        small.then(|| std::fs::read_to_string(file).ok()).flatten()
    })
}

/// What the form of a new issue or pull request starts with.
pub(super) struct Prepared {
    form: Form,
    base: String,
    title: String,
    body: String,
}

impl Prepared {
    pub(super) const fn form(&self) -> &Form {
        &self.form
    }
}

pub(super) fn prepare(
    gh: &Gh,
    pull: bool,
    wanted: &SourceControlConfig,
    of: Option<&str>,
) -> Result<Prepared, String> {
    let mut asked = vec!["repo", "view"];
    asked.extend(of);
    asked.extend(["--json", "url,defaultBranchRef"]);
    let view = gh.json(&asked)?;
    let url = view["url"].as_str().unwrap_or_default();
    // Read and checked as the address of an item of it is.
    let target = Target::of(&format!("{url}/issues/1"))
        .ok_or_else(|| tr("This repository is not on GitHub").to_owned())?;
    let directory = gh.directory.clone();
    let mut prepared = Prepared {
        form: Form {
            repository: target.repository(),
            directory,
            pull: None,
        },
        base: String::new(),
        title: String::new(),
        body: String::new(),
    };
    if pull {
        prepared.base = clean(
            view["defaultBranchRef"]["name"]
                .as_str()
                .unwrap_or_default(),
        );
        branch_of(&mut prepared, Provider::GitHub, wanted)?;
    }
    Ok(prepared)
}

/// Fill in what the branch that is checked out says of a new review into the base that is set.
fn branch_of(
    prepared: &mut Prepared,
    provider: Provider,
    wanted: &SourceControlConfig,
) -> Result<(), String> {
    let directory = &prepared.form.directory;
    let head = git(directory, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok_or_else(|| tr("Check out a branch first").to_owned())?;
    if head != prepared.base {
        let subject = git(directory, &["log", "-1", "--format=%s"]);
        prepared.title = clean(&subject.unwrap_or_default());
    }
    let top = git(directory, &["rev-parse", "--show-toplevel"]);
    let body = top
        .filter(|_| wanted.use_template)
        .and_then(|top| template(Path::new(&top), provider));
    prepared.body = clean(&body.unwrap_or_default());
    let unpushed = git(directory, &["rev-list", "--count", "@{upstream}..HEAD"])
        .and_then(|count| count.parse().ok());
    prepared.form.pull = Some(NewPull {
        provider,
        head,
        unpushed,
        draft: wanted.draft,
        default_base: prepared.base.clone(),
        stacked: None,
    });
    Ok(())
}

/// What the form of a new merge or pull request on another forge starts with.
pub(super) fn prepare_at(
    place: &hosted::Place,
    wanted: &SourceControlConfig,
) -> Result<Prepared, String> {
    let mut prepared = Prepared {
        form: Form {
            repository: place.repository(),
            directory: place.directory.clone(),
            pull: None,
        },
        base: clean(&place.base_branch()),
        title: String::new(),
        body: String::new(),
    };
    branch_of(&mut prepared, place.provider, wanted)?;
    Ok(prepared)
}

/// The method to merge with, `wanted` or else the one the repository has as its default, and the commit of the pull
/// request unless `seen`.
fn ask_merge(
    gh: &Gh,
    target: &Target,
    seen: Option<String>,
    wanted: Option<&'static str>,
) -> Result<(String, String), String> {
    let repository = target.repository();
    let method = if let Some(wanted) = wanted {
        wanted.to_owned()
    } else {
        let view = gh.json(&[
            "repo",
            "view",
            &repository,
            "--json",
            "viewerDefaultMergeMethod",
        ])?;
        view["viewerDefaultMergeMethod"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let head = if let Some(seen) = seen {
        seen
    } else {
        let number = target.number.to_string();
        let said = gh.json(&[
            "pr",
            "view",
            &number,
            "--repo",
            &repository,
            "--json",
            "headRefOid",
        ])?;
        said["headRefOid"].as_str().unwrap_or_default().to_owned()
    };
    // It goes on the command line, so it is to be what it says it is.
    if !head.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(tr("GitHub named no commit").to_owned());
    }
    Ok((method, head))
}

/// How `target` is merged once it can be: by the merge queue of its base where there is one, by auto-merge else.
fn ask_auto_merge(gh: &Gh, target: Target, seen: Option<String>) -> Result<Write, String> {
    let number = target.number.to_string();
    let repository = target.repository();
    let said = gh.json(&[
        "pr",
        "view",
        &number,
        "--repo",
        &repository,
        "--json",
        "id,headRefOid,baseRefName",
    ])?;
    let subject = said["id"].as_str().unwrap_or_default().to_owned();
    if subject.is_empty() {
        return Err(tr("Could not resolve pull request ID").to_owned());
    }
    let head = seen.unwrap_or_else(|| said["headRefOid"].as_str().unwrap_or_default().to_owned());
    if !head.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(tr("GitHub named no commit").to_owned());
    }
    let base = clean(said["baseRefName"].as_str().unwrap_or_default());
    let mut standing = Standing::default();
    let methods = branch::merging_into(gh, &target, &base, &mut standing);
    let method = methods.first().copied().unwrap_or("SQUASH").to_owned();
    Ok(match (standing.merge_queue, standing.auto_merge_allowed) {
        // `gh pr merge --auto` is refused where the repository has auto-merge off.
        (true, Some(false)) => Write::AutoMerge {
            target,
            how: Auto::Enqueue { subject, head },
        },
        (true, _) => Write::Merge {
            target,
            method,
            auto: true,
            head,
        },
        (false, _) => Write::AutoMerge {
            target,
            how: Auto::Enable {
                subject,
                method,
                head,
            },
        },
    })
}

// The questions of the three ways to merge, which are translated once the number is known.
const MERGE_TITLE: &str = "Merge PR #{} with a merge commit?";
const SQUASH_TITLE: &str = "Squash and merge PR #{}?";
const REBASE_TITLE: &str = "Rebase and merge PR #{}?";

const CLOSE_TITLE: &str = "Close PR #{}?";
const REOPEN_TITLE: &str = "Reopen PR #{}?";

/// Whether `write` is asked about before it is sent: what Orca asks about, and what replaces or removes something.
const fn asks(write: &Write) -> bool {
    match write {
        Write::Merge { .. }
        | Write::StackMerge { .. }
        | Write::AutoMerge { .. }
        | Write::Edit { .. }
        | Write::DeleteComment { .. } => true,
        Write::Close { target, .. } | Write::Reopen { target } => target.pull,
        Write::Assign { remove, .. } => !remove.is_empty(),
        _ => false,
    }
}

/// What the question for `write` is called, what its button says and whether something is lost.
fn headline(write: &Write) -> (String, &'static str, bool) {
    let (title, confirm, destructive) = match write {
        Write::Comment { .. } | Write::Reply { .. } | Write::LineComment { .. } => {
            (tr("Send this comment?"), "Send", false)
        }
        Write::EditComment { .. } => (tr("Send this comment?"), "Send", false),
        Write::DeleteComment { .. } => (tr("Delete"), "Delete", true),
        Write::Close { .. } => (CLOSE_TITLE, "Close", true),
        Write::Reopen { .. } => (REOPEN_TITLE, "Reopen", false),
        Write::Ready { draft: false, .. } => {
            (tr("Mark as ready for review?"), "Ready for review", false)
        }
        Write::Ready { draft: true, .. } => (tr("Convert to a draft?"), "Convert to draft", false),
        Write::Review {
            verdict: Verdict::Approve,
            ..
        } => (tr("Approve this pull request?"), "Approve", false),
        Write::Review { .. } => (tr("Request changes?"), "Request changes", false),
        Write::StackMerge { queue: true, .. } => (tr("Queue through #{}?"), "Queue", true),
        Write::StackMerge { .. } => (tr("Merge through #{}?"), "Merge", true),
        Write::Merge {
            auto: false,
            method,
            ..
        } => match method.as_str() {
            "SQUASH" => (SQUASH_TITLE, "Squash and merge", true),
            "REBASE" => (REBASE_TITLE, "Rebase and merge", true),
            _ => (MERGE_TITLE, "Create merge commit", true),
        },
        Write::Merge { .. } => (
            tr("Merge this pull request when it can be?"),
            "Auto-merge",
            true,
        ),
        Write::AutoMerge { how, .. } => match how {
            Auto::Enable { .. } => (
                tr("Merge this pull request when it can be?"),
                "Auto-merge",
                true,
            ),
            Auto::Enqueue { .. } => (
                tr("Add this pull request to the merge queue?"),
                "Merge when ready",
                true,
            ),
            Auto::Disable => (tr("Disable auto-merge?"), "Disable auto-merge", false),
        },
        Write::NewIssue { .. } => (tr("Create this issue?"), "Create", false),
        Write::NewPull {
            provider: Provider::GitLab,
            ..
        } => (tr("Create this merge request?"), "Create", false),
        Write::NewPull { .. } => (tr("Create this pull request?"), "Create", false),
        Write::Rerun { .. } => (tr("Run these checks again?"), "Rerun", false),
        Write::Edit { .. } => (tr("Change this on GitHub?"), "Change", true),
        Write::Assign { remove, .. } => {
            (tr("Change this on GitHub?"), "Change", !remove.is_empty())
        }
        Write::React { on: true, .. } => (tr("Add this reaction?"), "Add", false),
        Write::React { on: false, .. } => (tr("Remove your reaction?"), "Remove", true),
        Write::ResolveThread { resolve: true, .. } => {
            (tr("Resolve this conversation?"), "Resolve", false)
        }
        Write::ResolveThread { resolve: false, .. } => {
            (tr("Reopen this conversation?"), "Unresolve", false)
        }
    };
    let title = match write {
        // These name the number; the others are translated already.
        Write::Merge {
            auto: false,
            target,
            ..
        }
        | Write::StackMerge { target, .. }
        | Write::Close { target, .. }
        | Write::Reopen { target } => trf(title, &[&target.number.to_string()]),
        _ => title.to_owned(),
    };
    (title, confirm, destructive)
}

/// What is given and what is taken away, in words.
fn assigned(what: Given, add: &[String], remove: &[String]) -> Vec<Line> {
    let (added, removed) = match what {
        Given::Labels => (tr("Labels added: {}"), tr("Labels removed: {}")),
        Given::Assignees => (tr("Assignees added: {}"), tr("Assignees removed: {}")),
        Given::Reviewers => (tr("Reviewers added: {}"), tr("Reviewers removed: {}")),
    };
    let filled = |said: &str, names: &[String]| said.replacen("{}", &names.join(", "), 1);
    let mut lines = Vec::new();
    if !add.is_empty() {
        lines.push(Line::Text(filled(added, add)));
    }
    if !remove.is_empty() {
        lines.push(Line::Warning(filled(removed, remove)));
    }
    lines
}

/// What Orca says of closing or reopening a pull request.
fn said_of_state(write: &Write) -> Option<&'static str> {
    match write {
        Write::Close { target, .. } if target.pull => {
            Some(tr("This will close the pull request on GitHub."))
        }
        Write::Reopen { target } if target.pull => {
            Some(tr("This will reopen the pull request on GitHub."))
        }
        _ => None,
    }
}

/// What Orca says of merging through a stack.
fn stack_said(method: &str, queue: bool, count: u64, numbers: &[u64]) -> Vec<String> {
    let listed = (numbers.iter())
        .map(|number| format!("#{number}"))
        .collect::<Vec<_>>()
        .join(", ");
    let included = if listed.is_empty() {
        String::new()
    } else {
        trf("Included: {}. ", &[&listed])
    };
    let counted = count.to_string();
    let method = method.to_lowercase();
    let said = match (queue, count) {
        (true, 1) => trf(
            "{}GitHub will add {} pull request to the merge queue together. The queue chooses the merge method and may merge them in separate groups.",
            &[&included, &counted],
        ),
        (true, _) => trf(
            "{}GitHub will add {} pull requests to the merge queue together. The queue chooses the merge method and may merge them in separate groups.",
            &[&included, &counted],
        ),
        (false, 1) => trf(
            "{}GitHub will merge {} pull request atomically using {}. If it cannot merge, nothing will be merged.",
            &[&included, &counted, &method],
        ),
        (false, _) => trf(
            "{}GitHub will merge {} pull requests atomically using {}. If any cannot merge, none will.",
            &[&included, &counted, &method],
        ),
    };
    vec![said]
}

/// What the button of the question says, where that names how many pull requests land.
fn counted(write: &Write) -> Option<String> {
    let Write::StackMerge { queue, count, .. } = write else {
        return None;
    };
    let said = match (queue, count) {
        (true, 1) => "Queue {} PR",
        (true, _) => "Queue {} PRs",
        (false, 1) => "Merge {} PR",
        (false, _) => "Merge {} PRs",
    };
    Some(trf(said, &[&count.to_string()]))
}

/// What the question about a new pull request says.
fn new_pull_said(write: &Write) -> Vec<Line> {
    let mut lines = Vec::new();
    if let Write::NewPull {
        repository,
        title,
        base,
        head,
        draft,
        push,
        ..
    } = write
    {
        lines.push(Line::Text(repository.clone()));
        lines.push(Line::Text(trf("Title: {}", &[title])));
        lines.push(Line::Text(format!("{base} ← {head}")));
        if let Write::NewPull {
            stack: Some(parent),
            ..
        } = write
        {
            let said = trf("Stack this PR above #{}", &[&parent.to_string()]);
            lines.push(Line::Text(said));
        }
        if *draft {
            lines.push(Line::Text(tr("As a draft").to_owned()));
        }
        if *push {
            lines.push(Line::Text(
                tr("The branch is pushed first. It is not forced.").to_owned(),
            ));
        }
    }
    lines
}

/// What the question for `write` says: where it goes, what runs, and the text that goes with it.
fn explanation(write: &Write) -> Vec<Line> {
    let mut lines = Vec::new();
    match write {
        Write::StackMerge {
            method,
            queue,
            count,
            numbers,
            ..
        } => lines.extend(
            stack_said(method, *queue, *count, numbers)
                .into_iter()
                .map(Line::Text),
        ),
        Write::NewIssue {
            repository, title, ..
        } => {
            lines.push(Line::Text(repository.clone()));
            lines.push(Line::Text(trf("Title: {}", &[title])));
        }
        Write::NewPull { .. } => lines = new_pull_said(write),
        Write::Comment { target, .. }
        | Write::Reply { target, .. }
        | Write::EditComment { target, .. }
        | Write::DeleteComment { target, .. }
        | Write::Close { target, .. }
        | Write::Reopen { target }
        | Write::ResolveThread { target, .. }
        | Write::Ready { target, .. }
        | Write::Review { target, .. }
        | Write::Merge { target, .. }
        | Write::AutoMerge { target, .. }
        | Write::Rerun { target, .. }
        | Write::Edit { target, .. }
        | Write::Assign { target, .. }
        | Write::React { target, .. }
        | Write::LineComment { target, .. } => {
            lines.push(Line::Text(format!(
                "{} #{}",
                target.repository(),
                target.number
            )));
        }
    }
    match write {
        Write::DeleteComment { was, .. } => {
            lines.push(Line::Warning(
                tr("This will permanently remove the comment from the PR.").to_owned(),
            ));
            lines.push(Line::Item(was.clone()));
        }
        Write::Rerun { .. } => {
            lines.push(Line::Warning(
                tr("Their results so far are replaced.").to_owned(),
            ));
        }
        Write::Edit { title, body, .. } => {
            if let Some((was, now)) = title {
                lines.push(Line::Text(trf("New title: {}", &[now])));
                lines.push(Line::Warning(
                    tr("What it says now is replaced:").to_owned(),
                ));
                lines.push(Line::Item(was.clone()));
            }
            if let Some((was, now)) = body {
                lines.push(Line::Text(tr("New description:").to_owned()));
                lines.push(Line::Item(now.clone()));
                lines.push(Line::Warning(
                    tr("What it says now is replaced:").to_owned(),
                ));
                lines.push(Line::Item(was.clone()));
            }
        }
        Write::Assign {
            what, add, remove, ..
        } => lines.extend(assigned(*what, add, remove)),
        Write::React { content, .. } => {
            let emoji = REACTIONS.iter().find(|(known, _)| known == content);
            lines.extend(emoji.map(|(_, emoji)| Line::Item((*emoji).to_owned())));
        }
        Write::LineComment {
            path, line, start, ..
        } => {
            let range = start.map_or_default(|(start, _)| format!("{start}-"));
            lines.push(Line::Text(format!("{path}:{range}{line}")));
        }
        _ => {}
    }
    if let Some(text) = write.text().filter(|text| !text.is_empty()) {
        lines.push(Line::Item(text.to_owned()));
    }
    lines.extend(
        write
            .command()
            .lines()
            .map(|line| Line::Text(line.to_owned())),
    );
    lines.extend(said_of_state(write).map(|said| Line::Text(said.to_owned())));
    lines
}

impl Workbench {
    /// The field for `key`, made when it is first wanted; what was typed in it stays.
    pub(super) fn line_field(
        &mut self,
        key: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        self.review
            .lines
            .entry(key)
            .or_insert_with(|| cx.new(|cx| InputState::new(window, cx)))
            .clone()
    }

    pub(super) fn text_field(
        &mut self,
        key: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        self.review
            .texts
            .entry(key)
            .or_insert_with(|| {
                cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(2, 8)
                        .placeholder(tr("Write in Markdown"))
                })
            })
            .clone()
    }

    pub(super) fn written(&self, key: &Field, cx: &App) -> String {
        let line = self.review.lines.get(key).map(|i| i.read(cx).value());
        let text = self.review.texts.get(key).map(|i| i.read(cx).value());
        without_holders(&line.or(text).unwrap_or_default())
    }

    /// Say something about writing, where the list and the items are.
    pub(super) fn tell(&mut self, said: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.review.said = Some(said.into());
        cx.notify();
    }

    /// Send `write`, or first show what it would send where Orca asks, or where it takes something away.
    pub(super) fn ask_write(
        &mut self,
        write: Write,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.waits_for_images(cx) {
            return;
        }
        if self.review.sending {
            self.tell(tr("Wait for what is being sent"), cx);
            return;
        }
        self.review.said = None;
        if !asks(&write) {
            self.send_write(write, directory, window, cx);
            return;
        }
        let (title, confirm, destructive) = headline(&write);
        let lines = explanation(&write);
        let said = counted(&write);
        let send = Choice::new("send", confirm, destructive, move |this, window, cx| {
            this.send_write(write.clone(), directory.clone(), window, cx);
        })
        .saying(said);
        let ticket = self.next_id();
        let mut confirmation = Confirmation::new(title, lines, vec![send], ticket, cx);
        if let Some(focus) = window.focused(cx) {
            confirmation = confirmation.back_to(focus);
        }
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Resolve the conversations an agent was given, one after the other; the dialog that sent them said so.
    pub(super) fn resolve_sent(
        &self,
        writes: Vec<Write>,
        directory: PathBuf,
        window: &Window,
        cx: &Context<Self>,
    ) {
        if writes.is_empty() {
            return;
        }
        let gh = self.gh_at(directory.clone());
        let glab = self.glab_at(directory);
        let vars = self.forge_vars.clone();
        let sending = cx.background_spawn(async move {
            // A conversation of a merge request is resolved through GitLab.
            let gitlab =
                hosted::place(&glab, &vars).filter(|place| place.provider == Provider::GitLab);
            let refused = writes.iter().filter_map(|write| match (&gitlab, write) {
                (
                    Some(place),
                    Write::ResolveThread {
                        target,
                        thread,
                        resolve,
                    },
                ) => {
                    let at = Reference {
                        merge_request: true,
                        number: target.number,
                    };
                    let change = Change::Resolve(thread.clone(), *resolve);
                    hosted::item::send(place, at, &change).err()
                }
                _ => write.send(&gh).err(),
            });
            refused.collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let refused = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(error) = refused.first() {
                    this.tell(trf("Not done: {}", &[&clean(error)]), cx);
                }
                this.read_checks(window, cx);
            });
        })
        .detach();
    }

    fn send_write(
        &mut self,
        write: Write,
        directory: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.sending = true;
        let provider = match &write {
            Write::NewPull { provider, .. } => *provider,
            _ => Provider::GitHub,
        };
        self.tell(trf("Telling {}…", &[provider.name()]), cx);
        let gh = self.gh_at(directory.clone());
        let glab = self.glab_at(directory.clone());
        let vars = self.forge_vars.clone();
        let sent = write.clone();
        let pushed_from = directory;
        let sending = cx.background_spawn(async move {
            if let Write::NewPull {
                push: true, head, ..
            } = &sent
            {
                push_head(&pushed_from, head)?;
            }
            match &sent {
                Write::NewPull {
                    provider,
                    base,
                    head,
                    title,
                    body,
                    draft,
                    ..
                } if *provider != Provider::GitHub => {
                    let place = hosted::place(&glab, &vars).ok_or_else(|| {
                        tr("the address of origin names no repository").to_owned()
                    })?;
                    let new = NewReview {
                        base,
                        head,
                        title,
                        body,
                        draft: *draft,
                    };
                    hosted::create(&place, new)
                }
                _ => sent.send(&gh),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.review.sending = false;
                match done {
                    Ok(answer) => this.sent(&write, &answer, window, cx),
                    Err(error) => {
                        this.tell(trf("Not done: {}", &[&clean(&error)]), cx);
                        // It may have been made all the same, or be there already.
                        if provider != Provider::GitHub {
                            this.read_checks(window, cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Forget the texts that were sent, and ask GitHub how things are now.
    fn sent(&mut self, write: &Write, answer: &str, window: &mut Window, cx: &mut Context<Self>) {
        for key in fields_of(write) {
            let sent = self.written(&key, cx);
            // What was typed since then stays.
            let goes = match &key {
                Field::Comment(_)
                | Field::Reply(..)
                | Field::CommentEdit(..)
                | Field::Body(..)
                | Field::LineComment(_) => write.text() == Some(sent.as_str()),
                Field::Title(..)
                | Field::Base(..)
                | Field::PullTitle(_)
                | Field::EditBody(_)
                | Field::LinkPull
                | Field::Duplicate(_)
                | Field::TicketTitle(_)
                | Field::TicketLabels(_)
                | Field::TicketComment(_)
                | Field::TicketDescription(_)
                | Field::TicketEstimate(_)
                | Field::TicketSubIssue(_)
                | Field::NewTicketTitle(_)
                | Field::NewTicketBody(_)
                | Field::NewTicketExtra(_)
                | Field::NewProject(_)
                | Field::JiraTemplate
                | Field::JiraTemplateOther
                | Field::Gitlab(_) => true,
            };
            if !goes {
                continue;
            }
            if let Some(input) = self.review.lines.get(&key) {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
            if let Some(input) = self.review.texts.get(&key) {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        self.tell(tr("Done"), cx);
        if matches!(write, Write::NewPull { .. }) {
            let made = answer.lines().rev().map(str::trim);
            let address = made.filter(|line| line.starts_with("https://")).take(1);
            Self::count_pulls(address, cx);
            self.pulls_changed(cx);
        }
        self.open_made_pull(write, answer, cx);
        if self.checks_sent(write, window, cx) {
            return;
        }
        let shown = self.overlay == Some(Overlay::Tasks);
        if let Some(open) = &mut self.review.open {
            match write {
                Write::Edit { target, .. } if open.target == *target => open.editing = false,
                Write::LineComment { target, .. } if open.target == *target => open.line = None,
                _ => {}
            }
        }
        match write {
            Write::NewIssue { .. } | Write::NewPull { .. } => {
                let made = answer.lines().rev().find_map(Target::of);
                let Some(form) = self.review.form.take() else {
                    return;
                };
                if let Some(target) = made.filter(|_| shown) {
                    self.open_item(target, form.directory, window, cx);
                }
            }
            Write::Reply { target, .. } => {
                if let Some(open) = self.review.open.as_mut().filter(|o| o.target == *target) {
                    open.replying = None;
                }
                self.read_item(window, cx);
            }
            _ => self.read_item(window, cx),
        }
        if shown {
            self.list_tasks(window, cx);
        }
    }

    /// Show the pull request that was just made in the browser, when the settings ask for it.
    fn open_made_pull(&self, write: &Write, answer: &str, cx: &Context<Self>) {
        let Write::NewPull { provider, .. } = write else {
            return;
        };
        // The address of what was made is on the last line that is one; other forges are not on github.com.
        let is_address = |line: &&str| match provider {
            Provider::GitHub => Target::of(line).is_some(),
            _ => line.starts_with("https://"),
        };
        let directory = self.review.form.as_ref().map(|form| form.directory.clone());
        let wanted = self.review_defaults(directory.as_deref()).open_after_create;
        let mut lines = answer.lines().rev().map(str::trim);
        if let Some(address) = lines.find(is_address).filter(|_| wanted) {
            cx.open_url(address);
        }
    }

    /// Approve or merge a pull request of the list or the one that is shown, once that is agreed to.
    pub(super) fn act_on_pull(
        &mut self,
        target: &Target,
        how: Act,
        directory: PathBuf,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self
            .review
            .open
            .as_ref()
            .filter(|open| open.target == *target)
            .and_then(|open| open.detail.as_ref())
            .map(|detail| detail.head_commit.clone());
        let body = self.written(&Field::Comment(target.clone()), cx);
        // The text in the field goes with a review of the item that is shown.
        let body = if shown.is_some() { body } else { String::new() };
        // What was shown in the panel is what is merged from it.
        let seen = shown.or_else(|| self.panel_head(target));
        self.tell(tr("Asking…"), cx);
        let gh = self.gh_at(directory.clone());
        let asked = target.clone();
        let asking = cx.background_spawn(async move {
            match how {
                Act::Approve => Ok(Write::Review {
                    target: asked,
                    verdict: Verdict::Approve,
                    body: body.trim().to_owned(),
                }),
                Act::Merge(wanted) => {
                    let (method, head) = ask_merge(&gh, &asked, seen, wanted)?;
                    Ok(Write::Merge {
                        target: asked,
                        method,
                        auto: false,
                        head,
                    })
                }
                Act::AutoMerge => ask_auto_merge(&gh, asked, seen),
                Act::DisableAutoMerge => Ok(Write::AutoMerge {
                    target: asked,
                    how: Auto::Disable,
                }),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let made: Result<Write, String> = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Whoever has left the page, or is asked something else, is not asked now.
                let there = this.overlay == Some(Overlay::Tasks)
                    || (this.overlay.is_none() && this.side == Some(Side::Checks));
                if !there || this.confirmation.is_some() {
                    this.review.said = None;
                    return;
                }
                match made {
                    Ok(write) => this.ask_write(write, directory, window, cx),
                    Err(error) => this.tell(clean(&error), cx),
                }
            });
        })
        .detach();
    }

    /// Ask about the comment or the reply in the field of the item that is shown.
    pub(super) fn ask_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let (target, directory) = (open.target.clone(), open.directory.clone());
        let thread = open.replying.as_ref().map(|(thread, _)| *thread);
        let key = thread.map_or_else(
            || Field::Comment(target.clone()),
            |thread| Field::Reply(target.clone(), thread),
        );
        let body = self.written(&key, cx);
        if body.trim().is_empty() {
            self.tell(tr("Write a comment first"), cx);
            return;
        }
        let write = match thread {
            Some(thread) => Write::Reply {
                target,
                thread,
                body,
            },
            None => Write::Comment { target, body },
        };
        self.ask_write(write, directory, window, cx);
    }

    fn ask_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let (target, directory) = (open.target.clone(), open.directory.clone());
        let body = self.written(&Field::Comment(target.clone()), cx);
        if body.trim().is_empty() {
            self.tell(tr("Write what should change first"), cx);
            return;
        }
        let write = Write::Review {
            target,
            verdict: Verdict::RequestChanges,
            body,
        };
        self.ask_write(write, directory, window, cx);
    }

    /// Answer the thread of a comment on a line, or with nothing go back to commenting on the item.
    pub(super) fn reply_to(
        &mut self,
        thread: Option<&(u64, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.review.open else {
            return;
        };
        open.replying = thread.cloned();
        let target = open.target.clone();
        let key = match thread {
            Some((thread, _)) => Field::Reply(target, *thread),
            None => Field::Comment(target),
        };
        let field = self.text_field(key, window, cx);
        field.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// The field and the buttons under an item.
    pub(super) fn composer(&self, open: &Open, detail: &Detail, cx: &Context<Self>) -> Div {
        let target = &open.target;
        let key = match &open.replying {
            Some((thread, _)) => Field::Reply(target.clone(), *thread),
            None => Field::Comment(target.clone()),
        };
        let replying = open.replying.as_ref().map(|(_, to)| {
            div()
                .flex()
                .gap_2()
                .child(trf("Replying to {}", &[to]))
                .child(
                    div()
                        .id("item-reply-cancel")
                        .cursor_pointer()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Cancel"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reply_to(None, window, cx);
                        })),
                )
        });
        let comment = button("item-comment", tr("Send comment"), true, cx)
            .on_click(cx.listener(|this, _, window, cx| this.ask_comment(window, cx)));
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_2()
            .children(self.duplicate_picker(open, detail, cx))
            .children(replying)
            .children(
                (self.review.texts.get(&key))
                    .map(|input| Self::github_field(input, Some((&open.target).into()), cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .children(Self::state_buttons(open, detail, cx))
                    .child(comment),
            )
    }

    /// What can be done with an item in the state it is in.
    fn state_buttons(open: &Open, detail: &Detail, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let target = open.target.clone();
        let directory = open.directory.clone();
        let asks = |id: &'static str, label: &'static str, write: Write| {
            let directory = directory.clone();
            button(id, label, false, cx).on_click(cx.listener(move |this, _, window, cx| {
                this.ask_write(write.clone(), directory.clone(), window, cx);
            }))
        };
        let acts = |id: &'static str, label: &'static str, how: Act| {
            let (target, directory) = (target.clone(), directory.clone());
            button(id, label, false, cx).on_click(cx.listener(move |this, _, window, cx| {
                this.act_on_pull(&target, how, directory.clone(), window, cx);
            }))
        };
        let close = |reason| Write::Close {
            target: target.clone(),
            reason,
        };
        let reopen = Write::Reopen {
            target: target.clone(),
        };
        match detail.state.as_str() {
            // Merging, marking as ready and reopening are in the strip under the tabs.
            "OPEN" if target.pull => {
                let draft = Write::Ready {
                    target: target.clone(),
                    draft: true,
                };
                let mut buttons = vec![asks("item-close", tr("Close pull request"), close(None))];
                if !detail.draft {
                    buttons.push(asks("item-draft", tr("Convert to draft"), draft));
                }
                buttons.push(
                    button("item-changes", tr("Request changes"), false, cx)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_changes(window, cx))),
                );
                buttons.push(acts("item-approve", tr("Approve"), Act::Approve));
                buttons
            }
            "OPEN" if open.duplicate.is_some() => Vec::new(),
            "OPEN" => vec![
                asks(
                    "item-close-done",
                    tr("Close as completed"),
                    close(Some(Reason::Completed)),
                ),
                asks(
                    "item-close-not",
                    tr("Close as not planned"),
                    close(Some(Reason::NotPlanned)),
                ),
                button("item-close-duplicate", tr("Close as duplicate"), false, cx)
                    .debug_selector(|| "item-close-duplicate".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.pick_duplicate(window, cx))),
            ],
            "CLOSED" if !target.pull => vec![asks("item-reopen", tr("Reopen"), reopen)],
            _ => Vec::new(),
        }
    }

    /// Start to write a new issue, or a pull request of the branch of the workspace.
    pub(super) fn new_item(&mut self, pull: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        self.tell(tr("Asking…"), cx);
        let gh = self.gh_at(directory.clone());
        let glab = self.glab_at(directory.clone());
        let vars = self.forge_vars.clone();
        let gitlab = self.tasks.gitlab;
        let wanted = self.review_defaults(Some(&directory));
        // A new issue of a fork goes where its issues are read from.
        let choice = (!pull).then(|| self.issue_source(&directory));
        let asking = cx.background_spawn(async move {
            if !gitlab {
                let sources =
                    choice.and_then(|choice| Some((issue_source::of(&gh.directory)?, choice)));
                let of = sources
                    .as_ref()
                    .map(|(sources, choice)| sources.chosen(*choice));
                return prepare(&gh, pull, &wanted, of);
            }
            let place = hosted::place(&glab, &vars)
                .ok_or_else(|| tr("the address of origin names no repository").to_owned())?;
            if pull {
                prepare_at(&place, &wanted)
            } else {
                Ok(Prepared {
                    form: Form {
                        repository: place.repository(),
                        directory: place.directory,
                        pull: None,
                    },
                    base: String::new(),
                    title: String::new(),
                    body: String::new(),
                })
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.tasks.repository.as_ref() != Some(&directory) {
                    return;
                }
                match found {
                    Ok(prepared) => this.show_form(prepared, window, cx),
                    Err(error) => this.tell(clean(&error), cx),
                }
            });
        })
        .detach();
    }

    fn show_form(&mut self, prepared: Prepared, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.fill_form(prepared, window, cx);
        let title_input = self.line_field(form.title_field(), window, cx);
        self.review.said = None;
        self.review.form = Some(form);
        title_input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Make the fields of a new issue or pull request, have them written where that is asked for, and give back what
    /// they are of.
    pub(super) fn fill_form(
        &mut self,
        prepared: Prepared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Form {
        let form = self.fill_fields(prepared, window, cx);
        let repository = self.sidebar.repository_holding(&form.directory);
        if form.pull.is_some()
            && self.review_defaults(Some(&form.directory)).generate_on_open
            && self.ai.config.enabled_in(repository.as_deref())
        {
            self.draft_details(&form, window, cx);
        }
        form
    }

    /// Make the fields of a new issue or pull request, and give back what they are of.
    pub(super) fn fill_fields(
        &mut self,
        prepared: Prepared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Form {
        let Prepared {
            form,
            base,
            title,
            body,
        } = prepared;
        let title_input = self.line_field(form.title_field(), window, cx);
        let body_input = self.text_field(form.body_field(), window, cx);
        // Only an empty field is filled: what was typed before stays.
        if title_input.read(cx).value().is_empty() {
            title_input.update(cx, |input, cx| input.set_value(title, window, cx));
        }
        if body_input.read(cx).value().is_empty() {
            body_input.update(cx, |input, cx| input.set_value(body, window, cx));
        }
        if form.pull.is_some() {
            let input = self.line_field(form.base_field(), window, cx);
            if input.read(cx).value().is_empty() {
                input.update(cx, |input, cx| input.set_value(base, window, cx));
            }
        }
        form
    }

    pub(super) fn ask_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.review.form.clone() {
            self.ask_create_of(form, window, cx);
        }
    }

    /// Ask about making what `form` describes.
    pub(super) fn ask_create_of(
        &mut self,
        form: Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self.written(&form.title_field(), cx).trim().to_owned();
        let body = self.written(&form.body_field(), cx);
        if title.is_empty() {
            self.tell(tr("Write a title first"), cx);
            return;
        }
        if form.pull.is_none() && self.tasks.gitlab {
            let issue = Reference {
                merge_request: false,
                number: 0,
            };
            let change = Change::NewIssue { title, body };
            self.ask_gitlab_at(issue, change, &form.directory, None, window, cx);
            return;
        }
        let write = match &form.pull {
            None => Write::NewIssue {
                repository: form.repository.clone(),
                title,
                body,
            },
            Some(pull) => {
                let base = self.written(&form.base_field(), cx).trim().to_owned();
                if base.is_empty() || base == pull.head {
                    self.tell(tr("Choose a base other than the branch itself"), cx);
                    return;
                }
                let stack = self.stacked_on(&form, &base);
                Write::NewPull {
                    provider: pull.provider,
                    repository: form.repository.clone(),
                    base,
                    head: pull.head.clone(),
                    title,
                    body,
                    draft: pull.draft,
                    push: pull.unpushed != Some(0),
                    stack,
                }
            }
        };
        self.ask_write(write, form.directory, window, cx);
    }

    fn close_new_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.form = None;
        self.review.said = None;
        self.focus_active(window, cx);
    }

    pub(super) fn form_view(&self, form: &Form, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let heading = if form.pull.is_some() {
            tr("New pull request")
        } else {
            tr("New issue")
        };
        let pull =
            form.pull.as_ref().map(|pull| {
                let unpushed = match pull.unpushed {
                    None => Some(tr("The branch is pushed first. It is not forced.").to_owned()),
                    Some(0) => None,
                    Some(count) => Some(trf("Commits not yet pushed: {}", &[&count.to_string()])),
                };
                let draft = if pull.draft {
                    tr("Draft: on")
                } else {
                    tr("Draft: off")
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(trf("From {} into:", &[&pull.head]))
                    .children(self.review.lines.get(&form.base_field()).map(Input::new))
                    .children(unpushed.map(|said| div().text_color(cx.theme().danger).child(said)))
                    .child(div().flex().child(
                        button("form-draft", draft, pull.draft, cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                let form = this.review.form.as_mut();
                                if let Some(pull) = form.and_then(|form| form.pull.as_mut()) {
                                    pull.draft = !pull.draft;
                                    cx.notify();
                                }
                            },
                        )),
                    ))
            });
        div()
            .id("new-item")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(button("form-back", tr("Back"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_new_item(window, cx)),
                    ))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
                    .child(div().text_color(muted).child(form.repository.clone())),
            )
            .children(self.review.said.clone())
            .children(pull)
            .child(tr("Title"))
            .children(self.review.lines.get(&form.title_field()).map(Input::new))
            .child(tr("Description"))
            .children(self.review.texts.get(&form.body_field()).map(|input| {
                let github =
                    (form.pull.as_ref()).is_none_or(|pull| pull.provider == Provider::GitHub);
                if github {
                    Self::github_field(input, Repository::named(&form.repository), cx)
                } else {
                    div().child(Textarea::new(input))
                }
            }))
            .child(
                div().flex().justify_end().child(
                    button("form-create", create_label(form), true, cx)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_create(window, cx))),
                ),
            )
            .into_any_element()
    }
}
