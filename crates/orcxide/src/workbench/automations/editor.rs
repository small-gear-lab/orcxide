// The editor of an automation, its choices, defaults and templates follow Orca (https://github.com/stablyai/orca),
// commit 544803b9c3fb:
//   src/renderer/src/components/automations/authoring/AutomationEditorDialog.tsx
//   src/renderer/src/components/automations/authoring/AutomationEditorSettingsSidebar.tsx
//   src/renderer/src/components/automations/authoring/automation-draft-model.ts
//   src/renderer/src/components/automations/authoring/automation-templates.ts
//   src/renderer/src/components/automations/authoring/AutomationDraftDecision.tsx
//   src/renderer/src/components/automations/authoring/AutomationPrecheckFields.tsx
//   src/renderer/src/components/automations/authoring/AutomationMissedRunGraceField.tsx
//   src/renderer/src/components/automations/authoring/AutomationSessionField.tsx
//   src/renderer/src/components/automations/authoring/AutomationWorkspaceField.tsx
//   src/renderer/src/components/automations/authoring/AutomationSetupDecisionField.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An automation is made or changed in the place of the list of them.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::super::Workbench;
use super::super::bot_automations::{Cadence, WEEKDAYS, cron, said_by};
use super::super::confirm::{Choice, Confirmation, Line};
use super::super::dialog::button;
use super::super::setup_choice::usual;
use crate::automations::{Automation, PRECHECK_TIMEOUT};
use crate::cli::automation::{add, rewrite};
use crate::i18n::{tr, trf};

struct Template {
    label: &'static str,
    name: &'static str,
    prompt: &'static str,
    cron: &'static str,
    grace: u32,
}

