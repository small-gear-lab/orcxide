// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/right-sidebar/source-control/commit/recovery-notice.tsx
//   src/renderer/src/components/right-sidebar/source-control/ai/recovery-launch.ts
//   src/renderer/src/components/right-sidebar/source-control/ai/SourceControlAgentActionDialogForm.tsx
//   src/renderer/src/components/right-sidebar/source-control/panel/source-control-fix-split-button.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The AI actions of source control: the cards of a failed commit or push, and how an agent is started for an
//! action, at once or after the dialog that shows what it is told.

use super::bot_settings::permission_label;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::source_ai::{
    ActionId, Failed, FailedEntry, Recipe, commit_failure_prompt, failure_details, has_details,
    is_push_hook_failure, kind_label, pick_agent, push_failure_prompt, render, summarize, words,
};
use orcxide_core::{AGENTS, Error, Permissions};

use super::Workbench;
use super::dialog::button;
use super::diff::Act;
use super::launch_picker::Picker;
use super::quick::chip;
use crate::config::{DraftsConfig, SourceAiConfig};
use crate::github::item::Target;
use crate::github::write::Write;
use crate::i18n::{tr, trf};
use crate::launch::launches_of;

/// A commit or a push that failed, as it is shown until the next one.
struct Failure {
    directory: PathBuf,
    /// What git and the hooks printed.
    output: String,
    summary: String,
    /// What an agent is asked.
    prompt: String,
}

/// A commit or a push that is under way, as things were when it was asked for.
pub(super) struct Attempt {
    failed: Failed,
    directory: PathBuf,
    entries: Vec<FailedEntry>,
    message: String,
    branch: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    /// How commit messages and pull requests are drafted.
    pub(super) drafts: DraftsConfig,
    pub(super) config: SourceAiConfig,
    commit: Option<Failure>,
    push: Option<Failure>,
    /// The failure whose output is shown in a dialog.
    details: Option<(Failed, FocusHandle)>,
}

impl State {
    const fn failure(&self, failed: Failed) -> Option<&Failure> {
        match failed {
            Failed::Commit => self.commit.as_ref(),
            Failed::Push => self.push.as_ref(),
        }
    }

    /// Keep how `attempt` went; true when a card says it.
    pub(super) fn note(&mut self, attempt: Attempt, done: Result<&(), &Error>) -> bool {
        let output = match done {
            Err(Error::Git(said))
                if attempt.failed == Failed::Commit || is_push_hook_failure(said) =>
            {
                Some(said.clone())
            }
            _ => None,
        };
        let failure = output.map(|output| {
            let worktree = attempt.directory.display().to_string();
            let prompt = match attempt.failed {
                Failed::Commit => {
                    commit_failure_prompt(&output, &attempt.entries, &worktree, &attempt.message)
                }
                Failed::Push => push_failure_prompt(
                    &output,
                    &attempt.entries,
                    &worktree,
                    attempt.branch.as_deref(),
                ),
            };
            Failure {
                summary: summarize(attempt.failed, &output),
                directory: attempt.directory,
                output,
                prompt,
            }
        });
        let shown = failure.is_some();
        match attempt.failed {
            Failed::Commit => self.commit = failure,
            Failed::Push => self.push = failure,
        }
        shown
    }
}

/// What is done once an agent was started with what it was to be told.
#[derive(Clone, Default)]
pub(super) enum After {
    #[default]
    Nothing,
    /// The conversations of a pull request that the agent was given are resolved.
    Resolve {
        target: Target,
        threads: Vec<String>,
    },
}

/// What the launch dialog has beside the choice of the agent.
pub(super) struct Chosen {
    action: ActionId,
    title: String,
    description: &'static str,
    /// What `{basePrompt}` stands for.
    base: String,
    directory: PathBuf,
    /// The repository a recipe of its own can be saved for.
    repository: Option<PathBuf>,
    arguments: Entity<InputState>,
    /// The template the dialog opened with, which Reset puts back.
    first_template: String,
    save: bool,
    for_repository: bool,
    after: After,
    _typing: [Subscription; 2],
}

