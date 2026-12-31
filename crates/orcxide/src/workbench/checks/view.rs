// The list of checks, the details of one, the conversations and the state without a pull request follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/checks-panel/presentation/
//   src/renderer/src/components/right-sidebar/checks-panel/comments/
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/HostedReviewActions.tsx
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/HostedReviewStateActions.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the Checks panel shows.

use std::path::{Component, Path};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::Removal;
use orcxide_core::merge_preview::RECALCULATE;

use super::ai::Queued;
use super::comments::mutable;
use crate::github::branch::{Annotation, Check, Details, Pull, State, Thread};
use crate::github::hosted::Provider;
use crate::github::item::{Entry, Target, clean};
use crate::github::items::Act;
use crate::github::merge_state::{self, Standing, method_label};
use crate::github::write::Write;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::item_edit::{Send, reaction_row};
use crate::workbench::page::nothing;
use crate::workbench::web_picture::{Signed, document, github_avatar, untrusted};
use crate::workbench::write::Field;

/// How many checks `gh` gives at once.
const CHECKS: usize = 100;

fn mark(state: State, cx: &Context<Workbench>) -> Icon {
    let theme = cx.theme();
    let (icon, colour) = match state {
        State::Passed => (IconName::CircleCheck, theme.success),
        State::Failed => (IconName::CircleX, theme.danger),
        State::Running => (IconName::LoaderCircle, theme.warning),
        State::Cancelled | State::Neutral => (IconName::CircleDashed, theme.muted_foreground),
    };
    Icon::new(icon).size_3p5().flex_none().text_color(colour)
}

/// How many checks passed, failed and so on.
fn summary(checks: &[Check]) -> String {
    let counted = [
        (State::Passed, "{} passing"),
        (State::Failed, "{} failing"),
        (State::Cancelled, "{} cancelled"),
        (State::Running, "{} pending"),
        (State::Neutral, "{} unresolved"),
    ];
    let said = counted.into_iter().filter_map(|(state, words)| {
        let count = checks.iter().filter(|check| check.state == state).count();
        (count > 0).then(|| trf(words, &[&count.to_string()]))
    });
    said.collect::<Vec<_>>().join(" · ")
}

fn state_of(pull: &Pull) -> &'static str {
    match pull.state.as_str() {
        "OPEN" if pull.draft => tr("draft"),
        "OPEN" => tr("open"),
        "MERGED" => tr("merged"),
        "CLOSED" => tr("closed"),
        _ => "",
    }
}

fn heading(said: &'static str) -> Div {
    div()
        .pt_2()
        .font_weight(FontWeight::SEMIBOLD)
        .child(tr(said))
}

/// A button that copies `text`, at the right.
fn copy(id: &'static str, label: &'static str, text: String) -> Div {
    div()
        .debug_selector(move || id.to_owned())
        .flex()
        .justify_end()
        .child(Clipboard::new(id).value(text).tooltip(label).xsmall())
}

fn copy_output(read: &Details) -> Option<Div> {
    let parts = [&read.title, &read.summary, &read.text];
    let said: Vec<&str> = parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| p.as_str())
        .collect();
    (!said.is_empty()).then(|| copy("check-output-copy", tr("Copy output"), said.join("\n\n")))
}

/// Where an annotation points, as `path:line`.
fn location(one: &Annotation) -> String {
    let path = if one.path.is_empty() {
        tr("Annotation")
    } else {
        &one.path
    };
    match one.line {
        0 => path.to_owned(),
        line => format!("{path}:{line}"),
    }
}

fn copied(all: &[Annotation]) -> String {
    let one = |one: &Annotation| {
        let parts = [
            &location(one),
            &one.level,
            &one.title,
            &one.message,
            &one.raw,
        ];
        let parts: Vec<&str> = parts
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| p.as_str())
            .collect();
        parts.join("\n")
    };
    all.iter().map(one).collect::<Vec<_>>().join("\n\n")
}

