// The contextual tours are ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/feature-education/contextual-tours/contextual-tours.ts
//   src/renderer/src/components/contextual-tours/contextual-tour-gate.ts, ContextualTourOverlaySurface.tsx,
//   ContextualTourProgressDots.tsx, use-contextual-tour.ts
//   src/renderer/src/app-shell/startup/use-onboarding-and-feature-tips.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Contextual tours: a small card beside the parts of a surface the first time it is shown, for those who began with
//! the first start. A tour is shown once, one in a run of the window, and never over what is asked.
//!
//! What a step is about says where it is by an [`anchor`](Workbench::tour_anchor) inside it, which is measured in
//! each frame.

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::dialog::button;
use super::shortcuts::hint;
use super::sidebar::Question;
use super::{Direction, Overlay, SplitRight, Workbench};
use crate::i18n::{tr, trf};

/// The parts of the window that a step can be about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum TourTarget {
    BoardColumns,
    BoardDone,
    NewTab,
    SplitPane,
    NewWorktree,
    Annotate,
    BrowserMenu,
    TaskModes,
    TaskFilter,
    TaskStart,
    AutomationAdd,
    AutomationRuns,
    FloatingPanel,
    CreationProject,
    CreationName,
    CreationAgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    Right,
    Bottom,
    Left,
}

struct Step {
    title: &'static str,
    /// `{}` stands for the key that splits a terminal.
    body: &'static str,
    target: TourTarget,
    placement: Placement,
    /// Ring what it is about.
    ringed: bool,
}

const fn step(
    title: &'static str,
    body: &'static str,
    target: TourTarget,
    placement: Placement,
) -> Step {
    Step {
        title,
        body,
        target,
        placement,
        ringed: false,
    }
}

const fn ringed(mut step: Step) -> Step {
    step.ringed = true;
    step
}

use Placement::{Bottom, Left, Right};

const CREATION: [Step; 3] = [
    step(
        "Pick a project",
        "Each task gets its own worktree and branch.",
        TourTarget::CreationProject,
        Right,
    ),
    step(
        "Name your workspace",
        "Link an issue or PR, or leave blank to auto-name.",
        TourTarget::CreationName,
        Right,
    ),
    step(
        "Choose an agent",
        "Opens when this worktree is created.",
        TourTarget::CreationAgent,
        Right,
    ),
];

const FLOATING: [Step; 2] = [
    step(
        "Run an agent across every repo",
        "Agents here run in any folder you choose. Point one at the directory above your services to work across all your repos at once.",
        TourTarget::FloatingPanel,
        Left,
    ),
    step(
        "Or use it as a scratchpad",
        "Open agents and terminals without cluttering your current workspace.",
        TourTarget::FloatingPanel,
        Left,
    ),
];

const BOARD: [Step; 2] = [
    step(
        "Plan work on the board",
        "Use the board when you want to see workspaces by status instead of by project.",
        TourTarget::BoardColumns,
        Bottom,
    ),
    step(
        "Move work through lanes",
        "Drag workspaces between lanes as their status changes.",
        TourTarget::BoardDone,
        Left,
    ),
];

const BROWSER: [Step; 2] = [
    step(
        "Mark design feedback in place",
        "Annotate elements and send those notes to an agent.",
        TourTarget::Annotate,
        Bottom,
    ),
    step(
        "Stay logged in",
        "Bring your existing logins into orcxide to stay signed in immediately.",
        TourTarget::BrowserMenu,
        Bottom,
    ),
];

const TASKS: [Step; 3] = [
    step(
        "Choose the work source",
        "Switch between connected providers and project filters without changing pages.",
        TourTarget::TaskModes,
        Right,
    ),
    step(
        "Filter to the work you need",
        "Use presets and search to narrow issues, reviews, merge requests, or tasks.",
        TourTarget::TaskFilter,
        Bottom,
    ),
    step(
        "Start from work items",
        "Use Start or Open on a task, issue, review, or merge request to bring its context into a workspace.",
        TourTarget::TaskStart,
        Bottom,
    ),
];

const AUTOMATIONS: [Step; 2] = [
    step(
        "What is an automation?",
        "Automations run agent work on a schedule. Add an automation by clicking this button.",
        TourTarget::AutomationAdd,
        Bottom,
    ),
    step(
        "Find the results",
        "Runs show when automations ran, what happened, and where to inspect their output.",
        TourTarget::AutomationRuns,
        Bottom,
    ),
];

