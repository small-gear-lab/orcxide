// The catalog of the agents and the settings of each are ported from Orca (https://github.com/stablyai/orca), commit
// 9e2ada721b08:
//   src/renderer/src/components/settings/agents/AgentsPane.tsx
//   src/renderer/src/components/settings/agents/launch/AgentDetectionCatalog.tsx
//   src/renderer/src/components/settings/agents/launch/AgentCatalogRow.tsx
//   src/shared/agent-launch/catalog/tui-agent-selection.ts (what turning an agent off does)
//   src/shared/shell/path/shell-path-hydration.ts (reading the PATH of the login shell)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The "Agents" page of the settings: the installed and the missing agents, and how each is started.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{AGENTS, Agent, Permissions, effort_name, efforts, models};
use toml_edit::{Array, InlineTable, Value};

use super::super::Workbench;
use super::super::chat::shows_as_chat;
use super::super::dialog::button;
use super::custom_agents::{Form, Registry};
use super::{managed, switch};
use crate::config::{AgentSettings, Config, Surface};
use crate::i18n::{tr, trf};
use crate::launch::{command_of, permissions_of};
use crate::terminal_view::TerminalView;

/// Whether the agent has a chat, over its transcripts or over its protocol.
fn has_chat(id: &str) -> bool {
    shows_as_chat(id, false) || crate::acp::spec_of(id).is_some()
}

/// One field of the row that is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Field {
    Command,
    Arguments,
    Environment,
}

impl Field {
    const fn key(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Arguments => "args",
            Self::Environment => "env",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Command => "Command",
            Self::Arguments => "Arguments",
            Self::Environment => "Environment",
        }
    }

    fn shown(self, own: &AgentSettings) -> String {
        match self {
            Self::Command => own.command.clone().unwrap_or_default(),
            Self::Arguments => joined(own.args.iter().map(String::as_str)),
            Self::Environment => {
                let pairs: Vec<String> = own.env.iter().map(|(n, v)| format!("{n}={v}")).collect();
                joined(pairs.iter().map(String::as_str))
            }
        }
    }
}

/// The row that is open, with its fields.
pub(super) struct Open {
    id: &'static str,
    fields: Vec<(Field, Entity<InputState>, Subscription)>,
    /// The sign-in of `ZCode` in a terminal of this row, and whether it is the one for an API key.
    sign_in: Option<(bool, Entity<TerminalView>)>,
}

// Ported from `src/renderer/src/components/settings/agents/launch/ZcodeCliSetupSection.tsx` of Orca
// (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
// licenses/orca-MIT.txt.
/// The ways to sign in to `ZCode`: the key of the button, its words and what follows the program in the command.
const ZCODE_SIGN_INS: [(&str, &str, &[&str]); 3] = [
    (
        "zcode-zai",
        "Z.AI browser sign-in",
        &["login", "zai", "--no-browser"],
    ),
    (
        "zcode-bigmodel",
        "BigModel browser sign-in",
        &["login", "bigmodel", "--no-browser"],
    ),
    ("zcode-api-key", "ZCode API-key setup", &[]),
];

pub(super) struct Page {
    /// Which of the catalog are installed here, as last looked for.
    detected: Vec<&'static str>,
    open: Option<Open>,
    /// Where agents open was changed since the page was opened: those that keep a choice of their own are named.
    pub(super) surface_changed: bool,
    /// The agent of the user that is being added or edited.
    pub(super) form: Option<Form>,
    /// The official ACP registry, as far as it is open.
    pub(in crate::workbench) registry: Registry,
    /// The hooks of each agent are listed under their switch.
    hooks_open: bool,
    refreshing: bool,
    /// The shell that is asked for its `PATH` when the agents are looked for again.
    shell: Option<OsString>,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            detected: Vec::new(),
            open: None,
            surface_changed: false,
            form: None,
            registry: Registry::default(),
            hooks_open: false,
            refreshing: false,
            // A test never runs the shell of whoever runs it.
            shell: std::env::var_os("SHELL").filter(|_| !cfg!(test)),
        }
    }
}

