// The editor of an automation, its fields, choices, defaults and templates follow Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/automations/authoring/AutomationEditorDialog.tsx
//   src/renderer/src/components/automations/authoring/AutomationEditorDialogHeader.tsx
//   src/renderer/src/components/automations/authoring/AutomationEditorDialogFooter.tsx
//   src/renderer/src/components/automations/authoring/AutomationEditorPromptSection.tsx
//   src/renderer/src/components/automations/authoring/AutomationEditorSettingsSidebar.tsx
//   src/renderer/src/components/automations/authoring/AutomationSchedulePicker.tsx
//   src/renderer/src/components/automations/authoring/AutomationTimeField.tsx
//   src/renderer/src/components/automations/authoring/AutomationCustomCronPanel.tsx
//   src/renderer/src/components/automations/authoring/automation-draft-model.ts
//   src/renderer/src/components/automations/authoring/automation-templates.ts
//   src/renderer/src/components/automations/authoring/AutomationTemplateEmptyState.tsx
//   src/renderer/src/components/automations/authoring/AutomationDraftDecision.tsx
//   src/renderer/src/components/automations/authoring/AutomationPrecheckFields.tsx
//   src/renderer/src/components/automations/authoring/AutomationMissedRunGraceField.tsx
//   src/renderer/src/components/automations/authoring/AutomationSessionField.tsx
//   src/renderer/src/components/automations/authoring/AutomationWorkspaceField.tsx
//   src/renderer/src/components/automations/authoring/AutomationSetupDecisionField.tsx
//   src/renderer/src/components/automations/authoring/AutomationExtraAgentArgsField.tsx
// and the name an unnamed one gets follows
//   src/main/persistence/scheduling-automations/automation-definition-operations.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The dialog in which an automation is made or changed.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, MoveDown, MoveUp, SelectAll, Textarea, TextareaState,
};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Bot, Hooks};

use super::super::bot_automations::{Cadence, cron, said_by};
use super::super::bot_cards::agent_name;
use super::super::confirm::{Choice, Confirmation, Dismiss, Line};
use super::super::dialog::button;
use super::super::settings::switch;
use super::super::setup_choice::usual;
use super::super::{Overlay, Workbench};
use super::words;
use crate::automations::{
    Automation, PRECHECK_TIMEOUT, ResultsTo, RunsIn, Schedule, Store, takes_effort,
    takes_extra_arguments, takes_model,
};
use crate::backend::Change;
use crate::cli::automation::{add, rewrite};
use crate::config::Surface;
use crate::github::Trigger;
use crate::i18n::{tr, trf};

/// The key context of the dialog, in which Escape puts it away.
pub(in crate::workbench) const CONTEXT: &str = "AutomationEditor";

struct Template {
    category: &'static str,
    label: &'static str,
    description: &'static str,
    name: &'static str,
    prompt: &'static str,
    cron: &'static str,
    grace: u32,
}

const TEMPLATES: [Template; 4] = [
    Template {
        category: "Repo health",
        label: "Weekday repo audit",
        description: "Check dependencies, failing tests, and risky open changes each weekday.",
        name: "Weekday repo audit",
        prompt: "Review the repository health. Check dependency updates, failing tests, lint/typecheck status, and risky open changes. Summarize findings and suggest the next action.",
        cron: "0 9 * * 1-5",
        grace: 720,
    },
    Template {
        category: "Release prep",
        label: "Release readiness",
        description: "Prepare a weekly release risk summary from the current project state.",
        name: "Release readiness review",
        prompt: "Prepare a release readiness summary. Look for blockers, unmerged risky changes, missing validation, and documentation gaps. End with a concise release/no-release recommendation.",
        cron: "0 14 * * 4",
        grace: 1440,
    },
    Template {
        category: "Recurring review",
        label: "Daily change review",
        description: "Scan recent work and call out correctness, UX, and test coverage risks.",
        name: "Daily change review",
        prompt: "Review recent changes in this workspace. Focus on correctness risks, UX regressions, missing tests, and follow-up tasks. Keep the report short and actionable.",
        cron: "30 16 * * *",
        grace: 180,
    },
    Template {
        category: "Maintenance",
        label: "Hourly queue check",
        description: "Look for stuck work, stale generated files, and failed local validation.",
        name: "Hourly maintenance check",
        prompt: "Check for stuck work, stale generated files, failing validation, and anything that needs human attention. Report only actionable issues.",
        cron: "15 * * * *",
        grace: 30,
    },
];

/// The limits of a check before a run, in seconds, and how long a run that was missed may be late, in minutes.
const TIMEOUTS: [(u32, &str); 5] = [
    (30, "30 sec"),
    (PRECHECK_TIMEOUT, "1 min"),
    (120, "2 min"),
    (300, "5 min"),
    (600, "10 min"),
];
const GRACES: [(u32, &str); 7] = [
    (0, "No grace"),
    (30, "30 minutes"),
    (60, "1 hour"),
    (180, "3 hours"),
    (720, "12 hours"),
    (1440, "24 hours"),
    (2880, "48 hours"),
];
/// What the precheck field shows where nothing is typed.
const PRECHECK_EXAMPLE: &str = "gh pr list --json number -q '.[0].number'";
/// The five fields of cron.
const CRON_FIELDS: [&str; 5] = ["Minute", "Hour", "Day", "Month", "Weekday"];

/// The text fields, in the order of `Form::fields`.
const NAME: usize = 0;
const HOUR: usize = 1;
const MINUTE: usize = 2;
const CRON: usize = 3;
const BASE: usize = 4;
const MODEL: usize = 5;
const EFFORT: usize = 6;
const ARGUMENTS: usize = 7;
const FIELDS: usize = 8;

/// What the fields that need explaining say of themselves, in Orca's words.
const GRACE_HELP: &str = "If orcxide or the execution host was unavailable at the scheduled time, orcxide runs one missed occurrence when it becomes available within this window. Older missed runs are skipped.";
const SESSION_HELP: &str = "Reuse sends future runs to the previous live automation session. If that session is gone, orcxide starts a fresh one.";
const WORKSPACE_HELP: &str = "Worktree runs in the selected workspace. New run creates a fresh workspace from the selected branch each time.";
const SETUP_HELP: &str = "When this automation creates a workspace, prepare it the same way creating a worktree by hand does — run the project's setup and open its terminal tabs.";

/// Which half of the day an hour is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Period {
    Am,
    Pm,
}

impl Period {
    const fn of(hour: u8) -> Self {
        if hour >= 12 { Self::Pm } else { Self::Am }
    }
}

/// What is chosen rather than typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    agent: String,
    directory: Option<PathBuf>,
    cadence: Cadence,
    /// The day of a weekly one, Sunday being 0.
    day: usize,
    period: Period,
    reuse: bool,
    /// Chat or terminal, once one was picked; else as new agents open.
    surface: Option<Surface>,
    new_workspace: bool,
    setup: bool,
    grace: u32,
    timeout: u32,
    /// Where a run of a bot is, and where its result goes.
    runs_in: RunsIn,
    results_to: ResultsTo,
}

pub(super) struct Form {
    /// The automation that is changed; none for a new one.
    was: Option<Automation>,
    fields: [Entity<InputState>; FIELDS],
    prompt: Entity<TextareaState>,
    precheck: Entity<TextareaState>,
    chosen: Chosen,
    /// Whether the setup was chosen by hand, and no longer follows the policy of the project.
    setup_chosen: bool,
    /// What the project of the chosen workspace runs, once it is read.
    hooks: Option<Hooks>,
    advanced: bool,
    /// Saving was asked for, so that what is missing is said.
    attempted: bool,
    /// What it said when it was opened, to know whether closing it loses anything.
    opened: (Vec<String>, Chosen),
    problem: Option<String>,
}

impl Form {
    fn said(&self, cx: &App) -> (Vec<String>, Chosen) {
        let typed = self.fields.iter().map(|f| f.read(cx).value().to_string());
        let areas = [&self.prompt, &self.precheck].map(|area| area.read(cx).value().to_string());
        (typed.chain(areas).collect(), self.chosen.clone())
    }

    /// The hour of the day that the field and the AM or PM say.
    fn hour(&self, cx: &App) -> u8 {
        let twelve = committed(&self.fields[HOUR].read(cx).value(), 1, 12);
        twelve % 12
            + if self.chosen.period == Period::Pm {
                12
            } else {
                0
            }
    }

    /// The five fields of cron that the form says.
    fn cron(&self, cx: &App) -> String {
        let minute = committed(&self.fields[MINUTE].read(cx).value(), 0, 59);
        let time = format!("{:02}:{minute:02}", self.hour(cx));
        let custom = self.fields[CRON].read(cx).value();
        cron(
            self.chosen.cadence,
            self.chosen.day,
            &time,
            &minute.to_string(),
            &custom,
        )
        .unwrap_or_default()
    }
}