const SESSIONS: [Step; 3] = [
    ringed(step(
        "New agents start here",
        "Click + to start an agent, a terminal, or a browser tab.",
        TourTarget::NewTab,
        Bottom,
    )),
    step(
        "Split a terminal pane",
        "Open a second terminal pane with {}, or right-click the pane for split options.",
        TourTarget::SplitPane,
        Bottom,
    ),
    ringed(step(
        "Start another task in parallel",
        "Each worktree gets its own branch, so parallel work stays separate.",
        TourTarget::NewWorktree,
        Right,
    )),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tour {
    Creation,
    Floating,
    Board,
    Browser,
    Tasks,
    Automations,
    Sessions,
}

impl Tour {
    const ALL: [Self; 7] = [
        Self::Creation,
        Self::Floating,
        Self::Board,
        Self::Browser,
        Self::Tasks,
        Self::Automations,
        Self::Sessions,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::Creation => "workspace-creation",
            Self::Floating => "floating-workspace",
            Self::Board => "workspace-board",
            Self::Browser => "browser",
            Self::Tasks => "tasks",
            Self::Automations => "automations",
            Self::Sessions => "workspace-agent-sessions",
        }
    }

    /// The first of them has to be there for the tour to start.
    const fn steps(self) -> &'static [Step] {
        match self {
            Self::Creation => &CREATION,
            Self::Floating => &FLOATING,
            Self::Board => &BOARD,
            Self::Browser => &BROWSER,
            Self::Tasks => &TASKS,
            Self::Automations => &AUTOMATIONS,
            Self::Sessions => &SESSIONS,
        }
    }
}

type Measured = HashMap<TourTarget, Bounds<Pixels>>;

#[derive(Default)]
pub(super) struct Tours {
    /// Where the targets are, as they are being measured in this frame.
    measuring: Rc<RefCell<Measured>>,
    /// Where they were in the frame before.
    measured: Rc<Measured>,
    /// The tour that is shown, and the step of it.
    pub(super) active: Option<(Tour, usize)>,
    /// One was shown in this run of the window.
    used: bool,
}