/// The titles of the dialog of an action.
const fn titles(action: ActionId) -> (&'static str, &'static str) {
    let described = "Choose the agent and edit the full command input before launch.";
    match action {
        ActionId::FixCommitFailure => ("Fix Commit Failure With AI", described),
        ActionId::FixPushFailure => ("Fix Push Failure With AI", described),
        ActionId::ResolveConflicts => (
            "Resolve Conflicts With AI",
            "Review and edit the full command input before starting an agent.",
        ),
        ActionId::ResolveComments => (
            "Resolve Comments With AI",
            "Review and edit the full command input before starting an agent.",
        ),
        _ => (
            "Fix With AI",
            "Review and edit the full command input before starting an agent.",
        ),
    }
}

const fn words_of_action(failed: Failed) -> (ActionId, [&'static str; 6]) {
    match failed {
        Failed::Commit => (
            ActionId::FixCommitFailure,
            [
                "Commit blocked",
                "Commit Failed",
                "Start the default AI agent to fix this commit failure",
                "Choose an agent for this commit failure",
                "Commit failure prompt is empty. Update Source Control AI settings.",
                "commit",
            ],
        ),
        Failed::Push => (
            ActionId::FixPushFailure,
            [
                "Push blocked",
                "Push Failed",
                "Start the default AI agent to fix this push failure",
                "Choose an agent for this push failure",
                "Push failure prompt is empty. Update Source Control AI settings.",
                "push",
            ],
        ),
    }
}

impl Workbench {
    pub fn set_source_ai(&mut self, config: SourceAiConfig) {
        self.ai.config = config;
    }

    /// Whether the buttons of the AI actions are shown for the changes that are shown.
    pub(super) fn ai_offered(&self) -> bool {
        let repository = self.sidebar.repository_holding(&self.diff.directory);
        self.ai.config.enabled_in(repository.as_deref())
    }

    /// What is to be kept of `act`, when it is a commit or a push.
    pub(super) fn attempt(&self, act: &Act, message: &str) -> Option<Attempt> {
        let failed = match act {
            Act::Commit { .. } | Act::CommitThen(_) => Failed::Commit,
            Act::Push | Act::Sync | Act::ForcePush(_) => Failed::Push,
            _ => return None,
        };
        let source = &self.diff.source;
        let entry = |path: &String, area: &'static str| {
            let found = self.diff.files.iter().find(|file| &file.path == path);
            let status = match found.map(|file| file.status) {
                Some('A') => "added",
                Some('D') => "deleted",
                Some('?') => "untracked",
                _ => "modified",
            };
            FailedEntry {
                path: path.clone(),
                status,
                area,
            }
        };
        let mut entries: Vec<FailedEntry> = source
            .staged
            .iter()
            .map(|path| entry(path, "staged"))
            .collect();
        if failed == Failed::Push {
            entries.extend(source.unstaged.iter().map(|path| entry(path, "unstaged")));
            let untracked = self.diff.files.iter().filter(|file| file.status == '?');
            entries.extend(untracked.map(|file| entry(&file.path, "untracked")));
        }
        Some(Attempt {
            failed,
            directory: self.diff.directory.clone(),
            entries,
            message: message.to_owned(),
            branch: source.branch.clone(),
        })
    }

    /// The cards of the failed commit and push of the directory that is shown.
    pub(super) fn failure_cards(&self, cx: &Context<Self>) -> Vec<Div> {
        [Failed::Commit, Failed::Push]
            .into_iter()
            .filter_map(|failed| {
                let failure = self
                    .ai
                    .failure(failed)
                    .filter(|one| one.directory == self.diff.directory)?;
                Some(self.failure_card(failed, failure, cx))
            })
            .collect()
    }

    fn failure_card(&self, failed: Failed, failure: &Failure, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (_, said) = words_of_action(failed);
        let name = said[5];
        let kind = kind_label(&failure.summary).map(|kind| {
            div()
                .flex_none()
                .rounded_full()
                .px_1p5()
                .bg(theme.danger.opacity(0.1))
                .text_color(theme.danger)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(kind))
        });
        let head = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size_3p5()
                    .text_color(theme.danger),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(said[0])),
            )
            .children(kind);
        let details = has_details(&failure.output, &failure.summary).then(|| {
            Button::new(SharedString::from(format!("{name}-details")))
                .outline()
                .xsmall()
                .label(tr("Details"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    this.ai.details = Some((failed, focus));
                    cx.notify();
                }))
        });
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .children(
                self.ai_offered()
                    .then(|| Self::fix_button(failed, "AI Fix", "card", cx)),
            )
            .children(details);
        div()
            .debug_selector(move || format!("{name}-failure"))
            .flex_none()
            .rounded_lg()
            .overflow_hidden()
            .border_1()
            .border_color(theme.danger.opacity(0.2))
            .child(div().h_0p5().bg(theme.danger.opacity(0.7)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .child(head)
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .line_clamp(3)
                            .text_color(theme.muted_foreground)
                            .child(failure.summary.clone()),
                    )
                    .child(actions),
            )
    }

    /// The button that starts the agent at once, and the one beside it whose menu opens the dialog.
    fn fix_button(failed: Failed, label: &'static str, at: &str, cx: &Context<Self>) -> Div {
        let (_, said) = words_of_action(failed);
        let name = said[5];
        let workbench = cx.weak_entity();
        let start = Button::new(SharedString::from(format!("{name}-fix-{at}")))
            .primary()
            .xsmall()
            .icon(IconName::Sparkles)
            .label(tr(label))
            .tooltip(tr(said[2]))
            .on_click(cx.listener(move |this, _, window, cx| this.fix_failure(failed, window, cx)));
        let choose = Button::new(SharedString::from(format!("{name}-choose-{at}")))
            .primary()
            .xsmall()
            .icon(IconName::ChevronDown)
            .tooltip(tr(said[3]))
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let workbench = workbench.clone();
                menu.item(PopupMenuItem::new(tr("Customize launch...")).on_click(
                    move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.customize_fix(failed, window, cx);
                        });
                    },
                ))
            });
        div().flex().gap_0p5().child(start).child(choose)
    }

    /// Start the saved agent, or the preferred one, on the failure.
    pub(super) fn fix_failure(
        &mut self,
        failed: Failed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(failure) = self.ai.failure(failed) else {
            return;
        };
        let (directory, prompt) = (failure.directory.clone(), failure.prompt.clone());
        let (action, said) = words_of_action(failed);
        match self.start_recipe(action, &directory, &prompt, window, cx) {
            Ok(()) => self.ai.details = None,
            Err(Refused::Empty) => self.sidebar.report(tr(said[4]).to_owned()),
            Err(Refused::Said(problem)) => self.sidebar.report(problem),
        }
        cx.notify();
    }

    pub(super) fn customize_fix(
        &mut self,
        failed: Failed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(failure) = self.ai.failure(failed) else {
            return;
        };
        let (directory, prompt) = (failure.directory.clone(), failure.prompt.clone());
        let (action, _) = words_of_action(failed);
        self.ai.details = None;
        self.ask_agent(action, directory, prompt, window, cx);
    }

    /// The dialog with what git and the hooks printed.
    pub(super) fn failure_details(&self, cx: &Context<Self>) -> Option<(&'static str, AnyElement)> {
        let (failed, focus) = self.ai.details.clone()?;
        let failure = self.ai.failure(failed)?;
        let theme = cx.theme();
        let (_, said) = words_of_action(failed);
        let close = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.ai.details = None;
            this.focus_active(window, cx);
            cx.notify();
        };
        let body =
            div()
                .flex()
                .flex_col()
                .gap_3()
                .track_focus(&focus)
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        close(this, window, cx);
                    }
                }))
                .child(
                    div()
                        .line_clamp(2)
                        .text_color(theme.muted_foreground)
                        .child(failure.summary.clone()),
                )
                .child(
                    div()
                        .id("failure-output")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted)
                        .p_3()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(failure_details(&failure.output)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .children(
                            self.ai_offered()
                                .then(|| Self::fix_button(failed, "Fix with AI", "dialog", cx)),
                        )
                        .child(button("failure-close", tr("Close"), false, cx).on_click(
                            cx.listener(move |this, _, window, cx| close(this, window, cx)),
                        )),
                );
        Some((tr(said[1]), body.into_any_element()))
    }

    /// The agents an action can start, by their ids.
    pub(super) fn action_agents(&self) -> Vec<(&'static str, String)> {
        self.launches()
            .into_iter()
            .filter_map(|launch| Some((launch.id?, launch.name)))
            .collect()
    }

    /// The agent of `recipe`.
    fn agent_of(&self, recipe: &Recipe) -> Result<&'static str, Refused> {
        let installed: Vec<&'static str> = self.action_agents().into_iter().map(|a| a.0).collect();
        let saved = recipe.named_agent();
        if saved.is_some_and(|saved| !installed.contains(&saved)) {
            return Err(Refused::said(
                "Saved AI agent is unavailable. Use Customize launch to choose another agent.",
            ));
        }
        let preferred = Some(self.agents.default.as_str());
        pick_agent(saved, preferred, &installed)
            .and_then(|id| installed.iter().copied().find(|one| *one == id))
            .ok_or_else(|| Refused::said("No enabled AI agents. Configure agents in Settings."))
    }

    /// Start the agent of the recipe of `action` with `base`, without asking.
    fn start_recipe(
        &mut self,
        action: ActionId,
        directory: &Path,
        base: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Refused> {
        let repository = self.sidebar.repository_holding(directory);
        let recipe = self.ai.config.recipe(action, repository.as_deref());
        let agent = self.agent_of(&recipe)?;
        self.start_with(agent, &recipe, directory, base, window, cx)
    }

    /// Start the agent of `action` without asking, and say why when it cannot be started.
    pub(super) fn start_saved_or_default(
        &mut self,
        action: ActionId,
        directory: &Path,
        base: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repository = self.sidebar.repository_holding(directory);
        let recipe = self.ai.config.recipe(action, repository.as_deref());
        let installed = self.action_agents();
        if action == ActionId::FixChecks
            && let Some(saved) = recipe.named_agent()
            && !installed.iter().any(|(id, _)| *id == saved)
        {
            self.sidebar.report(
                tr("Saved checks agent is not available on this workspace host.").to_owned(),
            );
            return;
        }
        match self.start_recipe(action, directory, base, window, cx) {
            Ok(()) => {}
            Err(Refused::Empty) => self
                .sidebar
                .report(tr("Could not build the agent prompt.").to_owned()),
            Err(Refused::Said(problem)) => self.sidebar.report(problem),
        }
    }

    /// As [`Self::start_saved_or_ask`], for the comments of a review, with what follows the start.
    pub(super) fn start_comments(
        &mut self,
        directory: PathBuf,
        base: String,
        title: String,
        after: After,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = ActionId::ResolveComments;
        let repository = self.sidebar.repository_holding(&directory);
        let recipe = self.ai.config.recipe(action, repository.as_deref());
        if recipe.named_agent().is_some()
            && self
                .start_recipe(action, &directory, &base, window, cx)
                .is_ok()
        {
            self.follow_start(after, directory, window, cx);
            return;
        }
        self.ask_agent(action, directory, base, window, cx);
        let resolves = matches!(&after, After::Resolve { threads, .. } if !threads.is_empty());
        if let Some(chosen) = self.quick.picker.as_mut().and_then(|p| p.action.as_mut()) {
            chosen.title = title;
            if resolves {
                chosen.description = "Review the prompt before starting an agent. After the prompt is delivered, Orcxide resolves the selected host threads.";
            }
            chosen.after = after;
        }
    }

    fn follow_start(&self, after: After, directory: PathBuf, window: &Window, cx: &Context<Self>) {
        let After::Resolve { target, threads } = after else {
            return;
        };
        let writes = threads.into_iter().map(|thread| Write::ResolveThread {
            target: target.clone(),
            thread,
            resolve: true,
        });
        self.resolve_sent(writes.collect(), directory, window, cx);
    }

    /// Start the saved agent of `action` when one is saved, else show the dialog.
    pub(super) fn start_saved_or_ask(
        &mut self,
        action: ActionId,
        directory: PathBuf,
        base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repository = self.sidebar.repository_holding(&directory);
        let recipe = self.ai.config.recipe(action, repository.as_deref());
        if recipe.named_agent().is_some()
            && self
                .start_recipe(action, &directory, &base, window, cx)
                .is_ok()
        {
            return;
        }
        self.ask_agent(action, directory, base, window, cx);
    }

    /// Name the dialog of an action, when one is open, after what it is about.
    pub(super) fn retitle_asked(&mut self, title: &str) {
        if let Some(chosen) = self.quick.picker.as_mut().and_then(|p| p.action.as_mut()) {
            title.clone_into(&mut chosen.title);
        }
    }

    /// Start `agent` as `recipe` says, in `directory`.
    fn start_with(
        &mut self,
        agent: &'static str,
        recipe: &Recipe,
        directory: &Path,
        base: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Refused> {
        let prompt = render(recipe.template(), &[("basePrompt", base)]);
        if prompt.trim().is_empty() {
            return Err(Refused::Empty);
        }
        let added = words(recipe.arguments.as_deref().unwrap_or_default())
            .map_err(|problem| Refused::Said(tr(problem).to_owned()))?;
        let mut agents = self.agents.clone();
        let own = agents.settings.entry(agent.to_owned()).or_default();
        // An empty one is the agent's own choice; none leaves what the settings of the agent say.
        for (kept, chosen) in [
            (&mut own.model, &recipe.model),
            (&mut own.effort, &recipe.effort),
        ] {
            if let Some(chosen) = chosen {
                *kept = Some(chosen.clone()).filter(|c| !c.is_empty());
            }
        }
        own.permissions = recipe.permissions.or(own.permissions);
        let Some(mut launch) = launches_of(&agents, &self.agent_search_path())
            .into_iter()
            .find(|launch| launch.id == Some(agent))
        else {
            return Err(Refused::said(
                "Saved AI agent is unavailable. Use Customize launch to choose another agent.",
            ));
        };
        launch.arguments.extend(added);
        launch.prompt = Some(prompt.trim().to_owned());
        launch.directory = Some(directory.to_owned());
        self.focus_active(window, cx);
        self.start_launch_with(launch, false, Some(&agents), window, cx);
        Ok(())
    }

    /// The dialog that shows the agent and the input of an action before it starts.
    pub(super) fn ask_agent(
        &mut self,
        action: ActionId,
        directory: PathBuf,
        base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repository = self.sidebar.repository_holding(&directory);
        let recipe = self.ai.config.recipe(action, repository.as_deref());
        let installed = self.action_agents();
        let Some(agent) = self
            .agent_of(&recipe)
            .ok()
            .or_else(|| installed.first().map(|a| a.0))
        else {
            self.sidebar
                .report(tr("No enabled AI agents. Configure agents in Settings.").to_owned());
            cx.notify();
            return;
        };
        // Saving goes where the recipe that is in force comes from.
        let for_repository = repository.as_deref().is_some_and(|path| {
            let own = self.ai.config.repositories.get(path);
            own.is_some_and(|own| {
                own.actions
                    .get(action.key())
                    .is_some_and(|recipe| recipe.agent.is_some())
            })
        });
        let first_template = recipe.template().to_owned();
        let template = first_template.clone();
        let prompt = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(5, 12);
            state.set_value(template, window, cx);
            state
        });
        let arguments = recipe.arguments.clone().unwrap_or_default();
        let arguments = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("--flag value");
            state.set_value(arguments, window, cx);
            state
        });
        // What is typed changes the warning and what saving says.
        let typing = [
            cx.subscribe(&prompt, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&arguments, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        let (title, description) = titles(action);
        let title = tr(title).to_owned();
        self.quick.picker = Some(Picker {
            agent,
            model: String::new(),
            effort: String::new(),
            permissions: Permissions::default(),
            prompt,
            action: Some(Chosen {
                action,
                title,
                description,
                base,
                directory,
                repository,
                arguments,
                first_template,
                save: true,
                for_repository,
                after: After::Nothing,
                _typing: typing,
            }),
        });
        self.pick_agent(agent, cx);
        // What the recipe chose comes before what the settings of the agent say, for the agent it chose it for.
        if recipe.named_agent().is_none_or(|saved| saved == agent)
            && let Some(picker) = &mut self.quick.picker
        {
            if let Some(model) = recipe.model {
                picker.model = model;
            }
            if let Some(effort) = recipe.effort {
                picker.effort = effort;
            }
            if let Some(permissions) = recipe.permissions {
                picker.permissions = permissions;
            }
        }
        self.focus_launch_picker(window, cx);
        cx.notify();
    }

    /// The recipe the dialog shows.
    fn recipe_shown(picker: &Picker, chosen: &Chosen, cx: &App) -> Recipe {
        Recipe {
            agent: Some(picker.agent.to_owned()),
            template: Some(picker.prompt.read(cx).value().trim().to_owned()),
            arguments: Some(chosen.arguments.read(cx).value().trim().to_owned()),
            model: Some(picker.model.clone()),
            effort: Some(picker.effort.clone()),
            permissions: Some(picker.permissions),
        }
    }

    /// Whether `shown` is what is saved where the dialog would save it.
    fn is_saved(&self, chosen: &Chosen, shown: &Recipe) -> bool {
        let repository = chosen
            .repository
            .as_deref()
            .filter(|_| chosen.for_repository);
        let saved = self.ai.config.recipe(chosen.action, repository);
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        saved.agent == shown.agent
            && saved.template() == shown.template()
            && text(&saved.arguments) == text(&shown.arguments)
            && text(&saved.model) == text(&shown.model)
            && text(&saved.effort) == text(&shown.effort)
            && saved.permissions == shown.permissions
    }

    /// Keep `recipe` as the one of `action`, for `repository` or for all.
    pub(super) fn save_recipe(
        &mut self,
        action: ActionId,
        repository: Option<&Path>,
        recipe: &Recipe,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut at = vec!["source_control_ai".to_owned()];
        if let Some(repository) = repository {
            at.push("repositories".to_owned());
            at.push(repository.display().to_string());
        }
        at.push("actions".to_owned());
        at.push(action.key().to_owned());
        let permissions = recipe
            .permissions
            .and_then(|one| serde_json::to_value(one).ok()?.as_str().map(str::to_owned));
        let fields = [
            ("agent", recipe.agent.clone()),
            ("template", recipe.template.clone()),
            ("arguments", recipe.arguments.clone()),
            ("model", recipe.model.clone()),
            ("effort", recipe.effort.clone()),
            ("permissions", permissions),
        ];
        let settings = fields
            .into_iter()
            .map(|(field, value)| {
                let mut key = at.clone();
                key.push(field.to_owned());
                (key, value.map(Into::into))
            })
            .collect();
        self.write_settings_at(settings, window, cx);
    }

    /// Start what the dialog shows, and save it when that was ticked.
    pub(super) fn start_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &self.quick.picker else {
            return;
        };
        let Some(chosen) = &picker.action else {
            return;
        };
        let recipe = Self::recipe_shown(picker, chosen, cx);
        let (agent, action, base) = (picker.agent, chosen.action, chosen.base.clone());
        let directory = chosen.directory.clone();
        let repository = chosen.repository.clone().filter(|_| chosen.for_repository);
        let save = chosen.save && !self.is_saved(chosen, &recipe);
        let after = chosen.after.clone();
        // A template that is left empty sends nothing, so the dialog stays.
        if render(recipe.template(), &[("basePrompt", &base)])
            .trim()
            .is_empty()
        {
            return;
        }
        self.quick.picker = None;
        if let Err(Refused::Said(problem)) =
            self.start_with(agent, &recipe, &directory, &base, window, cx)
        {
            self.sidebar.report(problem);
        } else {
            self.follow_start(after, directory, window, cx);
            if save {
                self.save_recipe(action, repository.as_deref(), &recipe, window, cx);
                self.focus_active(window, cx);
            }
        }
        cx.notify();
    }

    fn change_chosen(&mut self, change: impl FnOnce(&mut Chosen), cx: &mut Context<Self>) {
        if let Some(chosen) = self.quick.picker.as_mut().and_then(|p| p.action.as_mut()) {
            change(chosen);
            cx.notify();
        }
    }

    pub(super) fn chosen_view(&self, cx: &Context<Self>) -> Option<(String, AnyElement)> {
        let picker = self.quick.picker.as_ref()?;
        let chosen = picker.action.as_ref()?;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let note = |text: &'static str| div().text_xs().text_color(muted).child(tr(text));
        let row = || div().flex().flex_wrap().items_center().gap_1();
        let agents = row().children(self.action_agents().into_iter().enumerate().map(
            |(at, (id, name))| {
                chip(("pick-agent", at), name.into(), id == picker.agent, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_agent(id, cx)))
            },
        ));
        let agent = AGENTS.iter().find(|one| one.id == picker.agent);
        let permissions = Permissions::ALL
            .into_iter()
            .filter(|one| agent.is_some_and(|agent| agent.offers(*one)));
        let permissions = row().children(permissions.map(|one| {
            let chosen = one == picker.permissions;
            let said = permission_label(one, agent.map(|agent| agent.name));
            chip(("pick-permission", one as usize), said.into(), chosen, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(picker) = &mut this.quick.picker {
                        picker.permissions = one;
                        cx.notify();
                    }
                },
            ))
        }));
        let saved = self.is_saved(chosen, &Self::recipe_shown(picker, chosen, cx));
        let start = if chosen.save && !saved {
            "Save & start agent"
        } else {
            "Start agent"
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_launch_picker(window, cx);
                }
            }))
            .child(note(chosen.description))
            .child(heading("Agent"))
            .child(agents)
            .children(self.picked_model(picker, cx))
            .child(heading("Permissions"))
            .child(permissions)
            .child(heading("Arguments"))
            .child(Input::new(&chosen.arguments))
            .child(Self::template_field(picker, chosen, cx))
            .child(self.save_choice(chosen, saved, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("pick-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_launch_picker(window, cx)),
                    ))
                    .child(
                        button("pick-start", tr(start), true, cx)
                            .debug_selector(|| "pick-start".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_chosen(window, cx);
                            })),
                    ),
            );
        Some((chosen.title.clone(), body.into_any_element()))
    }

    /// The template of the dialog, with the variables it can hold.
    fn template_field(picker: &Picker, chosen: &Chosen, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let row = || div().flex().flex_wrap().items_center().gap_1();
        let template = picker.prompt.read(cx).value();
        let variables = row().children(chosen.action.variables().iter().enumerate().map(
            |(at, variable)| {
                let variable: &'static str = variable;
                chip(
                    ("pick-variable", at),
                    format!("{{{variable}}}").into(),
                    false,
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(picker) = &this.quick.picker {
                        picker.prompt.update(cx, |prompt, cx| {
                            let now = prompt.value().to_string();
                            let apart = if now.is_empty() || now.ends_with('\n') {
                                ""
                            } else {
                                " "
                            };
                            let longer = format!("{now}{apart}{{{variable}}}");
                            prompt.set_value(longer, window, cx);
                        });
                        cx.notify();
                    }
                }))
            },
        ));
        let first = chosen.first_template.clone();
        let reset = (template != first.as_str()).then(|| {
            Button::new("pick-reset")
                .outline()
                .xsmall()
                .label(tr("Reset"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(picker) = &this.quick.picker {
                        let first = first.clone();
                        picker
                            .prompt
                            .update(cx, |prompt, cx| prompt.set_value(first, window, cx));
                        cx.notify();
                    }
                }))
        });
        let missing = (!template.contains("{basePrompt}")).then(|| {
            div().text_xs().text_color(theme.danger).child(tr(
                "This template does not include {basePrompt}, so the agent will not receive Orcxide's default prompt.",
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(tr("Prompt template")),
                            )
                            .child(div().text_xs().text_color(muted).child(tr(
                                "Customize what the agent receives before Orcxide starts it.",
                            ))),
                    )
                    .children(reset),
            )
            .child(Textarea::new(&picker.prompt))
            .child(variables)
            .children(missing)
    }

    /// The box that keeps what the dialog shows, and where it is kept.
    fn save_choice(&self, chosen: &Chosen, saved: bool, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (said, under) = if saved {
            (
                "Launch recipe already saved",
                "Change the agent, arguments, or prompt template to update the saved recipe.",
            )
        } else {
            (
                "Save this prompt and don't show this review next time",
                "You can change it later in Source Control AI settings.",
            )
        };
        let tick = Checkbox::new("pick-save")
            .label(tr(said))
            .checked(chosen.save)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.change_chosen(|chosen| chosen.save = !chosen.save, cx);
            }));
        let targets = chosen.save.then(|| {
            let targets = [(false, "All repositories"), (true, "This repository")];
            let offered = targets
                .into_iter()
                .filter(|(own, _)| !own || chosen.repository.is_some());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(div().text_color(muted).child(tr("Save for")))
                .children(offered.map(|(own, said)| {
                    chip(
                        ("pick-save-for", usize::from(own)),
                        tr(said).into(),
                        own == chosen.for_repository,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_chosen(|chosen| chosen.for_repository = own, cx);
                    }))
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(tick)
            .child(div().text_xs().text_color(muted).child(tr(under)))
            .children(targets)
            .children(self.override_note(chosen, cx))
    }

    /// That a repository has an agent of its own, so that saving for all repositories changes nothing here.
    fn override_note(&self, chosen: &Chosen, cx: &Context<Self>) -> Option<Div> {
        let repository = chosen.repository.as_deref()?;
        let own = self.ai.config.repositories.get(repository)?;
        let effective = own.actions.get(chosen.action.key())?.agent.clone()?;
        let general = self.ai.config.recipe(chosen.action, None);
        let global = general
            .agent
            .unwrap_or_else(|| tr("Default agent").to_owned());
        let name = |id: String| {
            let found = self.action_agents().into_iter().find(|(one, _)| *one == id);
            found.map_or(id, |(_, name)| name)
        };
        let (global, effective) = (name(global), name(effective));
        Some(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(trf(
                    "This repository overrides your global default ({}) and currently runs {}. Save to this repository to change what runs here.",
                    &[&global, &effective],
                )),
        )
    }
}

/// Why no agent was started.
enum Refused {
    /// The template left nothing to send.
    Empty,
    Said(String),
}

impl Refused {
    fn said(text: &'static str) -> Self {
        Self::Said(tr(text).to_owned())
    }
}
