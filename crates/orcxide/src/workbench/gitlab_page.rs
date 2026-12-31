//! One merge request or issue of GitLab in place of the list: its description, the conversation, the changed files
//! and the pipeline, and what is done to it. Everything that writes is shown as it will be run, and asked first.
//!
//! The tabs, the actions and the words follow Orca (<https://github.com/stablyai/orca>, commit 482c3f7633df):
//! src/renderer/src/components/gitlab-item-dialog/ and src/renderer/src/components/task-page/gitlab/.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

mod actions;
mod changes;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::diff::{colour, shown};
use super::page::nothing;
use super::review::day;
use super::web_picture::{Signed, by, document, untrusted};
use super::write::Field;
use crate::github::hosted::item::{Detail, Discussion, Job, LineAt, Reference};
use crate::github::hosted::{self, Place, Provider};
use crate::i18n::{tr, trf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Description,
    Conversation,
    Files,
    Pipeline,
}

/// The merge request or issue that is shown.
pub(super) struct Page {
    pub(super) directory: PathBuf,
    /// The project, when it is not that of the directory, as of a to-do.
    pub(super) project: Option<String>,
    pub(super) reference: Reference,
    pub(super) detail: Option<Detail>,
    problem: Option<SharedString>,
    pub(super) tab: Tab,
    /// The file whose changes are shown.
    file: usize,
    /// The job whose log is shown; nothing in it while it is read.
    log: Option<(u64, Option<Result<String, String>>)>,
    /// The discussion that is being answered.
    replying: Option<String>,
    editing: bool,
    /// The line of the change that is being commented on.
    line: Option<LineAt>,
    /// Tells the last question about it from those before.
    ticket: u64,
}

impl Page {
    /// What its fields are kept by.
    fn key(&self, what: &str) -> Field {
        let project = self.project.clone().unwrap_or_default();
        let of = self.directory.display();
        let (mark, number) = (self.reference.mark(), self.reference.number);
        Field::Gitlab(format!("{what}:{of}:{project}{mark}{number}"))
    }
}

/// The repository of GitLab at `directory`, or the `project` on the same host.
fn place_of(
    glab: &crate::github::Gh,
    vars: &hosted::Vars,
    project: Option<&str>,
) -> Result<Place, String> {
    let mut place = hosted::place(glab, vars)
        .filter(|place| place.provider == Provider::GitLab)
        .ok_or_else(|| tr("the address of origin names no repository").to_owned())?;
    if let Some(project) = project {
        project.clone_into(&mut place.path);
    }
    Ok(place)
}

/// The state of it in the words of the window.
fn state_name(detail: &Detail) -> &'static str {
    match detail.state.as_str() {
        "opened" if detail.draft => tr("draft"),
        "opened" => tr("open"),
        "closed" => tr("closed"),
        "merged" => tr("merged"),
        _ => "",
    }
}

/// How many approved and how many more it takes.
fn approval(detail: &Detail) -> Option<String> {
    let approvals = detail.approvals.as_ref()?;
    let mut said = Vec::new();
    // Nothing left also means nobody has to approve, so look for an approver.
    let approved = !approvals.approved_by.is_empty() && approvals.left == 0;
    if approved {
        said.push(tr("Approved").to_owned());
    } else if approvals.left > 0 {
        said.push(trf("Approvals left: {}", &[&approvals.left.to_string()]));
    }
    if !approvals.approved_by.is_empty() {
        said.push(trf("Approved by {}", &[&approvals.approved_by.join(", ")]));
    }
    (!said.is_empty()).then(|| said.join(" · "))
}

fn scrolled(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap_2()
        .overflow_y_scroll()
}

impl Workbench {
    /// Show a merge request or issue of GitLab in place of the list.
    pub(super) fn open_gitlab(
        &mut self,
        reference: Reference,
        project: Option<String>,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review.said = None;
        self.review.form = None;
        self.review.open = None;
        let page = Page {
            directory,
            project,
            reference,
            detail: None,
            problem: None,
            tab: Tab::default(),
            file: 0,
            log: None,
            replying: None,
            editing: false,
            line: None,
            ticket: 0,
        };
        self.text_field(page.key("comment"), window, cx);
        self.review.gitlab = Some(page);
        self.read_gitlab(window, cx);
    }

