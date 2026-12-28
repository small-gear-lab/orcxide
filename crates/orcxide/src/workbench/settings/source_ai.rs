// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/settings/SourceControlAiDefaultsSection.tsx
//   src/renderer/src/components/settings/SourceControlAiActionDefaultRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The recipe of each AI action of source control, as the settings show and save it.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::source_ai::{
    ActionId, CUSTOM, DEFAULT_TEMPLATE, GENERATORS, Recipe, variable_description,
};

use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::quick::chip;

/// What is typed for one action.
pub(super) struct Editor {
    action: ActionId,
    /// None for the preferred agent.
    agent: Option<String>,
    arguments: Entity<InputState>,
    template: Entity<TextareaState>,
    _typing: [Subscription; 2],
}

/// The fields of the recipes, while the settings are shown.
#[derive(Default)]
pub(in crate::workbench) struct Editors {
    /// The repository whose own recipes are edited; none for those of all.
    repository: Option<PathBuf>,
    /// The actions for which that repository has, or is being given, a recipe of its own.
    customized: Vec<ActionId>,
    actions: Vec<Editor>,
    command: Option<(Entity<InputState>, Subscription)>,
}

/// Chips in a row that wraps.
fn row() -> Div {
    div().flex().flex_wrap().items_center().gap_1()
}

