// What the list of Linear is of follows Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/task-page/linear/Filters.tsx
//   src/renderer/src/components/task-page/linear/projects/ProjectList.tsx
//   src/renderer/src/components/task-page/linear/projects/ProjectOverview.tsx
//   src/renderer/src/components/task-page/linear/views/CustomViewList.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The list of Linear: its issues, its projects, its custom views, and the issues that have a workspace.

use std::sync::LazyLock;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::github::linear_browse::{Ask, Got, Project, View};
use crate::github::trackers::Ticket;
use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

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
    pub(in crate::workbench) mode: Mode,
    /// What was opened, the innermost last: a view of projects opens a project.
    pub(in crate::workbench) open: Vec<Opened>,
    /// The projects and the views of the list that is shown; none while they are read.
    pub(in crate::workbench) projects: Option<Vec<Project>>,
    pub(in crate::workbench) views: Option<Vec<View>>,
    search: Option<(Entity<InputState>, Subscription)>,
    /// What the projects are searched for.
    term: String,
}

/// The identifier of an issue that a branch is named after, as `en-12-fix-it` or `me/EN-12`.
fn identifier_of_branch(branch: &str) -> Option<String> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|/)([a-z][a-z0-9]*-\d+)(?:$|[-_/])").expect("a pattern")
    });
    Some(KEY.captures(branch)?[1].to_uppercase())
}

impl Workbench {
    /// Whether there is a Linear whose issues are listed.
    pub(super) fn linear_listed(&self) -> bool {
        self.settings.integrations.sources.linear
            && self.tracker_variables()("ORCXIDE_LINEAR_API_KEY").is_some()
    }

    /// What is asked of Linear for what is shown.
    pub(super) fn linear_ask(&self) -> Ask {
        let linear = &self.review.linear;
        match (linear.open.last(), linear.mode) {
            (Some(Opened::Project(project)), _) => Ask::ProjectIssues(project.id.clone()),
            (Some(Opened::View(view)), _) if view.of_projects => Ask::ViewProjects(view.id.clone()),
            (Some(Opened::View(view)), _) => Ask::ViewIssues(view.id.clone()),
            (None, Mode::Issues) => Ask::Preset(self.review.preset),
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

    /// Put what Linear answered where it is shown, and give its issues.
    pub(super) fn take_linear(&mut self, got: Got) -> Vec<Ticket> {
        match got {
            Got::Tickets(tickets) => return tickets,
            Got::Projects(projects) => self.review.linear.projects = Some(projects),
            Got::Views(views) => self.review.linear.views = Some(views),
        }
        Vec::new()
    }

    /// Ask anew after what is shown changed.
    fn linear_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.review.linear.projects = None;
        self.review.linear.views = None;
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
        self.review.linear.open.push(opened);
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
                        .children(web),
                )
                .children((!description.is_empty()).then(|| {
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(description.clone())
                })),
        )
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
        let note = |text: &'static str| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr(text))
                .into_any_element()
        };
        let rows: Vec<AnyElement> = if shows_projects {
            match &linear.projects {
                None => vec![note("Asking…")],
                Some(projects) if projects.is_empty() => vec![note("No projects found")],
                Some(projects) => Self::project_rows(projects, cx)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect(),
            }
        } else if top && linear.mode == Mode::Views {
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
        };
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
                ),
        )
    }
}
