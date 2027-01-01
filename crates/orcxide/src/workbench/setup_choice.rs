// Choosing whether the setup runs follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/new-workspace/setup/WorkspaceSetupSection.tsx
//   src/renderer/src/components/new-workspace/setup/workspace-setup-composer-copy.ts
//   src/shared/workspace-setup/hooks/orca-hook-setup-config.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether the setup script and the default tab commands run in a new workspace.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::*;
use orcxide_core::{AgentStart, Hooks, SetupRun};

use super::Workbench;
use super::dialog::button;
use super::sidebar::Field;
use crate::backend::Change;
use crate::i18n::tr;

/// What would run, and whether it shall.
pub(super) struct SetupChoice {
    /// The setup script and the commands of the default tabs.
    commands: Vec<String>,
    /// The words for what it is: see [`words`].
    words: [&'static str; 3],
    ask: bool,
    /// Nothing until it is chosen, when the project asks every time.
    pub(super) run: Option<bool>,
    /// With a setup script: whether the agent starts once it has succeeded, and what the project and its `orca.yaml`
    /// say of that.
    wait: Option<(bool, bool)>,
}

impl SetupChoice {
    /// What the user changed about waiting, which the project keeps.
    pub(super) fn wait_changed(&self) -> Option<bool> {
        self.wait
            .and_then(|(now, before)| (now != before).then_some(now))
    }
}

/// The title, the choice that is preset and the question, for what there is to run.
pub(super) const fn words(setup: bool, tabs: bool) -> [&'static str; 3] {
    match (setup, tabs) {
        (true, false) => ["Setup script", "Run setup", "Run setup now?"],
        (false, _) => [
            "Default tab commands",
            "Run default tab commands",
            "Run default tab commands now?",
        ],
        (true, true) => [
            "Setup and default tab commands",
            "Run setup and default tab commands",
            "Run setup and default tab commands now?",
        ],
    }
}

/// What the policy of a project says when nothing else was said; nothing when it asks.
pub(super) const fn usual(policy: SetupRun) -> Option<bool> {
    match policy {
        SetupRun::Ask => None,
        SetupRun::RunByDefault => Some(true),
        SetupRun::SkipByDefault => Some(false),
    }
}

impl SetupChoice {
    fn of(hooks: &Hooks, policy: SetupRun) -> Option<Self> {
        let tabs: Vec<&String> = hooks
            .tabs
            .iter()
            .filter_map(|t| t.command.as_ref())
            .collect();
        let words = words(hooks.setup.is_some(), !tabs.is_empty());
        let commands: Vec<String> = hooks.setup.iter().chain(tabs).cloned().collect();
        (!commands.is_empty()).then_some(Self {
            commands,
            words,
            ask: policy == SetupRun::Ask,
            run: usual(policy),
            wait: hooks
                .setup
                .is_some()
                .then_some((hooks.agent_waits_for_setup, hooks.agent_waits_for_setup)),
        })
    }
}

impl Workbench {
    pub(super) fn setup_policy(&self, repository: &Path) -> SetupRun {
        let mut projects = self.sidebar.projects.iter();
        projects
            .find(|p| p.repository.path == repository)
            .map_or_default(|p| p.repository.settings.setup_run)
    }

    /// Read what the primary checkout would run, to offer the choice in the dialog of a new workspace.
    pub(super) fn read_setup(&self, repository: PathBuf, window: &Window, cx: &Context<Self>) {
        let policy = self.setup_policy(&repository);
        let Some(name) = self.sidebar.field.as_ref().map(|field| field.input.clone()) else {
            return;
        };
        self.with_hooks(
            repository.clone(),
            repository,
            window,
            cx,
            move |this, hooks, _, _| {
                // The dialog may have been put away meanwhile, and another one opened.
                let field = this.sidebar.field.as_mut();
                if let Some(work) = field
                    .filter(|field| field.input == name)
                    .and_then(|field| field.work.as_mut())
                {
                    // A broken `orca.yaml` is said when the workspace is made.
                    work.setup = hooks.ok().and_then(|h| SetupChoice::of(&h, policy));
                }
            },
        );
    }

    fn choose_setup(&mut self, run: bool, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        if let Some(setup) = field.work.as_mut().and_then(|work| work.setup.as_mut()) {
            setup.run = Some(run);
            field.error = None;
            cx.notify();
        }
    }

    fn choose_wait(&mut self, wait: bool, cx: &mut Context<Self>) {
        let field = self.sidebar.field.as_mut();
        if let Some(setup) = field.and_then(|f| f.work.as_mut()?.setup.as_mut())
            && let Some((now, _)) = &mut setup.wait
        {
            *now = wait;
            cx.notify();
        }
    }

    /// Keep what was chosen about waiting with the project, before its new workspace is started.
    pub(super) fn keep_wait(
        &mut self,
        repository: &Path,
        wait: Option<bool>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(wait) = wait else {
            return;
        };
        let mut projects = self.sidebar.projects.iter_mut();
        let Some(project) = projects.find(|p| p.repository.path == repository) else {
            return;
        };
        project.repository.settings.agent_start = if wait {
            AgentStart::WaitForSetup
        } else {
            AgentStart::StartImmediately
        };
        let change = Change::Configure {
            repository: repository.to_owned(),
            name: project.repository.name.clone(),
            settings: Box::new(project.repository.settings.clone()),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    pub(super) fn setup_section(field: &Field, cx: &Context<Self>) -> Option<Div> {
        let setup = field.work.as_ref()?.setup.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let [title, preset, question] = setup.words;
        let section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
            .children(
                setup
                    .commands
                    .iter()
                    .map(|command| div().text_color(muted).child(command.clone())),
            );
        let wait = setup
            .wait
            .filter(|_| setup.run != Some(false))
            .map(|(now, _)| {
                div().debug_selector(|| "setup-wait".to_owned()).child(
                    Checkbox::new("setup-wait")
                        .label(tr("Wait before agent"))
                        .checked(now)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.choose_wait(*checked, cx);
                        })),
                )
            });
        if !setup.ask {
            let run = setup.run == Some(true);
            let section = section.child(
                div()
                    .debug_selector(|| "setup-run-toggle".to_owned())
                    .child(
                        Checkbox::new("setup-run-toggle")
                            .label(tr(preset))
                            .checked(run)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.choose_setup(*checked, cx);
                            })),
                    ),
            );
            return Some(section.children(wait));
        }
        let (now, later) = if title == "Default tab commands" {
            ("Run commands now", "Skip commands")
        } else {
            ("Run setup now", "Skip for now")
        };
        let choice = |id: &'static str, label: &'static str, run: bool| {
            button(id, tr(label), setup.run == Some(run), cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| this.choose_setup(run, cx)))
        };
        Some(
            section
                .child(tr(question))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(choice("setup-now", now, true))
                        .child(choice("setup-later", later, false)),
                )
                .children(wait),
        )
    }
}
