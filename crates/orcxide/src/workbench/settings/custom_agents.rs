// The agents of the user on the page of the agents are ported from Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/renderer/src/components/settings/agents/AgentsPane.tsx
//   src/renderer/src/components/settings/chat/CustomCliAgentsRows.tsx
//   src/renderer/src/components/settings/chat/CustomCliAgentDialog.tsx
//   src/renderer/src/components/settings/chat/CustomCliAdvancedFields.tsx
//   src/renderer/src/components/settings/chat/custom-cli-agent-form.ts
//   src/renderer/src/components/settings/chat/CustomAcpAgentsRows.tsx
//   src/renderer/src/components/settings/chat/CustomAcpAgentDialog.tsx
//   src/renderer/src/components/settings/chat/CustomAcpAdvancedFields.tsx
//   src/renderer/src/components/settings/chat/AcpRegistryCustomStep.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agents of the user under the installed ones: a row for each, and the form that adds and edits one.

mod probe;
mod registry;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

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
use crate::config::{Config, CustomAcpAgent, CustomAgent, PermissionModes};
use crate::custom_agents::{self, LIMIT, PRESETS, Preset, PromptDelivery, StatusPreset};
use crate::i18n::{tr, trf};
pub(in crate::workbench) use registry::Registry;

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

/// What the program of an agent of the user does: speaks the Agent Client Protocol, for a chat, or runs in a
/// terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Acp,
    Cli,
}

impl Kind {
    /// The name of its list under `agents`.
    const fn list(self) -> &'static str {
        match self {
            Self::Acp => "acp",
            Self::Cli => "custom",
        }
    }
}

/// The form of one agent of the user.
pub(in crate::workbench) struct Form {
    kind: Kind,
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
    icon: Entity<InputState>,
    full_access: Entity<InputState>,
    /// The ids of its modes: ask, accept edits, approve for me, full access.
    modes: [Entity<InputState>; 4],
    login: Entity<InputState>,
    prompt: PromptDelivery,
    status: StatusPreset,
    advanced: bool,
    error: Option<String>,
    check: probe::Check,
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
    icon: String,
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
    let icon = given(&typed.icon);
    if icon
        .as_deref()
        .is_some_and(|url| !custom_agents::is_icon(url))
    {
        return Err(tr("Enter an https address or an SVG data URL for the icon.").to_owned());
    }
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
        icon,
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
        ("icon", agent.icon.as_deref()),
    ] {
        if let Some(said) = said {
            table.insert(key, value(said));
        }
    }
    table
}