impl Workbench {
    pub(in crate::workbench) fn recipe_fields(
        &self,
        repository: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Editors {
        let actions = ActionId::ALL
            .into_iter()
            .map(|action| {
                let saved = self.shown_recipe(action, repository);
                let arguments = cx.new(|cx| {
                    let mut input = InputState::new(window, cx).placeholder("--flag value");
                    input.set_value(saved.arguments.clone().unwrap_or_default(), window, cx);
                    input
                });
                let template = cx.new(|cx| {
                    let mut input = TextareaState::new(window, cx).auto_grow(2, 8);
                    input.set_value(saved.template().to_owned(), window, cx);
                    input
                });
                let typing = [
                    cx.subscribe(&arguments, |_, _, event, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    }),
                    cx.subscribe(&template, |_, _, event, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    }),
                ];
                Editor {
                    action,
                    agent: saved.named_agent().map(str::to_owned),
                    arguments,
                    template,
                    _typing: typing,
                }
            })
            .collect();
        let command = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(tr("not set"));
            let own = repository
                .and_then(|path| self.ai.config.repositories.get(path))
                .and_then(|own| own.custom_command.clone());
            let typed = match repository {
                Some(_) => own.unwrap_or_default(),
                None => self.ai.config.custom_command.clone(),
            };
            input.set_value(typed, window, cx);
            input
        });
        let entered = cx.subscribe_in(&command, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let typed = input.read(cx).value().trim().to_owned();
                if let Some(repository) = this.settings.recipes.repository.clone() {
                    // An empty field stays as it was: "Use global" is what takes the command away.
                    let own = this.ai.config.repositories.get(&repository);
                    let kept = own.and_then(|own| own.custom_command.as_deref());
                    if !typed.is_empty() && kept != Some(typed.as_str()) {
                        let path = repository.display().to_string();
                        let key = ["source_control_ai", "repositories", &path, "custom_command"];
                        let key = key.map(str::to_owned).to_vec();
                        this.write_settings_at(vec![(key, Some(typed.into()))], window, cx);
                    }
                } else if typed != this.ai.config.custom_command {
                    let value = (!typed.is_empty()).then(|| typed.into());
                    this.put_setting("source_control_ai.custom_command", value, window, cx);
                }
            }
        });
        let own = repository.and_then(|path| self.ai.config.repositories.get(path));
        let customized = own.map_or_default(|own| {
            ActionId::ALL
                .into_iter()
                .filter(|action| own.actions.contains_key(action.key()))
                .collect()
        });
        Editors {
            repository: repository.map(Path::to_path_buf),
            customized,
            actions,
            command: Some((command, entered)),
        }
    }

    /// The template that `drafts.recipes`, which was set before the recipes, gives a text action.
    fn earlier_template(&self, action: ActionId) -> Option<String> {
        let recipes = &self.ai.drafts.recipes;
        let added = |words: &String| format!("{DEFAULT_TEMPLATE}\n\n{words}");
        match action {
            ActionId::CommitMessage => recipes.commit.as_ref().map(added),
            ActionId::PullRequest => recipes.pull_request.as_ref().map(added),
            ActionId::BranchName => recipes.branch_name.clone(),
            _ => None,
        }
    }

    /// The recipe of `repository`, or of all, with what `drafts.recipes` still gives it.
    fn shown_recipe(&self, action: ActionId, repository: Option<&Path>) -> Recipe {
        let mut recipe = self.ai.config.recipe(action, repository);
        recipe.template = recipe.template.or_else(|| self.earlier_template(action));
        recipe
    }

    /// What an editor would save, over what is saved already: a model, an effort and a permission stay with their
    /// agent.
    fn recipe_typed(&self, editor: &Editor, cx: &App) -> Recipe {
        let saved = self.shown_recipe(editor.action, self.settings.recipes.repository.as_deref());
        let same = saved.named_agent() == editor.agent.as_deref();
        let kept = |value: Option<String>| value.filter(|_| same);
        let arguments = editor.arguments.read(cx).value().trim().to_owned();
        let template = editor.template.read(cx).value().to_string();
        Recipe {
            agent: editor.agent.clone(),
            // The usual one is left out, unless an earlier setting would then take its place.
            template: (template != DEFAULT_TEMPLATE
                || self.earlier_template(editor.action).is_some())
            .then_some(template),
            arguments: (!arguments.is_empty()).then_some(arguments),
            model: kept(saved.model.clone()),
            effort: kept(saved.effort.clone()),
            permissions: saved.permissions.filter(|_| same),
        }
    }

    fn recipe_unsaved(&self, editor: &Editor, cx: &App) -> bool {
        let saved = self.shown_recipe(editor.action, self.settings.recipes.repository.as_deref());
        let edited = self.recipe_typed(editor, cx);
        saved.named_agent() != edited.named_agent()
            || saved.template() != edited.template()
            || saved.arguments.unwrap_or_default().trim() != edited.arguments.unwrap_or_default()
    }

    fn recipe_editor(&mut self, action: ActionId) -> Option<&mut Editor> {
        let editors = &mut self.settings.recipes.actions;
        editors.iter_mut().find(|editor| editor.action == action)
    }

    fn save_recipe_typed(&mut self, action: ActionId, window: &mut Window, cx: &mut Context<Self>) {
        let editors = &self.settings.recipes.actions;
        let Some(editor) = editors.iter().find(|editor| editor.action == action) else {
            return;
        };
        let recipe = self.recipe_typed(editor, cx);
        let repository = self.settings.recipes.repository.clone();
        self.save_recipe(action, repository.as_deref(), &recipe, window, cx);
    }

    fn discard_recipe_typed(
        &mut self,
        action: ActionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self.shown_recipe(action, self.settings.recipes.repository.as_deref());
        let Some(editor) = self.recipe_editor(action) else {
            return;
        };
        editor.agent = saved.named_agent().map(str::to_owned);
        let (arguments, template) = (editor.arguments.clone(), editor.template.clone());
        arguments.update(cx, |input, cx| {
            input.set_value(saved.arguments.clone().unwrap_or_default(), window, cx);
        });
        template.update(cx, |input, cx| {
            input.set_value(saved.template().to_owned(), window, cx);
        });
        cx.notify();
    }

    /// The agents an action can be given, each with its id and name.
    fn recipe_agents(&self, action: ActionId) -> Vec<(String, String)> {
        let installed = self.action_agents();
        let mut agents: Vec<(String, String)> = installed
            .into_iter()
            .filter(|(id, _)| !action.is_text() || GENERATORS.iter().any(|(one, _)| one == id))
            .map(|(id, name)| (id.to_owned(), name))
            .collect();
        if action.is_text() {
            agents.push((CUSTOM.to_owned(), tr("Custom command").to_owned()));
        }
        agents
    }

    /// "Default agent" and each agent the action can be given.
    fn recipe_agent_chips(&self, at: usize, editor: &Editor, cx: &Context<Self>) -> Div {
        let action = editor.action;
        let default = std::iter::once((None, tr("Default agent").to_owned()));
        let agents = self.recipe_agents(action);
        let agents = default.chain(agents.into_iter().map(|(id, name)| (Some(id), name)));
        row().children(agents.enumerate().map(|(which, (id, name))| {
            let chosen = id == editor.agent;
            chip(("recipe-agent", at * 100 + which), name.into(), chosen, cx)
                .debug_selector(move || format!("recipe-agent-{at}-{which}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editor) = this.recipe_editor(action) {
                        editor.agent.clone_from(&id);
                        cx.notify();
                    }
                }))
        }))
    }

    /// The variables of the template of `action`; one that is clicked is added to it.
    fn recipe_variables(at: usize, action: ActionId, cx: &Context<Self>) -> Div {
        row().children(
            action
                .variables()
                .iter()
                .enumerate()
                .map(|(which, variable)| {
                    let variable: &'static str = variable;
                    chip(
                        ("recipe-variable", at * 100 + which),
                        format!("{{{variable}}}").into(),
                        false,
                        cx,
                    )
                    .tooltip(move |window, cx| {
                        Tooltip::new(tr(variable_description(variable))).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(editor) = this.recipe_editor(action) else {
                            return;
                        };
                        editor.template.clone().update(cx, |input, cx| {
                            let now = input.value().to_string();
                            let apart = if now.is_empty() || now.ends_with('\n') {
                                ""
                            } else {
                                " "
                            };
                            input.set_value(format!("{now}{apart}{{{variable}}}"), window, cx);
                        });
                        cx.notify();
                    }))
                }),
        )
    }

    fn recipe_row(&self, at: usize, editor: &Editor, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let action = editor.action;
        let small = |text: SharedString| div().text_xs().text_color(muted).child(text);
        let agents = self.recipe_agent_chips(at, editor, cx);
        let variables = Self::recipe_variables(at, action, cx);
        let unsaved = self.recipe_unsaved(editor, cx);
        let supported = action.is_text().then(|| {
            let names = GENERATORS.map(|(_, name)| name).join(", ");
            small(trf("Supported agents for this recipe: {}.", &[&names]).into())
        });
        let arguments = action.is_text().then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(tr("Arguments"))
                .child(Input::new(&editor.arguments))
        });
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .child(small(
                tr(if unsaved { "Unsaved changes" } else { "Saved" }).into(),
            ))
            .child(
                Button::new(("recipe-discard", at))
                    .ghost()
                    .xsmall()
                    .label(tr("Discard"))
                    .disabled(!unsaved)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.discard_recipe_typed(action, window, cx);
                    })),
            )
            .child(
                Button::new(("recipe-save", at))
                    .debug_selector(move || format!("recipe-save-{at}"))
                    .primary()
                    .xsmall()
                    .label(tr("Save"))
                    .disabled(!unsaved)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.save_recipe_typed(action, window, cx);
                    })),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mx_4()
            .my_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr(action.label())),
                    )
                    .child(small(tr(action.description()).into())),
            )
            .child(agents)
            .children(supported)
            .children(arguments)
            .child(tr("Command template"))
            .child(Textarea::new(&editor.template))
            .child(variables)
            .child(foot)
            .into_any_element()
    }

    pub(in crate::workbench) fn keep_recipe_fields(&mut self, editors: Editors) {
        self.settings.recipes = editors;
    }

    /// The field of the "Custom command".
    pub(in crate::workbench) fn custom_command_field(&self) -> Option<&Entity<InputState>> {
        self.settings
            .recipes
            .command
            .as_ref()
            .map(|(input, _)| input)
    }

    /// Each action with whether the repository has a recipe of its own for it, and the fields of that recipe.
    pub(in crate::workbench) fn repository_recipes(
        &self,
        cx: &Context<Self>,
    ) -> Vec<(ActionId, bool, Option<AnyElement>)> {
        let editors = &self.settings.recipes;
        let rows = editors.actions.iter().enumerate();
        rows.map(|(at, editor)| {
            let own = editors.customized.contains(&editor.action);
            let fields = own.then(|| self.recipe_row(at, editor, cx));
            (editor.action, own, fields)
        })
        .collect()
    }

    /// Show the fields of a recipe of the repository's own, which starts as that of all.
    pub(in crate::workbench) fn customize_recipe(
        &mut self,
        action: ActionId,
        cx: &mut Context<Self>,
    ) {
        let customized = &mut self.settings.recipes.customized;
        if !customized.contains(&action) {
            customized.push(action);
            cx.notify();
        }
    }

    /// "Action recipes", and the custom command once a recipe uses it.
    pub(super) fn recipe_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let editors = &self.settings.recipes;
        if editors.actions.is_empty() {
            return Vec::new();
        }
        let heading = div()
            .px_4()
            .pt_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Action recipes")),
            )
            .child(div().text_xs().text_color(muted).child(tr(
                "Use variables to include context. Default follows your preferred agent.",
            )));
        let used = !self.ai.config.custom_command.is_empty()
            || editors
                .actions
                .iter()
                .any(|e| e.agent.as_deref() == Some(CUSTOM));
        let command = editors.command.as_ref().filter(|_| used).map(|(input, _)| {
            div()
                .px_4()
                .py_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Custom command")),
                )
                .child(div().text_xs().text_color(muted).child(tr(
                    "Command line Orcxide runs when a text recipe uses Custom command.",
                )))
                .child(Input::new(input))
                .into_any_element()
        });
        let rows = editors.actions.iter().enumerate();
        std::iter::once(heading.into_any_element())
            .chain(rows.map(|(at, editor)| self.recipe_row(at, editor, cx)))
            .chain(command)
            .collect()
    }
}