impl Workbench {
    /// To be put into what a step is about, which it covers without taking anything from it.
    pub(super) fn tour_anchor(&self, target: TourTarget) -> impl IntoElement + use<> {
        let measuring = Rc::clone(&self.guide.tours.measuring);
        canvas(
            move |bounds, _, _| {
                measuring.borrow_mut().insert(target, bounds);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The last of a frame: draw again when the targets are not where the frame took them to be.
    pub(super) fn tour_settle(&self) -> impl IntoElement + use<> {
        let measuring = Rc::clone(&self.guide.tours.measuring);
        let measured = Rc::clone(&self.guide.tours.measured);
        let watched = self.tours_wanted();
        canvas(
            move |_, window, _| {
                if watched && *measuring.borrow() != *measured {
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0()
    }

    fn tours_wanted(&self) -> bool {
        self.guide.tours.active.is_some()
            || !self.guide.tours.used && self.guide.setup.kept.tours_offered == Some(true)
    }

    /// Whether something is over the window that a tour does not speak over.
    fn tour_blocked(&self, tour: Tour) -> bool {
        let asked = self.sidebar.field.as_ref();
        let creating = asked.is_some_and(|f| matches!(f.question, Question::Worktree(_)));
        if tour == Tour::Creation {
            return !creating;
        }
        asked.is_some()
            || self.confirmation.is_some()
            || self.palette.is_some()
            || self.project_form.is_some()
            || self.guide.tips.open.is_some()
            || matches!(
                self.overlay,
                Some(
                    Overlay::Guide
                        | Overlay::SetupGuide
                        | Overlay::FeatureTour
                        | Overlay::StartPage
                )
            )
    }

    /// At the start of a frame: take what was measured, and start, keep or end a tour.
    pub(super) fn tour_advance(&mut self) {
        let measured = std::mem::take(&mut *self.guide.tours.measuring.borrow_mut());
        self.guide.tours.measured = Rc::new(measured);
        let measured = Rc::clone(&self.guide.tours.measured);
        if let Some((tour, at)) = self.guide.tours.active {
            if self.tour_blocked(tour) || !measured.contains_key(&tour.steps()[at].target) {
                self.guide.tours.active = None;
            }
            return;
        }
        if !self.tours_wanted() {
            return;
        }
        let agent_shown = self.tab().is_some_and(|tab| tab.agent.is_some());
        let found = Tour::ALL.into_iter().find(|&tour| {
            !self.guide.setup.kept.tours_seen.contains(tour.id())
                && !self.tour_blocked(tour)
                && (tour != Tour::Sessions || agent_shown)
                && measured.contains_key(&tour.steps()[0].target)
        });
        if let Some(tour) = found {
            self.guide.tours.active = Some((tour, 0));
            self.guide.tours.used = true;
            self.remember_guidance(|kept| {
                kept.tours_seen.insert(tour.id().to_owned());
            });
        }
    }

    /// Those of the steps whose targets are there.
    fn tour_steps_there(&self, tour: Tour) -> Vec<usize> {
        let measured = &self.guide.tours.measured;
        (0..tour.steps().len())
            .filter(|&at| measured.contains_key(&tour.steps()[at].target))
            .collect()
    }

    fn tour_go(&mut self, to: Option<usize>, cx: &mut Context<Self>) {
        if let Some((tour, _)) = self.guide.tours.active {
            self.guide.tours.active = to.map(|at| (tour, at));
        }
        cx.notify();
    }

    /// The dots of how far the tour is, and the buttons to move in it.
    fn tour_buttons(step: &Step, here: usize, visible: &[usize], cx: &Context<Self>) -> Div {
        let back = here.checked_sub(1).map(|i| visible[i]);
        let next = visible.get(here + 1).copied();
        let theme = cx.theme();
        let act = |id: &'static str, label: &'static str, primary: bool| {
            button(id, tr(label), primary, cx).debug_selector(move || id.to_owned())
        };
        let dots = (0..visible.len()).map(|dot| {
            div().size_1p5().rounded_full().bg(if dot == here {
                theme.foreground
            } else {
                theme.border
            })
        });
        let split = (step.target == TourTarget::SplitPane).then(|| {
            act("tour-split", "Split terminal", true).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.split(Direction::Right, window, cx);
                    this.tour_go(next, cx);
                },
            ))
        });
        let primary = split.unwrap_or_else(|| {
            let label = if next.is_some() { "Next" } else { "Finish" };
            act("tour-next", label, true)
                .on_click(cx.listener(move |this, _, _, cx| this.tour_go(next, cx)))
        });
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .pt_2()
            .text_xs()
            .child(div().flex().flex_1().gap_1().children(dots))
            .children(back.map(|back| {
                act("tour-back", "Back", false)
                    .on_click(cx.listener(move |this, _, _, cx| this.tour_go(Some(back), cx)))
            }))
            .child(primary)
    }

    /// The card of the step that is shown, beside what it is about.
    pub(super) fn tour_card(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (tour, at) = self.guide.tours.active?;
        let step = &tour.steps()[at];
        let target = *self.guide.tours.measured.get(&step.target)?;
        let visible = self.tour_steps_there(tour);
        let here = visible.iter().position(|&i| i == at)?;
        let body = if step.body.contains("{}") {
            trf(step.body, &[&hint(&SplitRight, cx)])
        } else {
            tr(step.body).to_owned()
        };
        let theme = cx.theme();
        let card = div()
            .id("tour")
            .debug_selector(move || format!("tour-{}-{at}", tour.id()))
            .occlude()
            .w(px(320.))
            .flex()
            .flex_col()
            .gap_1p5()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(step.title)),
                    )
                    .child(
                        div()
                            .id("tour-close")
                            .debug_selector(|| "tour-close".to_owned())
                            .px_1()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .child("✕")
                            .on_click(cx.listener(|this, _, _, cx| this.tour_go(None, cx))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(body),
            )
            .child(Self::tour_buttons(step, here, &visible, cx));
        let gap = px(8.);
        let (corner, position) = match step.placement {
            Placement::Right => (Anchor::TopLeft, point(target.right() + gap, target.top())),
            Placement::Bottom => (Anchor::TopLeft, point(target.left(), target.bottom() + gap)),
            Placement::Left => (Anchor::TopRight, point(target.left() - gap, target.top())),
        };
        let ring = step.ringed.then(|| {
            div()
                .absolute()
                .left(target.left())
                .top(target.top())
                .w(target.size.width)
                .h(target.size.height)
                .rounded_md()
                .border_2()
                .border_color(theme.ring)
        });
        let placed = anchored()
            .anchor(corner)
            .position(position)
            .snap_to_window_with_margin(gap)
            .child(card);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .when_some(ring, ParentElement::child)
                .child(deferred(placed).with_priority(2))
                .into_any_element(),
        )
    }
}
