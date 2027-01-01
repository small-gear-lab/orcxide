// What the list of Linear is of follows Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/task-page/linear/Filters.tsx
//   src/renderer/src/components/task-page/linear/projects/ProjectList.tsx
//   src/renderer/src/components/task-page/linear/projects/ProjectOverview.tsx
//   src/renderer/src/components/task-page/linear/projects/linear-project-overview-content.tsx
//   src/renderer/src/components/task-page/linear/issues/use-task-page-linear-list-projection.ts
//   src/renderer/src/components/task-page/linear/views/CustomViewList.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The list of Linear: its issues, its projects, its custom views, and the issues that have a workspace.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::github::linear_browse::{Answer, Ask, Detail, Got, MOST, PAGE, Project, View};
use crate::github::trackers::Ticket;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

mod filters;
pub(in crate::workbench) mod list;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::workbench) enum Mode {
    #[default]
    Issues,
    Projects,
    Views,
    HasWorkspace,
}

/// The project or the view that is open.
#[derive(Debug, Clone)]
pub(in crate::workbench) enum Opened {
    Project(Project),
    View(View),
}

#[derive(Default)]
pub(in crate::workbench) struct Linear {
    /// While the issues are filtered: the first of them without the filter, which say what can be chosen.
    pub(in crate::workbench) offered: Vec<Ticket>,
    pub(in crate::workbench) mode: Mode,
    /// What was opened, the innermost last: a view of projects opens a project.
    pub(in crate::workbench) open: Vec<Opened>,
    /// The projects and the views of the list that is shown; none while they are read.
    pub(in crate::workbench) projects: Option<Vec<Project>>,
    pub(in crate::workbench) views: Option<Vec<View>>,
    search: Option<(Entity<InputState>, Subscription)>,
    /// What the projects are searched for.
    term: String,
    /// The open project shows its issues, not its overview.
    issues_of_project: bool,
    /// The overview of the open project; none while it is read.
    pub(in crate::workbench) detail: Option<Box<Detail>>,
    /// The page of issues that is shown, from 0.
    pub(in crate::workbench) page: usize,
    /// The sections of a grouped list that are folded.
    folded: BTreeSet<String>,
    /// How many issues are asked for; 0 is the first page.
    limit: usize,
    /// There is more of the list that is shown than was read.
    more: bool,
}

/// The pages of a list of `loaded` issues: those read, and one to read more from while there are more.
fn pages(loaded: usize, more: bool, limit: usize) -> usize {
    loaded.div_ceil(PAGE).max(1) + usize::from(more && limit < MOST && loaded > 0)
}

/// The identifier of an issue that a branch is named after, as `en-12-fix-it` or `me/EN-12`.
fn identifier_of_branch(branch: &str) -> Option<String> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|/)([a-z][a-z0-9]*-\d+)(?:$|[-_/])").expect("a pattern")
    });
    Some(KEY.captures(branch)?[1].to_uppercase())
}

impl Workbench {
    /// The field that "Search this page" goes to.
    pub(super) fn linear_search(&self) -> Option<&Entity<InputState>> {
        self.review.linear.search.as_ref().map(|(input, _)| input)
    }

    /// Whether there is a Linear whose issues are listed.
    pub(super) fn linear_listed(&self) -> bool {
        self.settings.integrations.sources.linear
            && self.tracker_variables()("ORCXIDE_LINEAR_API_KEY").is_some()
    }

    /// What is asked of Linear for what is shown.
    pub(super) fn linear_ask(&self) -> Ask {
        let linear = &self.review.linear;
        match (linear.open.last(), linear.mode) {
            (Some(Opened::Project(project)), _) if linear.issues_of_project => {
                Ask::ProjectIssues(project.id.clone())
            }
            (Some(Opened::Project(project)), _) => Ask::Project(project.id.clone()),
            (Some(Opened::View(view)), _) if view.of_projects => Ask::ViewProjects(view.id.clone()),
            (Some(Opened::View(view)), _) => Ask::ViewIssues(view.id.clone()),
            (None, Mode::Issues) => Ask::Preset(
                self.review.preset,
                self.kept.view.linear_list.filter.asked(),
            ),
            (None, Mode::Projects) => Ask::Projects(linear.term.clone()),
            (None, Mode::Views) => Ask::Views,
            (None, Mode::HasWorkspace) => {
                let branches = self
                    .sidebar
                    .projects
                    .iter()
                    .flat_map(|project| &project.worktrees)
                    .filter_map(|worktree| worktree.branch.as_deref());
                let mut keys: Vec<String> = branches.filter_map(identifier_of_branch).collect();
                keys.sort();
                keys.dedup();
                Ask::Keys(keys)
            }
        }
    }

