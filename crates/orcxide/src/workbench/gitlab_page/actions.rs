//! What is done from the page: each is shown with what would run, and sent when that is agreed to.

use gpui_kit::*;

use super::super::confirm::{Choice, Confirmation, Line};
use super::super::dialog::button;
use super::{Page, place_of};
use crate::github::hosted::item::{self, Change, Detail, Reference};
use crate::github::item::clean;
use crate::i18n::{tr, trf};
use crate::workbench::side::Side;
use crate::workbench::{Overlay, Workbench};

/// The question, the words of its button, and whether it takes something away.
fn question(at: Reference, change: &Change) -> (&'static str, &'static str, bool) {
    let merge = at.merge_request;
    match change {
        Change::Comment(_) | Change::Reply(..) | Change::LineComment { .. } => {
            (tr("Send this comment?"), "Send", false)
        }
        Change::Resolve(_, true) => (tr("Resolve this conversation?"), "Resolve", false),
        Change::Resolve(_, false) => (tr("Reopen this conversation?"), "Unresolve", false),
        Change::Close if merge => (tr("Close this merge request?"), "Close it", true),
        Change::Close => (tr("Close this issue?"), "Close it", true),
        Change::Reopen if merge => (tr("Reopen this merge request?"), "Reopen", false),
        Change::Reopen => (tr("Reopen this issue?"), "Reopen", false),
        Change::Ready => (tr("Mark as ready for review?"), "Ready for review", false),
        Change::Approve => (tr("Approve this merge request?"), "Approve", false),
        Change::Revoke => (tr("Take your approval back?"), "Revoke approval", false),
        Change::Merge(_) => (tr("Merge this merge request?"), "Merge", true),
        Change::Squash(_) => (
            tr("Squash and merge this merge request?"),
            "Squash and merge",
            true,
        ),
        Change::Rebase => (
            tr("Rebase and merge this merge request?"),
            "Rebase and merge",
            true,
        ),
        Change::Members { removed, .. } => (tr("Save these changes?"), "Save", !removed.is_empty()),
        Change::Award(_) => (tr("Add this reaction?"), "Add", false),
        Change::Unaward(..) => (tr("Remove your reaction?"), "Remove", true),
        Change::Edit { .. } => (tr("Save these changes?"), "Save", false),
        Change::Retry(_) => (tr("Run this job again?"), "Retry", false),
        Change::NewIssue { .. } => (tr("Create this issue?"), "Create", false),
    }
}

/// Whether `change` is asked about before it is sent, as for GitHub: merging, closing and opening a merge request
/// again, and what replaces or removes something.
const fn asks(at: Reference, change: &Change) -> bool {
    match change {
        Change::Merge(_) | Change::Squash(_) | Change::Rebase | Change::Edit { .. } => true,
        Change::Close | Change::Reopen => at.merge_request,
        Change::Members { removed, .. } => !removed.is_empty(),
        _ => false,
    }
}

/// The text of the user that goes with it.
fn text_of(change: &Change) -> Vec<String> {
    match change {
        Change::Comment(body) | Change::Reply(_, body) => vec![body.clone()],
        Change::Members {
            reviewers,
            added,
            removed,
            ..
        } => {
            let (add, remove) = if *reviewers {
                (tr("Reviewers added: {}"), tr("Reviewers removed: {}"))
            } else {
                (tr("Assignees added: {}"), tr("Assignees removed: {}"))
            };
            [(add, added), (remove, removed)]
                .into_iter()
                .filter(|(_, names)| !names.is_empty())
                .map(|(said, names)| said.replacen("{}", &names.join(", "), 1))
                .collect()
        }
        Change::Award(name) | Change::Unaward(_, name) => {
            let found = item::AWARDS.iter().find(|(known, _)| known == name);
            found
                .map(|(_, emoji)| (*emoji).to_owned())
                .into_iter()
                .collect()
        }
        Change::LineComment { body, at, .. } => {
            let number = at.new.or(at.old).unwrap_or_default();
            vec![format!("{}:{number}", at.path), body.clone()]
        }
        Change::NewIssue { title, body } => vec![trf("Title: {}", &[title]), body.clone()],
        Change::Edit {
            title,
            body,
            add,
            remove,
        } => {
            let mut said = Vec::new();
            said.extend(title.as_ref().map(|title| trf("Title: {}", &[title])));
            said.extend(body.clone());
            if !add.is_empty() {
                said.push(trf("Labels added: {}", &[&add.join(", ")]));
            }
            if !remove.is_empty() {
                said.push(trf("Labels removed: {}", &[&remove.join(", ")]));
            }
            said
        }
        _ => Vec::new(),
    }
}

/// The texts that a change of title or description takes the place of.
fn replaced(detail: &Detail, change: &Change) -> Vec<Line> {
    let Change::Edit { title, body, .. } = change else {
        return Vec::new();
    };
    let old: Vec<&String> = [(title, &detail.title), (body, &detail.body)]
        .into_iter()
        .filter(|(new, old)| new.is_some() && !old.is_empty())
        .map(|(_, old)| old)
        .collect();
    if old.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![Line::Warning(
        tr("What it says now is replaced:").to_owned(),
    )];
    lines.extend(old.into_iter().map(|old| Line::Item(old.clone())));
    lines
}