impl Page {
    /// Forget the row that is open, when the settings are closed or opened.
    pub(super) fn close(&mut self) {
        self.open = None;
        self.surface_changed = false;
        self.form = None;
        self.registry.close();
        self.hooks_open = false;
    }
}

/// The word as a shell would need it written to keep it one.
fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./=:,@+%".contains(c));
    if plain {
        word.to_owned()
    } else if word.contains('\'') {
        let mut kept = String::from("\"");
        for c in word.chars() {
            if "\\\"$`".contains(c) {
                kept.push('\\');
            }
            kept.push(c);
        }
        kept.push('"');
        kept
    } else {
        format!("'{word}'")
    }
}

fn joined<'a>(words: impl Iterator<Item = &'a str>) -> String {
    words.map(quoted).collect::<Vec<_>>().join(" ")
}

/// What `field` of an agent is given in the file for what was typed; nothing for an empty one.
fn typed(field: Field, text: &str) -> Result<Option<Value>, &'static str> {
    const UNCLOSED: &str =
        "Words as a shell splits them, with quotes closed and nothing only a shell does.";
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let words = crate::bot_tools::words(text).ok_or(UNCLOSED)?;
    Ok(Some(match field {
        Field::Command => text.into(),
        Field::Arguments => words.iter().map(String::as_str).collect::<Array>().into(),
        Field::Environment => {
            let mut table = InlineTable::new();
            let mut pairs = BTreeMap::new();
            for word in &words {
                let (name, value) = word.split_once('=').ok_or("Variables are NAME=value.")?;
                let fine = !name.is_empty()
                    && !name.starts_with(|c: char| c.is_ascii_digit())
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !fine {
                    return Err("Variables are NAME=value.");
                }
                pairs.insert(name, value);
            }
            for (name, value) in pairs {
                table.insert(name, value.into());
            }
            table.into()
        }
    }))
}

/// The `PATH` that the login shell of the user has; nothing when it does not answer in time.
fn path_of(shell: &OsStr) -> Option<OsString> {
    const MARK: &str = "__ORCXIDE_PATH__";
    let mut child = Command::new(shell)
        .args(["-ilc", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Read on a thread of its own: what the shell prints on the way must not fill the pipe and stop it.
    let mut out = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let mut piece = [0; 4096];
        while let Ok(read @ 1..) = out.read(&mut piece) {
            said.extend_from_slice(&piece[..read]);
            let text = String::from_utf8_lossy(&said);
            // What a rc file starts may keep the pipe open; the second mark is the end.
            if let Some(path) = text
                .split(MARK)
                .nth(1)
                .filter(|_| text.matches(MARK).count() > 1)
            {
                let _ = send.send(path.to_owned());
                break;
            }
        }
    });
    let path = receive.recv_timeout(Duration::from_secs(5)).ok();
    let waited = Instant::now();
    while child.try_wait().ok()?.is_none() && waited.elapsed() < Duration::from_millis(200) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    path.filter(|path| !path.is_empty()).map(OsString::from)
}