/// The same for one that speaks the protocol, whose fields it has in common with one of a terminal.
/// The hint and the kept id of each of the four fields of the modes.
fn mode_values(held: Option<&PermissionModes>) -> [(&'static str, Option<&str>); 4] {
    [
        (tr("Ask (e.g. default)"), held.map(|m| m.ask.as_str())),
        (
            tr("Accept edits (optional)"),
            held.and_then(|m| m.accept_edits.as_deref()),
        ),
        (
            tr("Approve for me (optional)"),
            held.and_then(|m| m.auto.as_deref()),
        ),
        (
            tr("Full access (e.g. bypass)"),
            held.and_then(|m| m.full_access.as_deref()),
        ),
    ]
}

/// The names of the four fields of the modes, in their order.
const MODE_FIELDS: [&str; 4] = [
    "custom-mode-ask",
    "custom-mode-edits",
    "custom-mode-auto",
    "custom-mode-full",
];

fn acp_table_of(agent: &CustomAcpAgent) -> Table {
    let mut table = table_of(&CustomAgent {
        id: agent.id.clone(),
        name: agent.name.clone(),
        command: agent.command.clone(),
        env: agent.env.clone(),
        icon: agent.icon.clone(),
        ..CustomAgent::default()
    });
    if !agent.full_access_args.is_empty() {
        let flags: Array = agent.full_access_args.iter().map(String::as_str).collect();
        table.insert("full_access_args", value(flags));
    }
    if !agent.login.is_empty() {
        table.insert("login", value(&agent.login));
    }
    if let Some(modes) = &agent.permission_modes {
        let mut kept = InlineTable::new();
        for (key, id) in [
            ("ask", Some(&modes.ask)),
            ("accept-edits", modes.accept_edits.as_ref()),
            ("auto", modes.auto.as_ref()),
            ("full-access", modes.full_access.as_ref()),
        ] {
            if let Some(id) = id {
                kept.insert(key, id.as_str().into());
            }
        }
        table.insert("permission_modes", value(kept));
    }
    if let Some(origin) = &agent.registry {
        let mut kept = InlineTable::new();
        kept.insert("id", origin.id.as_str().into());
        kept.insert("version", origin.version.as_str().into());
        kept.insert("distribution", origin.distribution.as_str().into());
        table.insert("registry", value(kept));
    }
    table
}

/// The modes that the four fields name, of which "ask" must be one when there is any.
fn modes_of(typed: [String; 4]) -> Result<Option<PermissionModes>, String> {
    let [ask, accept_edits, auto, full_access] = typed.map(|id| id.trim().to_owned());
    let given = |id: String| Some(id).filter(|id| !id.is_empty());
    let modes = PermissionModes {
        ask,
        accept_edits: given(accept_edits),
        auto: given(auto),
        full_access: given(full_access),
    };
    if modes == PermissionModes::default() {
        return Ok(None);
    }
    if modes.ask.is_empty() {
        return Err(tr("Set the Ask mode id when defining agent permission modes.").to_owned());
    }
    Ok(Some(modes))
}

/// Put `new` in the place of the agent at `at` of the list `key` under `agents`, after the last without `at`; take the one at
/// `at` out without `new`.
fn put(
    document: &mut toml_edit::DocumentMut,
    key: &str,
    at: Option<usize>,
    new: Option<Table>,
) -> Result<(), String> {
    let agents = document
        .entry("agents")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| trf("{} is not a table", &["agents"]))?;
    let kept = agents.get(key).cloned().unwrap_or(Item::None);
    let mut list = match kept {
        Item::None => ArrayOfTables::new(),
        kept => kept
            .into_array_of_tables()
            .map_err(|_| trf("{} is not a table", &[&format!("agents.{key}")]))?,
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
        agents.remove(key);
    } else {
        agents.insert(key, Item::ArrayOfTables(list));
    }
    Ok(())
}

/// The ids of the agents of the user, of both kinds.
fn ids(config: &Config) -> impl Iterator<Item = &String> {
    let custom = config.agents.custom.iter().map(|a| &a.id);
    custom.chain(config.agents.acp.iter().map(|a| &a.id))
}

/// What both kinds of agents of the user are shown and removed by.
struct Kept<'a> {
    kind: Kind,
    id: &'a str,
    name: &'a str,
    command: &'a [String],
    env: &'a BTreeMap<String, String>,
    icon: Option<&'a str>,
}

impl<'a> From<&'a CustomAgent> for Kept<'a> {
    fn from(agent: &'a CustomAgent) -> Self {
        Self {
            kind: Kind::Cli,
            id: &agent.id,
            name: &agent.name,
            command: &agent.command,
            env: &agent.env,
            icon: agent.icon.as_deref(),
        }
    }
}

impl<'a> From<&'a CustomAcpAgent> for Kept<'a> {
    fn from(agent: &'a CustomAcpAgent) -> Self {
        Self {
            kind: Kind::Acp,
            id: &agent.id,
            name: &agent.name,
            command: &agent.command,
            env: &agent.env,
            icon: agent.icon.as_deref(),
        }
    }
}

/// An agent that the form is opened with.
enum Edited {
    New,
    Cli(CustomAgent),
    Acp(CustomAcpAgent),
}