    pub(super) fn linear_limit(&self) -> usize {
        self.review.linear.limit.max(PAGE)
    }

    /// Show the issues of a page, reading more of them if it is not read yet.
    fn show_linear_page(
        &mut self,
        page: usize,
        loaded: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.linear.page = page;
        if page >= loaded.div_ceil(PAGE) {
            self.review.linear.limit = ((page + 1) * PAGE).min(MOST);
            self.ask_trackers(window, cx);
        }
        cx.notify();
    }

    /// The pages under the issues of Linear, when there is more than one.
    pub(super) fn linear_pages(&self, loaded: usize, cx: &Context<Self>) -> Option<Div> {
        let linear = &self.review.linear;
        let count = pages(loaded, linear.more, self.linear_limit());
        let current = linear.page.min(loaded.div_ceil(PAGE).saturating_sub(1));
        (count > 1).then(|| {
            let numbers = (0..count).map(|page| {
                button(
                    ("linear-page", page),
                    (page + 1).to_string(),
                    page == current,
                    cx,
                )
                .debug_selector(move || format!("linear-page-{page}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_linear_page(page, loaded, window, cx);
                }))
            });
            div()
                .flex()
                .justify_center()
                .gap_1()
                .debug_selector(|| "linear-pages".to_owned())
                .children(numbers)
        })
    }

    /// Put what Linear answered where it is shown, and give its issues.
    pub(super) fn take_linear(&mut self, answer: Answer) -> Vec<Ticket> {
        self.review.linear.more = answer.more;
        match answer.got {
            Got::Tickets(tickets) => {
                self.review.linear.offered.clear();
                return tickets;
            }
            Got::Filtered { tickets, offered } => {
                self.review.linear.offered = offered;
                return tickets;
            }
            Got::Projects(projects) => self.review.linear.projects = Some(projects),
            Got::Views(views) => self.review.linear.views = Some(views),
            Got::Project(detail) => self.review.linear.detail = Some(detail),
        }
        Vec::new()
    }

    /// Ask anew after what is shown changed.
    fn linear_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.review.linear.projects = None;
        self.review.linear.views = None;
        self.review.linear.detail = None;
        self.review.linear.page = 0;
        self.review.linear.limit = 0;
        self.review.linear.more = false;
        self.tasks.tickets.clear();
        self.tasks.moving = None;
        self.ask_trackers(window, cx);
        cx.notify();
    }

    pub(in crate::workbench) fn show_linear(
        &mut self,
        mode: Mode,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.linear.mode = mode;
        self.review.linear.open.clear();
        self.keep_linear(cx);
        self.linear_changed(window, cx);
    }

    pub(in crate::workbench) fn open_in_linear(
        &mut self,
        opened: Opened,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.linear.issues_of_project = false;
        self.review.linear.open.push(opened);
        self.linear_changed(window, cx);
    }

    /// Show the issues of the open project, or its overview again.
    pub(in crate::workbench) fn show_project_issues(
        &mut self,
        issues: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.linear.issues_of_project = issues;
        self.linear_changed(window, cx);
    }

    /// Make the field that the projects are searched in.
    pub(super) fn linear_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.linear.search.is_some() || !self.linear_listed() {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search Linear projects...")));
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                input
                    .read(cx)
                    .value()
                    .trim()
                    .clone_into(&mut this.review.linear.term);
                this.linear_changed(window, cx);
            }
        });
        self.review.linear.search = Some((input, events));
    }

    fn project_rows(projects: &[Project], cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let muted = cx.theme().muted_foreground;
        projects
            .iter()
            .enumerate()
            .map(|(number, project)| {
                let said = [
                    &project.status,
                    &project.health,
                    &project.priority,
                    &project.lead,
                    &project.target,
                ];
                let said: Vec<&str> = said
                    .into_iter()
                    .map(String::as_str)
                    .filter(|one| !one.is_empty())
                    .collect();
                let opened = project.clone();
                div()
                    .id(("linear-project", number))
                    .debug_selector(move || format!("linear-project-{number}"))
                    .flex()
                    .gap_3()
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(project.name.clone()),
                    )
                    .child(div().text_color(muted).child(said.join(" · ")))
                    .child({
                        let opened = opened.clone();
                        button(("linear-project-issues", number), tr("Issues"), false, cx)
                            .debug_selector(move || format!("linear-project-issues-{number}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_in_linear(Opened::Project(opened.clone()), window, cx);
                                this.show_project_issues(true, window, cx);
                            }))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_in_linear(Opened::Project(opened.clone()), window, cx);
                    }))
            })
            .collect()
    }

    fn view_rows(views: &[View], cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let muted = cx.theme().muted_foreground;
        views
            .iter()
            .enumerate()
            .map(|(number, view)| {
                let model = if view.of_projects {
                    tr("Projects")
                } else {
                    tr("Issues")
                };
                let visibility = if view.shared {
                    tr("Shared")
                } else {
                    tr("Personal")
                };
                let said = [model, visibility, &view.owner, &view.updated];
                let said: Vec<&str> = said.into_iter().filter(|one| !one.is_empty()).collect();
                let opened = view.clone();
                div()
                    .id(("linear-view", number))
                    .debug_selector(move || format!("linear-view-{number}"))
                    .flex()
                    .gap_3()
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .child(div().flex_1().min_w_0().truncate().child(view.name.clone()))
                    .child(div().text_color(muted).child(said.join(" · ")))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_in_linear(Opened::View(opened.clone()), window, cx);
                    }))
            })
            .collect()
    }

    /// What is open, with the way back.
    fn opened_heading(&self, cx: &Context<Self>) -> Option<Div> {
        let opened = self.review.linear.open.last()?;
        let (name, url, description) = match opened {
            Opened::Project(project) => (&project.name, &project.url, &project.description),
            Opened::View(view) => (&view.name, &String::new(), &String::new()),
        };
        let back = button("linear-back", tr("Back"), false, cx)
            .debug_selector(|| "linear-back".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                // The issues of a project go back to its overview.
                if this.review.linear.issues_of_project
                    && matches!(this.review.linear.open.last(), Some(Opened::Project(_)))
                {
                    return this.show_project_issues(false, window, cx);
                }
                this.review.linear.open.pop();
                this.linear_changed(window, cx);
            }));
        let url = url.clone();
        let web = (!url.is_empty()).then(|| {
            button("linear-web", tr("Open in Linear"), false, cx)
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(back)
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
                        .children(self.project_buttons(cx))
                        .children(web),
                )
                // The overview of a project says it itself.
                .children(
                    (!description.is_empty() && !matches!(opened, Opened::Project(_))).then(|| {
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(description.clone())
                    }),
                ),
        )
    }

    /// "Issues" and "Refresh" of the overview of a project.
    fn project_buttons(&self, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let linear = &self.review.linear;
        if !matches!(linear.open.last(), Some(Opened::Project(_))) || linear.issues_of_project {
            return Vec::new();
        }
        vec![
            button("linear-project-tab", tr("Issues"), false, cx)
                .debug_selector(|| "linear-project-tab".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_project_issues(true, window, cx);
                })),
            button("linear-project-refresh", tr("Refresh"), false, cx).on_click(cx.listener(
                |this, _, window, cx| {
                    this.show_project_issues(false, window, cx);
                },
            )),
        ]
    }

    /// The overview of the open project, when it is what is shown.
    fn project_overview(&self, cx: &Context<Self>) -> Option<Div> {
        let linear = &self.review.linear;
        if !matches!(linear.open.last(), Some(Opened::Project(_))) || linear.issues_of_project {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let Some(detail) = &linear.detail else {
            return Some(div().text_color(muted).child(tr("Asking…")));
        };
        let project = &detail.project;
        let body = [&detail.content, &project.description]
            .into_iter()
            .find(|one| !one.is_empty());
        let body = body.map_or_else(|| tr("No project description.").to_owned(), Clone::clone);
        let row = |label: &str, value: String| {
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_color(muted)
                        .child(label.to_owned()),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let said = |value: &str, none: &'static str| {
            if value.is_empty() {
                tr(none).to_owned()
            } else {
                value.to_owned()
            }
        };
        // Orca shows the first four of each.
        let four = |list: &[String]| {
            let shown: Vec<&str> = list.iter().take(4).map(String::as_str).collect();
            if shown.is_empty() {
                tr("None").to_owned()
            } else {
                shown.join(", ")
            }
        };
        let progress = detail.progress.map(|progress| {
            let scope = detail
                .scope
                .map(|scope| trf("{} scoped issues", &[&scope.to_string()]));
            let shown = [Some(format!("{progress}%")), scope];
            row(
                tr("Progress"),
                shown.into_iter().flatten().collect::<Vec<_>>().join(" · "),
            )
        });
        let planned = !detail.milestones.is_empty()
            || !detail.resources.is_empty()
            || !detail.update.is_empty();
        let planning = planned.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Planning")),
                )
                .child(row(tr("Milestones"), four(&detail.milestones)))
                .child(row(tr("Resources"), four(&detail.resources)))
                .child(row(tr("Latest update"), said(&detail.update, "None")))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .debug_selector(|| "linear-overview".to_owned())
                .child(div().child(body))
                .children(progress)
                .children(planning)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(row(tr("Status"), said(&project.status, "Backlog")))
                        .child(row(tr("Health"), said(&project.health, "None")))
                        .child(row(tr("Priority"), said(&project.priority, "None")))
                        .child(row(tr("Lead"), said(&project.lead, "Unassigned")))
                        .child(row(tr("Start"), said(&detail.start, "None")))
                        .child(row(tr("Target"), said(&project.target, "None")))
                        .child(row(tr("Teams"), four(&detail.teams)))
                        .child(row(tr("Members"), four(&detail.members)))
                        .child(row(tr("Labels"), four(&detail.labels))),
                ),
        )
    }

    /// The projects or the views that are listed; nothing where issues are.
    fn linear_rows(&self, shows_projects: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let linear = &self.review.linear;
        let note = |text: &'static str| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr(text))
                .into_any_element()
        };
        if shows_projects {
            match &linear.projects {
                None => vec![note("Asking…")],
                Some(projects) if projects.is_empty() => vec![note("No projects found")],
                Some(projects) => Self::project_rows(projects, cx)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect(),
            }
        } else if linear.open.is_empty() && linear.mode == Mode::Views {
            match &linear.views {
                None => vec![note("Asking…")],
                Some(views) if views.is_empty() => vec![note("No views found")],
                Some(views) => Self::view_rows(views, cx)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect(),
            }
        } else {
            Vec::new()
        }
    }

    /// That a list of projects or views goes on, as Orca says it.
    fn cut_off(&self, shows_projects: bool, cx: &Context<Self>) -> Option<Div> {
        let linear = &self.review.linear;
        let (count, text) = if shows_projects {
            (
                linear.projects.as_ref()?.len(),
                "Showing the first {} projects. Search or open Linear for the full set.",
            )
        } else if linear.open.is_empty() && linear.mode == Mode::Views {
            (
                linear.views.as_ref()?.len(),
                "Showing the first {} views. Search or open Linear for the full set.",
            )
        } else {
            return None;
        };
        linear.more.then(|| {
            div()
                .text_color(cx.theme().muted_foreground)
                .debug_selector(|| "linear-cut-off".to_owned())
                .child(trf(text, &[&count.to_string()]))
        })
    }

    /// What the list of Linear is of, when one is set up.
    pub(super) fn linear_bar(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.linear_listed() {
            return None;
        }
        let linear = &self.review.linear;
        let modes = [
            ("linear-issues", "Issues", Mode::Issues),
            ("linear-projects", "Projects", Mode::Projects),
            ("linear-views", "Views", Mode::Views),
            ("linear-linked", "Has Workspace", Mode::HasWorkspace),
        ]
        .map(|(id, label, mode)| {
            button(id, tr(label), linear.mode == mode, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_linear(mode, window, cx);
                }))
        });
        let top = linear.open.is_empty();
        let search = linear
            .search
            .as_ref()
            .filter(|_| top && linear.mode == Mode::Projects)
            .map(|(input, _)| div().w(px(300.)).child(Input::new(input).small()));
        // A view of projects lists them once it is open.
        let of_projects =
            matches!(linear.open.last(), Some(Opened::View(view)) if view.of_projects);
        let shows_projects = of_projects || (top && linear.mode == Mode::Projects);
        let rows = self.linear_rows(shows_projects, cx);
        let of_issues = !(shows_projects || top && linear.mode == Mode::Views);
        let notice = self.cut_off(shows_projects, cx);
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child("Linear")
                        .children(modes)
                        .children(search)
                        .children(of_issues.then(|| self.linear_filter_menu(cx)))
                        .children(of_issues.then(|| self.linear_view_menu(cx)))
                        .children((top && linear.mode == Mode::Projects).then(|| {
                            button("linear-new-project", tr("New Linear project"), false, cx)
                                .debug_selector(|| "linear-new-project".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.new_linear_project(window, cx);
                                }))
                        })),
                )
                .children(self.opened_heading(cx))
                .child(
                    div()
                        .id("linear-rows")
                        .flex()
                        .flex_col()
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .children(notice)
                .children(self.project_overview(cx).map(|overview| {
                    div()
                        .id("linear-overview")
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .child(overview)
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{MOST, PAGE, pages};

    #[test]
    fn there_is_a_page_to_read_more_from_while_there_are_more() {
        assert_eq!(pages(0, false, PAGE), 1);
        assert_eq!(pages(36, false, PAGE), 1);
        assert_eq!(pages(36, true, PAGE), 2);
        assert_eq!(pages(72, false, 72), 2);
        assert_eq!(pages(MOST, true, MOST), 6);
    }
}