/// What typed digits mean: empty is the smallest, and more than the largest is the largest.
fn committed(text: &str, least: u8, most: u8) -> u8 {
    text.trim()
        .parse::<u8>()
        .map_or(least, |value| value.clamp(least, most))
}

/// What the digit field of the hour or of the minute shows for a value.
fn shown(at: usize, value: u8) -> String {
    if at == HOUR {
        value.to_string()
    } else {
        format!("{value:02}")
    }
}

/// The smallest and the largest of a digit field.
const fn range(at: usize) -> (u8, u8) {
    if at == HOUR { (1, 12) } else { (0, 59) }
}

/// The label over a setting.
/// Keep of the automation `name` what the options of the command do not say.
fn keep_unsaid(
    store: &Store,
    name: &str,
    surface: Surface,
    target: Option<&Target>,
) -> Result<(), String> {
    store.change(|all| {
        if let Some(kept) = all.iter_mut().find(|a| a.name == name) {
            kept.options.surface = Some(surface);
            if let Some((runs_in, results_to, send_to)) = target {
                kept.runs_in = *runs_in;
                kept.results_to = *results_to;
                kept.send_to.clone_from(send_to);
            }
        }
        Ok(())
    })
}

/// Where the runs are, where their results go, and what names that place.
type Target = (RunsIn, ResultsTo, Option<String>);

/// Whether a run of `agent` can be opened as a chat.
fn has_chat(agent: &str) -> bool {
    matches!(agent.split(':').next(), Some("claude" | "codex"))
}

/// Where the result goes, when the editor says where the runs of a bot are, or takes an automation from a bot.
fn target_of(
    chosen: &Chosen,
    was: Option<&Automation>,
    of_bot: bool,
    is_bot: impl Fn(&Path) -> bool,
) -> Option<Target> {
    if !of_bot {
        // A project has no Chat to run or to report in.
        let was = was?;
        return Some(if is_bot(&was.directory) {
            (RunsIn::New, ResultsTo::Chat, None)
        } else {
            (was.runs_in, was.results_to, was.send_to.clone())
        });
    }
    // A wait reports in the Home Chat.
    let waits = was.is_some_and(|was| was.once.is_some());
    let runs_in = if waits { RunsIn::Chat } else { chosen.runs_in };
    let elsewhere = matches!(
        chosen.results_to,
        ResultsTo::Thread | ResultsTo::Owner | ResultsTo::Channel | ResultsTo::Linear
    );
    let results_to = if runs_in == RunsIn::Chat && elsewhere {
        ResultsTo::Chat
    } else {
        chosen.results_to
    };
    let send_to = was
        .filter(|was| was.results_to == results_to)
        .and_then(|was| was.send_to.clone());
    Some((runs_in, results_to, send_to))
}

fn chosen_is_project(workbench: &Workbench, form: &Form) -> bool {
    let directory = form.chosen.directory.as_deref();
    directory.is_none_or(|d| workbench.bot_at(d).is_none())
}

fn label(text: &'static str, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

/// A setting: its label above what sets it.
fn setting(text: &'static str, cx: &App) -> Div {
    div().flex().flex_col().gap_1().child(label(text, cx))
}

/// A line that explains the one above it.
fn help(text: &'static str, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

fn field(form: &Form, at: usize) -> Div {
    div()
        .debug_selector(move || format!("automation-field-{at}"))
        .child(Input::new(&form.fields[at]).small())
}

/// What a choice of a list does.
type Pick = Rc<dyn Fn(&mut Workbench, usize, &mut Window, &mut Context<Workbench>)>;

/// A button that says what is chosen, and opens the list of what can be.
fn select(
    id: &'static str,
    chosen: String,
    options: Vec<(String, bool)>,
    pick: Pick,
    cx: &Context<Workbench>,
) -> impl IntoElement + use<> {
    let trigger = Button::new(id)
        .debug_selector(move || id.to_owned())
        .label(chosen)
        .dropdown_caret(true)
        .outline()
        .small()
        .w_full();
    let workbench = cx.weak_entity();
    Popover::new(SharedString::from(format!("{id}-list")))
        .trigger(trigger)
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let hover = cx.theme().accent;
            let rows = options.iter().enumerate().map(|(at, (said, on))| {
                let (workbench, popover, pick) = (workbench.clone(), popover.clone(), pick.clone());
                div()
                    .id((id, at))
                    .debug_selector(move || format!("{id}-{at}"))
                    .flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |row| row.bg(hover))
                    .child(
                        div()
                            .w_3()
                            .flex_none()
                            .child(if *on { "\u{2713}" } else { "" }),
                    )
                    .child(said.clone())
                    .on_click(move |_, window, cx| {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        let _ = workbench.update(cx, |this, cx| pick(this, at, window, cx));
                    })
            });
            div()
                .id("automation-options")
                .flex()
                .flex_col()
                .min_w(px(200.))
                .max_h(px(288.))
                .overflow_y_scroll()
                .text_sm()
                .children(rows)
        })
}

/// The choice of one of two, as a pair of buttons.
fn pair(
    name: &'static str,
    labels: [&'static str; 2],
    second: bool,
    set: fn(&mut Chosen, bool),
    cx: &Context<Workbench>,
) -> Div {
    let choices = [false, true]
        .into_iter()
        .zip(labels)
        .map(move |(value, said)| {
            let id = (name, usize::from(value));
            button(id, tr(said), second == value, cx)
                .debug_selector(move || format!("{name}-{}", usize::from(value)))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.choose_in_editor(|c| set(c, value), cx)),
                )
        });
    div().flex().gap_1().children(choices)
}

/// A card of a template.
fn card(id: (&'static str, usize), template: &Template, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .hover(|card| card.bg(cx.theme().accent))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(template.category).to_uppercase()),
        )
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(tr(template.label)),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(template.description)),
        )
}

impl Workbench {
    /// Open the editor for a new automation, or with `was` to change that one.
    pub(super) fn edit_automation(
        &mut self,
        was: Option<Automation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let schedule = was.as_ref().map_or("0 9 * * 1-5", |a| a.schedule.as_str());
        let (cadence, day, time, minute) = said_by(schedule);
        let (hour, past) = time.split_once(':').unwrap_or_default();
        let hour: u8 = hour.parse().unwrap_or(9);
        // An hourly one says only the minute past the hour.
        let past = if cadence == Cadence::Hourly {
            minute.parse().unwrap_or(0)
        } else {
            past.parse().unwrap_or(0)
        };
        let options = was.as_ref().map_or_default(|a| a.options.clone());
        let fields = Self::editor_fields(was.as_ref(), hour, past, window, cx);
        let [prompt, precheck] = Self::editor_areas(was.as_ref(), window, cx);
        fields[NAME].update(cx, |input, cx| input.focus(window, cx));
        let mut chosen = Chosen {
            agent: was.as_ref().map_or_else(
                // The agent of new workspaces, when it can be started.
                || {
                    let offered = self.automation_agents();
                    let usual = offered.iter().find(|(id, _)| *id == self.agents.default);
                    let first = usual.or_else(|| offered.first());
                    first.map_or_else(|| "claude".to_owned(), |(id, _)| id.clone())
                },
                |a| a.agent.clone(),
            ),
            directory: was.as_ref().map_or_else(
                || {
                    self.sidebar_directories()
                        .first()
                        .map(|(_, path)| path.clone())
                },
                |a| Some(a.directory.clone()),
            ),
            cadence,
            day,
            period: Period::of(hour),
            reuse: was.as_ref().is_some_and(|a| a.reuse),
            surface: options.surface,
            new_workspace: options.new_workspace,
            setup: options.setup,
            grace: was.as_ref().map_or(720, |a| a.grace_minutes),
            timeout: options.precheck_seconds(),
            runs_in: was.as_ref().map_or_default(|a| a.runs_in),
            results_to: was.as_ref().map_or_default(|a| a.results_to),
        };
        if was.is_none() {
            chosen.setup = self.setup_by_policy(chosen.directory.as_deref());
        }
        let chosen_at_first = chosen.clone();
        let edits = was.is_some();
        let mut form = Form {
            was,
            fields,
            prompt,
            precheck,
            chosen,
            setup_chosen: edits,
            hooks: None,
            advanced: false,
            attempted: false,
            opened: (Vec::new(), chosen_at_first),
            problem: None,
        };
        form.opened = form.said(cx);
        self.automations.form = Some(form);
        self.read_automation_setup(window, cx);
        cx.notify();
    }