impl Workbench {
    /// Write what changes one agent of the user, and follow it. `id` is absent for a new one.
    fn keep_custom_agent(
        &mut self,
        kind: Kind,
        id: Option<&str>,
        new: Option<Table>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let written = Config::load_from(Some(&files.user), &files.managed).and_then(|config| {
            let at = id.and_then(|id| match kind {
                Kind::Acp => config.agents.acp.iter().position(|a| a.id == id),
                Kind::Cli => config.agents.custom.iter().position(|a| a.id == id),
            });
            let mut document = read_document(&files.user)?;
            put(&mut document, kind.list(), at, new)?;
            save_document(&files.user, &document)
        });
        let changed = written.and_then(|()| Config::load_from(Some(&files.user), &files.managed));
        self.follow_settings(changed, window, cx);
        self.detect_for_page();
    }

    /// Open the form, with what the agent has, or empty for a new one: of the chat first, as Orca.
    fn open_custom_form(&mut self, edited: &Edited, window: &mut Window, cx: &mut Context<Self>) {
        let (kind, agent, acp) = match edited {
            Edited::New => (Kind::Acp, None, None),
            Edited::Cli(agent) => (Kind::Cli, Some(agent), None),
            Edited::Acp(agent) => (Kind::Acp, None, Some(agent)),
        };
        let kept: Option<Kept> = agent.map(Kept::from).or_else(|| acp.map(Kept::from));
        let field = |hint: &str, said: String, window: &mut Window, cx: &mut Context<Self>| {
            let hint = hint.to_owned();
            cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(hint);
                input.set_value(said, window, cx);
                input
            })
        };
        let said = |text: Option<&String>| text.cloned().unwrap_or_default();
        let text = |text: Option<&str>| text.unwrap_or_default().to_owned();
        let name = field("", text(kept.as_ref().map(|k| k.name)), window, cx);
        let id = field("", text(kept.as_ref().map(|k| k.id)), window, cx);
        let command = kept.as_ref().and_then(|k| k.command.first());
        let command = field("", said(command), window, cx);
        let rest = kept.as_ref().map_or_default(|k| {
            custom_agents::joined_arguments(k.command.get(1..).unwrap_or_default())
        });
        let arguments = field("", rest, window, cx);
        let flags = acp.map_or_default(|a| custom_agents::joined_arguments(&a.full_access_args));
        let full_access = field("--always-approve", flags, window, cx);
        let held = acp.and_then(|a| a.permission_modes.as_ref());
        let modes = mode_values(held).map(|(hint, id)| field(hint, text(id), window, cx));
        let login = field(
            "vibe login",
            text(acp.map(|a| a.login.as_str())),
            window,
            cx,
        );
        let flag = agent.and_then(|a| a.prompt_flag.as_ref());
        let flag = field("-p", said(flag), window, cx);
        let detect = agent.and_then(|a| a.detect.as_ref());
        let detect = field("openhands", said(detect), window, cx);
        let process = agent.and_then(|a| a.process.as_ref());
        let process = field("openhands", said(process), window, cx);
        let icon = agent.map(|a| &a.icon).or_else(|| acp.map(|a| &a.icon));
        let icon = field(
            "https://example.com/icon.svg",
            said(icon.and_then(Option::as_ref)),
            window,
            cx,
        );
        let lines = kept
            .as_ref()
            .map_or_default(|k| custom_agents::joined_variables(k.env));
        let variables = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(2, 8);
            input.set_value(lines, window, cx);
            input
        });
        let advanced = agent.is_some_and(|a| {
            a.detect.is_some()
                || a.process.is_some()
                || a.prompt != PromptDelivery::Paste
                || a.status != StatusPreset::None
                || a.icon.is_some()
        }) || acp.is_some_and(|a| {
            !a.full_access_args.is_empty()
                || !a.login.is_empty()
                || a.icon.is_some()
                || a.permission_modes.is_some()
        });
        name.update(cx, |input, cx| input.focus(window, cx));
        self.settings.agents.form = Some(Form {
            kind,
            full_access,
            modes,
            login,
            editing: kept.as_ref().map(|k| k.id.to_owned()),
            name,
            id,
            command,
            arguments,
            variables,
            flag,
            detect,
            process,
            icon,
            prompt: agent.map_or_default(|a| a.prompt),
            status: agent.map_or_default(|a| a.status),
            advanced,
            error: None,
            check: probe::Check::default(),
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
            icon: read(&form.icon),
        };
        let editing = form.editing.clone();
        let kind = form.kind;
        let others = ids(&config).filter(|&id| Some(id) != editing.as_ref());
        let others = others.cloned().collect();
        let new = parsed(
            &typed,
            form.prompt,
            form.status,
            editing.as_deref(),
            &others,
        );
        let full_access = custom_agents::split_arguments(&read(&form.full_access));
        let login = read(&form.login).trim().to_owned();
        // Only an agent of the protocol has modes.
        let modes = match kind {
            Kind::Cli => Ok(None),
            Kind::Acp => modes_of(form.modes.each_ref().map(read)),
        };
        match new.and_then(|new| Ok((new, modes?))) {
            Ok((new, permission_modes)) => {
                let table = match kind {
                    Kind::Cli => table_of(&new),
                    Kind::Acp => acp_table_of(&CustomAcpAgent {
                        // What came from the registry stays of it.
                        registry: (config.agents.acp.iter())
                            .find(|a| Some(&a.id) == editing.as_ref())
                            .and_then(|a| a.registry.clone()),
                        id: new.id,
                        name: new.name,
                        command: new.command,
                        env: new.env,
                        full_access_args: full_access,
                        permission_modes,
                        login,
                        icon: new.icon,
                    }),
                };
                self.settings.agents.form = None;
                self.keep_custom_agent(kind, editing.as_deref(), Some(table), window, cx);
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
        agent: &Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = vec![
            Line::Text(custom_agents::joined_arguments(agent.command)),
            Line::Warning(
                tr("Its command, arguments, variables and options are removed from your settings.")
                    .to_owned(),
            ),
        ];
        lines.extend(agent.env.keys().cloned().map(Line::Item));
        if agent.kind == Kind::Acp {
            lines.push(Line::Text(
                tr("Its chats are kept, but cannot be continued without it.").to_owned(),
            ));
        }
        // What orcxide installed goes with it; the same entry added twice keeps it for the other.
        let installed = self.installed_for(agent);
        lines.push(match &installed {
            Some((_, folder)) => Line::Warning(trf(
                "What was installed for it in {} is deleted.",
                &[&folder.display().to_string()],
            )),
            None => Line::Text(tr("The program and its own files are left alone.").to_owned()),
        });
        let (kind, id) = (agent.kind, agent.id.to_owned());
        let remove = Choice::new(
            "custom-remove-confirm",
            "Remove",
            true,
            move |this, window, cx| {
                this.keep_custom_agent(kind, Some(&id), None, window, cx);
                if let Some((entry, _)) = &installed {
                    this.remove_installed(entry, cx);
                }
            },
        );
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[agent.name]);
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The entry of the registry whose installed files only `agent` uses, and where they are.
    fn installed_for(&self, agent: &Kept) -> Option<(String, PathBuf)> {
        let config = self.settings_config().filter(|_| agent.kind == Kind::Acp)?;
        let origin = |a: &CustomAcpAgent| a.registry.as_ref().map(|r| r.id.clone());
        let own = config.agents.acp.iter().find(|a| a.id == agent.id);
        let entry = own.and_then(origin)?;
        let mut others = config.agents.acp.iter().filter(|a| a.id != agent.id);
        if others.any(|a| origin(a).as_ref() == Some(&entry)) {
            return None;
        }
        let data = self.settings.agents.registry.data()?;
        let folder = crate::acp_registry::folder(&data, &entry).filter(|f| f.is_dir())?;
        Some((entry, folder))
    }

    /// Delete what was installed of `entry`, unless the settings still have the agent.
    fn remove_installed(&mut self, entry: &str, cx: &mut Context<Self>) {
        let still = self.settings_config().is_none_or(|config| {
            let mut agents = config.agents.acp.iter();
            agents.any(|a| a.registry.as_ref().is_some_and(|r| r.id == entry))
        });
        let data = self.settings.agents.registry.data().filter(|_| !still);
        if let Some(data) = data
            && let Err(why) = crate::acp_registry::remove(&data, entry)
        {
            self.settings.said = Some(why.into());
            cx.notify();
        }
    }

    /// The agents of the user, the button that adds one and the form that is open.
    pub(super) fn custom_rows(
        &self,
        config: &Config,
        fixed: (bool, bool),
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let (custom, acp) = (&config.agents.custom, &config.agents.acp);
        let (fixed_custom, fixed_acp) = fixed;
        let heading = |text: &'static str, count: usize| {
            div()
                .flex()
                .justify_between()
                .px_4()
                .py_1()
                .bg(cx.theme().muted)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(text))
                .child(count.to_string())
                .into_any_element()
        };
        let mut rows = Vec::new();
        if !acp.is_empty() {
            rows.push(heading("Added via ACP · Chat UI", acp.len()));
        }
        rows.extend(acp.iter().enumerate().map(|(at, agent)| {
            let edited = agent.clone();
            let edit = move || Edited::Acp(edited.clone());
            let managed = agent.registry.as_ref();
            let managed = managed.map(|r| trf("Managed · v{}", &[&r.version]));
            let badges = managed.into_iter().collect();
            Self::custom_row(at, &Kept::from(agent), badges, edit, fixed_acp, cx)
        }));
        if !custom.is_empty() {
            rows.push(heading("Custom CLI · Terminal", custom.len()));
        }
        rows.extend(custom.iter().enumerate().map(|(at, agent)| {
            let status = match agent.status {
                StatusPreset::None => None,
                StatusPreset::Osc7501 => Some("OSC 7501"),
                StatusPreset::ClaudeHooks => Some(tr("Claude hooks")),
                StatusPreset::PiExtension => Some(tr("Pi extension")),
            };
            let badges = [Some(tr("Terminal")), status].into_iter().flatten();
            let badges = badges.map(str::to_owned);
            let edited = agent.clone();
            let edit = move || Edited::Cli(edited.clone());
            let kept = Kept::from(agent);
            Self::custom_row(at, &kept, badges.collect(), edit, fixed_custom, cx)
        }));
        if let Some(panel) = self.registry_panel(config, cx) {
            rows.push(panel.into_any_element());
        } else if let Some(form) = &self.settings.agents.form {
            rows.push(Self::custom_form(form, cx).into_any_element());
        } else {
            let registry = Button::new("custom-registry")
                .debug_selector(|| "custom-registry".to_owned())
                .outline()
                .small()
                .label(tr("Official ACP Registry"))
                .disabled(fixed_acp || acp.len() >= LIMIT)
                .on_click(cx.listener(|this, _, window, cx| this.open_registry(window, cx)));
            let fixed = fixed_custom && fixed_acp;
            let add = Button::new("custom-add")
                .debug_selector(|| "custom-add".to_owned())
                .outline()
                .small()
                .icon(IconName::Plus)
                .label(tr("Add agent"))
                .disabled(fixed || (acp.len() >= LIMIT && custom.len() >= LIMIT))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_custom_form(&Edited::New, window, cx);
                }));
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
                    .child(registry)
                    .children(said)
                    .into_any_element(),
            );
        }
        rows
    }

    fn custom_row(
        at: usize,
        agent: &Kept,
        badges: Vec<String>,
        edited: impl Fn() -> Edited + 'static,
        fixed: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let badge = |text: String| {
            div()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .child(text)
        };
        let prefix = agent.kind.list();
        let (kind, id, name) = (agent.kind, agent.id.to_owned(), agent.name.to_owned());
        let edit = Button::new(SharedString::from(format!("{prefix}-edit-{at}")))
            .debug_selector(move || format!("{prefix}-edit-{at}"))
            .ghost()
            .xsmall()
            .icon(IconName::Pencil)
            .tooltip(trf("Edit {}", &[&name]))
            .disabled(fixed)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_custom_form(&edited(), window, cx);
            }));
        let remove = Button::new(SharedString::from(format!("{prefix}-remove-{at}")))
            .debug_selector(move || format!("{prefix}-remove-{at}"))
            .ghost()
            .xsmall()
            .icon(IconName::Delete)
            .tooltip(trf("Remove {}", &[&name]))
            .disabled(fixed)
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(config) = this.settings_config() else {
                    return;
                };
                let found = match kind {
                    Kind::Acp => config
                        .agents
                        .acp
                        .iter()
                        .find(|a| a.id == id)
                        .map(Kept::from),
                    Kind::Cli => {
                        let mut custom = config.agents.custom.iter();
                        custom.find(|a| a.id == id).map(Kept::from)
                    }
                };
                if let Some(found) = found {
                    this.confirm_custom_removal(&found, window, cx);
                }
            }));
        div()
            .debug_selector(move || format!("{prefix}-agent-{at}"))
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
                            .children(
                                (agent.icon.filter(|url| custom_agents::is_icon(url)))
                                    .map(crate::workbench::web_picture::agent_icon),
                            )
                            .child(div().font_weight(FontWeight::MEDIUM).child(name))
                            .children(badges.into_iter().map(badge)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(custom_agents::joined_arguments(agent.command)),
                    ),
            )
            .child(edit)
            .child(remove)
            .into_any_element()
    }

    /// What the settings files say now.
    fn settings_config(&self) -> Option<Config> {
        let files = self.settings.files.as_ref()?;
        Config::load_from(Some(&files.user), &files.managed).ok()
    }

    /// Which of the two the new agent is.
    fn kind_tabs(chosen: Kind, cx: &Context<Self>) -> Div {
        let tabs = [
            (Kind::Acp, "custom-kind-acp", "Chat UI (ACP)"),
            (Kind::Cli, "custom-kind-cli", "Terminal (CLI)"),
        ];
        div().flex().gap_1().children(tabs.map(|(kind, id, name)| {
            let tab = Button::new(id)
                .debug_selector(move || id.to_owned())
                .small()
                .label(tr(name))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.settings.agents.form {
                        form.kind = kind;
                        form.error = None;
                        cx.notify();
                    }
                }));
            if kind == chosen {
                tab.primary()
            } else {
                tab.outline()
            }
        }))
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

    /// What one of the protocol does in full access, and what signs it in.
    fn protocol_options(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::form_row(
                "Full access arguments",
                Self::form_input("custom-full-access", &form.full_access, false),
            ))
            .child(div().text_xs().text_color(muted).child(tr(
                "Optional extra flags appended when launching in Full access mode.",
            )))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Agent-enforced ACP permission mode IDs (optional)")),
            )
            .child(div().text_xs().text_color(muted).child(tr(
                "Leave empty to let orcxide handle ACP permission requests (Ask / Full access).",
            )))
            .child(
                div().grid().grid_cols(2).gap_2().children(
                    form.modes
                        .iter()
                        .zip(MODE_FIELDS)
                        .map(|(input, name)| Self::form_input(name, input, false)),
                ),
            )
            .child(Self::form_row(
                "Sign-in command",
                Self::form_input("custom-login", &form.login, false),
            ))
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

    fn advanced_toggle(open: bool, cx: &Context<Self>) -> Button {
        Button::new("custom-advanced")
            .debug_selector(|| "custom-advanced".to_owned())
            .ghost()
            .xsmall()
            .icon(if open {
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
            }))
    }

    /// What "Advanced options" unfolds: the icon, and what only one of the two kinds has.
    fn advanced_of(form: &Form, cx: &Context<Self>) -> Div {
        let icon = Self::form_input("custom-icon", &form.icon, false);
        let own = match form.kind {
            Kind::Cli => Self::advanced_options(form, cx),
            Kind::Acp => Self::protocol_options(form, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::form_row("Icon URL (optional)", icon))
            .child(own)
    }

    fn custom_form(form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let new = form.editing.is_none();
        let cli = form.kind == Kind::Cli;
        let workbench = cx.weak_entity();
        let presets = (new && cli).then(|| {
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
        let title = tr(match (new, cli) {
            (true, _) => "Add custom agent",
            (false, true) => "Edit custom CLI agent",
            (false, false) => "Edit custom ACP agent",
        });
        let said = tr(if cli {
            "Launch any terminal agent CLI or alternate profile from orcxide’s new-tab menu with optional status hooks."
        } else {
            "Connect any stdio Agent Client Protocol (ACP) server to orcxide Chat UI."
        });
        let toggle = Self::advanced_toggle(form.advanced, cx);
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
            .children(new.then(|| Self::kind_tabs(form.kind, cx)))
            .child(div().text_color(muted).child(said))
            .children(presets)
            .child(Self::form_row(
                "Name",
                Self::form_input("custom-name", &form.name, false),
            ))
            .child(Self::form_row(
                "ID",
                Self::form_input("custom-id", &form.id, !new),
            ))
            .child(Self::form_row(
                "Command",
                Self::form_input("custom-command", &form.command, false),
            ))
            .child(Self::form_row(
                "Arguments",
                Self::form_input("custom-arguments", &form.arguments, false),
            ))
            .child(Self::form_row(
                "Environment variables (optional)",
                Textarea::new(&form.variables).into_any_element(),
            ))
            .child(div().text_xs().text_color(muted).child(tr(
                "One KEY=value pair per line, passed to the agent process.",
            )))
            .children((!cli).then(|| Self::connection_check(form, cx)))
            .child(div().flex().child(toggle))
            .children(form.advanced.then(|| Self::advanced_of(form, cx)))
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
    use super::{
        Config, CustomAcpAgent, CustomAgent, PermissionModes, PromptDelivery, StatusPreset,
        acp_table_of, put, table_of,
    };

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
            icon: Some("https://example.com/a.svg".to_owned()),
        };
        put(&mut document, "custom", None, Some(table_of(&new))).expect("added");
        let written = document.to_string();
        assert!(written.contains("# mine"), "{written}");
        let config = Config::parse(&written).expect("settings");
        assert_eq!(config.agents.custom[1], new);
        put(&mut document, "custom", Some(0), None).expect("removed");
        let config = Config::parse(&document.to_string()).expect("settings");
        assert_eq!(config.agents.custom, [new]);
        let chat = CustomAcpAgent {
            id: "chatty".to_owned(),
            name: "Chatty".to_owned(),
            command: ["chatty", "acp"].map(str::to_owned).to_vec(),
            env: [("A".to_owned(), "1".to_owned())].into(),
            full_access_args: vec!["--yes".to_owned()],
            permission_modes: Some(PermissionModes {
                ask: "default".to_owned(),
                accept_edits: Some("edits".to_owned()),
                auto: None,
                full_access: Some("bypass".to_owned()),
            }),
            login: "chatty login".to_owned(),
            registry: Some(crate::config::RegistryOrigin {
                id: "chatty".to_owned(),
                version: "1.0.0".to_owned(),
                distribution: "npx".to_owned(),
            }),
            icon: Some("data:image/svg+xml;base64,PHN2Zz4=".to_owned()),
        };
        put(&mut document, "acp", None, Some(acp_table_of(&chat))).expect("added");
        let config = Config::parse(&document.to_string()).expect("settings");
        assert_eq!(config.agents.acp, [chat]);
    }
}
