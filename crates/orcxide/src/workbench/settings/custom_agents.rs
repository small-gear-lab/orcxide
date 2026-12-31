// The agents of the user on the page of the agents are ported from Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/renderer/src/components/settings/agents/AgentsPane.tsx
//   src/renderer/src/components/settings/chat/CustomCliAgentsRows.tsx
//   src/renderer/src/components/settings/chat/CustomCliAgentDialog.tsx
//   src/renderer/src/components/settings/chat/CustomCliAdvancedFields.tsx
//   src/renderer/src/components/settings/chat/custom-cli-agent-form.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agents of the user under the installed ones: a row for each, and the form that adds and edits one.

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;
use toml_edit::{Array, ArrayOfTables, InlineTable, Item, Table, value};

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line};
use super::{read_document, save_document};
use crate::config::{Config, CustomAgent};
use crate::custom_agents::{self, LIMIT, PRESETS, Preset, PromptDelivery, StatusPreset};
use crate::i18n::{tr, trf};

const PROMPTS: [(PromptDelivery, &str); 3] = [
    (PromptDelivery::Paste, "Paste after start"),
    (PromptDelivery::Argument, "Positional argument"),
    (PromptDelivery::Flag, "Prompt flag (e.g. -p)"),
];

const STATUSES: [(StatusPreset, &str); 4] = [
    (StatusPreset::None, "None"),
    (StatusPreset::Osc7501, "OSC 7501 terminal status"),
    (StatusPreset::ClaudeHooks, "Claude-compatible hooks"),
    (StatusPreset::PiExtension, "Pi-compatible extension"),
];

/// The form of one agent of the user.
pub(in crate::workbench) struct Form {
    /// The id of the agent that is edited; a new one without it.
    editing: Option<String>,
    name: Entity<InputState>,
    id: Entity<InputState>,
    command: Entity<InputState>,
    arguments: Entity<InputState>,
    variables: Entity<TextareaState>,
    flag: Entity<InputState>,
    detect: Entity<InputState>,
    process: Entity<InputState>,
    prompt: PromptDelivery,
    status: StatusPreset,
    advanced: bool,
    error: Option<String>,
}

/// What was typed into a form.
struct Typed {
    name: String,
    id: String,
    command: String,
    arguments: String,
    variables: String,
    flag: String,
    detect: String,
    process: String,
}

/// The agent that was typed, or why it is none. `others` are the ids of the other agents of the user.
fn parsed(
    typed: &Typed,
    prompt: PromptDelivery,
    status: StatusPreset,
    editing: Option<&str>,
    others: &BTreeSet<String>,
) -> Result<CustomAgent, String> {
    let name = typed.name.trim();
    if name.is_empty() {
        return Err(tr("Enter a display name for this agent.").to_owned());
    }
    let id = match (editing, typed.id.trim()) {
        (None, "") => custom_agents::id_from_name(name, others),
        (editing, typed) => editing.unwrap_or(typed).to_owned(),
    };
    if custom_agents::is_reserved(&id) {
        return Err(trf(
            "“{}” is reserved for a built-in agent. Choose another id.",
            &[&id],
        ));
    }
    if !custom_agents::is_id(&id) {
        return Err(tr(
            "Id must start with a letter and use only letters, digits, hyphens, or underscores.",
        )
        .to_owned());
    }
    if others.contains(&id) {
        return Err(trf("An agent with id “{}” already exists.", &[&id]));
    }
    let command = typed.command.trim();
    if command.is_empty() {
        return Err(tr("Enter the executable or path to launch.").to_owned());
    }
    let env = custom_agents::variables(&typed.variables).map_err(|line| {
        trf(
            "Invalid environment variable line: {}. Use KEY=value.",
            &[&line],
        )
    })?;
    let given = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let mut words = vec![command.to_owned()];
    words.extend(custom_agents::split_arguments(&typed.arguments));
    Ok(CustomAgent {
        id,
        name: name.to_owned(),
        command: words,
        env,
        prompt,
        prompt_flag: given(&typed.flag).filter(|_| prompt == PromptDelivery::Flag),
        detect: given(&typed.detect),
        process: given(&typed.process),
        status,
    })
}