    /// The text fields of the dialog, filled with what `was` says.
    fn editor_fields(
        was: Option<&Automation>,
        hour: u8,
        past: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Entity<InputState>; FIELDS] {
        let schedule = was.map_or("", |a| a.schedule.as_str());
        let cadence = was.map_or(Cadence::Weekdays, |a| said_by(&a.schedule).0);
        let options = was.map_or_default(|a| a.options.clone());
        let text = |value: Option<&String>| value.cloned().unwrap_or_default();
        let custom = if cadence == Cadence::Custom {
            schedule.to_owned()
        } else {
            String::new()
        };
        let values: [(String, &str); FIELDS] = [
            (text(was.map(|a| &a.name)), tr("Weekday repo audit")),
            (shown(HOUR, (hour + 11) % 12 + 1), "9"),
            (shown(MINUTE, past), "00"),
            (custom, "0 9 * * 1-5"),
            (text(options.base_branch.as_ref()), tr("Project default")),
            (text(options.model.as_ref()), tr("Agent default")),
            (text(options.effort.as_ref()), tr("Agent default")),
            (text(options.arguments.as_ref()), "--add-dir ../shared"),
        ];
        let fields = values.map(|(value, placeholder)| {
            let input = cx.new(|cx| InputState::new(window, cx));
            input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
                input.set_placeholder(placeholder, window, cx);
            });
            input
        });
        for (at, input) in fields.iter().enumerate() {
            if at == HOUR || at == MINUTE {
                Self::follow_digits(at, input, window, cx);
            } else {
                cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.save_automation(window, cx),
                    // What is said under the fields follows what is typed.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                })
                .detach();
            }
        }
        fields
    }

    /// The prompt and the precheck, which take more than a line.
    fn editor_areas(
        was: Option<&Automation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Entity<TextareaState>; 2] {
        let area = |placeholder: SharedString,
                    rows: (usize, usize),
                    said: String,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let area = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(rows.0, rows.1)
                    .placeholder(placeholder)
            });
            area.update(cx, |input, cx| input.set_value(said, window, cx));
            area
        };
        let prompt = area(
            tr("Run the weekly dependency audit and summarize risky changes.").into(),
            (10, 18),
            was.map_or_default(|a| a.prompt.clone()),
            window,
            cx,
        );
        let precheck = area(
            // A command, the same in every language.
            PRECHECK_EXAMPLE.into(),
            (2, 4),
            was.and_then(|a| a.precheck.clone()).unwrap_or_default(),
            window,
            cx,
        );
        [prompt, precheck]
    }

    /// Keep the field of an hour or a minute to two digits in its range, as Orca's time field does.
    fn follow_digits(
        at: usize,
        input: &Entity<InputState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(input, window, move |_, input, event, window, cx| {
            let (least, most) = range(at);
            let typed = input.read(cx).value().to_string();
            let digits: String = typed.chars().filter(char::is_ascii_digit).take(2).collect();
            let kept = match event {
                // What is there is replaced by what is typed.
                InputEvent::Focus => {
                    window.dispatch_action(Box::new(SelectAll), cx);
                    return;
                }
                InputEvent::Change if digits.len() < 2 => digits,
                InputEvent::Change | InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    shown(at, committed(&digits, least, most))
                }
            };
            if kept != typed {
                input.update(cx, |input, cx| input.set_value(kept, window, cx));
            }
            cx.notify();
        })
        .detach();
    }

    /// Write the hour and the minute out as what they mean.
    fn finish_digits(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.automations.form else {
            return;
        };
        for at in [HOUR, MINUTE] {
            let (least, most) = range(at);
            let value = committed(&form.fields[at].read(cx).value(), least, most);
            form.fields[at].update(cx, |input, cx| {
                input.set_value(shown(at, value), window, cx);
            });
        }
    }

    /// Step an hour or a minute with the arrows, round from one end to the other.
    fn step_digits(&self, at: usize, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.automations.form else {
            return;
        };
        let (least, most) = range(at);
        let value = committed(&form.fields[at].read(cx).value(), least, most);
        let next = match (up, value) {
            (true, value) if value >= most => least,
            (true, value) => value + 1,
            (false, value) if value <= least => most,
            (false, value) => value - 1,
        };
        form.fields[at].update(cx, |input, cx| {
            input.set_value(shown(at, next), window, cx);
        });
        cx.notify();
    }

    /// Read what the project of the chosen workspace runs, to offer the choice of its setup.
    fn read_automation_setup(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(form) = &mut self.automations.form else {
            return;
        };
        form.hooks = None;
        let repository = form
            .chosen
            .directory
            .clone()
            .and_then(|directory| self.automation_project_of(&directory));
        let Some(repository) = repository else {
            return;
        };
        let wanted = repository.clone();
        self.with_hooks(
            repository.clone(),
            repository,
            window,
            cx,
            move |this, hooks, _, cx| {
                // Another one may have been chosen meanwhile.
                let chosen = this.automations.form.as_ref();
                let chosen = chosen.and_then(|form| form.chosen.directory.clone());
                if chosen.and_then(|d| this.automation_project_of(&d)).as_ref() != Some(&wanted) {
                    return;
                }
                if let Some(form) = &mut this.automations.form {
                    form.hooks = hooks.ok();
                    cx.notify();
                }
            },
        );
    }

    /// The repository of the project that has the workspace at `directory`.
    fn automation_project_of(&self, directory: &Path) -> Option<PathBuf> {
        let mut projects = self.sidebar.projects.iter();
        let project = projects.find(|p| {
            p.repository.path == directory || p.worktrees.iter().any(|w| w.path == directory)
        })?;
        Some(project.repository.path.clone())
    }

    /// Whether the project of `directory` runs its setup in new workspaces without being asked.
    fn setup_by_policy(&self, directory: Option<&Path>) -> bool {
        directory
            .and_then(|directory| self.automation_project_of(directory))
            .is_some_and(|repository| usual(self.setup_policy(&repository)) == Some(true))
    }

    /// The workspaces of the projects, where an automation can run.
    fn sidebar_directories(&self) -> Vec<(String, PathBuf)> {
        let chosen = self.automations.form.as_ref();
        let chosen = chosen.and_then(|form| form.chosen.directory.as_deref());
        self.picker_projects(chosen)
            .flat_map(|project| {
                project
                    .worktrees
                    .iter()
                    .map(|worktree| (project.repository.name.clone(), worktree.path.clone()))
            })
            .collect()
    }

    /// Run it in this workspace.
    fn place_automation(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let setup = self.setup_by_policy(Some(&path));
        let Some(form) = &mut self.automations.form else {
            return;
        };
        if !form.setup_chosen {
            form.chosen.setup = setup;
        }
        form.chosen.directory = Some(path);
        self.read_automation_setup(window, cx);
        cx.notify();
    }

    /// Close the editor; what was typed is lost only when that is confirmed.
    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.automations.form else {
            return;
        };
        if form.said(cx) == form.opened {
            self.drop_editor(window, cx);
            return;
        }
        let name = form.fields[NAME].read(cx).value().trim().to_owned();
        let lost = if name.is_empty() {
            tr("Closing the editor will delete this draft.").to_owned()
        } else {
            trf("Changes to “{}” will be lost.", &[&name])
        };
        let discard = Choice::new("discard-automation", "Discard", true, |this, window, cx| {
            this.drop_editor(window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Discard unsaved changes?").to_owned();
        let lines = vec![Line::Warning(lost)];
        let confirmation =
            Confirmation::new(title, lines, vec![discard], ticket, cx).cancel_named("Keep editing");
        self.ask_confirmation(confirmation, window, cx);
    }

    fn drop_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.automations.form = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Fill the editor from a template; what was written is replaced only when that is confirmed.
    fn use_automation_template(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.automations.form else {
            return;
        };
        let typed = |text: &str| !text.trim().is_empty();
        let written = typed(&form.fields[NAME].read(cx).value())
            || typed(&form.prompt.read(cx).value())
            || form.said(cx) != form.opened;
        if !written {
            self.fill_template(at, window, cx);
            return;
        }
        let template = &TEMPLATES[at];
        let lines = vec![
            Line::Warning(
                tr("This replaces the automation’s name, prompt, schedule and grace period.")
                    .to_owned(),
            ),
            Line::Text(tr(template.name).to_owned()),
            Line::Text(tr(template.prompt).to_owned()),
        ];
        let replace = Choice::new(
            "replace-prompt",
            "Use template",
            false,
            move |this, window, cx| {
                this.fill_template(at, window, cx);
            },
        );
        let ticket = self.next_id();
        let title = tr("Replace this draft?").to_owned();
        let confirmation =
            Confirmation::new(title, lines, vec![replace], ticket, cx).cancel_named("Keep editing");
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Open the editor for a new automation with a template in it.
    fn new_from_template(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_automation(None, window, cx);
        self.fill_template(at, window, cx);
    }

    /// The templates that are offered where there is no automation yet, and the way to one of one's own.
    pub(super) fn template_offer(cx: &Context<Self>) -> Div {
        let templates = TEMPLATES.iter().enumerate().map(|(at, template)| {
            card(("offer", at), template, cx).on_click(
                cx.listener(move |this, _, window, cx| this.new_from_template(at, window, cx)),
            )
        });
        let new = button("add-new-automation", tr("Add new"), false, cx)
            .debug_selector(|| "add-new-automation".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.edit_automation(None, window, cx)));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .w_full()
            .max_w(px(672.))
            .mx_auto()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Start from a template")),
            )
            .children(templates)
            .child(new)
    }

    fn fill_template(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.automations.form else {
            return;
        };
        let template = &TEMPLATES[at];
        let (cadence, day, time, minute) = said_by(template.cron);
        let (hour, past) = time.split_once(':').unwrap_or_default();
        let hour: u8 = hour.parse().unwrap_or(9);
        let past = if cadence == Cadence::Hourly {
            minute.parse().unwrap_or(0)
        } else {
            past.parse().unwrap_or(0)
        };
        form.chosen.cadence = cadence;
        form.chosen.day = day;
        form.chosen.period = Period::of(hour);
        form.chosen.grace = template.grace;
        for (field, value) in [
            (NAME, tr(template.name).to_owned()),
            (HOUR, shown(HOUR, (hour + 11) % 12 + 1)),
            (MINUTE, shown(MINUTE, past)),
        ] {
            form.fields[field].update(cx, |input, cx| input.set_value(value, window, cx));
        }
        form.prompt.update(cx, |input, cx| {
            input.set_value(tr(template.prompt), window, cx);
        });
        cx.notify();
    }

    /// Keep what the editor says, or say what is wrong with it.
    pub(super) fn save_automation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ask_to_approve_setup(window, cx) {
            self.keep_automation(window, cx);
        }
    }

    /// Where the setup is to run and was not accepted, ask for it, as Orca does when the place, the choice of the
    /// setup or the base branch is new. Whether it was asked: the automation is kept with the answer.
    fn ask_to_approve_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(form) = &self.automations.form else {
            return false;
        };
        let chosen = &form.chosen;
        let Some(hooks) = form.hooks.clone() else {
            return false;
        };
        if !chosen.new_workspace || !chosen.setup || hooks.trusted || hooks.commands().is_empty() {
            return false;
        }
        let base = form.fields[BASE].read(cx).value().trim().to_owned();
        let same = form.was.as_ref().is_some_and(|was| {
            was.options.new_workspace
                && was.options.setup
                && Some(&was.directory) == chosen.directory.as_ref()
                && was.options.base_branch.as_deref().unwrap_or_default() == base
        });
        let repository = chosen.directory.as_deref();
        let Some(repository) = repository.and_then(|d| self.automation_project_of(d)) else {
            return false;
        };
        if same {
            return false;
        }
        let commands = hooks.commands();
        let mut lines = vec![Line::Text(
            tr("orca.yaml of this repository wants to run:").to_owned(),
        )];
        lines.extend(commands.lines().map(|line| Line::Item(line.to_owned())));
        let run = Choice::new("approve-setup", "Run", false, move |this, window, cx| {
            let change = Change::Accept {
                repository: repository.clone(),
                commands: commands.clone(),
            };
            this.change(change, window, cx, |this, result, window, cx| {
                if result.is_ok() {
                    this.keep_automation(window, cx);
                }
            });
        });
        let skip = Choice::new("skip-setup", "Do not run", false, |this, window, cx| {
            if let Some(form) = &mut this.automations.form {
                form.chosen.setup = false;
                form.setup_chosen = true;
            }
            this.keep_automation(window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Setup script").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![skip, run], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
        true
    }

    fn keep_automation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.automations.form else {
            return;
        };
        let kept = self.kept_form(form, cx);
        if let Some(form) = &mut self.automations.form {
            form.attempted = true;
        }
        match kept {
            Ok(()) => {
                self.drop_editor(window, cx);
                self.read_automations();
                self.read_bot_page(cx);
            }
            Err(problem) => {
                if let Some(form) = &mut self.automations.form {
                    form.problem = Some(problem);
                }
            }
        }
        cx.notify();
    }

    fn kept_form(&self, form: &Form, cx: &App) -> Result<(), String> {
        let value = |at: usize| form.fields[at].read(cx).value().trim().to_owned();
        let prompt = form.prompt.read(cx).value().trim().to_owned();
        let precheck = form.precheck.read(cx).value().trim().to_owned();
        let chosen = &form.chosen;
        let was = form.was.as_ref();
        // It is an argument of the agent: with a `-` in front it would be taken for an option.
        if prompt.is_empty() {
            return Err(tr("Enter what it should do.").to_owned());
        }
        if prompt.starts_with('-') {
            return Err(tr("Write a prompt that does not start with a dash.").to_owned());
        }
        let directory = chosen.directory.as_ref().ok_or_else(|| {
            tr("Choose a run location and enter a prompt before saving.").to_owned()
        })?;
        let bot = self.bot_at(directory);
        let target = target_of(chosen, was, bot.is_some(), |home| {
            self.bot_at(home).is_some()
        });
        let directory = directory.to_string_lossy().into_owned();
        let store = self.bots.automations.as_ref();
        let store = store.ok_or_else(|| tr("The automations cannot be kept here.").to_owned())?;
        let kept = store.automations()?;
        let taken = |name: &str| kept.iter().any(|a| a.name == name);
        let mut name = value(NAME);
        if name.is_empty() {
            // Orca's name for one that was given none; the names here tell them apart.
            let unnamed = tr("Untitled automation");
            name = std::iter::once(unnamed.to_owned())
                // One more number than there are automations is free.
                .chain((2..=kept.len() + 2).map(|number| format!("{unnamed} {number}")))
                .find(|name| !taken(name) || was.is_some_and(|was| was.name == *name))
                .unwrap_or_default();
        }
        if was.is_none_or(|was| was.name != name) && taken(&name) {
            return Err(tr("Another automation already has that name.").to_owned());
        }
        let (grace, timeout) = (chosen.grace.to_string(), chosen.timeout.to_string());
        // What runs for a bot is the bot.
        let agent = bot.map_or(chosen.agent.as_str(), |bot| {
            if bot.settings.agent.split(':').next() == Some("codex") {
                "codex"
            } else {
                "claude"
            }
        });
        // A run of a bot is in its home, with a session of its own.
        let (reuse, new_workspace) = if bot.is_some() {
            (false, false)
        } else {
            (chosen.reuse, chosen.new_workspace)
        };
        let mut words = vec!["--agent", agent, "--cwd", &directory, "--prompt", &prompt];
        let schedule = form.cron(cx);
        if let Some(on) = was.and_then(|was| was.on) {
            words.extend(["--on", on.name()]);
        } else {
            if Schedule::parse(&schedule).is_err() {
                return Err(tr("Enter a valid five-field cron before saving.").to_owned());
            }
            words.extend(["--schedule", &schedule]);
        }
        words.extend(["--grace", &grace]);
        if reuse {
            words.push("--reuse");
        }
        if new_workspace {
            words.extend(["--workspace-mode", "new_per_run"]);
            words.extend(["--setup", if chosen.setup { "run" } else { "skip" }]);
        }
        let typed = [
            ("--precheck", precheck),
            ("--base-branch", value(BASE)),
            ("--model", value(MODEL)),
            ("--effort", value(EFFORT)),
            ("--extra-agent-args", value(ARGUMENTS)),
        ];
        let surface = self.run_surface(agent, chosen.surface);
        // As in Orca, a chat takes no extra arguments.
        let typed = typed
            .into_iter()
            .filter(|(option, _)| surface != Surface::Chat || *option != "--extra-agent-args")
            .collect::<Vec<_>>();
        for (option, value) in &typed {
            if !value.is_empty() && (new_workspace || *option != "--base-branch") {
                words.extend([option, value.as_str()]);
            }
        }
        // A new schedule is read by the clock of this computer as it is now; a changed one keeps its own.
        let zone = was.map_or_else(
            || jiff::tz::TimeZone::system().iana_name().map(str::to_owned),
            |was| was.options.timezone.clone(),
        );
        if let Some(zone) = &zone {
            words.extend(["--timezone", zone]);
        }
        if chosen.timeout != PRECHECK_TIMEOUT {
            words.extend(["--precheck-timeout", &timeout]);
        }
        was.map_or_else(
            || add(store, Path::new("/"), &name, &words),
            |was| rewrite(store, &was.name, &name, &words),
        )?;
        keep_unsaid(store, &name, surface, target.as_ref())
    }

    /// Change what is chosen in the editor.
    fn choose_in_editor(&mut self, set: impl FnOnce(&mut Chosen), cx: &mut Context<Self>) {
        if let Some(form) = &mut self.automations.form {
            set(&mut form.chosen);
        }
        cx.notify();
    }

    /// The dialog of the editor over the window, when an automation is written.
    pub(in crate::workbench) fn automation_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let form = self.automations.form.as_ref()?;
        if self.overlay != Some(Overlay::Automations) {
            return None;
        }
        let theme = cx.theme();
        let heading = if form.was.is_some() {
            "Edit automation"
        } else {
            "Create automation"
        };
        let templates = form.was.is_none().then(|| Self::template_picker(cx));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px_5()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(heading)),
            )
            .children(templates);
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(Self::editor_prompt(form, cx))
            .child(self.editor_settings(form, cx));
        let card = div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close_editor(window, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w_full()
            .max_w(px(1080.))
            .h(relative(0.9))
            .max_h(px(880.))
            .mx_4()
            .flex()
            .flex_col()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .debug_selector(|| "automation-editor".to_owned())
            .child(header)
            .child(body)
            .child(Self::editor_footer(form, cx));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .bg(hsla(0., 0., 0., 0.4))
                // A press beside the dialog puts it away, unless something would be lost.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        let unchanged = this
                            .automations
                            .form
                            .as_ref()
                            .is_some_and(|form| form.said(cx) == form.opened);
                        if unchanged {
                            this.drop_editor(window, cx);
                        }
                    }),
                )
                .child(card),
        )
    }

    /// "Use template", with the cards of the templates.
    fn template_picker(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let trigger = Button::new("use-template")
            .debug_selector(|| "use-template".to_owned())
            .label(tr("Use template"))
            .ghost()
            .small();
        Popover::new("automation-templates")
            .anchor(Anchor::TopRight)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let cards = TEMPLATES.iter().enumerate().map(|(at, template)| {
                    let (workbench, popover) = (workbench.clone(), popover.clone());
                    card(("template", at), template, cx).on_click(move |_, window, cx| {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        let _ = workbench.update(cx, |this, cx| {
                            this.use_automation_template(at, window, cx);
                        });
                    })
                });
                div()
                    .id("automation-template-cards")
                    .flex()
                    .flex_col()
                    .gap_2()
                    .w(px(384.))
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .text_sm()
                    .children(cards)
            })
    }

    /// The name and the prompt.
    fn editor_prompt(form: &Form, cx: &Context<Self>) -> Stateful<Div> {
        let missing = form.attempted && form.prompt.read(cx).value().trim().is_empty();
        let edit_name = Button::new("edit-name")
            .icon(IconName::Pencil)
            .ghost()
            .xsmall()
            .tooltip(tr("Edit name"))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = &this.automations.form {
                    form.fields[NAME].update(cx, |input, cx| input.focus(window, cx));
                }
            }));
        div()
            .id("automation-editor-prompt")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_2()
            .p_5()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(field(form, NAME).flex_1())
                    .child(edit_name),
            )
            .child(label("Prompt", cx))
            .child(
                div()
                    .debug_selector(|| "automation-prompt".to_owned())
                    .child(Textarea::new(&form.prompt)),
            )
            .children(missing.then(|| {
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(tr("Enter what it should do."))
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(
                        "Supports skills, file paths, and built-in commands like /goal.",
                    )),
            )
    }

    /// Who runs it, where, and when.
    fn editor_settings(&self, form: &Form, cx: &Context<Self>) -> Stateful<Div> {
        let timed = form.was.as_ref().is_none_or(|was| was.on.is_none());
        let schedule = if timed {
            Self::editor_schedule(form, cx)
        } else {
            let event = form.was.as_ref().and_then(|was| was.on);
            let said = event.map_or("", |on| tr(on.words()));
            setting("Schedule", cx).child(said)
        };
        div()
            .id("automation-editor-settings")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(340.))
            .gap_4()
            .p_4()
            .border_l_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .child(self.editor_agent(form, cx))
            .children(self.editor_place(form, cx))
            .children(chosen_is_project(self, form).then(|| Self::editor_session(form, cx)))
            .child(schedule)
            .child(Self::editor_grace(form, cx))
            .child(Self::editor_precheck(form, cx))
            .children(Self::editor_advanced(form, cx))
    }

    /// What the runs of `agent` open as, when `picked` was picked.
    fn run_surface(&self, agent: &str, picked: Option<Surface>) -> Surface {
        if has_chat(agent) {
            picked.unwrap_or(self.agents.default_surface)
        } else {
            Surface::Terminal
        }
    }

    /// What a run can use: the installed agents that are not turned off and those of the user, by what names them in
    /// an automation and in the list. The accounts of an agent are not listed apart.
    fn automation_agents(&self) -> Vec<(String, String)> {
        let launches = self.launches().into_iter();
        launches
            .filter_map(|launch| match &launch.key {
                Some(key) if key.contains(':') => None,
                Some(key) => Some((key.clone(), launch.name.clone())),
                None => Some((launch.name.clone(), launch.name)),
            })
            .collect()
    }

    /// The agent, and what it is told at its start.
    fn editor_agent(&self, form: &Form, cx: &Context<Self>) -> Div {
        let chosen = &form.chosen;
        let mut offered = self.automation_agents();
        let kind = |agent: &str| agent_name(agent.split(':').next().unwrap_or_default()).to_owned();
        if !offered.iter().any(|(id, _)| *id == chosen.agent) {
            offered.push((chosen.agent.clone(), kind(&chosen.agent)));
        }
        let options = offered
            .iter()
            .map(|(id, name)| (name.clone(), *id == chosen.agent))
            .collect();
        let agents: Vec<String> = offered.into_iter().map(|(id, _)| id).collect();
        let pick: Pick = Rc::new(move |this, at, _, cx| {
            let agent = agents[at].clone();
            this.choose_in_editor(|c| c.agent = agent, cx);
        });
        let typed = |at: usize| !form.fields[at].read(cx).value().trim().is_empty();
        let bot = chosen.directory.as_deref().and_then(|d| self.bot_at(d));
        let run = bot.map_or(chosen.agent.as_str(), |bot| bot.settings.agent.as_str());
        let kind_of = run.split(':').next().unwrap_or_default();
        // Only these have a chat to open a run as.
        let chats = has_chat(run);
        let surface = chosen.surface.unwrap_or(self.agents.default_surface);
        let terminal = self.run_surface(run, chosen.surface) == Surface::Terminal;
        let told = typed(MODEL) || typed(EFFORT) || (terminal && typed(ARGUMENTS));
        let fresh = (told && chosen.reuse && !chosen.new_workspace).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_xs()
                .child(
                    div()
                        .text_color(cx.theme().danger)
                        .child(tr("Extra arguments require a fresh session for every run.")),
                )
                .child(
                    button("use-fresh-sessions", tr("Use fresh sessions"), false, cx)
                        .debug_selector(|| "use-fresh-sessions".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.choose_in_editor(|c| c.reuse = false, cx);
                        })),
                )
        });
        let agent = bot.map_or_else(
            || select("form-agent", kind(&chosen.agent), options, pick, cx).into_any_element(),
            |bot| {
                let said = if chosen.runs_in == RunsIn::Chat {
                    tr("This chat's agent").to_owned()
                } else {
                    trf("Same as {}", &[&bot.name])
                };
                div().child(said).into_any_element()
            },
        );
        setting("Agent", cx)
            .gap_2()
            .child(agent)
            // As in Orca, only what the agent can be told is asked; what was typed stays in sight.
            .children(
                (takes_model(kind_of) || typed(MODEL))
                    .then(|| setting("Model", cx).child(field(form, MODEL))),
            )
            .children(
                (takes_effort(kind_of) || typed(EFFORT))
                    .then(|| setting("Effort", cx).child(field(form, EFFORT))),
            )
            .children(
                (terminal && (takes_extra_arguments(kind_of) || typed(ARGUMENTS))).then(|| {
                    setting("Extra agent arguments", cx)
                        .child(field(form, ARGUMENTS))
                        .child(help(
                            "Added to this host's default arguments for each fresh session.",
                            cx,
                        ))
                }),
            )
            .children(fresh)
            .children(chats.then(|| setting("Open in", cx).child(self.editor_surface(surface, cx))))
    }

    /// Chat or terminal, the one that new agents open in last, as Orca lists them.
    fn editor_surface(&self, surface: Surface, cx: &Context<Self>) -> Div {
        let chat = ("form-surface-chat", "Chat", Surface::Chat);
        let terminal = ("form-surface-terminal", "Terminal", Surface::Terminal);
        let surfaces = if self.agents.default_surface == Surface::Chat {
            [terminal, chat]
        } else {
            [chat, terminal]
        };
        let each = surfaces.map(|(id, label, of)| {
            button(id, tr(label), surface == of, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_in_editor(|c| c.surface = Some(of), cx);
                }))
        });
        div().flex().gap_1().children(each)
    }

    /// The project, and the workspace of it that a run is in.
    fn editor_place(&self, form: &Form, cx: &Context<Self>) -> [Div; 2] {
        let chosen = &form.chosen;
        let directory = chosen.directory.clone();
        let chosen_repository = directory
            .as_deref()
            .and_then(|d| self.automation_project_of(d));
        let projects: Vec<(String, PathBuf)> = self
            .sidebar
            .projects
            .iter()
            .map(|p| (p.repository.name.clone(), p.repository.path.clone()))
            .collect();
        let project_said = projects
            .iter()
            .find(|(_, path)| chosen_repository.as_ref() == Some(path))
            .map(|(name, _)| name.clone());
        // The one it has now may be of no project.
        let elsewhere = directory.as_ref().filter(|_| chosen_repository.is_none());
        let bot = directory.as_deref().and_then(|d| self.bot_at(d));
        let bots: Vec<(String, PathBuf)> = self
            .bots
            .list
            .iter()
            .map(|bot| (trf("Bot · {}", &[&bot.name]), bot.home.clone()))
            .collect();
        let project_said = bot
            .map(|bot| trf("Bot · {}", &[&bot.name]))
            .or(project_said)
            .or_else(|| elsewhere.map(|path| path.display().to_string()))
            .unwrap_or_else(|| tr("Select project").to_owned());
        let project_options = projects
            .iter()
            .map(|(name, path)| (name.clone(), chosen_repository.as_ref() == Some(path)))
            .chain(
                bots.iter()
                    .map(|(name, home)| (name.clone(), directory.as_ref() == Some(home))),
            )
            .collect();
        let pick_project: Pick = Rc::new(move |this, at, window, cx| {
            let mut places = projects.iter().chain(&bots);
            if let Some((_, path)) = places.nth(at) {
                this.place_automation(path.clone(), window, cx);
            }
        });
        let project = setting("Project", cx).child(select(
            "form-project",
            project_said,
            project_options,
            pick_project,
            cx,
        ));
        if let Some(bot) = bot {
            return [project, Self::editor_target(bot, form, cx)];
        }
        let mode = pair(
            "form-workspace",
            ["Worktree", "New run"],
            chosen.new_workspace,
            |c, new| {
                c.new_workspace = new;
                // A new worktree has no session to go on with.
                c.reuse &= !new;
            },
            cx,
        );
        let mut workspace = setting("Workspace", cx).child(mode);
        if chosen.new_workspace {
            workspace = workspace.child(field(form, BASE));
        } else {
            let worktrees: Vec<(String, PathBuf)> = self
                .sidebar
                .projects
                .iter()
                .filter(|p| chosen_repository.as_ref() == Some(&p.repository.path))
                .flat_map(|p| p.worktrees.iter())
                .map(|w| (self.labels_of(&w.path).1, w.path.clone()))
                .collect();
            let said = worktrees
                .iter()
                .find(|(_, path)| directory.as_ref() == Some(path))
                .map_or_else(
                    || tr("Select workspace").to_owned(),
                    |(name, _)| name.clone(),
                );
            let options = worktrees
                .iter()
                .map(|(name, path)| (name.clone(), directory.as_ref() == Some(path)))
                .collect();
            let pick: Pick = Rc::new(move |this, at, window, cx| {
                this.place_automation(worktrees[at].1.clone(), window, cx);
            });
            workspace = workspace.child(select("form-place", said, options, pick, cx));
        }
        [project, workspace.child(help(WORKSPACE_HELP, cx))]
    }

    fn bot_at(&self, directory: &Path) -> Option<&Bot> {
        self.bots.list.iter().find(|bot| bot.home == directory)
    }

    /// Where the runs of a bot are, and where their results go.
    fn editor_target(bot: &Bot, form: &Form, cx: &Context<Self>) -> Div {
        let chosen = &form.chosen;
        let chat = trf("{}'s Chat", &[&bot.name]);
        let choice = |id: &'static str, said: String, on: bool| {
            button(id, said, on, cx).debug_selector(move || id.to_owned())
        };
        let runs =
            [
                (
                    RunsIn::New,
                    "form-runs-in-new",
                    tr("A new conversation each time").to_owned(),
                ),
                (RunsIn::Chat, "form-runs-in-chat", chat.clone()),
            ]
            .map(|(runs_in, id, said)| {
                choice(id, said, chosen.runs_in == runs_in).on_click(cx.listener(
                    move |this, _, _, cx| this.choose_in_editor(|c| c.runs_in = runs_in, cx),
                ))
            });
        let fresh = chosen.runs_in == RunsIn::New;
        let in_chat = matches!(chosen.results_to, ResultsTo::Chat | ResultsTo::React);
        let mut places = vec![
            (ResultsTo::Chat, "form-results-to-chat", chat),
            (
                ResultsTo::None,
                "form-results-to-none",
                tr("Nowhere").to_owned(),
            ),
        ];
        let threaded = form
            .was
            .as_ref()
            .and_then(|was| was.on)
            .is_some_and(Trigger::has_thread);
        if fresh && threaded {
            let said = tr("The event's thread").to_owned();
            places.push((ResultsTo::Thread, "form-results-to-thread", said));
        }
        // A channel or an issue is named on the bot's page; what was named there stays.
        let named = form.was.as_ref().and_then(|was| match was.results_to {
            ResultsTo::Channel => Some((was.results_to, tr("A channel"))),
            ResultsTo::Linear => Some((was.results_to, tr("A Linear issue"))),
            _ => None,
        });
        if let Some((to, said)) = named.filter(|_| fresh) {
            let send = form.was.as_ref().and_then(|was| was.send_to.clone());
            let said = send.map_or_else(|| said.to_owned(), |send| format!("{said}: {send}"));
            places.push((to, "form-results-to-named", said));
        }
        let results = places.into_iter().map(|(to, id, said)| {
            let on = chosen.results_to == to || to == ResultsTo::Chat && in_chat;
            choice(id, said, on).on_click(cx.listener(move |this, _, _, cx| {
                // Choosing what is chosen keeps whether the bot reacts.
                if !on {
                    this.choose_in_editor(|c| c.results_to = to, cx);
                }
            }))
        });
        let react = (in_chat && fresh).then(|| {
            let on = chosen.results_to == ResultsTo::React;
            div()
                .id("form-let-react")
                .debug_selector(|| "form-let-react".to_owned())
                .flex()
                .flex_col()
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(trf("Let {} react", &[&bot.name]))
                        .child(switch(on, cx)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(trf(
                            "Each result starts a turn so {} can act on it.",
                            &[&bot.name],
                        )),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let to = if on {
                        ResultsTo::Chat
                    } else {
                        ResultsTo::React
                    };
                    this.choose_in_editor(|c| c.results_to = to, cx);
                }))
        });
        setting("Runs in", cx)
            .gap_2()
            .child(div().flex().flex_wrap().gap_1().children(runs))
            .child(
                setting("Send results to", cx)
                    .child(div().flex().flex_wrap().gap_1().children(results))
                    .children(react),
            )
    }

    fn editor_session(form: &Form, cx: &Context<Self>) -> Div {
        let session = pair(
            "form-session",
            ["Fresh", "Reuse"],
            form.chosen.reuse && !form.chosen.new_workspace,
            |c, reuse| {
                c.reuse = reuse;
                c.new_workspace &= !reuse;
            },
            cx,
        );
        setting("Session", cx)
            .child(session)
            .child(help(SESSION_HELP, cx))
    }

    /// The cadence, and the day and time that go with it.
    fn editor_schedule(form: &Form, cx: &Context<Self>) -> Div {
        let chosen = &form.chosen;
        let cadence = chosen.cadence;
        let options = Cadence::ALL
            .into_iter()
            .map(|one| (tr(one.label()).to_owned(), one == cadence))
            .collect();
        let pick: Pick = Rc::new(|this, at, window, cx| {
            let next = Cadence::ALL[at];
            let Some(form) = &this.automations.form else {
                return;
            };
            // A cron of one's own starts from what the schedule said.
            let seed = (next == Cadence::Custom
                && form.chosen.cadence != Cadence::Custom
                && form.fields[CRON].read(cx).value().trim().is_empty())
            .then(|| form.cron(cx));
            if let Some(seed) = seed {
                form.fields[CRON].clone().update(cx, |input, cx| {
                    input.set_value(seed, window, cx);
                });
            }
            this.choose_in_editor(|c| c.cadence = next, cx);
        });
        let schedule = setting("Schedule", cx).child(select(
            "form-cadence",
            tr(cadence.label()).to_owned(),
            options,
            pick,
            cx,
        ));
        if cadence == Cadence::Custom {
            return schedule.child(Self::editor_cron(form, cx));
        }
        let day = (cadence == Cadence::Weekly).then(|| {
            let options = words::DAYS
                .into_iter()
                .enumerate()
                .map(|(day, name)| (tr(name).to_owned(), day == chosen.day))
                .collect();
            let pick: Pick = Rc::new(|this, day, _, cx| this.choose_in_editor(|c| c.day = day, cx));
            let said = tr(words::DAYS[chosen.day]).to_owned();
            setting("Day", cx).child(select("form-day", said, options, pick, cx))
        });
        let time = if cadence == Cadence::Hourly {
            setting("Minute", cx).child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(":")
                    .child(Self::digit_field(form, MINUTE, cx)),
            )
        } else {
            let (said, other) = match chosen.period {
                Period::Am => ("AM", Period::Pm),
                Period::Pm => ("PM", Period::Am),
            };
            setting("Time", cx).child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Self::digit_field(form, HOUR, cx))
                    .child(":")
                    .child(Self::digit_field(form, MINUTE, cx))
                    .child(div().flex_1())
                    .child(
                        button("form-period", said, false, cx)
                            .debug_selector(|| "form-period".to_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // A press does not take the keys from a digit field: finish what was typed.
                                this.finish_digits(window, cx);
                                this.choose_in_editor(|c| c.period = other, cx);
                            })),
                    ),
            )
        };
        schedule.children(day).child(time)
    }

    /// The field of an hour or a minute: typed, or stepped with the arrows.
    fn digit_field(form: &Form, at: usize, cx: &Context<Self>) -> Div {
        field(form, at)
            .w_16()
            // A press would leave the cursor where it fell; what is typed is to replace the digits, as in Orca.
            .on_mouse_up(MouseButton::Left, |_, window, cx| {
                window.dispatch_action(Box::new(SelectAll), cx);
            })
            .capture_action(cx.listener(move |this, _: &MoveUp, window, cx| {
                cx.stop_propagation();
                this.step_digits(at, true, window, cx);
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, window, cx| {
                cx.stop_propagation();
                this.step_digits(at, false, window, cx);
            }))
    }

    /// The five fields of a cron of one's own, and what it says.
    fn editor_cron(form: &Form, cx: &Context<Self>) -> Div {
        let typed = form.fields[CRON].read(cx).value().trim().to_owned();
        let parts: Vec<&str> = typed.split_whitespace().collect();
        let tiles = CRON_FIELDS.into_iter().enumerate().map(|(at, name)| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(tr(name)),
                )
                .child(parts.get(at).map_or("...", |part| part).to_owned())
        });
        let valid = Schedule::parse(&typed).is_ok();
        let invalid = !valid && (form.attempted || !typed.is_empty());
        let said = if typed.is_empty() {
            tr("Enter a five-field cron.").to_owned()
        } else if !valid {
            tr("Enter a valid five-field cron before saving.").to_owned()
        } else if said_by(&typed).0 == Cadence::Custom {
            tr("Valid custom cron").to_owned()
        } else {
            words::schedule(&typed)
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label("Cron expression", cx))
            .child(field(form, CRON))
            .child(div().flex().gap_1().children(tiles))
            .child(
                div()
                    .text_xs()
                    .text_color(if invalid {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(said),
            )
    }

    fn editor_grace(form: &Form, cx: &Context<Self>) -> Div {
        let grace = form.chosen.grace;
        let said = GRACES.iter().find(|(minutes, _)| *minutes == grace);
        let said = said.map_or_else(|| grace.to_string(), |(_, words)| tr(words).to_owned());
        let options = GRACES
            .into_iter()
            .map(|(minutes, words)| (tr(words).to_owned(), minutes == grace))
            .collect();
        let pick: Pick = Rc::new(|this, at, _, cx| {
            this.choose_in_editor(|c| c.grace = GRACES[at].0, cx);
        });
        setting("Grace", cx)
            .child(select("form-grace", said, options, pick, cx))
            .child(help(GRACE_HELP, cx))
    }

    fn editor_precheck(form: &Form, cx: &Context<Self>) -> Div {
        let timeout = form.chosen.timeout;
        let said = TIMEOUTS.iter().find(|(seconds, _)| *seconds == timeout);
        let said = said.map_or_else(|| timeout.to_string(), |(_, words)| tr(words).to_owned());
        let options = TIMEOUTS
            .into_iter()
            .map(|(seconds, words)| (tr(words).to_owned(), seconds == timeout))
            .collect();
        let pick: Pick = Rc::new(|this, at, _, cx| {
            this.choose_in_editor(|c| c.timeout = TIMEOUTS[at].0, cx);
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(label("Precheck", cx))
                    .child(div().flex_1())
                    .child(label("Timeout", cx))
                    .child(
                        div()
                            .w_24()
                            .child(select("form-timeout", said, options, pick, cx)),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "automation-precheck".to_owned())
                    .child(Textarea::new(&form.precheck)),
            )
    }

    /// Whether a new worktree runs the setup of the project, where there is one.
    fn editor_advanced(form: &Form, cx: &Context<Self>) -> Option<Div> {
        let hooks = form.hooks.as_ref()?;
        let prepared = hooks.setup.is_some() || hooks.tabs.iter().any(|tab| tab.command.is_some());
        if !form.chosen.new_workspace || !prepared {
            return None;
        }
        let open = form.advanced;
        let setup = form.chosen.setup;
        let mark = if open { "\u{25be}" } else { "\u{25b8}" };
        let heading = div()
            .id("form-advanced")
            .debug_selector(|| "form-advanced".to_owned())
            .flex()
            .gap_1()
            .cursor_pointer()
            .child(mark)
            .child(tr("Advanced"))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.automations.form {
                    form.advanced = !form.advanced;
                }
                cx.notify();
            }));
        let body = open.then(|| {
            let each = div()
                .id("form-setup")
                .debug_selector(|| "form-setup".to_owned())
                .flex()
                .gap_2()
                .cursor_pointer()
                .child(if setup { "\u{2611}" } else { "\u{2610}" })
                .child(tr("Run setup for each new workspace"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.automations.form {
                        form.setup_chosen = true;
                    }
                    this.choose_in_editor(|c| c.setup = !setup, cx);
                }));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(each)
                .child(help(SETUP_HELP, cx))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading)
                .children(body),
        )
    }

    fn editor_footer(form: &Form, cx: &Context<Self>) -> Div {
        let save = if form.was.is_some() {
            "Save Changes"
        } else {
            "Create"
        };
        let problem = form.problem.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Once saved, runs automatically until paused.")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().danger)
                    .children(problem),
            )
            .child(
                button("cancel-automation", tr("Cancel"), false, cx)
                    .debug_selector(|| "cancel-automation".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
            )
            .child(
                button("save-automation", tr(save), true, cx)
                    .debug_selector(|| "save-automation".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.save_automation(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::{
        Entity, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
    };

    use super::super::tests::{click, on_the_page};
    use super::{ARGUMENTS, CRON, HOUR, MINUTE, MODEL, NAME, Surface, Workbench, add};
    use crate::automations::Store;

    fn type_into(
        view: &Entity<Workbench>,
        field: Option<usize>,
        value: &str,
        cx: &mut VisualTestContext,
    ) {
        let value = value.to_owned();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let form = this.automations.form.as_ref().expect("editor");
                match field {
                    Some(at) => form.fields[at]
                        .clone()
                        .update(cx, |input, cx| input.set_value(value, window, cx)),
                    None => form
                        .prompt
                        .clone()
                        .update(cx, |input, cx| input.set_value(value, window, cx)),
                }
            });
        });
        cx.run_until_parked();
    }

    fn digits(view: &Entity<Workbench>, at: usize, cx: &mut VisualTestContext) -> String {
        view.update(cx, |this, cx| {
            let form = this.automations.form.as_ref().expect("editor");
            form.fields[at].read(cx).value().to_string()
        })
    }

    fn prompt(view: &Entity<Workbench>, cx: &mut VisualTestContext) -> String {
        view.update(cx, |this, cx| {
            let form = this.automations.form.as_ref().expect("editor");
            form.prompt.read(cx).value().to_string()
        })
    }

    fn edit(view: &Entity<Workbench>, store: &Store, name: &str, cx: &mut VisualTestContext) {
        let was = store.automations().expect("read");
        let was = was.into_iter().find(|a| a.name == name).expect("one");
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.edit_automation(Some(was), window, cx));
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn an_automation_is_written_and_changed_and_nothing_typed_is_lost_unasked(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.clone());
        let (view, cx) = on_the_page(&root, cx);
        let shown = |cx: &mut VisualTestContext| cx.debug_bounds("save-automation").is_some();

        click("add-automation", cx);
        // A template fills what is empty, and replaces what was written only when told to.
        click("use-template", cx);
        click("template-0", cx);
        assert!(prompt(&view, cx).starts_with("Review the repository health."));
        type_into(&view, None, "look at it", cx);
        click("use-template", cx);
        click("template-1", cx);
        click("cancel", cx);
        assert_eq!(prompt(&view, cx), "look at it");
        view.update(cx, |this, cx| {
            this.choose_in_editor(|c| c.directory = None, cx);
        });
        click("save-automation", cx);
        assert!(shown(cx), "it says nowhere to run");
        view.update(cx, |this, cx| {
            this.choose_in_editor(|c| c.directory = Some(root.clone()), cx);
        });
        type_into(&view, Some(NAME), "nightly", cx);
        click("save-automation", cx);
        assert!(!shown(cx));
        let made = store.automations().expect("read").remove(0);
        assert_eq!(
            (
                made.name.as_str(),
                made.schedule.as_str(),
                made.grace_minutes
            ),
            ("nightly", "0 9 * * 1-5", 720)
        );
        assert_eq!(made.prompt, "look at it");

        store.pause("nightly", true, 0).expect("paused");
        edit(&view, &store, "nightly", cx);
        click("cancel-automation", cx);
        assert!(!shown(cx), "nothing was changed: nothing to ask");
        edit(&view, &store, "nightly", cx);
        type_into(&view, Some(MODEL), "opus", cx);
        click("cancel-automation", cx);
        click("cancel", cx);
        assert!(shown(cx));
        click("cancel-automation", cx);
        click("discard-automation", cx);
        assert!(!shown(cx));
        assert_eq!(store.automations().expect("read")[0].options.model, None);
        edit(&view, &store, "nightly", cx);
        type_into(&view, Some(MODEL), "opus", cx);
        type_into(&view, Some(NAME), "every night", cx);
        type_into(&view, Some(ARGUMENTS), "--add-dir /x", cx);
        // A chat takes no extra arguments.
        click("form-surface-chat", cx);
        click("save-automation", cx);
        let changed = store.automations().expect("read").remove(0);
        assert_eq!(changed.options.surface, Some(Surface::Chat));
        assert_eq!(changed.options.arguments, None);
        assert_eq!(changed.name, "every night");
        assert_eq!(changed.options.model.as_deref(), Some("opus"));
        assert!(changed.paused, "it stays paused");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn the_time_is_picked_a_cron_is_checked_and_an_unnamed_one_is_named(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.clone());
        let options = ["--schedule", "0 9 * * 1-5", "--prompt", "look"];
        add(&store, &root, "nightly", &options).expect("added");
        let (view, cx) = on_the_page(&root, cx);
        let shown = |cx: &mut VisualTestContext| cx.debug_bounds("save-automation").is_some();

        // The time is an hour, a minute and AM or PM; the digits keep to their range and the arrows go round.
        edit(&view, &store, "nightly", cx);
        // The schedule is further down the column of settings.
        let over = cx.debug_bounds("form-agent").expect("shown").center();
        cx.simulate_event(ScrollEvent {
            position: over,
            delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
        click("automation-field-1", cx);
        cx.simulate_input("7");
        cx.run_until_parked();
        assert_eq!(digits(&view, HOUR, cx), "7");
        click("automation-field-1", cx);
        cx.simulate_input("77");
        cx.run_until_parked();
        assert_eq!(digits(&view, HOUR, cx), "12");
        cx.simulate_keystrokes("up");
        assert_eq!(digits(&view, HOUR, cx), "1");
        cx.simulate_keystrokes("down down");
        assert_eq!(digits(&view, HOUR, cx), "11");
        click("automation-field-2", cx);
        cx.simulate_input("5");
        click("form-period", cx);
        assert_eq!(digits(&view, MINUTE, cx), "05");
        click("save-automation", cx);
        let changed = store.automations().expect("read").remove(0);
        assert_eq!(changed.schedule, "5 23 * * 1-5");

        // A cron of one's own starts from the schedule, and a wrong one is not kept.
        edit(&view, &store, "nightly", cx);
        click("form-cadence", cx);
        click("form-cadence-4", cx);
        assert_eq!(digits(&view, CRON, cx), "5 23 * * 1-5");
        type_into(&view, Some(CRON), "whenever", cx);
        click("save-automation", cx);
        assert!(shown(cx));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        click("cancel", cx);
        assert!(shown(cx), "Escape asked before the change was lost");
        click("cancel-automation", cx);
        click("discard-automation", cx);

        // One that is given no name gets Orca's, and a number when that is taken.
        for name in ["Untitled automation", "Untitled automation 2"] {
            click("add-automation", cx);
            type_into(&view, None, "look", cx);
            view.update(cx, |this, cx| {
                this.choose_in_editor(|c| c.directory = Some(root.clone()), cx);
            });
            click("save-automation", cx);
            let all = store.automations().expect("read");
            assert_eq!(all.last().expect("one").name, name);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn a_setup_that_was_not_accepted_is_asked_for_before_it_is_saved(cx: &mut TestAppContext) {
        let (view, cx, root, repository) = crate::workbench::tests::with_project("approve", cx);
        std::fs::write(
            repository.join("orca.yaml"),
            "scripts:\n  setup: make deps\n",
        )
        .expect("orca.yaml");
        std::fs::create_dir_all(root.join("store")).expect("store");
        let store = Store::new(root.join("store"));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.set_automations(Store::new(root.join("store")));
                this.refresh(window, cx);
                this.toggle_automations(window, cx);
            });
        });
        let listed = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            view.update(cx, |this, _| !this.sidebar.projects.is_empty())
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !listed(cx) {
            assert!(Instant::now() < deadline, "no project");
            std::thread::sleep(Duration::from_millis(10));
        }
        let write = |name: &str, cx: &mut VisualTestContext| {
            click("add-automation", cx);
            type_into(&view, None, "look", cx);
            type_into(&view, Some(NAME), name, cx);
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.choose_in_editor(
                        |c| {
                            c.new_workspace = true;
                            c.setup = true;
                        },
                        cx,
                    );
                    let form = this.automations.form.as_mut().expect("editor");
                    form.setup_chosen = true;
                    this.place_automation(repository.clone(), window, cx);
                });
            });
            cx.run_until_parked();
            click("save-automation", cx);
        };
        let setup = |name: &str| {
            let all = store.automations().expect("read");
            all.iter().find(|a| a.name == name).map(|a| a.options.setup)
        };

        // Without it the automation is kept, and its setup is skipped.
        write("skipping", cx);
        assert_eq!(setup("skipping"), None, "asked first");
        click("skip-setup", cx);
        assert_eq!(setup("skipping"), Some(false));
        write("running", cx);
        click("approve-setup", cx);
        assert_eq!(setup("running"), Some(true));
        // Accepted once, it is not asked again.
        write("again", cx);
        assert_eq!(setup("again"), Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_editor_says_where_the_runs_of_a_bot_are_and_their_results_go() {
        use super::{Chosen, target_of};
        use crate::automations::{Automation, ResultsTo, RunsIn};
        let chosen = |runs_in, results_to| Chosen {
            agent: "claude".to_owned(),
            directory: None,
            cadence: super::Cadence::Daily,
            day: 0,
            period: super::Period::Am,
            reuse: false,
            surface: None,
            new_workspace: false,
            setup: false,
            grace: 0,
            timeout: 0,
            runs_in,
            results_to,
        };
        let no = |_: &std::path::Path| false;
        let target = target_of(&chosen(RunsIn::Chat, ResultsTo::Thread), None, true, no);
        assert_eq!(target, Some((RunsIn::Chat, ResultsTo::Chat, None)));
        let was: Automation = serde_json::from_value(serde_json::json!({
            "name": "n", "schedule": "0 9 * * *", "agent": "claude", "directory": "/bot",
            "prompt": "p", "precheck": null, "grace_minutes": 1, "reuse": false, "paused": false, "since": 0,
            "runs_in": "new",
            "results_to": "channel", "send_to": "#ops",
        }))
        .expect("automation");
        let kept = chosen(RunsIn::New, ResultsTo::Channel);
        assert_eq!(
            target_of(&kept, Some(&was), true, no),
            Some((RunsIn::New, ResultsTo::Channel, Some("#ops".to_owned())))
        );
        // Taken from a bot to a project, it has no Chat any more.
        assert_eq!(
            target_of(&kept, Some(&was), false, |_| true),
            Some((RunsIn::New, ResultsTo::Chat, None))
        );
    }
}
