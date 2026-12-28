//! The form of a new project of Linear, in place of the list.
//!
//! The fields and the words follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/creation/ProjectDialog.tsx`, `ProjectFields.tsx`,
//! `use-task-page-linear-creation-state.ts` and `use-task-page-linear-project-creation.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::tasks::linear::{Mode, Opened};
use super::write::Field;
use crate::github::linear_browse::{self, NewProject as Draft, Project};
use crate::github::new_ticket::{self, Options};
use crate::github::tickets::{Choice, PRIORITIES};
use crate::github::trackers::Tracker;
use crate::i18n::{tr, trf};

/// The new project that is being written.
pub(super) struct ProjectForm {
    /// The teams, and the people and labels of the chosen one.
    options: Option<Options>,
    /// What was chosen; the texts stay in their fields.
    draft: Draft,
    problem: Option<SharedString>,
    sending: bool,
    /// Tells the last question about the choices from those before.
    ticket: u64,
}

/// What a choice of the form sets.
#[derive(Debug, Clone)]
enum Pick {
    Team(String),
    Priority(u8),
    Lead(Option<String>),
    Member(String),
    Label(String),
}

/// The lines of the form, with what each says while it is empty.
const LINES: [(&str, &str); 4] = [
    ("name", "Project name"),
    ("summary", "Add a short summary..."),
    ("start", "Start date"),
    ("target", "Target date"),
];

fn toggle(all: &mut Vec<String>, one: String) {
    if all.contains(&one) {
        all.retain(|other| *other != one);
    } else {
        all.push(one);
    }
}

/// Whether a day was left out or is one.
fn is_day(typed: &str) -> bool {
    typed.is_empty() || typed.parse::<jiff::civil::Date>().is_ok()
}