/// The directories of `first`, then those of `then` that are not among them.
fn merged(first: &OsStr, then: &OsStr) -> OsString {
    let mut directories: Vec<_> = std::env::split_paths(first).collect();
    for directory in std::env::split_paths(then) {
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    std::env::join_paths(directories).unwrap_or_else(|_| then.to_owned())
}

impl Workbench {
    #[cfg(test)]
    pub(in crate::workbench) fn look_for_agents_with(&mut self, shell: OsString) {
        self.settings.agents.shell = Some(shell);
    }

    fn search_of_agents(&self) -> OsString {
        self.agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH").filter(|_| !cfg!(test)))
            .unwrap_or_default()
    }

    /// Look for the agents of the catalog, disabled ones too.
    pub(super) fn detect_for_page(&mut self) {
        let search = self.search_of_agents();
        self.settings.agents.detected = AGENTS
            .iter()
            .filter(|agent| {
                let own = self.agents.settings.get(agent.id);
                let own = own.and_then(|own| own.command.as_deref());
                agent.installed(&search).is_some()
                    || (own.is_some() && command_of(agent, own, &search).is_some())
            })
            .map(|agent| agent.id)
            .collect();
    }

    /// Read the `PATH` of the login shell again, and look for the agents on it.
    fn refresh_agents(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.settings.agents.refreshing {
            return;
        }
        let Some(shell) = self.settings.agents.shell.clone() else {
            self.detect_for_page();
            cx.notify();
            return;
        };
        self.settings.agents.refreshing = true;
        let asked = cx.background_spawn(async move { path_of(&shell) });
        cx.spawn_in(window, async move |this, cx| {
            let path = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.agents.refreshing = false;
                if let Some(path) = path {
                    this.agent_path = Some(merged(&path, &this.search_of_agents()));
                    this.install_hooks();
                }
                this.detect_for_page();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Turn an agent off or on; one that is turned off is no longer the default.
    fn set_agent_enabled(
        &mut self,
        id: &'static str,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let config = match Config::load_from(Some(&files.user), &files.managed) {
            Ok(config) => config,
            Err(error) => {
                self.settings.said = Some(error.into());
                cx.notify();
                return;
            }
        };
        let mut disabled = config.agents.disabled;
        disabled.retain(|other| other != id);
        if !enabled {
            disabled.push(id.to_owned());
        }
        let disabled: Array = disabled.iter().map(String::as_str).collect();
        self.put_setting("agents.disabled", Some(disabled.into()), window, cx);
        if !enabled && config.agents.default == id {
            self.put_setting("agents.default", None, window, cx);
        }
    }

    // The list of agents under "Agent status hooks" is ported from Orca (https://github.com/stablyai/orca),
    // commit e00f8a7b6: src/renderer/src/components/settings/agents/behavior/AgentStatusHooksSetting.tsx.
    // Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
    /// The title of the switch of the hooks, with what opens the list of the agents while it is on.
    pub(super) fn hooks_title(&self, title: &'static str, on: bool, cx: &Context<Self>) -> Div {
        let open = self.settings.agents.hooks_open;
        let chevron = on.then(|| {
            Button::new("hooks-per-agent")
                .debug_selector(|| "hooks-per-agent".to_owned())
                .icon(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .ghost()
                .xsmall()
                .tooltip(tr(title))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.settings.agents.hooks_open = !this.settings.agents.hooks_open;
                    cx.notify();
                }))
        });
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
            .children(chevron)
    }

    /// A switch for each installed agent that has hooks.
    pub(super) fn hook_rows(
        &self,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !self.settings.agents.hooks_open || !config.agents.status_hooks {
            return None;
        }
        let search = self.hook_search_path();
        let rows = AGENTS.iter().filter(|agent| {
            crate::agent_hooks::speaks(agent.id)
                && !config.agents.disabled.iter().any(|id| id == agent.id)
                && agent.installed(&search).is_some()
        });
        let rows = rows.map(|agent| {
            let id = agent.id;
            // What is in the files of the agent is shown, else what is saved.
            let there = self.hook_places.as_ref();
            let there = there.and_then(|places| crate::agent_hooks::present(places, id));
            let on = there
                .unwrap_or_else(|| !config.agents.status_hooks_off.iter().any(|off| off == id));
            div()
                .id(SharedString::from(format!("hooks-of-{id}")))
                .debug_selector(move || format!("hooks-of-{id}"))
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(div().flex_1().min_w_0().child(agent.name))
                .child(switch(on, cx))
                .when(!fixed, |row| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set_agent_hooks(id, !on, window, cx);
                        }))
                })
        });
        Some(div().px_8().pb_3().flex().flex_col().children(rows))
    }

    fn set_agent_hooks(
        &mut self,
        id: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut off = self.agents.status_hooks_off.clone();
        // The files can say otherwise than the settings, which then stay as they are.
        let saved = off.iter().any(|other| other == id) != on;
        off.retain(|other| other != id);
        if !on {
            off.push(id.to_owned());
        }
        let off: Array = off.iter().map(String::as_str).collect();
        self.put_setting("agents.status_hooks_off", Some(off.into()), window, cx);
        if saved {
            self.install_hooks();
        }
        // The files are written aside, and read again when that is likely done.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Open the settings of one agent, or close them.
    fn open_agent_settings(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.agents.open.take().is_some_and(|o| o.id == id) {
            cx.notify();
            return;
        }
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let own = config.agents.settings.get(id).cloned().unwrap_or_default();
        let fields = [Field::Command, Field::Arguments, Field::Environment]
            .map(|field| {
                let hint = match field {
                    Field::Command => trf(
                        "If {} isn’t on PATH, enter its full executable path on this host.",
                        &[AGENTS.iter().find(|a| a.id == id).map_or(id, |a| a.name)],
                    ),
                    Field::Arguments => tr("No default arguments").to_owned(),
                    Field::Environment => tr("No default environment").to_owned(),
                };
                let input = cx.new(|cx| {
                    let mut input = InputState::new(window, cx).placeholder(hint);
                    input.set_value(field.shown(&own), window, cx);
                    input
                });
                let entered =
                    cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            let text = input.read(cx).value().to_string();
                            this.keep_agent_field(id, field, &text, window, cx);
                        }
                    });
                (field, input, entered)
            })
            .into();
        self.settings.agents.open = Some(Open {
            id,
            fields,
            sign_in: None,
        });
        cx.notify();
    }

    /// Write what was typed for an agent, when it differs from what the file says.
    pub(in crate::workbench) fn keep_agent_field(
        &mut self,
        id: &'static str,
        field: Field,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let new = match typed(field, text) {
            Ok(new) => new,
            Err(why) => {
                self.settings.said = Some(tr(why).into());
                cx.notify();
                return;
            }
        };
        let Ok(config) = Config::load_from(Some(&files.user), &files.managed) else {
            return;
        };
        let own = config.agents.settings.get(id).cloned().unwrap_or_default();
        // A field that is only left as it was is not written over.
        if field.shown(&own) == text.trim() {
            return;
        }
        let key = format!("agents.settings.{id}.{}", field.key());
        self.put_setting(&key, new, window, cx);
        self.detect_for_page();
    }

    /// The model and effort new sessions of `agent` start with, each from a menu; none for an agent whose models
    /// are not known.
    fn model_menus(
        agent: &'static Agent,
        own: &AgentSettings,
        fixed: (bool, bool),
        cx: &Context<Self>,
    ) -> Option<Div> {
        let known = models(agent.id);
        if known.is_empty() {
            return None;
        }
        let model = own.model.clone().unwrap_or_default();
        let effort = own.effort.clone().unwrap_or_default();
        let mut choices: Vec<(String, String)> =
            vec![(String::new(), tr("Agent’s own choice").to_owned())];
        choices.extend(known.iter().map(|m| (m.id.to_owned(), m.name.to_owned())));
        // One that was written in the file stays in sight.
        if !choices.iter().any(|(id, _)| *id == model) {
            choices.push((model.clone(), model.clone()));
        }
        let levels = efforts(agent.id, &model);
        let with_effort = !model.is_empty() && !levels.is_empty();
        let mut offered = vec![(String::new(), tr("Agent’s own choice").to_owned())];
        offered.extend(
            levels
                .iter()
                .map(|level| ((*level).to_owned(), tr(effort_name(level)).to_owned())),
        );
        let menu = |id: &'static str,
                    key: &'static str,
                    label: &'static str,
                    choices: Vec<(String, String)>,
                    chosen: String,
                    fixed: bool| {
            let name = choices
                .iter()
                .find(|(id, _)| *id == chosen)
                .map_or_else(|| chosen.clone(), |(_, name)| name.clone());
            let button = Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .label(name)
                .dropdown_caret(true);
            let workbench = cx.weak_entity();
            let agent_id = agent.id;
            let control = if fixed {
                button.disabled(true).into_any_element()
            } else {
                button
                    .dropdown_menu(move |menu, _, _| {
                        choices.iter().fold(menu, |menu, (value, name)| {
                            let workbench = workbench.clone();
                            let (value, checked) = (value.clone(), *value == chosen);
                            let item = PopupMenuItem::new(name.clone()).checked(checked);
                            menu.item(item.on_click(move |_, window, cx| {
                                let new = (!value.is_empty()).then(|| Value::from(value.as_str()));
                                let _ = workbench.update(cx, |this, cx| {
                                    let full = format!("agents.settings.{agent_id}.{key}");
                                    this.put_setting(&full, new, window, cx);
                                });
                            }))
                        })
                    })
                    .into_any_element()
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(tr(label))
                .child(control)
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(menu(
                    "agent-model",
                    "model",
                    "Default model",
                    choices,
                    model,
                    fixed.0,
                ))
                .children(
                    with_effort.then(|| {
                        menu("agent-effort", "effort", "Effort", offered, effort, fixed.1)
                    }),
                ),
        )
    }

    /// What is under the row of the agent that is open.
    fn agent_fields(
        &self,
        agent: &'static Agent,
        config: &Config,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let open = self.settings.agents.open.as_ref()?;
        if open.id != agent.id {
            return None;
        }
        let files = self.settings.files.as_ref()?;
        let fixed = |key: &str| {
            managed(
                &files.managed,
                &format!("agents.settings.{}.{key}", agent.id),
            )
        };
        let own = config
            .agents
            .settings
            .get(agent.id)
            .cloned()
            .unwrap_or_default();
        let fields = open.fields.iter().map(|(field, input, _)| {
            let selector = field.key();
            div()
                .debug_selector(move || format!("agent-field-{selector}"))
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(112.)).flex_none().child(tr(field.label())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(input).disabled(fixed(field.key()))),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .pb_3()
                .child(div().text_color(cx.theme().muted_foreground).child(tr(
                    "Customize the executable, launch arguments and environment.",
                )))
                .children(fields)
                .children(Self::model_menus(
                    agent,
                    &own,
                    (fixed("model"), fixed("effort")),
                    cx,
                ))
                .children((agent.id == "zcode").then(|| Self::zcode_setup(open, &own, cx))),
        )
    }

    /// "Use GLM with ZCode": each way to sign in puts its command into a terminal, where Enter runs it.
    fn zcode_setup(open: &Open, own: &AgentSettings, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let program = own
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .unwrap_or("zcode");
        let buttons = ZCODE_SIGN_INS.map(|(key, words, rest)| {
            let command = std::iter::once(program)
                .chain(rest.iter().copied())
                .collect::<Vec<_>>()
                .join(" ");
            Button::new(key)
                .xsmall()
                .label(tr(words))
                .disabled(open.sign_in.is_some())
                .debug_selector(move || key.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sign_in_to_zcode(rest.is_empty(), &command, window, cx);
                }))
        });
        let close = open.sign_in.is_some().then(|| {
            Button::new("zcode-close")
                .xsmall()
                .ghost()
                .label(tr("Close setup terminal"))
                .debug_selector(|| "zcode-close".to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(open) = &mut this.settings.agents.open {
                        open.sign_in = None;
                        cx.notify();
                    }
                }))
        });
        let terminal = open.sign_in.as_ref().map(|(api_key, view)| {
            let instructions = if *api_key {
                "Press Enter to start ZCode, then enter /login and choose the API-key option for your plan site. Enter the key in ZCode’s masked prompt."
            } else {
                "Press Enter to run the sign-in command, then open the authorization URL printed by ZCode. Sign-in is saved on this terminal’s execution host."
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(muted).child(tr(instructions)))
                .child(div().h(px(240.)).child(view.clone()))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Use GLM with ZCode")))
            .child(div().text_color(muted).child(tr(
                "Sign in to ZCode to use GLM. The quota key only tracks usage.",
            )))
            .child(div().text_color(muted).child(tr(
                "Sign in through your browser or ZCode’s masked API key prompt. Run /model in ZCode to choose a GLM model.",
            )))
            .child(div().flex().flex_wrap().gap_2().children(buttons).children(close))
            .children(terminal)
    }

    /// Open a shell on this computer with `command` typed and not yet run.
    fn sign_in_to_zcode(
        &mut self,
        api_key: bool,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = orcxide_terminal::SpawnOptions::default();
        let (opened, _) = crate::backend::Backend::Local(None).spawn(options, None);
        let font = self.font.clone();
        let terminal = self.terminal.clone();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(opened, font.clone(), window, cx);
            view.configure(font, terminal, cx);
            view
        });
        view.read(cx).send_bytes(command.as_bytes().to_vec());
        if let Some(open) = &mut self.settings.agents.open {
            open.sign_in = Some((api_key, view));
        }
        cx.notify();
    }

    fn agent_row(
        &self,
        agent: &'static Agent,
        installed: bool,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let id = agent.id;
        let enabled = config.agents.enabled(id);
        let open = self
            .settings
            .agents
            .open
            .as_ref()
            .is_some_and(|o| o.id == id);
        let muted = cx.theme().muted_foreground;
        let homepage = agent.homepage();
        let link = if installed { "Docs" } else { "Install" };
        let row = div()
            .id(("agent", AGENTS.iter().position(|a| a.id == id).unwrap_or(0)))
            .debug_selector(move || format!("agent-{id}"))
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .cursor_pointer()
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_agent_settings(id, window, cx)),
            )
            .child(
                gpui_kit::component::Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_4(),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child(agent.name))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(muted)
                    .child(if enabled { "" } else { tr("Disabled") }),
            )
            .children(homepage.map(|url| {
                Button::new((
                    "agent-link",
                    AGENTS.iter().position(|a| a.id == id).unwrap_or(0),
                ))
                .debug_selector(move || format!("agent-link-{id}"))
                .ghost()
                .xsmall()
                .icon(IconName::ExternalLink)
                .label(tr(link))
                .tooltip(url)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(url);
                })
            }))
            .children(
                (installed && enabled && has_chat(id))
                    .then(|| Self::surface_choice(id, config, cx)),
            )
            .children(installed.then(|| {
                div()
                    .id((
                        "agent-switch",
                        AGENTS.iter().position(|a| a.id == id).unwrap_or(0),
                    ))
                    .debug_selector(move || format!("agent-switch-{id}"))
                    .child(switch(enabled, cx))
                    .when(!fixed, |toggle| {
                        toggle.on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.set_agent_enabled(id, !enabled, window, cx);
                        }))
                    })
            }));
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(self.agent_fields(agent, config, cx))
    }

    /// "Chat | CLI" of an agent's row. The one that is the default leaves the agent without a choice of its own.
    fn surface_choice(id: &'static str, config: &Config, cx: &Context<Self>) -> Div {
        let chosen = config.agents.surface_of(id);
        let default = config.agents.default_surface;
        let fixed = [Surface::Chat, Surface::Terminal].map(|surface| {
            let (name, label) = match surface {
                Surface::Chat => ("chat", tr("Chat")),
                Surface::Terminal => ("cli", tr("CLI")),
            };
            let kept = (surface != default).then(|| {
                Value::from(match surface {
                    Surface::Chat => "chat",
                    Surface::Terminal => "terminal",
                })
            });
            button(
                SharedString::from(format!("agent-{name}-{id}")),
                label,
                chosen == surface,
                cx,
            )
            .debug_selector(move || format!("agent-{name}-{id}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let key = format!("agents.settings.{id}.surface");
                this.put_setting(&key, kept.clone(), window, cx);
            }))
        });
        div().flex().gap_1().children(fixed)
    }

    /// After a change of where agents open: those that stay where they were set, and one click for them to follow.
    pub(super) fn kept_surfaces(&self, config: &Config, cx: &Context<Self>) -> Option<Div> {
        if !self.settings.agents.surface_changed {
            return None;
        }
        let default = config.agents.default_surface;
        let kept: Vec<&'static Agent> = AGENTS
            .iter()
            .filter(|a| self.settings.agents.detected.contains(&a.id))
            .filter(|a| config.agents.enabled(a.id) && has_chat(a.id))
            .filter(|a| config.agents.surface_of(a.id) != default)
            .collect();
        if kept.is_empty() {
            return None;
        }
        let names: Vec<&str> = kept.iter().map(|a| a.name).collect();
        let names = names.join(", ");
        let one = kept.len() == 1;
        let (title, said, all) = match default {
            Surface::Chat => (
                tr("Agents now open as chats"),
                if one {
                    trf("{} stays in the terminal, as you set.", &[&names])
                } else {
                    trf("{} stay in the terminal, as you set.", &[&names])
                },
                tr("Set all to Chat"),
            ),
            Surface::Terminal => (
                tr("Agents now open in the terminal"),
                if one {
                    trf("{} stays as a chat, as you set.", &[&names])
                } else {
                    trf("{} stay as chats, as you set.", &[&names])
                },
                tr("Set all to Terminal"),
            ),
        };
        let follow = button("agents-follow-surface", all, false, cx)
            .debug_selector(|| "agents-follow-surface".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                let own = |a: &&Agent| {
                    let parts = ["agents", "settings", a.id, "surface"];
                    (parts.map(str::to_owned).to_vec(), None)
                };
                let settings = kept.iter().map(own).collect();
                this.write_settings_at(settings, window, cx);
            }));
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().flex_1().min_w_0().text_color(muted).child(said))
                .child(follow),
        )
    }

    /// The installed agents and those that can be installed, under the settings of the page.
    pub(super) fn agent_catalog(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(files) = &self.settings.files else {
            return Vec::new();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let fixed = managed(&files.managed, "agents.disabled");
        let muted = cx.theme().muted_foreground;
        let page = &self.settings.agents;
        let (installed, missing): (Vec<&Agent>, Vec<&Agent>) = AGENTS
            .iter()
            .partition(|agent| page.detected.contains(&agent.id));
        let heading = |title: &str, count: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_owned()),
                )
                .child(div().flex_1().text_color(muted).child(count))
        };
        let refresh = Button::new("agents-refresh")
            .debug_selector(|| "agents-refresh".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::RefreshCw)
            .label(tr(if page.refreshing {
                "Refreshing…"
            } else {
                "Refresh"
            }))
            .disabled(page.refreshing)
            .tooltip(tr("Re-read your shell PATH and re-detect installed agents"))
            .on_click(cx.listener(|this, _, window, cx| this.refresh_agents(window, cx)));
        let count = trf("{} detected", &[&installed.len().to_string()]);
        let mut rows = vec![
            heading(tr("Installed"), count)
                .child(refresh)
                .into_any_element(),
        ];
        if installed.is_empty() {
            rows.push(
                div()
                    .px_4()
                    .py_2()
                    .text_color(muted)
                    .child(tr(
                        "No agents detected. If one is installed, the probe may have timed out.",
                    ))
                    .into_any_element(),
            );
        }
        let row = |agent: &&'static Agent, installed| {
            let agent: &'static Agent = agent;
            self.agent_row(agent, installed, &config, fixed, cx)
                .into_any_element()
        };
        rows.extend(installed.iter().map(|agent| row(agent, true)));
        let fixed_own = (
            managed(&files.managed, "agents.custom"),
            managed(&files.managed, "agents.acp"),
        );
        rows.extend(self.custom_rows(&config, fixed_own, cx));
        let count = trf("{} agents", &[&missing.len().to_string()]);
        rows.push(heading(tr("Available to install"), count).into_any_element());
        rows.extend(missing.iter().map(|agent| row(agent, false)));
        rows
    }
}