/// The labels of a line in which commas part them.
fn labels_of(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What of the form differs from what was read; nothing when nothing does.
pub(super) fn edit_of(detail: &Detail, title: &str, body: &str, labels: &str) -> Option<Change> {
    let title = title.trim();
    let labels = labels_of(labels);
    let not_in = |all: &[String], in_: &[String]| -> Vec<String> {
        all.iter()
            .filter(|label| !in_.contains(label))
            .cloned()
            .collect()
    };
    let title = (title != detail.title).then(|| title.to_owned());
    let body = (body != detail.body).then(|| body.to_owned());
    let add = not_in(&labels, &detail.labels);
    let remove = not_in(&detail.labels, &labels);
    let changed = title.is_some() || body.is_some() || !add.is_empty() || !remove.is_empty();
    changed.then_some(Change::Edit {
        title,
        body,
        add,
        remove,
    })
}

impl Workbench {
    /// The buttons that act on what is shown.
    pub(super) fn gitlab_actions(page: &Page, detail: &Detail, cx: &Context<Self>) -> Div {
        let open = detail.state == "opened";
        let merge_request = page.reference.merge_request;
        let mut acts: Vec<(&'static str, &'static str, Change)> = Vec::new();
        if merge_request && open {
            if detail.draft {
                acts.push(("gitlab-ready", tr("Ready for review"), Change::Ready));
            }
            acts.push(("gitlab-approve", tr("Approve"), Change::Approve));
            acts.push(("gitlab-revoke", tr("Revoke approval"), Change::Revoke));
            // Drafts can be closed like any other; only merging waits for them to be ready.
            if !detail.draft {
                let head = detail.head.clone();
                acts.push(("gitlab-merge", tr("Merge"), Change::Merge(head.clone())));
                acts.push((
                    "gitlab-squash",
                    tr("Squash and merge"),
                    Change::Squash(head),
                ));
            }
        }
        if open {
            acts.push(("gitlab-close", tr("Close"), Change::Close));
        } else if detail.state == "closed" {
            acts.push(("gitlab-reopen", tr("Reopen"), Change::Reopen));
        }
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .children(acts.into_iter().map(|(id, label, change)| {
                button(id, label, false, cx)
                    .debug_selector(move || id.to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_gitlab(change.clone(), window, cx);
                    }))
            }))
    }

    /// Show what `change` would run for what is shown, and run it when that is agreed to.
    pub(super) fn ask_gitlab(
        &mut self,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.review.gitlab else {
            return;
        };
        let at = page.reference;
        let (directory, project) = (page.directory.clone(), page.project.clone());
        self.ask_gitlab_at(at, change, &directory, project.as_deref(), window, cx);
    }

    /// The same of an item that need not be shown, as a new issue.
    pub(in crate::workbench) fn ask_gitlab_at(
        &mut self,
        at: Reference,
        change: Change,
        directory: &std::path::Path,
        project: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review.sending {
            self.tell(tr("Wait for what is being sent"), cx);
            return;
        }
        self.review.said = None;
        let glab = self.glab_at(directory.to_path_buf());
        let place = match place_of(&glab, &self.forge_vars, project) {
            Ok(place) => place,
            Err(problem) => return self.tell(problem, cx),
        };
        if !asks(at, &change) {
            self.send_gitlab(at, change, place, window, cx);
            return;
        }
        let (title, confirm, destructive) = question(at, &change);
        let of = match change {
            Change::NewIssue { .. } => place.repository(),
            _ => format!("{} {}{}", place.repository(), at.mark(), at.number),
        };
        let mut lines = vec![Line::Text(of)];
        for text in text_of(&change).into_iter().filter(|text| !text.is_empty()) {
            lines.push(Line::Item(text));
        }
        let shown = self.review.gitlab.as_ref().filter(|p| p.reference == at);
        if let Some(detail) = shown.and_then(|page| page.detail.as_ref()) {
            lines.extend(replaced(detail, &change));
        }
        let (words, _) = item::command(&place, at, &change);
        lines.push(Line::Text(format!("glab {}", words.join(" "))));
        let send = Choice::new("send", confirm, destructive, move |this, window, cx| {
            this.send_gitlab(at, change.clone(), place.clone(), window, cx);
        });
        let ticket = self.next_id();
        let mut confirmation = Confirmation::new(title.to_owned(), lines, vec![send], ticket, cx);
        if let Some(focus) = window.focused(cx) {
            confirmation = confirmation.back_to(focus);
        }
        self.ask_confirmation(confirmation, window, cx);
    }

    fn send_gitlab(
        &mut self,
        at: Reference,
        change: Change,
        place: crate::github::hosted::Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.sending = true;
        self.tell(trf("Telling {}…", &["GitLab"]), cx);
        let sent = change.clone();
        let sending = cx.background_spawn(async move { item::send(&place, at, &sent) });
        cx.spawn_in(window, async move |this, cx| {
            let done = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.review.sending = false;
                match done {
                    Ok(_) => this.gitlab_sent(at, &change, window, cx),
                    Err(error) => {
                        this.tell(trf("Not done: {}", &[&clean(&error)]), cx);
                        // What GitLab holds now is read, whatever it said.
                        this.read_gitlab(window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Forget the texts that were sent, and ask GitLab how things are now.
    fn gitlab_sent(
        &mut self,
        at: Reference,
        change: &Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tell(tr("Done"), cx);
        if matches!(change, Change::NewIssue { .. })
            && let Some(form) = self.review.form.take()
        {
            for key in [form.title_field(), form.body_field()] {
                if let Some(input) = self.review.lines.get(&key) {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                if let Some(input) = self.review.texts.get(&key) {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
            }
        }
        let key = self.review.gitlab.as_ref().filter(|p| p.reference == at);
        let key = match change {
            Change::LineComment { .. } => key.map(|page| page.key("line")),
            Change::Comment(_) => key.map(|page| page.key("comment")),
            Change::Reply(discussion, _) => key.map(|page| page.key(discussion)),
            _ => None,
        };
        if let Some(input) = key.and_then(|key| self.review.texts.get(&key)) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if let Some(page) = self.review.gitlab.as_mut().filter(|p| p.reference == at) {
            match change {
                Change::Reply(..) => page.replying = None,
                Change::Edit { .. } => page.editing = false,
                Change::LineComment { .. } => page.line = None,
                // The log of the job that runs again is of the run before.
                Change::Retry(_) => page.log = None,
                _ => {}
            }
        }
        self.read_gitlab(window, cx);
        if self.overlay == Some(Overlay::Tasks) {
            self.list_tasks(window, cx);
        }
        // It may be the one of the Checks panel.
        if self.overlay.is_none() && self.side == Some(Side::Checks) {
            self.read_checks(window, cx);
        }
        if matches!(
            change,
            Change::Merge(_) | Change::Squash(_) | Change::Rebase | Change::Close | Change::Reopen
        ) {
            self.pulls_changed(cx);
        }
    }

    /// Ask about the comment in the field, or the answer in `discussion`.
    pub(super) fn ask_reply(
        &mut self,
        discussion: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.review.gitlab else {
            return;
        };
        let key = page.key(discussion.as_deref().unwrap_or("comment"));
        let body = self.written(&key, cx);
        if body.trim().is_empty() {
            self.tell(tr("Write a comment first"), cx);
            return;
        }
        let change = match discussion {
            Some(discussion) => Change::Reply(discussion, body),
            None => Change::Comment(body),
        };
        self.ask_gitlab(change, window, cx);
    }

    /// Show the field that answers a discussion.
    pub(super) fn reply_gitlab(
        &mut self,
        discussion: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.review.gitlab else {
            return;
        };
        let key = page.key(&discussion);
        let field = self.text_field(key, window, cx);
        field.update(cx, |input, cx| input.focus(window, cx));
        if let Some(page) = &mut self.review.gitlab {
            page.replying = Some(discussion);
        }
        cx.notify();
    }

    pub(super) fn ask_resolve_gitlab(
        &mut self,
        discussion: String,
        resolve: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_gitlab(Change::Resolve(discussion, resolve), window, cx);
    }

    pub(super) fn ask_retry(&mut self, job: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_gitlab(Change::Retry(job), window, cx);
    }

    /// Put what was read into the fields, and show them.
    pub(super) fn edit_gitlab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.review.gitlab else {
            return;
        };
        let Some(detail) = &page.detail else {
            return;
        };
        let (title, labels) = (detail.title.clone(), detail.labels.join(", "));
        let body = detail.body.clone();
        let (title_key, body_key, labels_key) =
            (page.key("title"), page.key("body"), page.key("labels"));
        self.line_field(title_key, window, cx)
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.line_field(labels_key, window, cx)
            .update(cx, |input, cx| input.set_value(labels, window, cx));
        self.text_field(body_key, window, cx)
            .update(cx, |input, cx| input.set_value(body, window, cx));
        if let Some(page) = &mut self.review.gitlab {
            page.editing = true;
        }
        cx.notify();
    }

    pub(super) fn save_gitlab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.review.gitlab else {
            return;
        };
        let Some(detail) = &page.detail else {
            return;
        };
        let title = self.written(&page.key("title"), cx);
        if title.trim().is_empty() {
            self.tell(tr("Write a title first"), cx);
            return;
        }
        let body = self.written(&page.key("body"), cx);
        let labels = self.written(&page.key("labels"), cx);
        if let Some(change) = edit_of(detail, &title, &body, &labels) {
            self.ask_gitlab(change, window, cx);
            return;
        }
        if let Some(page) = &mut self.review.gitlab {
            page.editing = false;
        }
        cx.notify();
    }
}