/// The annotations of a check, each with its place, which opens the file there.
fn annotations(all: &[Annotation], cx: &Context<Workbench>) -> Div {
    let muted = cx.theme().muted_foreground;
    let heading = div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_color(muted).child(tr("Annotations")))
        .child(copy(
            "check-annotations-copy",
            tr("Copy annotations"),
            copied(all),
        ));
    let rows = all.iter().enumerate().map(|(at, one)| {
        let place = div()
            .id(("annotation", at))
            .debug_selector(move || format!("annotation-{at}"))
            .text_xs()
            .font_family(cx.theme().mono_font_family.clone())
            .child(location(one));
        // Only a line of a file that is in the workspace can be opened.
        let place = if one.path.is_empty() || one.line == 0 {
            place.text_color(muted)
        } else {
            let (path, line) = (one.path.clone(), one.line);
            place
                .cursor_pointer()
                .text_color(cx.theme().link)
                .tooltip(|window, cx| Tooltip::new(tr("Open file at this line")).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_annotation(&path, line, window, cx);
                }))
        };
        let said = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(place)
                    .child(div().text_xs().text_color(muted).child(one.level.clone())),
            )
            .children(
                said(&one.title).map(|title| div().font_weight(FontWeight::MEDIUM).child(title)),
            )
            .child(one.message.clone())
            .children(said(&one.raw).map(|raw| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(raw)
            }))
    });
    // As many as are asked for.
    let cut = (all.len() >= 20).then(|| {
        div()
            .text_xs()
            .text_color(muted)
            .child(tr("Showing first 20 annotations"))
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(heading)
        .children(rows)
        .children(cut)
}

/// What there is of one check.
fn details(read: &Details, cx: &Context<Workbench>) -> Div {
    let muted = cx.theme().muted_foreground;
    let listed = |title: &'static str, all: &[String]| {
        (!all.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .child(div().text_color(muted).child(tr(title)))
                .children(all.iter().cloned())
        })
    };
    let nothing_more = read.title.is_empty()
        && read.summary.is_empty()
        && read.annotations.is_empty()
        && read.failed_steps.is_empty()
        && read.log.is_none()
        && read.text.is_empty();
    let empty = nothing_more.then(|| {
        let said = if read.status == "action_required" {
            tr("Needs a manual action on GitHub (e.g. approving the run) to unblock merging.")
        } else {
            tr("No inline details are available for this check.")
        };
        div().text_color(muted).child(said)
    });
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(trf("Status: {}", &[&read.status]))
        .children(copy_output(read))
        .children((!read.title.is_empty()).then(|| read.title.clone()))
        .children(
            (!read.summary.is_empty())
                .then(|| document("check-summary", &read.summary, &Signed::default())),
        )
        .children(listed("Failed steps", &read.failed_steps))
        .children(
            (!read.text.is_empty()).then(|| document("check-text", &read.text, &Signed::default())),
        )
        .children((!read.annotations.is_empty()).then(|| annotations(&read.annotations, cx)))
        .children(
            read.log
                .as_ref()
                .map(|log| copy("check-log-copy", tr("Copy log excerpt"), log.clone())),
        )
        .children(read.log.as_ref().map(|log| {
            div()
                .id("check-log")
                .debug_selector(|| "check-log".to_owned())
                .max_h_64()
                .overflow_y_scroll()
                .p_1()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .child(log.clone())
        }))
        .children(empty)
}

impl Workbench {
    /// Open the file of an annotation at its line, when it is a file of the workspace.
    fn open_annotation(
        &mut self,
        path: &str,
        line: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.workspace().path.clone() else {
            return;
        };
        // What the forge names must not lead out of the workspace.
        let inside = Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        let file = root.join(path);
        if inside && file.is_file() {
            self.view_file_at(&file, u32::try_from(line).ok(), None, window, cx);
        }
    }

