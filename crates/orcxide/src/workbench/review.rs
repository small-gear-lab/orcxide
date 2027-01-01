//! One issue or pull request in place of the list: its text, the conversation, the checks and the changed files.
//!
//! The layout follows Orca (<https://github.com/stablyai/orca>, commit 5958ef38fc61):
//! src/renderer/src/components/github-item-dialog/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::item_edit::OnLine;
use super::jira_copy::PromptForm;
use super::linear_project::ProjectForm;
use super::new_ticket::NewTicket;
use super::page::nothing;
use super::ticket::Shown;
use super::web_picture::{Signed, by, document, github_avatar};
use super::write::{Field, Form};
use crate::github::Gh;
use crate::github::item::{Detail, Entry, EntryKind, Target, hidden_label, read};
use crate::github::query::Filter;
use crate::github::trackers::Preset;
use crate::github::viewed;
use crate::i18n::{tr, trf};

pub(in crate::workbench) mod activity;
mod duplicate;
mod files;
mod strip;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Conversation,
    Checks,
    Files,
}

/// The item that is shown.
pub(super) struct Open {
    pub(super) target: Target,
    /// Where `gh` is run for it.
    pub(super) directory: PathBuf,
    pub(super) detail: Option<Detail>,
    pub(super) problem: Option<SharedString>,
    pub(super) tab: Tab,
    /// The changes of a pull request.
    pub(super) changes: files::Changes,
    /// The thread of a comment on a line that the field answers, and where it is.
    pub(super) replying: Option<(u64, String)>,
    /// The title and the description are being changed.
    pub(super) editing: bool,
    /// The line of the change that is being commented on.
    pub(super) line: Option<OnLine>,
    /// The issue to close this one as a duplicate of is being chosen.
    pub(super) duplicate: Option<duplicate::Picker>,
    /// Tells the last question about it from those before.
    ticket: u64,
}

#[derive(Default)]
pub(super) struct Review {
    /// The repositories whose pull requests and issues are listed; none is that of the workspace.
    pub(super) repositories: Vec<PathBuf>,
    /// Which issues of the trackers are listed.
    pub(super) preset: Preset,
    /// How the list of the issues of Jira is narrowed.
    pub(super) jira: super::tasks::jira::Jira,
    /// Which issues, projects or views of Linear are listed.
    pub(super) linear: super::tasks::linear::Linear,
    /// The file that keeps the chosen repositories and the default view.
    pub(super) view_file: Option<PathBuf>,
    pub(super) open: Option<Open>,
    /// The merge request or issue of GitLab that is shown.
    pub(super) gitlab: Option<super::gitlab_page::Page>,
    pub(super) form: Option<Form>,
    /// The issue of Linear or Jira that is shown.
    pub(super) ticket: Option<Shown>,
    /// The new issue of Linear or Jira that is being written.
    pub(super) new_ticket: Option<NewTicket>,
    pub(super) linear_form: Option<ProjectForm>,
    pub(super) prompt_form: Option<PromptForm>,
    /// The template of one's own for a prompt of Jira, as it is kept.
    pub(super) jira_template: Option<String>,
    /// What says where the trackers are, in place of the environment: tests set it.
    pub(super) variables: Vec<(String, String)>,
    /// The fields that are written in, by what for. They keep their text until it is sent.
    pub(super) lines: HashMap<Field, Entity<InputState>>,
    pub(super) texts: HashMap<Field, Entity<TextareaState>>,
    /// What a field of the page of an issue of a tracker was filled with, to tell what was typed there.
    pub(super) filled: HashMap<Field, String>,
    /// The list that is searched as it is typed.
    pub(super) finder: Option<super::finder::Finder>,
    /// What was last said about writing to GitHub.
    pub(super) said: Option<SharedString>,
    pub(super) sending: bool,
    /// The files whose mark is on its way to GitHub.
    marking: HashSet<(Target, String)>,
    /// The hidden comments that were opened.
    pub(super) revealed: HashSet<String>,
    /// How many images are on their way to GitHub.
    pub(super) uploading: usize,
    /// The `@` names that are offered in the fields.
    pub(super) mentions: super::mentions::State,
    /// What the list shows; kept while the window lives.
    pub(super) filter: Filter,
    /// The field that the list is searched with, made when the list is first shown.
    pub(super) search: Option<(Entity<InputState>, Subscription)>,
}

