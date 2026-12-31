// The setup guide is ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/feature-education/explore/feature-wall-setup-steps.ts
//   src/renderer/src/components/setup-guide/SetupGuideModal.tsx, SetupGuideSidebarEntry.tsx,
//   SetupGuideSidebarEntryBody.tsx
//   src/renderer/src/components/feature-wall/setup/FeatureWallSetupChecklist.tsx, FeatureWallSetupWorkflowActions.tsx,
//   feature-wall-setup-progress.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The setup guide: what is left to set up, how far one is, and the way to each step. It is opened from its row in the
//! sidebar, which shows the progress until all is done or it is hidden, and from the help menu.

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::AGENTS;

use super::dialog::button;
use super::settings::Section;
use super::{Overlay, Workbench};
use crate::cli::bundled::{self, Action, BUNDLED};
use crate::education::{self, Education};
use crate::i18n::{tr, trf};

/// The steps, in the order they are listed: those of the setup, then the milestones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Notifications,
    DefaultAgent,
    Skills,
    TaskSources,
    SetupScript,
    TwoRepositories,
    TwoWorktrees,
    Browser,
}

impl Step {
    pub(super) const ALL: [Self; 8] = [
        Self::Notifications,
        Self::DefaultAgent,
        Self::Skills,
        Self::TaskSources,
        Self::SetupScript,
        Self::TwoRepositories,
        Self::TwoWorktrees,
        Self::Browser,
    ];
    /// How many of them are of the setup; the others are milestones.
    const SETUP: usize = 6;

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Notifications => "notifications",
            Self::DefaultAgent => "default-agent",
            Self::Skills => "agent-capabilities",
            Self::TaskSources => "task-sources",
            Self::SetupScript => "setup-script",
            Self::TwoRepositories => "add-two-repos",
            Self::TwoWorktrees => "two-worktrees",
            Self::Browser => "browser",
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Notifications => "Turn on notifications",
            Self::DefaultAgent => "Choose your default agent",
            Self::Skills => "Give agents orcxide skills",
            Self::TaskSources => "Connect integrations",
            Self::SetupScript => "Automate workspace setup",
            Self::TwoRepositories => "Start work in multiple repos",
            Self::TwoWorktrees => "Work on two tasks at once",
            Self::Browser => "Use orcxide's browser",
        }
    }

    const fn description(self) -> &'static str {
        match self {
            Self::Notifications => {
                "Know the moment an agent finishes, needs attention, or gets blocked."
            }
            Self::DefaultAgent => {
                "Start new work faster with your preferred agent already selected."
            }
            Self::Skills => {
                "Install the skills agents use to drive orcxide's browser, control your computer, and coordinate multi-step work."
            }
            Self::TaskSources => {
                "Start an agent from a task in one click and keep PR status in view."
            }
            Self::SetupScript => {
                "Run install and setup commands automatically so every new worktree is ready for agents."
            }
            Self::TwoRepositories => {
                "Bring your key repos into orcxide so you can start agent work without hunting for folders."
            }
            Self::TwoWorktrees => {
                "Work in 2 different worktrees at once. Each one is isolated (even in the same project). Perfect for working on 2 features at once."
            }
            Self::Browser => {
                "Browse your web app without leaving orcxide. Grab any element and send its exact source and styles to an agent with one click."
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Guidance {
    /// Where it is kept what was put away and shown; without one nothing is offered by itself.
    file: Option<PathBuf>,
    pub(super) kept: Education,
    /// Whether the skills that orcxide brings for its agents are there.
    pub(super) skills: bool,
    /// The card that says that the hooks of agents are on is shown.
    pub(super) hooks_card: bool,
    /// Orchestration is being set up in a dialog over the window.
    pub(super) orchestration_dialog: bool,
    /// The window was opened by someone who had not been through the first start; unknown until it is asked.
    pub(super) first_start: Option<bool>,
    /// The step that is looked at; the first that is left when none was chosen.
    chosen: Option<Step>,
}

impl Guidance {
    /// Whether there is a file in which what was shown is remembered.
    pub(super) const fn kept_somewhere(&self) -> bool {
        self.file.is_some()
    }
}

impl Workbench {
    /// Offer the guidance, and remember in `file` what was put away.
    pub fn set_education_file(
        &mut self,
        file: Option<PathBuf>,
        _: &Window,
        cx: &mut Context<Self>,
    ) {
        self.guide.setup.kept = file.as_deref().map_or_default(education::load);
        self.guide.setup.file = file;
        self.classify_tours();
        self.look_for_skills();
        self.offer_hooks_card();
        if self.guide.setup.file.is_some() && !self.guide.setup.kept.checklist_hidden {
            self.check_clients(false, cx);
        }
        cx.notify();
    }

    /// Tours are for those who begin with the first start: it is said once, when it is first known.
    pub(super) fn offer_tours_to(&mut self, first: bool) {
        self.guide.setup.first_start = Some(first);
        self.classify_tours();
    }

    fn classify_tours(&mut self) {
        let setup = &self.guide.setup;
        if let (Some(first), Some(_), None) =
            (setup.first_start, &setup.file, setup.kept.tours_offered)
        {
            self.remember_guidance(|kept| kept.tours_offered = Some(first));
        }
    }

    /// Change what is remembered of the guidance, and write it.
    pub(super) fn remember_guidance(&mut self, change: impl FnOnce(&mut Education)) {
        let mut changed = self.guide.setup.kept.clone();
        change(&mut changed);
        if changed == self.guide.setup.kept {
            return;
        }
        self.guide.setup.kept = changed;
        if let Some(file) = &self.guide.setup.file
            && let Err(error) = education::save(file, &self.guide.setup.kept)
        {
            self.sidebar.report(error.to_string());
        }
    }

    pub(super) fn note_browser_used(&mut self) {
        if self.guide.setup.file.is_some() {
            self.remember_guidance(|kept| kept.browser_used = true);
        }
    }

    /// Whether the skill for the command line and the one for orchestration are in a directory of skills.
    pub(super) fn look_for_skills(&mut self) {
        let Some(roots) = &self.skill_roots else {
            self.guide.setup.skills = false;
            return;
        };
        let directories = [roots.shared.clone(), roots.claude.clone()];
        self.guide.setup.skills = ["orcxide-cli", "orchestration"].iter().all(|&name| {
            let skill: Vec<_> = BUNDLED.iter().filter(|s| s.name == name).collect();
            bundled::plan(&skill, &directories)
                .iter()
                .any(|place| place.action != Action::Install)
        });
    }

    pub(super) fn step_done(&self, step: Step) -> bool {
        let projects = &self.sidebar.projects;
        match step {
            Step::Notifications => {
                self.notifications.enabled && self.notifications.kinds.agent_task_complete
            }
            Step::DefaultAgent => !self.agents.default.is_empty(),
            Step::Skills => self.guide.setup.skills,
            Step::TaskSources => self.task_source_connected() == Some(true),
            Step::SetupScript => projects.iter().any(|project| {
                let setup = project.repository.settings.setup.as_deref();
                setup.is_some_and(|script| !script.trim().is_empty())
            }),
            Step::TwoRepositories => projects.iter().filter(|p| !p.repository.folder).count() >= 2,
            Step::TwoWorktrees => projects.iter().any(|project| {
                let beside = |w: &orcxide_core::Worktree| {
                    !w.bare && !w.missing && w.path != project.repository.path
                };
                project.worktrees.iter().any(beside)
            }),
            Step::Browser => self.guide.setup.kept.browser_used,
        }
    }

    /// How many of the steps of the setup guide are done, while some are left.
    pub(super) fn milestones(&self) -> Option<(usize, usize)> {
        let (done, total) = (self.steps_done(), Step::ALL.len());
        (done < total).then_some((done, total))
    }

    fn steps_done(&self) -> usize {
        Step::ALL.iter().filter(|&&s| self.step_done(s)).count()
    }

    /// Open the guide, at `step` or at the first that is left.
    pub(super) fn show_setup_guide(
        &mut self,
        step: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.guide.setup.chosen = step;
        self.look_for_skills();
        self.check_clients(false, cx);
        self.overlay = Some(Overlay::SetupGuide);
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    fn close_setup_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::SetupGuide) {
            self.overlay = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    fn hide_checklist(&mut self, cx: &mut Context<Self>) {
        self.remember_guidance(|kept| kept.checklist_hidden = true);
        cx.notify();
    }

    /// The row of the sidebar that opens the guide and shows how far one is, until all is done or it is hidden.
    pub(super) fn checklist_entry(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.guide.setup.file.is_none()
            || self.guide.setup.kept.checklist_hidden
            || self.task_source_connected().is_none()
        {
            return None;
        }
        let done = self.steps_done();
        if done >= Step::ALL.len() {
            return None;
        }
        let workbench = cx.weak_entity();
        let row = div()
            .id("checklist")
            .debug_selector(|| "checklist".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h_8()
            .mx_2()
            .px_2()
            .rounded_lg()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(ring(done))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(tr("Onboarding checklist")),
            )
            .child(
                div()
                    .id("checklist-hide")
                    .debug_selector(|| "checklist-hide".to_owned())
                    .px_1()
                    .text_xs()
                    .child(tr("Hide"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.hide_checklist(cx);
                    })),
            )
            .on_click(cx.listener(|this, _, window, cx| this.show_setup_guide(None, window, cx)))
            .context_menu(move |menu, _, _| {
                let workbench = workbench.clone();
                menu.item(
                    PopupMenuItem::new(tr("Hide from sidebar")).on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, Self::hide_checklist);
                    }),
                )
            });
        Some(row.into_any_element())
    }

    fn step_rows(&self, active: Step, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let row = |(at, &step): (usize, &Step)| {
            let done = self.step_done(step);
            let selector = format!("setup-step-{}", step.id());
            let mark = if done {
                "✓".to_owned()
            } else {
                (at + 1).to_string()
            };
            div()
                .id(("setup-step", at))
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .py_1p5()
                .rounded_md()
                .cursor_pointer()
                .when(step == active, |row| row.bg(cx.theme().accent))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size_5()
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .text_xs()
                        .when(done, |mark| {
                            mark.bg(cx.theme().foreground)
                                .text_color(cx.theme().background)
                        })
                        .child(mark),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(done && step != active, |name| name.text_color(muted))
                        .child(tr(step.name())),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.guide.setup.chosen = Some(step);
                    cx.notify();
                }))
        };
        let section = |title: &'static str, steps: &[Step], from: usize| {
            let done = steps.iter().filter(|&&s| self.step_done(s)).count();
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .px_2()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(tr(title))
                        .child(format!("{done}/{}", steps.len())),
                )
                .children(
                    steps
                        .iter()
                        .enumerate()
                        .map(|(at, step)| row((from + at, step))),
                )
        };
        let (setup, milestones) = Step::ALL.split_at(Step::SETUP);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section("Setup", setup, 0))
            .child(section("Milestones", milestones, Step::SETUP))
    }

    fn notification_actions(&self, cx: &Context<Self>) -> Div {
        let turn = (!self.step_done(Step::Notifications)).then(|| {
            act("setup-notify", "Turn on notifications", cx).on_click(cx.listener(
                |this, _, window, cx| {
                    for key in [
                        "notifications.enabled",
                        "notifications.kinds.agent_task_complete",
                    ] {
                        this.put_setting(key, Some(true.into()), window, cx);
                    }
                    this.overlay_focus.focus(window, cx);
                },
            ))
        });
        let test = act("setup-test", "Send test notification", cx)
            .on_click(cx.listener(|this, _, window, cx| this.send_test_notification(window, cx)));
        let settings = act("setup-notification-settings", "View in settings", cx).on_click(
            cx.listener(|this, _, window, cx| {
                this.open_settings_at(Section::Notifications, window, cx);
            }),
        );
        row(turn.into_iter().chain([test, settings]).collect())
    }

    /// The installed agents, the default one filled.
    fn agent_actions(&self, cx: &Context<Self>) -> Div {
        let installed = self.detected_agents();
        if installed.is_empty() {
            return div().text_color(cx.theme().muted_foreground).child(tr(
                "No agents detected on your PATH. Pick one to install later, or continue with a blank terminal.",
            ));
        }
        let chips = AGENTS
            .iter()
            .filter(|agent| installed.contains(&agent.id))
            .map(|agent| {
                let id = agent.id;
                button(
                    SharedString::from(format!("setup-agent-{id}")),
                    agent.name,
                    self.agents.default == id,
                    cx,
                )
                .debug_selector(move || format!("setup-agent-{id}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.put_setting("agents.default", Some(id.into()), window, cx);
                    this.overlay_focus.focus(window, cx);
                }))
            });
        div().flex().flex_wrap().gap_2().children(chips)
    }

    fn step_action(&self, step: Step, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        match step {
            Step::Notifications => self.notification_actions(cx),
            Step::DefaultAgent => self.agent_actions(cx),
            Step::Skills => {
                let label = if self.guide.setup.skills {
                    "Installed"
                } else {
                    "Install skills"
                };
                row(vec![act("setup-skills", label, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.install_bundled(window, cx);
                        this.overlay_focus.focus(window, cx);
                    },
                ))])
            }
            Step::TaskSources => row(vec![
                act("setup-integrations", "Connect integrations", cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.open_settings_at(Section::Integrations, window, cx);
                        this.check_integrations(window, cx);
                    },
                )),
            ]),
            Step::SetupScript => {
                let first = self
                    .sidebar
                    .projects
                    .iter()
                    .find(|p| !p.repository.folder)
                    .map(|p| p.repository.path.clone());
                let Some(repository) = first else {
                    return div().text_color(muted).child(tr(
                        "Add a git project first, then configure the setup script for that repository.",
                    ));
                };
                // That of the workspace that is shown, when it is one.
                let repository = self
                    .sidebar
                    .repository_of(self.workspace().path.as_ref())
                    .unwrap_or(repository);
                row(vec![act("setup-script", "View in settings", cx).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.close_setup_guide(window, cx);
                        this.edit_project(repository.clone(), window, cx);
                    }),
                )])
            }
            Step::TwoRepositories => {
                row(vec![act("setup-add-project", "Add project", cx).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.close_setup_guide(window, cx);
                        this.ask_repository(window, cx);
                    }),
                )])
            }
            Step::TwoWorktrees => {
                let any = !self.sidebar.projects.is_empty();
                let label = if any { "Try it out" } else { "Add project" };
                row(vec![act("setup-worktree", label, cx).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.close_setup_guide(window, cx);
                        if this.sidebar.projects.is_empty() {
                            this.ask_repository(window, cx);
                        } else {
                            this.new_worktree(window, cx);
                        }
                    }),
                )])
            }
            Step::Browser => row(vec![act("setup-browser", "Try it out", cx).on_click(
                cx.listener(|this, _, window, cx| {
                    this.close_setup_guide(window, cx);
                    this.toggle_browser(window, cx);
                }),
            )]),
        }
    }

    fn guide_header(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let hide = (!self.guide.setup.kept.checklist_hidden).then(|| {
            button("setup-hide", tr("Hide checklist"), false, cx)
                .debug_selector(|| "setup-hide".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.hide_checklist(cx);
                    this.close_setup_guide(window, cx);
                }))
        });
        let close = button("setup-close", tr("Close"), false, cx)
            .debug_selector(|| "setup-close".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.close_setup_guide(window, cx)));
        div()
            .flex()
            .flex_none()
            .items_start()
            .gap_3()
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Getting started")),
                    )
                    .child(div().text_color(theme.muted_foreground).child(tr(
                        "Finish the core workflows that make orcxide useful for parallel agent work.",
                    ))),
            )
            .child(ring(self.steps_done()))
            .children(hide)
            .child(close)
    }

    /// The step that is looked at, with its buttons.
    fn guide_detail(&self, active: Step, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let done = self.step_done(active);
        div()
            .id("setup-detail")
            .debug_selector(move || format!("setup-detail-{}", active.id()))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .pl_6()
            .border_l_1()
            .border_color(theme.border)
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(active.name())),
                    )
                    .children(done.then(|| {
                        div()
                            .debug_selector(|| "setup-done".to_owned())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("✓ {}", tr("Done")))
                    })),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(tr(active.description())),
            )
            .child(div().pt_3().child(self.step_action(active, cx)))
    }

    /// The guide, over the whole window.
    pub(super) fn setup_guide_view(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let active = self.guide.setup.chosen.unwrap_or_else(|| {
            let left = Step::ALL.into_iter().find(|&step| !self.step_done(step));
            left.unwrap_or(Step::ALL[0])
        });
        let card = div()
            .id("setup-guide")
            .debug_selector(|| "setup-guide".to_owned())
            .track_focus(&self.overlay_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_setup_guide(window, cx);
                }
            }))
            .w_full()
            .max_w(px(920.))
            .h_full()
            .max_h(px(640.))
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .child(self.guide_header(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(
                        div()
                            .id("setup-steps")
                            .w(px(280.))
                            .flex_none()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(self.step_rows(active, cx)),
                    )
                    .child(self.guide_detail(active, cx)),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .occlude()
            .bg(hsla(0., 0., 0., 0.4))
            .child(card)
    }
}

/// A button of a step; the id is also its name in tests.
fn act(id: &'static str, label: &'static str, cx: &App) -> Stateful<Div> {
    button(id, tr(label), false, cx).debug_selector(move || id.to_owned())
}

fn row(children: Vec<Stateful<Div>>) -> Div {
    div().flex().gap_2().children(children)
}

/// How many of the steps are done, as a ring.
fn ring(done: usize) -> Stateful<Div> {
    let total = Step::ALL.len();
    let part = |count: usize| f32::from(u8::try_from(count).unwrap_or(u8::MAX));
    let said = trf("{} of {}", &[&done.to_string(), &total.to_string()]);
    div()
        .id("setup-ring")
        .flex_none()
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(said.clone()).build(window, cx)
        })
        .child(
            ProgressCircle::new("setup-progress")
                .xsmall()
                .value(100. * part(done) / part(total)),
        )
}