    pub(in crate::workbench) fn checks_panel(
        &self,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let body = match &self.checks.pull {
            None => div().child(nothing(tr("Checking pull request status"), cx)),
            Some(Err(problem)) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(tr("Could not check pull request status"))
                .child(div().text_color(cx.theme().danger).child(problem.clone()))
                .child(
                    div()
                        .flex()
                        .child(Self::checks_refresh("checks-retry", tr("Retry"), cx)),
                ),
            Some(Ok(None)) => self.no_pull(cx),
            Some(Ok(Some(pull))) => self.pull_shown(pull, cx),
        };
        div()
            .id("checks")
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .overflow_y_scroll()
            .children(self.review.said.clone())
            .child(body)
    }

    fn checks_refresh(id: &'static str, label: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        button(id, label, false, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.read_checks(window, cx)))
    }

    fn no_pull(&self, cx: &Context<Self>) -> Div {
        if let Some(form) = &self.checks.form {
            return self.checks_form(form, cx);
        }
        let merge = self.checks.provider == Provider::GitLab;
        let (label, none, hint) = if merge {
            (
                tr("Create merge request"),
                tr("No merge request found"),
                tr("Create a merge request to start checks and review."),
            )
        } else {
            (
                tr("Create pull request"),
                tr("No pull request found"),
                tr("Create a pull request to start checks and review."),
            )
        };
        let create = button("checks-new", label, true, cx)
            .debug_selector(|| "checks-new".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.start_pull(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(none))
            .child(div().text_color(cx.theme().muted_foreground).child(hint))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(create)
                    .child(Self::checks_refresh("checks-refresh", tr("Refresh"), cx))
                    .child(Self::link_button(
                        tr(if merge { "Link an MR" } else { "Link a PR" }),
                        cx,
                    )),
            )
            .children(self.link_row(cx))
    }