    /// Ask GitLab about what is shown, again when it was asked before.
    pub(super) fn read_gitlab(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let vars = self.forge_vars.clone();
        let Some(directory) = self.review.gitlab.as_ref().map(|p| p.directory.clone()) else {
            return;
        };
        let glab = self.glab_at(directory);
        let Some(page) = &mut self.review.gitlab else {
            return;
        };
        page.ticket = ticket;
        page.problem = Some(tr("Asking…").into());
        let (reference, project) = (page.reference, page.project.clone());
        cx.notify();
        let asking = cx.background_spawn(async move {
            let place = place_of(&glab, &vars, project.as_deref())?;
            hosted::item::read(&place, reference)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                // Another may be shown by now.
                let Some(page) = this.review.gitlab.as_mut().filter(|p| p.ticket == ticket) else {
                    return;
                };
                match found {
                    Ok(detail) => {
                        page.file = page.file.min(detail.files.len().saturating_sub(1));
                        page.detail = Some(detail);
                        page.problem = None;
                    }
                    Err(error) => page.problem = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show the log of a job, or hide it again.
    fn toggle_log(&mut self, job: u64, window: &Window, cx: &mut Context<Self>) {
        let vars = self.forge_vars.clone();
        let Some(page) = &mut self.review.gitlab else {
            return;
        };
        cx.notify();
        if page.log.as_ref().is_some_and(|(open, _)| *open == job) {
            page.log = None;
            return;
        }
        page.log = Some((job, None));
        let (directory, project) = (page.directory.clone(), page.project.clone());
        let glab = self.glab_at(directory);
        let reading = cx.background_spawn(async move {
            let place = place_of(&glab, &vars, project.as_deref())?;
            hosted::gitlab::job_log(&place, job)
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                let log = this.review.gitlab.as_mut().and_then(|p| p.log.as_mut());
                if let Some((_, said)) = log.filter(|(open, _)| *open == job) {
                    *said = Some(read);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn gitlab_view(&self, page: &Page, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let kind = if page.reference.merge_request {
            "MR"
        } else {
            "Issue"
        };
        let heading = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                button("gitlab-back", tr("Back"), false, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.review.gitlab = None;
                        this.review.said = None;
                        this.focus_active(window, cx);
                    },
                )),
            )
            .child(div().text_color(muted).child(format!(
                "{kind} {}{}",
                page.reference.mark(),
                page.reference.number
            )))
            .child(div().flex_1())
            .child(
                button("gitlab-reload", tr("Reload"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.read_gitlab(window, cx))),
            )
            .children(page.detail.as_ref().map(|detail| {
                let url = detail.url.clone();
                button("gitlab-browser", tr("Open in browser"), false, cx)
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }));
        let body = div()
            .id("gitlab-item")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(heading)
            .children(
                page.problem
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            )
            .children(
                self.review
                    .said
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            );
        let Some(detail) = &page.detail else {
            return body.into_any_element();
        };
        let content = match page.tab {
            Tab::Description => self.gitlab_description(page, detail, cx),
            Tab::Conversation => self.gitlab_conversation(page, detail, cx),
            Tab::Files => self.gitlab_files(page, detail, cx),
            Tab::Pipeline => Self::gitlab_pipeline(page, detail, cx),
        };
        let composer = self.gitlab_line_composer(page, cx);
        body.child(Self::gitlab_about(detail, cx))
            .child(Self::gitlab_actions(page, detail, cx))
            .child(Self::gitlab_tabs(page, detail, cx))
            .children(
                detail
                    .problems
                    .iter()
                    .map(|problem| div().text_color(cx.theme().danger).child(problem.clone())),
            )
            .child(content)
            .children(composer.filter(|_| page.tab == Tab::Files))
            .into_any_element()
    }

    fn gitlab_about(detail: &Detail, cx: &Context<Self>) -> Div {
        let mut said = vec![state_name(detail).to_owned(), detail.author.clone()];
        if !detail.target.is_empty() {
            said.push(format!("{} ← {}", detail.target, detail.source));
        }
        said.retain(|part| !part.is_empty());
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .debug_selector(|| "gitlab-title".to_owned())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(detail.title.clone()),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(said.join(" · ")),
            )
    }

    fn gitlab_tabs(page: &Page, detail: &Detail, cx: &Context<Self>) -> Div {
        let mut tabs = vec![
            (
                "gitlab-description",
                Tab::Description,
                tr("Description").to_owned(),
            ),
            (
                "gitlab-conversation",
                Tab::Conversation,
                format!("{} {}", tr("Conversation"), detail.discussions.len()),
            ),
        ];
        if page.reference.merge_request {
            tabs.push((
                "gitlab-files",
                Tab::Files,
                format!("{} {}", tr("Files"), detail.files.len()),
            ));
            tabs.push((
                "gitlab-pipeline",
                Tab::Pipeline,
                format!("{} {}", tr("Pipeline"), detail.jobs.len()),
            ));
        }
        let chosen = page.tab;
        div()
            .flex()
            .flex_none()
            .gap_2()
            .children(tabs.into_iter().map(|(id, tab, label)| {
                button(id, label, tab == chosen, cx)
                    .debug_selector(move || id.to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(page) = &mut this.review.gitlab {
                            page.tab = tab;
                            cx.notify();
                        }
                    }))
            }))
    }

    fn gitlab_description(&self, page: &Page, detail: &Detail, cx: &Context<Self>) -> AnyElement {
        if page.editing {
            return self.gitlab_editing(page, cx);
        }
        let muted = cx.theme().muted_foreground;
        let listed = |label: &'static str, all: &[String]| {
            (!all.is_empty()).then(|| {
                div()
                    .text_color(muted)
                    .child(trf(label, &[&all.join(", ")]))
            })
        };
        let body = if detail.body.trim().is_empty() {
            div().text_color(muted).child(tr("No description"))
        } else {
            div().child(document("gitlab-body", &detail.body, &Signed::default()))
        };
        let edit = button("gitlab-edit", tr("Edit"), false, cx)
            .debug_selector(|| "gitlab-edit".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.edit_gitlab(window, cx)));
        scrolled("gitlab-about")
            .children(listed("Labels: {}", &detail.labels))
            .children(listed("Assignees: {}", &detail.assignees))
            .children(listed("Reviewers: {}", &detail.reviewers))
            .children(approval(detail).map(|said| div().text_color(muted).child(said)))
            .child(div().flex_none().child(body))
            .child(Self::gitlab_reactions(detail, cx))
            .child(Self::gitlab_members(page, detail, cx).child(edit))
            .into_any_element()
    }