/// `agent` as a table of the settings file; what is as it would be unsaid is left out.
fn table_of(agent: &CustomAgent) -> Table {
    let mut table = Table::new();
    table.insert("id", value(&agent.id));
    table.insert("name", value(&agent.name));
    let command: Array = agent.command.iter().map(String::as_str).collect();
    table.insert("command", value(command));
    if !agent.env.is_empty() {
        let mut env = InlineTable::new();
        for (name, said) in &agent.env {
            env.insert(name, said.into());
        }
        table.insert("env", value(env));
    }
    let prompt = match agent.prompt {
        PromptDelivery::Paste => None,
        PromptDelivery::Argument => Some("argument"),
        PromptDelivery::Flag => Some("flag"),
    };
    let status = match agent.status {
        StatusPreset::None => None,
        StatusPreset::Osc7501 => Some("osc-7501"),
        StatusPreset::ClaudeHooks => Some("claude-hooks"),
        StatusPreset::PiExtension => Some("pi-extension"),
    };
    for (key, said) in [
        ("prompt", prompt),
        ("prompt_flag", agent.prompt_flag.as_deref()),
        ("detect", agent.detect.as_deref()),
        ("process", agent.process.as_deref()),
        ("status", status),
    ] {
        if let Some(said) = said {
            table.insert(key, value(said));
        }
    }
    table
}

/// Put `new` in the place of the agent at `at` of `[[agents.custom]]`, after the last without `at`; take the one at
/// `at` out without `new`.
fn put(
    document: &mut toml_edit::DocumentMut,
    at: Option<usize>,
    new: Option<Table>,
) -> Result<(), String> {
    let agents = document
        .entry("agents")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| trf("{} is not a table", &["agents"]))?;
    let kept = agents.get("custom").cloned().unwrap_or(Item::None);
    let mut list = match kept {
        Item::None => ArrayOfTables::new(),
        kept => kept
            .into_array_of_tables()
            .map_err(|_| trf("{} is not a table", &["agents.custom"]))?,
    };
    match (at.filter(|&at| at < list.len()), new) {
        (Some(at), Some(new)) => {
            if let Some(old) = list.get_mut(at) {
                let decor = old.decor().clone();
                *old = new;
                *old.decor_mut() = decor;
            }
        }
        (Some(at), None) => {
            list.remove(at);
        }
        (None, Some(new)) => list.push(new),
        (None, None) => {}
    }
    if list.is_empty() {
        agents.remove("custom");
    } else {
        agents.insert("custom", Item::ArrayOfTables(list));
    }
    Ok(())
}

/// The command of an agent as it would be typed.
fn command_line(agent: &CustomAgent) -> String {
    custom_agents::joined_arguments(&agent.command)
}

impl Workbench {
    /// Write what changes one agent of the user, and follow it. `id` is absent for a new one.
    fn keep_custom_agent(
        &mut self,
        id: Option<&str>,
        new: Option<&CustomAgent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let written = Config::load_from(Some(&files.user), &files.managed).and_then(|config| {
            let at = id.and_then(|id| config.agents.custom.iter().position(|a| a.id == id));
            let mut document = read_document(&files.user)?;
            put(&mut document, at, new.map(table_of))?;
            save_document(&files.user, &document)
        });
        let changed = written.and_then(|()| Config::load_from(Some(&files.user), &files.managed));
        self.follow_settings(changed, window, cx);
        self.detect_for_page();
    }