    fn link_button(label: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        button("checks-link", label, false, cx)
            .debug_selector(|| "checks-link".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.show_link(window, cx)))
    }

    /// "Link another MR", and what takes back one that was linked by hand.
    fn merge_request_links(&self, cx: &Context<Self>) -> Div {
        let unlink = self.linked_merge_request().is_some().then(|| {
            button("checks-unlink", tr("Unlink MR from workspace"), false, cx)
                .debug_selector(|| "checks-unlink".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.ask_unlink(window, cx)))
        });
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(Self::link_button(tr("Link another MR"), cx))
            .children(unlink)
    }

    /// The field for the pull request to link, while one is being typed.
    fn link_row(&self, cx: &Context<Self>) -> Option<Div> {
        let field = self.review.lines.get(&Field::LinkPull);
        let field = field.filter(|_| self.checks.linking)?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().child(tr(if self.checks.provider == Provider::GitLab {
                    "MR number or URL"
                } else {
                    "PR number or URL"
                })))
                .child(Input::new(field))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("checks-link-cancel", tr("Cancel"), false, cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.checks.linking = false;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            button("checks-link-do", tr("Link"), true, cx)
                                .debug_selector(|| "checks-link-do".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.link_pull(window, cx);
                                })),
                        ),
                ),
        )
    }

    /// The title, or the field that changes it.
    fn panel_title(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let mark = if pull.provider == Provider::GitLab {
            '!'
        } else {
            '#'
        };
        let title = format!("{mark}{} {}", pull.target.number, pull.title);
        let field = self
            .review
            .lines
            .get(&Field::PullTitle(pull.target.clone()));
        let Some(field) = field.filter(|_| self.checks.renaming) else {
            return div()
                .debug_selector(|| "checks-title".to_owned())
                .font_weight(FontWeight::SEMIBOLD)
                .child(title);
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(field))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("checks-rename-cancel", tr("Cancel"), false, cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.checks.renaming = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button("checks-rename-save", tr("Save"), true, cx)
                            .debug_selector(|| "checks-rename-save".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_rename(window, cx);
                            })),
                    ),
            )
    }

    /// The button of the panel that merges, with its menu; what a draft or a closed one has in its place.
    fn merge_actions(&self, pull: &Pull, cx: &Context<Self>) -> Option<Div> {
        match pull.state.as_str() {
            "OPEN" if pull.draft => Some(Self::draft_actions(pull, cx)),
            "OPEN" => Some(pull.stack.as_ref().map_or_else(
                || Self::open_actions(pull, cx),
                |stack| Self::stack_actions(pull, stack, cx),
            )),
            "CLOSED" => {
                let reopen = Write::Reopen {
                    target: pull.target.clone(),
                };
                Some(div().flex().child(Self::asking_button(
                    "checks-reopen",
                    tr("Reopen PR"),
                    reopen,
                    cx,
                )))
            }
            "MERGED" => self.merged_actions(cx),
            _ => None,
        }
    }

    fn asking_button(
        id: &'static str,
        label: &'static str,
        write: Write,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        button(id, label, false, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                let directory = this.checks.directory.clone();
                this.ask_write(write.clone(), directory, window, cx);
            }))
    }

    /// The menu item that asks about closing the pull request.
    pub(super) fn closing_item(target: Target, workbench: WeakEntity<Self>) -> PopupMenuItem {
        PopupMenuItem::new(tr("Close PR")).on_click(move |_, window, cx| {
            let write = Write::Close {
                target: target.clone(),
                reason: None,
            };
            let _ = workbench.update(cx, |this, cx| {
                let directory = this.checks.directory.clone();
                this.ask_write(write, directory, window, cx);
            });
        })
    }

    fn draft_actions(pull: &Pull, cx: &Context<Self>) -> Div {
        let ready = Write::Ready {
            target: pull.target.clone(),
            draft: false,
        };
        let (target, workbench) = (pull.target.clone(), cx.weak_entity());
        let more = Button::new("checks-more")
            .debug_selector(|| "checks-more".to_owned())
            .icon(IconName::ChevronDown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                menu.item(Self::closing_item(target.clone(), workbench.clone()))
            });
        div()
            .flex()
            .items_center()
            .gap_px()
            .child(Self::asking_button(
                "checks-ready",
                tr("Mark ready for review"),
                ready,
                cx,
            ))
            .child(more)
    }

    fn open_actions(pull: &Pull, cx: &Context<Self>) -> Div {
        let standing = pull.standing.clone().unwrap_or_default();
        let checks = merge_state::outcome(pull.checks.iter().map(|check| check.state));
        let decision = merge_state::resolve(&pull.state, pull.draft, &standing, checks);
        let methods = if pull.merge_methods.is_empty() {
            merge_state::methods(&[], None)
        } else {
            pull.merge_methods.clone()
        };
        let first = methods.first().copied().unwrap_or("SQUASH");
        let auto = decision.auto_merge.map(|auto| {
            let how = if auto == merge_state::AutoMerge::Disable {
                Act::DisableAutoMerge
            } else {
                Act::AutoMerge
            };
            (auto.label(), how)
        });
        // What the button does, and what it says.
        let (label, how) = match auto {
            _ if decision.direct_merge => (method_label(first), Some(Act::Merge(Some(first)))),
            Some((label, how)) => (label, Some(how)),
            None => (decision.kind.label(), None),
        };
        let target = pull.target.clone();
        let primary = Button::new("checks-merge")
            .debug_selector(|| "checks-merge".to_owned())
            .label(tr(label))
            .primary()
            .xsmall()
            .disabled(how.is_none())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(how) = how {
                    let directory = this.checks.directory.clone();
                    this.act_on_pull(&target, how, directory, window, cx);
                }
            }));
        let why = tr(decision.tooltip());
        let primary = div()
            .id("checks-merge-why")
            .child(primary)
            .when(how.is_none(), |wrapped| {
                wrapped.tooltip(move |window, cx| Tooltip::new(why).build(window, cx))
            });
        let (target, workbench) = (pull.target.clone(), cx.weak_entity());
        let direct = decision.direct_merge;
        let more = Button::new("checks-more")
            .debug_selector(|| "checks-more".to_owned())
            .icon(IconName::ChevronDown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let act = |label: &'static str, how: Act| {
                    let (workbench, target) = (workbench.clone(), target.clone());
                    PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            let directory = this.checks.directory.clone();
                            this.act_on_pull(&target, how, directory, window, cx);
                        });
                    })
                };
                let menu = match auto {
                    Some((label, how)) => menu.item(act(label, how)).separator(),
                    None => menu,
                };
                methods
                    .iter()
                    .fold(menu, |menu, &method| {
                        let item = act(method_label(method), Act::Merge(Some(method)));
                        menu.item(item.disabled(!direct))
                    })
                    .separator()
                    .item(Self::closing_item(target.clone(), workbench.clone()))
            });
        div()
            .flex()
            .items_center()
            .gap_px()
            .child(primary)
            .child(more)
    }

    /// The workspace of a merged pull request is offered to be removed; of the checkout of a project, the project.
    pub(super) fn merged_actions(&self, cx: &Context<Self>) -> Option<Div> {
        let path = self.checks.directory.clone();
        let project = self.sidebar.projects.iter().find(|project| {
            project.repository.path == path || project.worktrees.iter().any(|w| w.path == path)
        })?;
        let repository = project.repository.path.clone();
        let main = repository == path;
        let label = if main {
            tr("Remove Project")
        } else {
            tr("Delete Workspace")
        };
        let delete = button("checks-delete", label, false, cx)
            .debug_selector(|| "checks-delete".to_owned())
            .text_color(cx.theme().danger)
            .on_click(cx.listener(move |this, _, window, cx| {
                if main {
                    this.ask_to_remove_project(repository.clone(), window, cx);
                } else {
                    let how = Removal::default();
                    this.ask_removal(repository.clone(), path.clone(), how, window, cx);
                }
            }));
        Some(div().flex().child(delete))
    }

    /// What else can be done with a pull request of GitHub.
    fn pull_actions(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let draft = Write::Ready {
            target: pull.target.clone(),
            draft: true,
        };
        let rename = button("checks-rename", tr("Edit title"), false, cx)
            .debug_selector(|| "checks-rename".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.rename_pull(window, cx)));
        let linked = self.linked_pull().is_some().then(|| {
            button("checks-unlink", tr("Unlink PR"), false, cx)
                .debug_selector(|| "checks-unlink".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.ask_unlink(window, cx)))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(
                (pull.state == "OPEN" && !pull.draft).then(|| {
                    Self::asking_button("checks-to-draft", tr("Convert to draft"), draft, cx)
                }),
            )
            .child(rename)
            .child(Self::link_button(tr("Link another PR"), cx))
            .children(linked)
    }

    /// The files that conflict with the base, or what is known where none can be named.
    fn conflicting(pull: &Pull, cx: &Context<Self>) -> Option<Div> {
        if !pull.standing.as_ref().is_some_and(Standing::conflicting) {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let found = pull.conflicts.as_ref();
        if let Some(found) = found.filter(|found| !found.files.is_empty()) {
            let behind = if found.behind == 1 {
                trf("{} commit behind", &["1"])
            } else {
                trf("{} commits behind", &[&found.behind.to_string()])
            };
            let line = format!("{behind} ({} {})", tr("base commit:"), found.base_commit);
            return Some(
                div()
                    .debug_selector(|| "checks-conflicts".to_owned())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(line))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("Conflicting files")),
                    )
                    .children(found.files.iter().map(|path| {
                        div()
                            .px_2()
                            .py_1()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded_md()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(clean(path))
                    })),
            );
        }
        // The host reports conflicts that `git` here does not find: the commands that have it look again.
        let clean_here = found.is_some();
        let body = if clean_here {
            tr(
                "The hosting provider reports conflicts, but local Git did not reproduce them. Refresh the review or push the branch to recalculate mergeability.",
            )
        } else {
            tr("Conflict file details are unavailable")
        };
        let commands = clean_here.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().child(tr("Run from this worktree")))
                        .child(
                            button("checks-recalculate", tr("Copy commands"), false, cx)
                                .debug_selector(|| "checks-recalculate".to_owned())
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        RECALCULATE.to_owned(),
                                    ));
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(RECALCULATE),
                )
        });
        Some(
            div()
                .debug_selector(|| "checks-conflict-notice".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("This branch has conflicts that must be resolved")),
                )
                .child(div().text_xs().text_color(muted).child(body))
                .children(commands),
        )
    }

    /// The menu that runs checks again.
    fn rerun_menu(cx: &Context<Self>) -> Div {
        let workbench = cx.weak_entity();
        let menu = Button::new("checks-rerun")
            .debug_selector(|| "checks-rerun".to_owned())
            .label(tr("Rerun"))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                [
                    (tr("Rerun unsuccessful"), true),
                    (tr("Rerun all checks"), false),
                ]
                .into_iter()
                .fold(menu, |menu, (label, failed)| {
                    let workbench = workbench.clone();
                    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.ask_rerun(failed, window, cx);
                        });
                    }))
                })
            });
        div().flex().child(menu)
    }

    fn pull_shown(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let url = pull.url.clone();
        let opening = trf("Open on {}", &[pull.provider.name()]);
        let open =
            button("checks-open", opening, false, cx).on_click(move |_, _, cx| cx.open_url(&url));
        let header = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.panel_title(pull, cx))
            .child(div().text_color(muted).child(state_of(pull)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(open)
                    .child(Self::checks_refresh("checks-refresh", tr("Refresh"), cx)),
            )
            .children(self.stack_map(pull, cx))
            .children(match pull.provider {
                Provider::GitHub => self.merge_actions(pull, cx),
                Provider::GitLab => self.merge_request_actions(pull, cx),
                _ => None,
            })
            .children((pull.provider == Provider::GitHub).then(|| self.pull_actions(pull, cx)))
            .children((pull.provider == Provider::GitLab).then(|| self.merge_request_links(cx)))
            .children(self.link_row(cx));
        // Conflicts can keep checks from running: none are said to be missing before those are resolved.
        let listed =
            !pull.checks.is_empty() || !pull.standing.as_ref().is_some_and(Standing::conflicting);
        let checks = pull.checks.iter().enumerate();
        let checks = checks.map(|(index, check)| self.pull_check_row(index, check, cx));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .children(self.conflict_strip(pull, cx))
            .children(self.fix_checks_strip(pull, cx))
            .children(Self::conflicting(pull, cx))
            .children(
                pull.problems
                    .iter()
                    .map(|said| div().text_color(cx.theme().danger).child(said.clone())),
            )
            .children(listed.then(|| heading("Checks")))
            .child(div().text_color(muted).child(summary(&pull.checks)))
            .children(
                (pull.provider == Provider::GitHub && !pull.checks.is_empty())
                    .then(|| Self::rerun_menu(cx)),
            )
            .children(
                (listed && pull.checks.is_empty()).then(|| nothing(tr("No checks configured"), cx)),
            )
            .children(checks)
            .children(
                (pull.checks.len() >= CHECKS).then(|| nothing(tr("Showing first 100 checks"), cx)),
            )
            .children(
                matches!(pull.provider, Provider::GitHub | Provider::GitLab)
                    .then(|| self.pull_comments(pull, cx)),
            )
    }

    fn pull_comments(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.comments_heading(pull, cx))
            .child(self.comment_list(pull, cx))
            // GitLab's is only read and resolved here, as in Orca.
            .children((pull.provider == Provider::GitHub).then(|| self.comment_field(pull, cx)))
    }

    /// A comment on the pull request as a whole.
    /// The reactions to one comment of the panel. `index` tells it from the others of the panel.
    fn panel_reactions(
        index: usize,
        pull: &Pull,
        subject: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let given = pull.reactions.get(subject).map_or(&[][..], Vec::as_slice);
        let target = pull.target.clone();
        let workbench = cx.weak_entity();
        reaction_row(index, subject, target, given, Send::ToChecks, workbench, cx)
    }

    pub(super) fn said_shown(
        &self,
        pull: &Pull,
        index: usize,
        said: &Entry,
        cx: &Context<Self>,
    ) -> Div {
        let whole = || {
            let author = self.comment_author(pull, &said.author, &format!("comment-{index}"), cx);
            let queue = (said.hidden.is_none())
                .then(|| self.queue_button(index, Queued::Comment(index), cx))
                .flatten();
            let actions = div()
                .flex()
                .items_center()
                .children(queue)
                .children(self.comment_menu(
                    &format!("comment-{index}"),
                    &said.author,
                    &said.url,
                    mutable(pull, said),
                    cx,
                ));
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_color(cx.theme().muted_foreground)
                        .child(author)
                        .child(actions),
                )
                .child(
                    mutable(pull, said)
                        .filter(|(id, _)| self.checks.editing == Some(*id))
                        .and_then(|(id, _)| self.comment_editor(pull, id, &said.body, cx))
                        .unwrap_or_else(|| {
                            untrusted(("checks-comment", index), &said.body).into_any_element()
                        }),
                )
                .children(Self::panel_reactions(
                    20_000 + index,
                    pull,
                    &said.subject,
                    cx,
                ))
        };
        let Some(reason) = &said.hidden else {
            return whole();
        };
        self.folded(&said.subject, reason, &said.author, whole, cx)
    }

    fn pull_check_row(&self, index: usize, check: &Check, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let opened = check.job.and_then(|job| self.checks.opened.get(&job));
        let (job, state, url) = (check.job, check.state, check.url.clone());
        let row = div()
            .id(("check", index))
            .debug_selector(move || format!("check-{index}"))
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(mark(check.state, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(check.name.clone()),
            )
            .on_click(cx.listener(move |this, _, window, cx| match job {
                Some(job) => this.toggle_check(job, state, window, cx),
                // There is nothing to read here but what its own page says.
                None => cx.open_url(&url),
            }));
        let read = opened.map(|opened| match &opened.read {
            None => div().text_color(muted).child(tr("Loading check details…")),
            Some(Ok(read)) => details(read, cx).children(
                self.fix_check_button(index, check, cx)
                    .map(|button| div().flex().justify_end().child(button)),
            ),
            Some(Err(problem)) => {
                let retry = check.job.map(|job| {
                    button(("check-retry", index), tr("Retry"), false, cx).on_click(cx.listener(
                        move |this, _, window, cx| this.read_check(job, state, window, cx),
                    ))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(cx.theme().danger).child(problem.clone()))
                    .child(div().flex().children(retry))
            }
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(row)
            .children(read.map(Styled::pl_5))
    }

    pub(super) fn thread_shown(
        &self,
        pull: &Pull,
        index: usize,
        thread: &Thread,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let folded = thread.resolved && !self.checks.unfolded.contains(&thread.id);
        let mut place = match (thread.path.as_str(), thread.line) {
            // A conversation of GitLab need not be on a file.
            ("", _) => thread
                .comments
                .first()
                .map_or_default(|(author, _)| author.clone()),
            (path, 0) => path.to_owned(),
            (path, line) if thread.start == 0 => format!("{path}:{line}"),
            (path, line) => format!("{path}:{}-{line}", thread.start),
        };
        for (there, said) in [(thread.resolved, "Resolved"), (thread.outdated, "Outdated")] {
            if there {
                place = format!("{place} · {}", tr(said));
            }
        }
        let id = thread.id.clone();
        let head = div()
            .id(("thread", index))
            .debug_selector(move || format!("thread-{index}"))
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .child(place)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.checks.unfolded.remove(&id) {
                    this.checks.unfolded.insert(id.clone());
                }
                cx.notify();
            }));
        let queue = (!thread.resolved)
            .then(|| self.queue_button(index, Queued::Thread(thread.id.clone()), cx))
            .flatten();
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(head)
            .children(queue);
        let block = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .child(head);
        if folded {
            return block;
        }
        let said = thread.comments.iter().enumerate();
        let said = said.filter(|(_, (author, _))| self.comment_listed(pull, author));
        let said = said.map(|(one, (author, body))| {
            let id = SharedString::from(format!("thread-{index}-{one}"));
            let key = id.to_string();
            let menu = format!("thread-{index}-{one}");
            let whole = || {
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_color(muted)
                            .child(self.comment_author(pull, author, &menu, cx))
                            .children(self.comment_menu(
                                &menu,
                                author,
                                thread.urls.get(one).map_or("", String::as_str),
                                None,
                                cx,
                            )),
                    )
                    .child(untrusted(id, body))
                    .children(Self::panel_reactions(
                        30_000 + index * 1_000 + one,
                        pull,
                        thread.subjects.get(one).map_or("", String::as_str),
                        cx,
                    ))
            };
            let Some(reason) = thread.hidden.get(&one) else {
                return whole();
            };
            self.folded(&key, reason, author, whole, cx)
        });
        block
            .children(said)
            .child(self.thread_actions(pull, index, thread, cx))
    }

    fn thread_actions(
        &self,
        pull: &Pull,
        index: usize,
        thread: &Thread,
        cx: &Context<Self>,
    ) -> Div {
        let (id, root, resolve) = (thread.id.clone(), thread.root, !thread.resolved);
        let label = if resolve {
            tr("Resolve")
        } else {
            tr("Unresolve")
        };
        let resolving = button(("resolve", index), label, false, cx)
            .debug_selector(move || format!("resolve-{index}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_resolve(id.clone(), resolve, window, cx);
            }));
        let replying = self.checks.replying.as_ref() == Some(&thread.id);
        let key = Field::Reply(pull.target.clone(), root);
        let field = replying.then(|| self.review.texts.get(&key)).flatten();
        let id = thread.id.clone();
        let reply = if replying {
            button(("send-reply", index), tr("Send comment"), true, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.ask_said(Some(root), window, cx);
                },
            ))
        } else {
            button(("reply", index), tr("Reply"), false, cx).on_click(
                cx.listener(move |this, _, window, cx| this.answer(id.clone(), root, window, cx)),
            )
        };
        let reply = reply.debug_selector(move || format!("reply-{index}"));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(field.map(|input| {
                if pull.provider == Provider::GitHub {
                    Self::github_field(input, Some((&pull.target).into()), cx)
                } else {
                    div().child(Textarea::new(input))
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(resolving)
                    .children((pull.provider == Provider::GitHub).then_some(reply)),
            )
    }

    /// The field of a comment on the pull request as a whole, once it is asked for.
    fn comment_field(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let target = pull.target.clone();
        let field = self.review.texts.get(&Field::Comment(target.clone()));
        let add = if field.is_some() {
            button("checks-comment-send", tr("Send comment"), true, cx)
                .on_click(cx.listener(|this, _, window, cx| this.ask_said(None, window, cx)))
        } else {
            button("checks-comment-add", tr("Add comment"), false, cx)
                .debug_selector(|| "checks-comment-add".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let field = this.text_field(Field::Comment(target.clone()), window, cx);
                    field.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(field.map(|input| Self::github_field(input, Some((&pull.target).into()), cx)))
            .child(div().flex().justify_end().child(add))
    }
}

/// Where the avatar of an author is; only GitHub has them at a known address.
pub(super) fn pull_avatar(pull: &Pull, author: &str) -> String {
    if pull.provider == Provider::GitHub {
        github_avatar(&pull.url, author)
    } else {
        String::new()
    }
}