impl Workbench {
    pub(super) fn new_linear_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (name, placeholder) in LINES {
            let field = Field::NewProject(name);
            if self.review.lines.contains_key(&field) {
                continue;
            }
            let input = cx.new(|cx| {
                let shown = if matches!(name, "start" | "target") {
                    format!("{} (YYYY-MM-DD)", tr(placeholder))
                } else {
                    tr(placeholder).to_owned()
                };
                InputState::new(window, cx).placeholder(shown)
            });
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.create_linear_project(window, cx);
                }
            })
            .detach();
            self.review.lines.insert(field, input);
        }
        let content = Field::NewProject("content");
        self.review.texts.entry(content).or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(8, 16)
                    .placeholder(tr(
                        "Write a description, project brief, or collect ideas...",
                    ))
            });
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.create_linear_project(window, cx);
                }
            })
            .detach();
            input
        });
        // The texts of a form that was left are there again; the choices start anew.
        for name in ["start", "target"] {
            if let Some(input) = self.review.lines.get(&Field::NewProject(name)) {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        if let Some(input) = self.review.lines.get(&Field::NewProject("name")) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.review.said = None;
        self.review.linear_form = Some(ProjectForm {
            options: None,
            draft: Draft::default(),
            problem: None,
            sending: false,
            ticket: 0,
        });
        self.read_teams(None, window, cx);
    }

    /// Ask for the teams, and who and which labels one of them has.
    fn read_teams(&mut self, team: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let env = self.tracker_variables();
        let Some(new) = &mut self.review.linear_form else {
            return;
        };
        new.ticket = ticket;
        new.problem = Some(tr("Asking…").into());
        cx.notify();
        let asking = cx.background_spawn(async move {
            new_ticket::options(Tracker::Linear, team.as_deref(), None, &env)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                let new = this.review.linear_form.as_mut();
                let Some(new) = new.filter(|new| new.ticket == ticket) else {
                    return;
                };
                match found {
                    Ok(options) => {
                        new.problem = None;
                        new.draft.team.clone_from(&options.place);
                        new.options = Some(options);
                    }
                    Err(error) => new.problem = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_for_project(&mut self, pick: Pick, window: &Window, cx: &mut Context<Self>) {
        let Some(new) = &mut self.review.linear_form else {
            return;
        };
        let draft = &mut new.draft;
        match pick {
            Pick::Team(team) => {
                // Who leads, who is in it and its labels are of the team before.
                draft.lead = None;
                draft.members.clear();
                draft.labels.clear();
                draft.team.clone_from(&team);
                return self.read_teams(Some(team), window, cx);
            }
            Pick::Priority(priority) => draft.priority = priority,
            Pick::Lead(lead) => draft.lead = lead,
            Pick::Member(member) => toggle(&mut draft.members, member),
            Pick::Label(label) => toggle(&mut draft.labels, label),
        }
        cx.notify();
    }

    pub(super) fn create_linear_project(&mut self, window: &Window, cx: &mut Context<Self>) {
        let env = self.tracker_variables();
        let Some(new) = &self.review.linear_form else {
            return;
        };
        if new.options.is_none() || new.sending || new.draft.team.is_empty() {
            return;
        }
        let mut draft = new.draft.clone();
        let written = |name: &'static str| {
            let typed = self.written(&Field::NewProject(name), cx);
            typed.trim().to_owned()
        };
        draft.name = written("name");
        draft.summary = written("summary");
        draft.content = written("content");
        draft.start = written("start");
        draft.target = written("target");
        if draft.name.is_empty() {
            return;
        }
        let dated = is_day(&draft.start) && is_day(&draft.target);
        if let Some(new) = &mut self.review.linear_form {
            new.sending = dated;
            new.problem = Some(if dated {
                tr("Creating…").into()
            } else {
                tr("Enter a date as YYYY-MM-DD").into()
            });
        }
        cx.notify();
        if !dated {
            return;
        }
        let sending =
            cx.background_spawn(async move { linear_browse::create_project(&draft, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let made = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.linear_project_created(made, window, cx);
            });
        })
        .detach();
    }

    fn linear_project_created(
        &mut self,
        made: Result<Project, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = match made {
            Ok(project) => project,
            Err(error) => {
                if let Some(new) = &mut self.review.linear_form {
                    new.sending = false;
                    new.problem = Some(error.into());
                }
                return cx.notify();
            }
        };
        let fields = LINES.map(|(name, _)| name).into_iter().chain(["content"]);
        for name in fields {
            let field = Field::NewProject(name);
            if let Some(input) = self.review.lines.get(&field) {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
            if let Some(input) = self.review.texts.get(&field) {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        let said = trf("Created {}", &[&project.name]);
        // Whoever has left the form is not taken to the project.
        if self.review.linear_form.take().is_some() {
            self.review.linear.mode = Mode::Projects;
            self.review.linear.open.clear();
            self.keep_linear(cx);
            self.open_in_linear(Opened::Project(project), window, cx);
        }
        self.review.said = Some(said.into());
        cx.notify();
    }

    fn close_linear_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.linear_form = None;
        self.review.said = None;
        self.focus_active(window, cx);
    }

    /// Team, priority, lead, members and labels.
    fn linear_project_choices(draft: &Draft, options: &Options, cx: &Context<Self>) -> Div {
        let team = options
            .places
            .iter()
            .find(|one| one.id == draft.team)
            .map_or_else(|| tr("Select team").to_owned(), |one| one.name.clone());
        let teams = options
            .places
            .iter()
            .map(|one| {
                (
                    one.name.clone(),
                    one.id == draft.team,
                    Pick::Team(one.id.clone()),
                )
            })
            .collect();
        let priorities = (0..)
            .zip(PRIORITIES)
            .map(|(at, name)| {
                (
                    tr(name).to_owned(),
                    at == draft.priority,
                    Pick::Priority(at),
                )
            })
            .collect();
        let priority = PRIORITIES
            .get(usize::from(draft.priority))
            .copied()
            .unwrap_or_default();
        let lead = options
            .people
            .iter()
            .find(|one| Some(&one.id) == draft.lead.as_ref())
            .map_or_else(|| tr("No lead").to_owned(), |one| one.name.clone());
        let leads = std::iter::once((
            tr("No lead").to_owned(),
            draft.lead.is_none(),
            Pick::Lead(None),
        ))
        .chain(options.people.iter().map(|one| {
            let on = draft.lead.as_ref() == Some(&one.id);
            (one.name.clone(), on, Pick::Lead(Some(one.id.clone())))
        }))
        .collect();
        let many = |all: &[Choice], chosen: &[String], to: fn(String) -> Pick| {
            all.iter()
                .map(|one| {
                    (
                        one.name.clone(),
                        chosen.contains(&one.id),
                        to(one.id.clone()),
                    )
                })
                .collect::<Vec<_>>()
        };
        let counted = |count: usize, counted: &'static str, none: &'static str| {
            if count == 0 {
                tr(none).to_owned()
            } else {
                trf(counted, &[&count.to_string()])
            }
        };
        let chooser = |id: &'static str, name: &'static str, now: String, choices| {
            Self::chooser(id, tr(name), now, choices, Self::pick_for_project, cx)
        };
        let labels = if options.labels.is_empty() {
            div().child(tr("No labels"))
        } else {
            chooser(
                "new-project-labels",
                "Labels",
                counted(draft.labels.len(), "{} labels", "Labels"),
                many(&options.labels, &draft.labels, Pick::Label),
            )
        };
        div()
            .flex()
            .flex_wrap()
            .gap_3()
            .child(chooser("new-project-team", "Team", team, teams))
            .child(chooser(
                "new-project-priority",
                "Priority",
                tr(priority).to_owned(),
                priorities,
            ))
            .child(chooser("new-project-lead", "Lead", lead, leads))
            .child(chooser(
                "new-project-members",
                "Members",
                counted(draft.members.len(), "{} members", "Members"),
                many(&options.people, &draft.members, Pick::Member),
            ))
            .child(labels)
    }

    pub(super) fn linear_project_view(&self, new: &ProjectForm, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let line = |name: &'static str| self.review.lines.get(&Field::NewProject(name));
        let content = self.review.texts.get(&Field::NewProject("content"));
        div()
            .id("new-project")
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
                    .child(button("new-project-back", tr("Back"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_linear_project(window, cx)),
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("New Linear project")),
                    ),
            )
            .child(
                div()
                    .text_color(muted)
                    .child(tr("Create a Linear project for the selected team.")),
            )
            .children(new.problem.clone())
            .children(line("name").map(Input::new))
            .children(line("summary").map(Input::new))
            .children(
                new.options
                    .as_ref()
                    .map(|options| Self::linear_project_choices(&new.draft, options, cx)),
            )
            .child(
                div().flex().flex_wrap().gap_2().children(
                    ["start", "target"]
                        .map(|name| div().w(px(240.)).children(line(name).map(Input::new))),
                ),
            )
            .children(content.map(Textarea::new))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(muted)
                            .child(trf("{} to submit.", &["Ctrl+Enter"])),
                    )
                    .child(
                        button("new-project-create", tr("Create project"), true, cx)
                            .debug_selector(|| "new-project-create".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_linear_project(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