const TEMPLATES: [Template; 4] = [
    Template {
        label: "Weekday repo audit",
        name: "Weekday repo audit",
        prompt: "Review the repository health. Check dependency updates, failing tests, lint/typecheck status, and risky open changes. Summarize findings and suggest the next action.",
        cron: "0 9 * * 1-5",
        grace: 720,
    },
    Template {
        label: "Release readiness",
        name: "Release readiness review",
        prompt: "Prepare a release readiness summary. Look for blockers, unmerged risky changes, missing validation, and documentation gaps. End with a concise release/no-release recommendation.",
        cron: "0 14 * * 4",
        grace: 1440,
    },
    Template {
        label: "Daily change review",
        name: "Daily change review",
        prompt: "Review recent changes in this workspace. Focus on correctness risks, UX regressions, missing tests, and follow-up tasks. Keep the report short and actionable.",
        cron: "30 16 * * *",
        grace: 180,
    },
    Template {
        label: "Hourly queue check",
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

/// The text fields, in the order of `Form::fields`.
const NAME: usize = 0;
const TIME: usize = 1;
const MINUTE: usize = 2;
const CRON: usize = 3;
const PRECHECK: usize = 4;
const BASE: usize = 5;
const MODEL: usize = 6;
const EFFORT: usize = 7;
const ARGUMENTS: usize = 8;
const FIELDS: usize = 9;

/// What the fields that need explaining say of themselves, in Orca's words.
const GRACE_HELP: &str = "If orcxide or the execution host was unavailable at the scheduled time, orcxide runs one missed occurrence when it becomes available within this window. Older missed runs are skipped.";
const SESSION_HELP: &str = "Reuse sends future runs to the previous live automation session. If that session is gone, orcxide starts a fresh one.";
const WORKSPACE_HELP: &str = "Worktree runs in the selected workspace. New run creates a fresh workspace from the selected branch each time.";
const SETUP_HELP: &str = "When this automation creates a workspace, prepare it the same way creating a worktree by hand does — run the project's setup and open its terminal tabs.";

/// What is chosen rather than typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    agent: String,
    directory: Option<PathBuf>,
    cadence: Cadence,
    /// The day of a weekly one, Sunday being 0.
    day: usize,
    reuse: bool,
    new_workspace: bool,
    setup: bool,
    grace: u32,
    timeout: u32,
}

pub(super) struct Form {
    /// The automation that is changed; none for a new one.
    was: Option<Automation>,
    fields: [Entity<InputState>; FIELDS],
    prompt: Entity<TextareaState>,
    chosen: Chosen,
    /// Whether the setup was chosen by hand, and no longer follows the policy of the project.
    setup_chosen: bool,
    /// What it said when it was opened, to know whether closing it loses anything.
    opened: (Vec<String>, Chosen),
    problem: Option<String>,
}

impl Form {
    fn said(&self, cx: &App) -> (Vec<String>, Chosen) {
        let typed = self.fields.iter().map(|f| f.read(cx).value().to_string());
        let prompt = self.prompt.read(cx).value().to_string();
        (typed.chain([prompt]).collect(), self.chosen.clone())
    }
}

/// A choice of the editor.
fn chip(id: (&'static str, usize), label: String, on: bool, cx: &App) -> Stateful<Div> {
    button(id, label, on, cx).debug_selector(move || format!("{}-{}", id.0, id.1))
}

/// A line of the editor: what it is about, and what is chosen or typed for it.
fn row(label: &'static str, cx: &App) -> Div {
    div().flex().flex_wrap().items_center().gap_1().child(
        div()
            .w_40()
            .flex_none()
            .text_color(cx.theme().muted_foreground)
            .child(tr(label)),
    )
}

fn field(form: &Form, at: usize) -> Div {
    div()
        .w_64()
        .debug_selector(move || format!("automation-field-{at}"))
        .child(Input::new(&form.fields[at]).small())
}

/// A line that explains the one above it.
fn help(text: &'static str, cx: &App) -> Div {
    div()
        .pl_40()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

/// The choice of one of two.
fn pair(
    name: &'static str,
    labels: [&'static str; 2],
    second: bool,
    set: fn(&mut Chosen, bool),
    cx: &Context<Workbench>,
) -> impl Iterator<Item = Stateful<Div>> {
    [false, true]
        .into_iter()
        .zip(labels)
        .map(move |(value, label)| {
            let id = (name, usize::from(value));
            chip(id, tr(label).to_owned(), second == value, cx).on_click(
                cx.listener(move |this, _, _, cx| this.choose_in_editor(|c| set(c, value), cx)),
            )
        })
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
        let options = was.as_ref().map_or_default(|a| a.options.clone());
        let text = |value: Option<&String>| value.cloned().unwrap_or_default();
        let custom = if cadence == Cadence::Custom {
            schedule.to_owned()
        } else {
            String::new()
        };
        let values: [(String, String); FIELDS] = [
            (
                text(was.as_ref().map(|a| &a.name)),
                tr("Weekday repo audit").to_owned(),
            ),
            (time, "HH:MM".to_owned()),
            (minute, "0–59".to_owned()),
            (custom, "0 9 * * 1-5".to_owned()),
            (
                text(was.as_ref().and_then(|a| a.precheck.as_ref())),
                tr("Command that must succeed first").to_owned(),
            ),
            (
                text(options.base_branch.as_ref()),
                tr("Project default").to_owned(),
            ),
            (text(options.model.as_ref()), tr("Agent default").to_owned()),
            (
                text(options.effort.as_ref()),
                tr("Agent default").to_owned(),
            ),
            (
                text(options.arguments.as_ref()),
                "--add-dir ../shared".to_owned(),
            ),
        ];
        let fields = values.map(|(value, placeholder)| {
            let input = Self::enter_input(Self::save_automation, window, cx);
            input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
                input.set_placeholder(placeholder, window, cx);
            });
            input
        });
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 12)
                .placeholder(tr(
                    "Run the weekly dependency audit and summarize risky changes.",
                ))
        });
        if let Some(was) = &was {
            let said = was.prompt.clone();
            prompt.update(cx, |input, cx| input.set_value(said, window, cx));
        }
        fields[NAME].update(cx, |input, cx| input.focus(window, cx));
        let chosen = Chosen {
            agent: was.as_ref().map_or_else(
                // The agent of new workspaces, when automations can run it.
                || match self.agents.default.as_str() {
                    "codex" => "codex".to_owned(),
                    _ => "claude".to_owned(),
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
            reuse: was.as_ref().is_some_and(|a| a.reuse),
            new_workspace: options.new_workspace,
            setup: options.setup,
            grace: was.as_ref().map_or(720, |a| a.grace_minutes),
            timeout: options.precheck_seconds(),
        };
        let mut chosen = chosen;
        if was.is_none() {
            chosen.setup = self.setup_by_policy(chosen.directory.as_deref());
        }
        let chosen_at_first = chosen.clone();
        let edits = was.is_some();
        let mut form = Form {
            was,
            fields,
            prompt,
            chosen,
            setup_chosen: edits,
            opened: (Vec::new(), chosen_at_first),
            problem: None,
        };
        form.opened = form.said(cx);
        self.automations.form = Some(form);
        cx.notify();
    }

    /// Whether the project of `directory` runs its setup in new workspaces without being asked.
    fn setup_by_policy(&self, directory: Option<&Path>) -> bool {
        let project = directory.and_then(|directory| {
            let mut projects = self.sidebar.projects.iter();
            projects.find(|p| p.worktrees.iter().any(|w| w.path == directory))
        });
        project
            .is_some_and(|project| usual(self.setup_policy(&project.repository.path)) == Some(true))
    }

    /// The workspaces of the projects, where an automation can run.
    fn sidebar_directories(&self) -> Vec<(String, PathBuf)> {
        let projects = self.sidebar.projects.iter();
        projects
            .flat_map(|project| {
                project.worktrees.iter().map(|worktree| {
                    let own = worktree.path.file_name().map(|n| n.to_string_lossy());
                    let name = &project.repository.name;
                    let label = match own {
                        Some(own) if worktree.path != project.repository.path => {
                            format!("{name} · {own}")
                        }
                        _ => name.clone(),
                    };
                    (label, worktree.path.clone())
                })
            })
            .collect()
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

    /// The templates that are offered where there is no automation yet.
    pub(super) fn template_offer(cx: &Context<Self>) -> Div {
        let templates = TEMPLATES.iter().enumerate().map(|(at, template)| {
            chip(("offer", at), tr(template.label).to_owned(), false, cx).on_click(
                cx.listener(move |this, _, window, cx| this.new_from_template(at, window, cx)),
            )
        });
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(tr("Start from a template"))
            .children(templates)
    }

    fn fill_template(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.automations.form else {
            return;
        };
        let template = &TEMPLATES[at];
        let (cadence, day, time, minute) = said_by(template.cron);
        form.chosen.cadence = cadence;
        form.chosen.day = day;
        form.chosen.grace = template.grace;
        for (field, value) in [
            (NAME, tr(template.name).to_owned()),
            (TIME, time),
            (MINUTE, minute),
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
        let Some(form) = &self.automations.form else {
            return;
        };
        match self.kept_form(form, cx) {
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
        let name = value(NAME);
        let chosen = &form.chosen;
        let was = form.was.as_ref();
        if name.is_empty() {
            return Err(tr("Give it a name.").to_owned());
        }
        // It is an argument of the agent: with a `-` in front it would be taken for an option.
        if prompt.is_empty() {
            return Err(tr("Enter what it should do.").to_owned());
        }
        if prompt.starts_with('-') {
            return Err(tr("Write a prompt that does not start with a dash.").to_owned());
        }
        let directory = chosen.directory.as_ref();
        let directory = directory.ok_or_else(|| tr("Choose where it runs.").to_owned())?;
        let directory = directory.to_string_lossy().into_owned();
        let store = self.bots.automations.as_ref();
        let store = store.ok_or_else(|| tr("The automations cannot be kept here.").to_owned())?;
        let renamed = was.is_none_or(|was| was.name != name);
        if renamed && store.automations()?.iter().any(|a| a.name == name) {
            return Err(tr("Another automation already has that name.").to_owned());
        }
        let (grace, timeout) = (chosen.grace.to_string(), chosen.timeout.to_string());
        let mut words = vec![
            "--agent",
            &chosen.agent,
            "--cwd",
            &directory,
            "--prompt",
            &prompt,
        ];
        let schedule;
        if let Some(on) = was.and_then(|was| was.on) {
            words.extend(["--on", on.name()]);
        } else {
            let said = cron(
                chosen.cadence,
                chosen.day,
                &value(TIME),
                &value(MINUTE),
                &value(CRON),
            );
            schedule = said.ok_or_else(|| tr("Give a time as HH:MM.").to_owned())?;
            words.extend(["--schedule", &schedule]);
        }
        words.extend(["--grace", &grace]);
        if chosen.reuse {
            words.push("--reuse");
        }
        if chosen.new_workspace {
            words.extend(["--workspace-mode", "new_per_run"]);
            words.extend(["--setup", if chosen.setup { "run" } else { "skip" }]);
        }
        let typed = [
            ("--precheck", value(PRECHECK)),
            ("--base-branch", value(BASE)),
            ("--model", value(MODEL)),
            ("--effort", value(EFFORT)),
            ("--extra-agent-args", value(ARGUMENTS)),
        ];
        for (option, value) in &typed {
            if !value.is_empty() && (chosen.new_workspace || *option != "--base-branch") {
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
        )
    }

    /// Change what is chosen in the editor.
    fn choose_in_editor(&mut self, set: impl FnOnce(&mut Chosen), cx: &mut Context<Self>) {
        if let Some(form) = &mut self.automations.form {
            set(&mut form.chosen);
        }
        cx.notify();
    }

    pub(super) fn automation_editor(&self, form: &Form, cx: &Context<Self>) -> Div {
        let heading = if form.was.is_some() {
            "Edit automation"
        } else {
            "Create automation"
        };
        let templates = TEMPLATES.iter().enumerate().map(|(at, template)| {
            chip(("template", at), tr(template.label).to_owned(), false, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.use_automation_template(at, window, cx);
                },
            ))
        });
        let problem = form.problem.clone();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .max_w(px(900.))
            .child(div().font_weight(FontWeight::BOLD).child(tr(heading)))
            .child(row("Use template", cx).children(templates))
            .child(row("Automation name", cx).child(field(form, NAME)))
            .child(row("Prompt", cx))
            .child(
                div()
                    .debug_selector(|| "automation-prompt".to_owned())
                    .child(Textarea::new(&form.prompt)),
            )
            .children(self.editor_place(form, cx))
            .children(Self::editor_time(form, cx))
            .children(Self::editor_run(form, cx))
            .children(problem.map(|problem| div().text_color(cx.theme().danger).child(problem)))
            .child(Self::editor_buttons(form, cx))
    }

    /// Who runs it, and where.
    fn editor_place(&self, form: &Form, cx: &Context<Self>) -> [Div; 2] {
        let chosen = &form.chosen;
        let mut agents = vec!["claude".to_owned(), "codex".to_owned()];
        if !agents.contains(&chosen.agent) {
            agents.push(chosen.agent.clone());
        }
        let agents = agents.into_iter().enumerate().map(|(at, agent)| {
            chip(("form-agent", at), agent.clone(), chosen.agent == agent, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    let agent = agent.clone();
                    this.choose_in_editor(|c| c.agent = agent, cx);
                }),
            )
        });
        let mut places = self.sidebar_directories();
        // The one it has now may be of no project.
        if let Some(own) = &chosen.directory
            && !places.iter().any(|(_, path)| path == own)
        {
            places.push((own.display().to_string(), own.clone()));
        }
        let places = places.into_iter().enumerate().map(|(at, (label, path))| {
            let on = chosen.directory.as_ref() == Some(&path);
            chip(("form-place", at), label, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                let path = path.clone();
                let setup = this.setup_by_policy(Some(&path));
                let follows = this
                    .automations
                    .form
                    .as_ref()
                    .is_some_and(|f| !f.setup_chosen);
                this.choose_in_editor(
                    |c| {
                        c.directory = Some(path);
                        if follows {
                            c.setup = setup;
                        }
                    },
                    cx,
                );
            }))
        });
        [
            row("Agent", cx).children(agents),
            row("Project", cx).children(places),
        ]
    }

    /// When it runs, and what is checked then.
    fn editor_time(form: &Form, cx: &Context<Self>) -> Vec<Div> {
        let chosen = &form.chosen;
        let timed = form.was.as_ref().is_none_or(|was| was.on.is_none());
        let cadences = Cadence::ALL.into_iter().enumerate().map(|(at, cadence)| {
            let on = chosen.cadence == cadence;
            chip(("form-cadence", at), tr(cadence.label()).to_owned(), on, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.choose_in_editor(|c| c.cadence = cadence, cx);
                }),
            )
        });
        let days = WEEKDAYS.into_iter().enumerate().map(|(day, label)| {
            chip(
                ("form-day", day),
                tr(label).to_owned(),
                chosen.day == day,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose_in_editor(|c| c.day = day, cx)))
        });
        let when = match chosen.cadence {
            Cadence::Hourly => div().flex().gap_1().child(field(form, MINUTE)),
            Cadence::Daily | Cadence::Weekdays => div().flex().gap_1().child(field(form, TIME)),
            Cadence::Weekly => div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(days)
                .child(field(form, TIME)),
            Cadence::Custom => div().flex().gap_1().child(field(form, CRON)),
        };
        let graces = GRACES
            .into_iter()
            .enumerate()
            .map(|(at, (minutes, label))| {
                chip(
                    ("form-grace", at),
                    tr(label).to_owned(),
                    chosen.grace == minutes,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_in_editor(|c| c.grace = minutes, cx);
                }))
            });
        let timeouts = TIMEOUTS
            .into_iter()
            .enumerate()
            .map(|(at, (seconds, label))| {
                chip(
                    ("form-timeout", at),
                    tr(label).to_owned(),
                    chosen.timeout == seconds,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_in_editor(|c| c.timeout = seconds, cx);
                }))
            });
        let schedule = timed.then(|| row("Schedule", cx).children(cadences).child(when));
        let rest = [
            row("Precheck", cx).child(field(form, PRECHECK)),
            row("Timeout", cx).children(timeouts),
            row("Grace", cx).children(graces),
            help(GRACE_HELP, cx),
        ];
        schedule.into_iter().chain(rest).collect()
    }

    /// In what session and workspace a run starts, and what the agent is told then.
    fn editor_run(form: &Form, cx: &Context<Self>) -> Vec<Div> {
        let chosen = &form.chosen;
        let setup = chosen.setup;
        let session = pair(
            "form-session",
            ["Fresh", "Reuse"],
            chosen.reuse,
            |c, v| c.reuse = v,
            cx,
        );
        let mode = pair(
            "form-workspace",
            ["Worktree", "New run"],
            chosen.new_workspace,
            |c, v| c.new_workspace = v,
            cx,
        );
        let mut rows = vec![
            row("Session", cx).children(session),
            help(SESSION_HELP, cx),
            row("Workspace", cx).children(mode),
            help(WORKSPACE_HELP, cx),
        ];
        if chosen.new_workspace {
            let each = chip(
                ("form-setup", 0),
                tr("Run setup for each new workspace").to_owned(),
                setup,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(form) = &mut this.automations.form {
                    form.setup_chosen = true;
                }
                this.choose_in_editor(|c| c.setup = !setup, cx);
            }));
            rows.push(row("Base branch", cx).child(field(form, BASE)));
            rows.push(row("Advanced", cx).child(each));
            rows.push(help(SETUP_HELP, cx));
        }
        rows.extend([
            row("Model", cx).child(field(form, MODEL)),
            row("Effort", cx).child(field(form, EFFORT)),
            row("Extra agent arguments", cx).child(field(form, ARGUMENTS)),
        ]);
        rows
    }

    fn editor_buttons(form: &Form, cx: &Context<Self>) -> Div {
        let save = if form.was.is_some() {
            "Save Changes"
        } else {
            "Create"
        };
        div()
            .flex()
            .gap_1()
            .items_center()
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
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Once saved, runs automatically until paused.")),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Entity, TestAppContext, VisualTestContext};

    use super::super::tests::{click, on_the_page};
    use super::{MODEL, NAME, Workbench};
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
        click("template-0", cx);
        assert!(prompt(&view, cx).starts_with("Review the repository health."));
        type_into(&view, None, "look at it", cx);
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
        click("save-automation", cx);
        let changed = store.automations().expect("read").remove(0);
        assert_eq!(changed.name, "every night");
        assert_eq!(changed.options.model.as_deref(), Some("opus"));
        assert!(changed.paused, "it stays paused");
        let _ = std::fs::remove_dir_all(&root);
    }
}