impl Workbench {
    /// The row of the chat that says what new chats may do without asking, as Orca has it: a way to Settings →
    /// Agents, where it is set, and what each agent that has a chat starts with.
    pub(super) fn chat_permissions(config: &Config, cx: &Context<Self>) -> Div {
        let rows = AGENTS
            .iter()
            .filter(|agent| orcxide_core::chat_transcript(agent.id).is_some())
            .filter(|agent| {
                Permissions::ALL
                    .into_iter()
                    .any(|level| level != Permissions::Own && agent.offers(level))
            })
            .map(|agent| {
                let said = match permissions_of(&config.agents, agent, &[]) {
                    Permissions::Own => "Own settings",
                    Permissions::Ask => "Ask for approval",
                    Permissions::AcceptEdits => "Accept edits",
                    Permissions::Auto => "Approve for me",
                    Permissions::FullAccess => "Full access",
                };
                div()
                    .debug_selector(move || format!("chat-permission-{}", agent.id))
                    .flex()
                    .justify_between()
                    .gap_4()
                    .child(agent.name)
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr(said)),
                    )
            });
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(
                Button::new("chat-permissions-agents")
                    .debug_selector(|| "chat-permissions-agents".to_owned())
                    .link()
                    .xsmall()
                    .label(tr("Settings → Agents"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings_at(super::Section::Agents, window, cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("chat-permissions-list")
                    .w_full()
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};

    use super::{Field, joined, merged, path_of, typed};

    #[test]
    fn what_is_typed_is_kept_as_words_and_comes_back_as_typed() {
        let written = |field, text| typed(field, text).map(|v| v.map(|v| v.to_string()));
        assert_eq!(written(Field::Arguments, "  "), Ok(None));
        assert_eq!(
            written(Field::Arguments, "-m 'two words'")
                .unwrap()
                .unwrap(),
            r#"["-m", "two words"]"#
        );
        assert_eq!(
            written(Field::Environment, "B=2 A='x y'").unwrap().unwrap(),
            r#"{ A = "x y", B = "2" }"#
        );
        assert!(written(Field::Environment, "1A=2").is_err());
        assert!(written(Field::Environment, "A").is_err());
        assert!(written(Field::Arguments, "'open").is_err());
        assert!(written(Field::Command, "a | b").is_err());
        for words in [
            vec!["a b", "it's", "$HOME", "", "-x=1"],
            vec!["back\\slash \" and ' and `"],
        ] {
            let line = joined(words.iter().copied());
            assert_eq!(
                crate::bot_tools::words(&line).expect("words"),
                words,
                "{line}"
            );
        }
    }

    #[test]
    fn the_path_of_the_login_shell_is_read_between_its_marks() {
        let directory = std::env::temp_dir().join(format!("orcxide-shell-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("directory");
        let shell = directory.join("shell");
        // What a rc file prints comes before, and a program it left running keeps the pipe open.
        crate::stand_in::write(
            &shell,
            "#!/bin/sh\necho welcome\nPATH=/opt/new:/usr/bin\neval \"$2\"\nsleep 2 &\n",
        );
        let started = std::time::Instant::now();
        assert_eq!(
            path_of(shell.as_os_str()),
            Some(OsString::from("/opt/new:/usr/bin"))
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(path_of(OsStr::new("/bin/false")), None);
        assert_eq!(
            merged(OsStr::new("/a:/b"), OsStr::new("/b:/c")),
            OsString::from("/a:/b:/c")
        );
        let _ = std::fs::remove_dir_all(&directory);
    }
}