/// A comment that was hidden on GitHub: a line that says by whom it is and why it is hidden, which opens to it, as
/// Orca's fold. Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
/// src/renderer/src/components/github/HiddenCommentFold.tsx.
/// Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.
pub(super) fn hidden_fold<E: IntoElement>(
    key: &str,
    reason: &str,
    author: &str,
    open: bool,
    content: impl FnOnce() -> E,
    workbench: WeakEntity<Workbench>,
    cx: &App,
) -> Div {
    let (key, id) = (key.to_owned(), SharedString::from(format!("hidden-{key}")));
    let selector = id.to_string();
    let chevron = if open {
        IconName::ChevronUp
    } else {
        IconName::ChevronDown
    };
    let head = div()
        .id(id)
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_2()
        .py_1()
        .cursor_pointer()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(hidden_label(reason, author)),
        )
        .child(Icon::new(chevron).size_4().flex_none())
        .on_click(move |_, _, cx| {
            let _ = workbench.update(cx, |this, cx| {
                if !this.review.revealed.remove(&key) {
                    this.review.revealed.insert(key.clone());
                }
                cx.notify();
            });
        });
    div()
        .flex_none()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .child(head)
        .children(open.then(content))
}

/// What GitHub calls a state, in the words of the window.
fn state_name(state: &str, draft: bool) -> &'static str {
    match state {
        "OPEN" if draft => tr("draft"),
        "OPEN" => tr("open"),
        "CLOSED" => tr("closed"),
        "MERGED" => tr("merged"),
        _ => "",
    }
}

fn review_name(state: &str) -> &'static str {
    match state {
        "APPROVED" => tr("approved"),
        "CHANGES_REQUESTED" => tr("requested changes"),
        "DISMISSED" => tr("review dismissed"),
        _ => tr("reviewed"),
    }
}

/// The day of a time as GitHub writes it.
pub(super) fn day(when: &str) -> &str {
    when.split('T').next().unwrap_or_default()
}

impl Workbench {
    pub(super) fn gh_at(&self, directory: PathBuf) -> Gh {
        Gh::new(&self.gh_program, directory)
    }

    pub(super) fn glab_at(&self, directory: PathBuf) -> Gh {
        Gh::glab(&self.glab_program, directory)
    }

    /// Show the item at `target` in place of the list.
    pub(super) fn open_item(
        &mut self,
        target: Target,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text_field(Field::Comment(target.clone()), window, cx);
        self.review.said = None;
        self.review.form = None;
        self.review.open = Some(Open {
            target,
            directory,
            detail: None,
            problem: None,
            tab: Tab::default(),
            changes: files::Changes::new(window, cx),
            replying: None,
            editing: false,
            line: None,
            duplicate: None,
            ticket: 0,
        });
        self.read_item(window, cx);
    }