    /// Open the form, with what `agent` has, or empty for a new one.
    fn open_custom_form(
        &mut self,
        agent: Option<&CustomAgent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = |hint: &str, said: String, window: &mut Window, cx: &mut Context<Self>| {
            let hint = hint.to_owned();
            cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(hint);
                input.set_value(said, window, cx);
                input
            })
        };
        let said = |text: Option<&String>| text.cloned().unwrap_or_default();
        let name = field(
            tr("OpenHands CLI"),
            said(agent.map(|a| &a.name)),
            window,
            cx,
        );
        let id = field("openhands", said(agent.map(|a| &a.id)), window, cx);
        let command = agent.and_then(|a| a.command.first());
        let command = field("openhands", said(command), window, cx);
        let rest = agent.map_or_default(|a| {
            custom_agents::joined_arguments(a.command.get(1..).unwrap_or_default())
        });
        let arguments = field("--profile work", rest, window, cx);
        let flag = agent.and_then(|a| a.prompt_flag.as_ref());
        let flag = field("-p", said(flag), window, cx);
        let detect = agent.and_then(|a| a.detect.as_ref());
        let detect = field("openhands", said(detect), window, cx);
        let process = agent.and_then(|a| a.process.as_ref());
        let process = field("openhands", said(process), window, cx);
        let kept = agent.map_or_default(|a| custom_agents::joined_variables(&a.env));
        let variables = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(2, 8);
            input.set_value(kept, window, cx);
            input
        });
        let advanced = agent.is_some_and(|a| {
            a.detect.is_some()
                || a.process.is_some()
                || a.prompt != PromptDelivery::Paste
                || a.status != StatusPreset::None
        });
        name.update(cx, |input, cx| input.focus(window, cx));
        self.settings.agents.form = Some(Form {
            editing: agent.map(|a| a.id.clone()),
            name,
            id,
            command,
            arguments,
            variables,
            flag,
            detect,
            process,
            prompt: agent.map_or_default(|a| a.prompt),
            status: agent.map_or_default(|a| a.status),
            advanced,
            error: None,
        });
        cx.notify();
    }

    /// Fill the form with a preset.
    fn use_preset(&mut self, preset: &Preset, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.settings.agents.form else {
            return;
        };
        for (input, said) in [
            (&form.name, preset.name),
            (&form.id, ""),
            (&form.command, preset.command),
            (&form.arguments, ""),
            (&form.flag, preset.flag),
        ] {
            input.update(cx, |input, cx| input.set_value(said, window, cx));
        }
        let variables = preset.environment;
        form.variables
            .update(cx, |input, cx| input.set_value(variables, window, cx));
        form.prompt = preset.prompt;
        form.status = preset.status;
        form.advanced |=
            preset.status != StatusPreset::None || preset.prompt != PromptDelivery::Paste;
        cx.notify();
    }

    /// Write the agent of the form, or say in it why that cannot be done.
    fn save_custom_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let Some(form) = &self.settings.agents.form else {
            return;
        };
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let typed = Typed {
            name: read(&form.name),
            id: read(&form.id),
            command: read(&form.command),
            arguments: read(&form.arguments),
            variables: form.variables.read(cx).value().to_string(),
            flag: read(&form.flag),
            detect: read(&form.detect),
            process: read(&form.process),
        };
        let editing = form.editing.clone();
        let others = config.agents.custom.iter().map(|a| a.id.clone());
        let others = others.filter(|id| Some(id) != editing.as_ref()).collect();
        let new = parsed(
            &typed,
            form.prompt,
            form.status,
            editing.as_deref(),
            &others,
        );
        match new {
            Ok(new) => {
                self.settings.agents.form = None;
                self.keep_custom_agent(editing.as_deref(), Some(&new), window, cx);
            }
            Err(why) => {
                if let Some(form) = &mut self.settings.agents.form {
                    form.error = Some(why);
                }
                cx.notify();
            }
        }
    }

    /// Ask before an agent of the user is taken out of the settings.
    fn confirm_custom_removal(
        &mut self,
        agent: &CustomAgent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = vec![
            Line::Text(command_line(agent)),
            Line::Warning(
                tr("Its command, arguments, variables and options are removed from your settings.")
                    .to_owned(),
            ),
        ];
        lines.extend(agent.env.keys().cloned().map(Line::Item));
        lines.push(Line::Text(
            tr("The program and its own files are left alone.").to_owned(),
        ));
        let id = agent.id.clone();
        let remove = Choice::new(
            "custom-remove-confirm",
            "Remove",
            true,
            move |this, window, cx| this.keep_custom_agent(Some(&id), None, window, cx),
        );
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[&agent.name]);
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The agents of the user, the button that adds one and the form that is open.
    pub(super) fn custom_rows(
        &self,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let agents = &config.agents.custom;
        let mut rows = Vec::new();
        if !agents.is_empty() {
            let heading = div()
                .flex()
                .justify_between()
                .px_4()
                .py_1()
                .bg(cx.theme().muted)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr("Custom CLI · Terminal"))
                .child(agents.len().to_string());
            rows.push(heading.into_any_element());
        }
        rows.extend(
            agents
                .iter()
                .enumerate()
                .map(|(at, agent)| Self::custom_row(at, agent, fixed, cx).into_any_element()),
        );
        if let Some(form) = &self.settings.agents.form {
            rows.push(Self::custom_form(form, cx).into_any_element());
        } else {
            let add = Button::new("custom-add")
                .debug_selector(|| "custom-add".to_owned())
                .outline()
                .small()
                .icon(IconName::Plus)
                .label(tr("Add agent"))
                .disabled(fixed || agents.len() >= LIMIT)
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_custom_form(None, window, cx)),
                );
            let said = fixed.then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("set by the administrator"))
            });
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .child(add)
                    .children(said)
                    .into_any_element(),
            );
        }
        rows
    }

    fn custom_row(at: usize, agent: &CustomAgent, fixed: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let badge = |text: &'static str| {
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .child(text)
        };
        let status = match agent.status {
            StatusPreset::None => None,
            StatusPreset::Osc7501 => Some("OSC 7501"),
            StatusPreset::ClaudeHooks => Some(tr("Claude hooks")),
            StatusPreset::PiExtension => Some(tr("Pi extension")),
        };
        let (edited, removed) = (agent.clone(), agent.clone());
        let edit = Button::new(("custom-edit", at))
            .debug_selector(move || format!("custom-edit-{at}"))
            .ghost()
            .xsmall()
            .icon(IconName::Pencil)
            .tooltip(trf("Edit {}", &[&agent.name]))
            .disabled(fixed)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_custom_form(Some(&edited), window, cx);
            }));
        let remove = Button::new(("custom-remove", at))
            .debug_selector(move || format!("custom-remove-{at}"))
            .ghost()
            .xsmall()
            .icon(IconName::Delete)
            .tooltip(trf("Remove {}", &[&agent.name]))
            .disabled(fixed)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.confirm_custom_removal(&removed, window, cx);
            }));
        div()
            .debug_selector(move || format!("custom-agent-{at}"))
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(agent.name.clone()),
                            )
                            .child(badge(tr("Terminal")))
                            .children(status.map(badge)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(command_line(agent)),
                    ),
            )
            .child(edit)
            .child(remove)
    }

    /// A row of the form: what it is, and what takes it.
    fn form_row(label: &'static str, control: AnyElement) -> Div {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().w(px(200.)).flex_none().child(tr(label)))
            .child(div().flex_1().min_w_0().child(control))
    }

    fn form_input(id: &'static str, state: &Entity<InputState>, disabled: bool) -> AnyElement {
        div()
            .debug_selector(move || id.to_owned())
            .child(Input::new(state).disabled(disabled))
            .into_any_element()
    }

    /// How its status is told, how it takes a prompt and what it is found by.
    fn advanced_options(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let status = Self::form_menu(
            "custom-status",
            &STATUSES,
            form.status,
            |form, status| form.status = status,
            cx,
        );
        let prompt = Self::form_menu(
            "custom-prompt",
            &PROMPTS,
            form.prompt,
            |form, prompt| form.prompt = prompt,
            cx,
        );
        let hint = match form.status {
            StatusPreset::None => None,
            StatusPreset::Osc7501 => Some(tr(
                "Emit OSC 7501 to report live working/idle status to orcxide.",
            )),
            StatusPreset::ClaudeHooks => Some(tr(
                "orcxide gives it a Claude Code plugin with the status hooks.",
            )),
            StatusPreset::PiExtension => Some(tr(
                "orcxide installs its Pi status extension into PI_CODING_AGENT_DIR.",
            )),
        };
        let flag = (form.prompt == PromptDelivery::Flag).then(|| {
            Self::form_row(
                "Prompt flag",
                Self::form_input("custom-flag", &form.flag, false),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::form_row("Status hooks", status))
            .child(Self::form_row("Prompt delivery", prompt))
            .children(hint.map(|hint| div().text_xs().text_color(muted).child(hint)))
            .children(flag)
            .child(Self::form_row(
                "Detect executable (optional)",
                Self::form_input("custom-detect", &form.detect, false),
            ))
            .child(Self::form_row(
                "Process name (optional)",
                Self::form_input("custom-process", &form.process, false),
            ))
    }

    fn custom_form(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let new = form.editing.is_none();
        let workbench = cx.weak_entity();
        let presets = new.then(|| {
            let button = Button::new("custom-preset")
                .debug_selector(|| "custom-preset".to_owned())
                .outline()
                .small()
                .label(tr("Blank CLI or clone a built-in profile…"))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    PRESETS.iter().fold(menu, |menu, preset| {
                        let workbench = workbench.clone();
                        let item = PopupMenuItem::new(tr(preset.label));
                        menu.item(item.on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.use_preset(preset, window, cx);
                            });
                        }))
                    })
                });
            Self::form_row("Start from preset (optional)", button.into_any_element())
        });
        let title = tr(if new {
            "Add custom CLI agent"
        } else {
            "Edit custom CLI agent"
        });
        let toggle = Button::new("custom-advanced")
            .debug_selector(|| "custom-advanced".to_owned())
            .ghost()
            .xsmall()
            .icon(if form.advanced {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .label(tr("Advanced options"))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.settings.agents.form {
                    form.advanced = !form.advanced;
                    cx.notify();
                }
            }));
        let cancel = Button::new("custom-cancel")
            .debug_selector(|| "custom-cancel".to_owned())
            .outline()
            .small()
            .label(tr("Cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.agents.form = None;
                cx.notify();
            }));
        let save = Button::new("custom-save")
            .debug_selector(|| "custom-save".to_owned())
            .primary()
            .small()
            .label(tr(if new { "Add agent" } else { "Save changes" }))
            .on_click(cx.listener(|this, _, window, cx| this.save_custom_form(window, cx)));
        div()
            .debug_selector(|| "custom-form".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(muted).child(tr(
                "Launch any terminal agent CLI or alternate profile from orcxide’s new-tab menu with optional status hooks.",
            )))
            .children(presets)
            .child(Self::form_row("Name", Self::form_input("custom-name", &form.name, false)))
            .child(Self::form_row("ID", Self::form_input("custom-id", &form.id, !new)))
            .child(Self::form_row("Command", Self::form_input("custom-command", &form.command, false)))
            .child(Self::form_row("Arguments", Self::form_input("custom-arguments", &form.arguments, false)))
            .child(Self::form_row(
                "Environment variables (optional)",
                Textarea::new(&form.variables).into_any_element(),
            ))
            .child(div().text_xs().text_color(muted).child(tr(
                "One KEY=value pair per line, passed to the agent process.",
            )))
            .child(div().flex().child(toggle))
            .children(form.advanced.then(|| Self::advanced_options(form, cx)))
            .children(form.error.clone().map(|why| {
                div()
                    .debug_selector(|| "custom-error".to_owned())
                    .text_color(cx.theme().danger)
                    .child(why)
            }))
            .child(div().flex().justify_end().gap_2().child(cancel).child(save))
    }

    /// A menu of the form over `choices`, which `keep` writes into the form.
    fn form_menu<T: Copy + PartialEq + 'static>(
        id: &'static str,
        choices: &'static [(T, &'static str)],
        chosen: T,
        keep: fn(&mut Form, T),
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = choices.iter().find(|(value, _)| *value == chosen);
        let workbench = cx.weak_entity();
        Button::new(id)
            .debug_selector(move || id.to_owned())
            .outline()
            .small()
            .label(name.map_or("", |(_, name)| tr(name)))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, &(value, name)| {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(tr(name)).checked(value == chosen);
                    menu.item(item.on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            if let Some(form) = &mut this.settings.agents.form {
                                keep(form, value);
                                cx.notify();
                            }
                        });
                    }))
                })
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, CustomAgent, PromptDelivery, StatusPreset, put, table_of};

    #[test]
    fn what_is_written_is_read_back_and_the_rest_of_the_file_stays() {
        let file = "# mine\n[[agents.custom]]\nname = \"Old\"\ncommand = [\"old\"]\n";
        let mut document: toml_edit::DocumentMut = file.parse().expect("document");
        let new = CustomAgent {
            id: "mine".to_owned(),
            name: "Mine".to_owned(),
            command: ["mine", "a b"].map(str::to_owned).to_vec(),
            env: [("A".to_owned(), "1".to_owned())].into(),
            prompt: PromptDelivery::Flag,
            prompt_flag: Some("-t".to_owned()),
            detect: Some("mine".to_owned()),
            process: Some("minebin".to_owned()),
            status: StatusPreset::Osc7501,
        };
        put(&mut document, None, Some(table_of(&new))).expect("added");
        let written = document.to_string();
        assert!(written.contains("# mine"), "{written}");
        let config = Config::parse(&written).expect("settings");
        assert_eq!(config.agents.custom[1], new);
        put(&mut document, Some(0), None).expect("removed");
        let config = Config::parse(&document.to_string()).expect("settings");
        assert_eq!(config.agents.custom, [new]);
    }
}