    fn gitlab_editing(&self, page: &Page, cx: &Context<Self>) -> AnyElement {
        let cancel = button("gitlab-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
            |this, _, _, cx| {
                if let Some(page) = &mut this.review.gitlab {
                    page.editing = false;
                    cx.notify();
                }
            },
        ));
        let save = button("gitlab-save", tr("Save"), true, cx)
            .debug_selector(|| "gitlab-save".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.save_gitlab(window, cx)));
        scrolled("gitlab-editing")
            .child(tr("Title"))
            .children(self.review.lines.get(&page.key("title")).map(Input::new))
            .child(tr("Description"))
            .children(self.review.texts.get(&page.key("body")).map(Textarea::new))
            .child(tr("Labels, separated by commas"))
            .children(self.review.lines.get(&page.key("labels")).map(Input::new))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(save),
            )
            .into_any_element()
    }

    fn gitlab_discussion(
        &self,
        page: &Page,
        index: usize,
        said: &Discussion,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let notes = said.notes.iter().enumerate().map(|(one, note)| {
            let id = SharedString::from(format!("gitlab-note-{index}-{one}"));
            div()
                .flex()
                .flex_col()
                .child(div().text_color(muted).child(by(
                    &note.avatar,
                    &note.author,
                    format!("{} · {}", note.author, day(&note.when)),
                    cx,
                )))
                .child(untrusted(id, &note.body))
        });
        let mut place = said.place.clone().unwrap_or_default();
        if said.resolved {
            place = format!("{place} · {}", tr("Resolved"));
        }
        let id = said.id.clone();
        let replying = page.replying.as_ref() == Some(&said.id);
        let field = replying.then(|| page.key(&said.id));
        let field = field.and_then(|key| self.review.texts.get(&key));
        let reply = if replying {
            button(("gitlab-reply", index), tr("Send comment"), true, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.ask_reply(Some(id.clone()), window, cx);
                },
            ))
        } else {
            button(("gitlab-reply", index), tr("Reply"), false, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.reply_gitlab(id.clone(), window, cx);
                },
            ))
        };
        let (id, resolve) = (said.id.clone(), !said.resolved);
        let resolving = said.resolvable.then(|| {
            let label = if resolve {
                tr("Resolve")
            } else {
                tr("Unresolve")
            };
            button(("gitlab-resolve", index), label, false, cx)
                .debug_selector(move || format!("gitlab-resolve-{index}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_resolve_gitlab(id.clone(), resolve, window, cx);
                }))
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .when(!place.is_empty(), |block| {
                block.child(div().font_weight(FontWeight::MEDIUM).child(place))
            })
            .children(notes)
            .children(field.map(Textarea::new))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .children(resolving)
                    .child(reply),
            )
    }

    fn gitlab_conversation(&self, page: &Page, detail: &Detail, cx: &Context<Self>) -> AnyElement {
        let said = detail.discussions.iter().enumerate();
        let said = said.map(|(index, said)| self.gitlab_discussion(page, index, said, cx));
        let field = self.review.texts.get(&page.key("comment"));
        let send = button("gitlab-comment", tr("Add comment"), false, cx)
            .debug_selector(|| "gitlab-comment".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.ask_reply(None, window, cx)));
        scrolled("gitlab-said")
            .children(
                detail
                    .discussions
                    .is_empty()
                    .then(|| nothing(tr("No comments yet."), cx)),
            )
            .children(said)
            .children(field.map(|field| div().flex_none().child(Textarea::new(field))))
            .child(div().flex().flex_none().justify_end().child(send))
            .into_any_element()
    }

    /// The changed files, and the changes of the one that is chosen.
    fn gitlab_files(&self, page: &Page, detail: &Detail, cx: &Context<Self>) -> AnyElement {
        let Some((_, lines)) = detail.files.get(page.file) else {
            return nothing(tr("No changes"), cx).into_any_element();
        };
        let names = detail.files.iter().enumerate().map(|(index, (path, _))| {
            div()
                .id(("gitlab-file", index))
                .flex_none()
                .px_2()
                .rounded_sm()
                .cursor_pointer()
                .when(index == page.file, |row| row.bg(cx.theme().secondary))
                .child(path.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = &mut this.review.gitlab {
                        page.file = index;
                        cx.notify();
                    }
                }))
        });
        let path = detail.files[page.file].0.clone();
        let changes = lines.iter().enumerate().map(|(index, line)| {
            let row = div()
                .id(("gitlab-line", index))
                .debug_selector(move || format!("gitlab-line-{index}"))
                .flex_none()
                .whitespace_nowrap()
                .text_color(colour(line.kind, cx))
                .child(shown(line));
            if detail.refs.is_none() || (line.old.is_none() && line.new.is_none()) {
                return row;
            }
            let at = LineAt {
                old_path: detail.renamed.get(&path).unwrap_or(&path).clone(),
                path: path.clone(),
                old: line.old,
                new: line.new,
            };
            row.cursor_pointer()
                .hover(|row| row.bg(cx.theme().muted))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.comment_on_gitlab(at.clone(), window, cx);
                }))
        });
        let mono = self
            .font
            .family
            .clone()
            .map_or_else(|| cx.theme().mono_font_family.clone(), SharedString::from);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("gitlab-file-list")
                    .flex()
                    .flex_col()
                    .max_h_40()
                    .overflow_y_scroll()
                    .children(names),
            )
            .child(
                div()
                    .id("gitlab-lines")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .overflow_scroll()
                    .font_family(mono)
                    .children(changes)
                    .children(
                        lines
                            .is_empty()
                            .then(|| div().child(tr("No lines to show"))),
                    ),
            )
            .into_any_element()
    }

    fn gitlab_job(page: &Page, index: usize, job: &Job, cx: &Context<Self>) -> Div {
        let id = job.id;
        let url = job.url.clone();
        let log = page.log.as_ref().filter(|(open, _)| *open == id);
        let toggle = if log.is_some() {
            tr("Hide")
        } else {
            tr("Job log")
        };
        let mut name = format!("{}: {}", job.stage, job.name);
        if job.allowed_to_fail {
            name = format!("{name} · {}", tr("Allowed to fail"));
        }
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().w_20().flex_none().child(job.status.clone()))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                button(("gitlab-log", index), toggle, false, cx)
                    .debug_selector(move || format!("gitlab-log-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_log(id, window, cx);
                    })),
            )
            .child(
                button(("gitlab-retry", index), tr("Retry"), false, cx)
                    .debug_selector(move || format!("gitlab-retry-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_retry(id, window, cx);
                    })),
            )
            .children((!url.is_empty()).then(|| {
                button(("gitlab-job", index), tr("Open"), false, cx)
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }));
        let log = log.map(|(_, said)| match said {
            None => div().child(tr("Loading log")),
            Some(Err(problem)) => div().text_color(cx.theme().danger).child(problem.clone()),
            Some(Ok(log)) if log.is_empty() => div().child(tr("No log output.")),
            Some(Ok(log)) => div().child(
                div()
                    .id("gitlab-job-log")
                    .debug_selector(|| "gitlab-job-log".to_owned())
                    .max_h_64()
                    .overflow_y_scroll()
                    .p_1()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(log.clone()),
            ),
        });
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .child(row)
            .children(log)
    }

    fn gitlab_pipeline(page: &Page, detail: &Detail, cx: &Context<Self>) -> AnyElement {
        let Some((id, status, url)) = &detail.pipeline else {
            return nothing(tr("No pipeline runs for this MR."), cx).into_any_element();
        };
        let url = url.clone();
        let heading = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(format!("{} #{id} · {status}", tr("Pipeline")))
            .children((!url.is_empty()).then(|| {
                button("gitlab-pipeline-open", tr("Open"), false, cx)
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }));
        let jobs = detail.jobs.iter().enumerate();
        let jobs = jobs.map(|(index, job)| Self::gitlab_job(page, index, job, cx));
        scrolled("gitlab-jobs")
            .child(heading)
            .children(jobs)
            .into_any_element()
    }
}