    /// Ask GitHub about the item that is shown, again when it was asked before.
    pub(super) fn read_item(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let Some(open) = &mut self.review.open else {
            return;
        };
        open.ticket = ticket;
        open.problem = Some(tr("Asking…").into());
        let (target, directory) = (open.target.clone(), open.directory.clone());
        let gh = self.gh_at(directory);
        cx.notify();
        let asking = cx.background_spawn(async move { read(&gh, &target) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Another item may be shown by now.
                let Some(open) = this.review.open.as_mut().filter(|o| o.ticket == ticket) else {
                    return;
                };
                match found {
                    Ok(detail) => {
                        open.detail = Some(detail);
                        open.problem = None;
                        this.refresh_changes(cx);
                    }
                    Err(error) => open.problem = Some(error.into()),
                }
                this.read_sides(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn close_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.open = None;
        self.review.said = None;
        self.focus_active(window, cx);
    }

    pub(super) fn item_view(&self, open: &Open, cx: &Context<Self>) -> AnyElement {
        let kind = if open.target.pull { "PR" } else { "Issue" };
        let muted = cx.theme().muted_foreground;
        let heading = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                button("item-back", tr("Back"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.close_item(window, cx))),
            )
            .child(div().text_color(muted).child(format!(
                "{kind} #{} · {}",
                open.target.number,
                open.target.repository()
            )))
            .child(div().flex_1())
            .child(
                button("item-reload", tr("Reload"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.read_item(window, cx))),
            )
            .children(open.detail.as_ref().map(|detail| {
                let url = detail.url.clone();
                button("item-browser", tr("Open in browser"), false, cx)
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }));
        let page = div()
            .id("item")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(heading)
            .children(
                open.problem
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            )
            .children(
                self.review
                    .said
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            );
        let Some(detail) = &open.detail else {
            return page.into_any_element();
        };
        if open.editing {
            return page.child(self.item_editor(open, cx)).into_any_element();
        }
        let content = match open.tab {
            Tab::Conversation => self.conversation(detail, cx),
            Tab::Checks => Self::checks(detail, cx),
            Tab::Files => self.changed_files(open, detail, cx),
        };
        page.child(Self::about(detail, cx))
            .child(Self::item_changes(open, detail, cx))
            .children(open.target.pull.then(|| Self::tabs_of(open, detail, cx)))
            .children(open.target.pull.then(|| strip::strip(open, detail, cx)))
            .children(
                detail
                    .problems
                    .iter()
                    .map(|problem| div().text_color(cx.theme().danger).child(problem.clone())),
            )
            .child(content)
            .children(
                self.line_composer(open, cx)
                    .filter(|_| open.tab == Tab::Files),
            )
            .child(self.composer(open, detail, cx))
            .into_any_element()
    }

    /// The title, and in one row what state it is in and whose it is.
    fn about(detail: &Detail, cx: &Context<Self>) -> Div {
        let mut said = vec![
            state_name(&detail.state, detail.draft).to_owned(),
            detail.author.clone(),
        ];
        if !detail.base.is_empty() {
            said.push(format!("{} ← {}", detail.base, detail.head));
        }
        match detail.decision.as_str() {
            "APPROVED" => said.push(tr("approved").to_owned()),
            "CHANGES_REQUESTED" => said.push(tr("requested changes").to_owned()),
            "REVIEW_REQUIRED" => said.push(tr("review required").to_owned()),
            _ => {}
        }
        if !detail.labels.is_empty() {
            said.push(trf("Labels: {}", &[&detail.labels.join(", ")]));
        }
        if !detail.assignees.is_empty() {
            said.push(trf("Assignees: {}", &[&detail.assignees.join(", ")]));
        }
        if !detail.reviewers.is_empty() {
            said.push(trf(
                "Review requested from {}",
                &[&detail.reviewers.join(", ")],
            ));
        }
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(detail.title.clone()),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(by(
                &github_avatar(&detail.url, &detail.author),
                &detail.author,
                said.join(" · "),
                cx,
            )))
    }

    fn tabs_of(open: &Open, detail: &Detail, cx: &Context<Self>) -> Div {
        let tabs = [
            (
                "item-conversation",
                Tab::Conversation,
                tr("Conversation").to_owned(),
            ),
            (
                "item-checks",
                Tab::Checks,
                format!("{} {}", tr("Checks"), detail.checks.len()),
            ),
            (
                "item-files",
                Tab::Files,
                format!("{} {}", tr("Files"), detail.files.len()),
            ),
        ];
        let chosen = open.tab;
        div()
            .flex()
            .flex_none()
            .gap_2()
            .children(tabs.map(|(id, tab, label)| {
                button(id, label, tab == chosen, cx).on_click(
                    cx.listener(move |this, _, window, cx| this.show_item_tab(tab, window, cx)),
                )
            }))
    }

    /// The body of a tab, which scrolls.
    fn scrolled(id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
    }

    fn conversation(&self, detail: &Detail, cx: &Context<Self>) -> AnyElement {
        let body = if detail.body.trim().is_empty() {
            div()
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(tr("No description"))
        } else {
            div()
                .flex_none()
                .child(document("item-body", &detail.body, &Signed::default()))
        };
        let entry = |(index, entry): (usize, &Entry)| {
            let whole = || {
                Self::entry(index, entry, &detail.url, cx).children(self.reactions(
                    index + 1,
                    &entry.subject,
                    detail,
                    cx,
                ))
            };
            let Some(reason) = &entry.hidden else {
                return whole();
            };
            self.folded(&entry.subject, reason, &entry.author, whole, cx)
        };
        // Of a pull request only what was said; of an issue also what happened, each at its time.
        let pull = self
            .review
            .open
            .as_ref()
            .is_some_and(|open| open.target.pull);
        let count = detail.entries.len() + detail.events.len();
        let heading = (!pull).then(|| {
            let mut text = tr("Activity").to_owned();
            if count > 0 {
                text = format!("{text} · {count}");
            }
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(text)
        });
        let nothing = (!pull && count == 0).then(|| {
            div()
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(tr("No activity yet."))
        });
        let mut said = detail.entries.iter().enumerate().peekable();
        let mut shown = Vec::with_capacity(count);
        for (index, event) in detail.events.iter().enumerate() {
            while let Some(before) = said.next_if(|(_, one)| one.when <= event.when) {
                shown.push(entry(before));
            }
            shown.push(activity::row(index, event, cx));
        }
        shown.extend(said.map(entry));
        Self::scrolled("item-said")
            .child(body)
            .children(
                self.reactions(0, &detail.subject, detail, cx)
                    .map(Styled::flex_none),
            )
            .children(heading)
            .children(nothing)
            .children(shown)
            .into_any_element()
    }

    /// [`hidden_fold`] with what the window remembers of it.
    pub(super) fn folded<E: IntoElement>(
        &self,
        key: &str,
        reason: &str,
        author: &str,
        content: impl FnOnce() -> E,
        cx: &Context<Self>,
    ) -> Div {
        let open = self.review.revealed.contains(key);
        hidden_fold(key, reason, author, open, content, cx.weak_entity(), cx)
    }

    fn entry(index: usize, entry: &Entry, page: &str, cx: &Context<Self>) -> Div {
        let reply = match &entry.kind {
            EntryKind::Line { path, line, thread } => {
                let to = (*thread, format!("{} · {path}:{line}", entry.author));
                Some(
                    div()
                        .id(("item-reply", index))
                        .cursor_pointer()
                        .child(tr("Reply"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reply_to(Some(&to), window, cx);
                        })),
                )
            }
            _ => None,
        };
        let mut heading = vec![entry.author.clone(), day(&entry.when).to_owned()];
        match &entry.kind {
            EntryKind::Comment => {}
            EntryKind::Review(state) => heading.push(review_name(state).to_owned()),
            EntryKind::Line { path, line, .. } => heading.push(format!("{path}:{line}")),
        }
        div()
            .debug_selector(move || format!("item-entry-box-{index}"))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_color(cx.theme().muted_foreground)
                    .child(by(
                        &github_avatar(page, &entry.author),
                        &entry.author,
                        heading.join(" · "),
                        cx,
                    ))
                    .children(reply),
            )
            .when(!entry.body.trim().is_empty(), |said| {
                said.child(document(
                    ("item-entry", index),
                    &entry.body,
                    &Signed::default(),
                ))
            })
    }

    fn checks(detail: &Detail, cx: &Context<Self>) -> AnyElement {
        if detail.checks.is_empty() {
            return nothing(tr("No checks"), cx).into_any_element();
        }
        let rows = detail.checks.iter().enumerate().map(|(index, check)| {
            let url = check.url.clone();
            div()
                .flex()
                .flex_none()
                .gap_3()
                .child(div().w_20().child(check.state.name()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(check.name.clone()),
                )
                .children(url.starts_with("https://").then(|| {
                    div()
                        .id(("check-open", index))
                        .cursor_pointer()
                        .child(tr("Open"))
                        .on_click(move |_, _, cx| cx.open_url(&url))
                }))
        });
        Self::scrolled("item-check-list")
            .children(rows)
            .into_any_element()
    }

    /// Show the mark at once and send it, as Orca does, taking it back when GitHub refuses.
    pub(super) fn mark_viewed(
        &mut self,
        shown: &str,
        viewed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.review.open else {
            return;
        };
        let Some(detail) = &mut open.detail else {
            return;
        };
        let subject = detail.subject.clone();
        let Some(mark) = detail.marks.get_mut(shown) else {
            return;
        };
        let key = (open.target.clone(), mark.path.clone());
        if !self.review.marking.insert(key.clone()) {
            return;
        }
        mark.viewed = viewed;
        let directory = open.directory.clone();
        let gh = self.gh_at(directory);
        let shown = shown.to_owned();
        cx.notify();
        let sending = cx.background_spawn({
            let (target, path) = key.clone();
            async move { viewed::set(&gh, &target, &subject, &path, viewed) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let sent = sending.await;
            let _ = this.update(cx, |this, cx| {
                this.review.marking.remove(&key);
                if sent.is_err() {
                    let open = this.review.open.as_mut().filter(|o| o.target == key.0);
                    let detail = open.and_then(|open| open.detail.as_mut());
                    if let Some(mark) = detail.and_then(|d| d.marks.get_mut(&shown)) {
                        mark.viewed = !viewed;
                    }
                    this.tell(tr("Failed to sync viewed state with GitHub."), cx);
                } else if this.review.open.as_ref().is_some_and(|o| o.target == key.0) {
                    this.fold_viewed(&shown, viewed, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where the item of a row of the list is, when it can be shown in the window.
    pub(super) fn shown_target(&self, index: usize) -> Option<(Target, PathBuf)> {
        let item = self.tasks.items.get(index)?;
        let directory = self.item_home(index)?;
        Some((Target::of(&item.url)?, directory))
    }
}
