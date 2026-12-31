// Switching the model, the effort and the permission mode from the chat, the models' descriptions and the answer to
// Claude Code's question about the cache follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/agent-session/options/catalog-providers/agent-session-option-catalog-claude-codex.ts
//   src/renderer/src/components/native-chat/session/options/terminal/claude-model-switch-confirmation.ts
//   src/renderer/src/components/native-chat/session/options/controls/native-chat-permission-mode-labels.ts
//   src/shared/native-chat/input/session-options/native-chat-effort-levels.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The model, effort and permission mode of the agent of a chat, switched with its own commands.

use super::model_picker::{Model, ModelPicker};
use crate::workbench::agent_input::Kept;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Fold, Listed, model_folds, models};

use super::Chat;
use crate::i18n::tr;
use crate::status::Status;
use crate::workbench::composer::{AFTER_PASTE, BETWEEN_KEYS, Written};
use crate::workbench::{Id, Workbench};

/// The levels of effort Claude Code takes.
pub(in crate::workbench) const EFFORTS: [(&str, &str); 6] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra high"),
    ("max", "Max"),
    ("ultracode", "Ultracode"),
];

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(chat, [IncreaseReasoningEffort, DecreaseReasoningEffort]);
}
pub(in crate::workbench) use keys::{DecreaseReasoningEffort, IncreaseReasoningEffort};

/// Where a step of the effort goes.
#[derive(Debug, PartialEq, Eq)]
enum Step<'a> {
    To(&'a str),
    /// There is no level further that way.
    AtEnd,
}

/// The level one step up or down of `levels`, weakest first; `None` when the effort can not be stepped. No current
/// level is the agent's own default, one step below the first.
fn stepped<'a>(levels: &[&'a str], current: Option<&str>, up: bool) -> Option<Step<'a>> {
    let at = match current {
        Some(current) => Some(levels.iter().position(|level| *level == current)?),
        None => None,
    };
    if levels.len() < 2 {
        return None;
    }
    let next = match (at, up) {
        (None, up) => up.then_some(0),
        (Some(at), true) => Some(at + 1),
        (Some(at), false) => at.checked_sub(1),
    };
    let next = next.and_then(|next| levels.get(next));
    Some(next.map_or(Step::AtEnd, |level| Step::To(level)))
}

/// The levels that are stepped through, weakest first, and where the effort is on them. They are those the model
/// takes; a chat of Claude Code whose model is not among those listed, as one in a terminal, takes what Claude Code
/// takes. Ultracode is no step of the scale, as in Orca: it runs at xhigh.
fn scale<'a>(
    claude: bool,
    live: &'a crate::structured::Live,
    chosen: Option<&'a str>,
) -> (Vec<&'a str>, Option<&'a str>) {
    // Claude Code lists what it runs when nothing was chosen as the model `default`.
    let chosen_model = live
        .model
        .as_deref()
        .or_else(|| claude.then_some("default"));
    let model = live
        .models
        .iter()
        .find(|m| chosen_model == Some(m.id.as_str()));
    let mut levels: Vec<&str> = match model {
        Some(model) => model.efforts.iter().map(String::as_str).collect(),
        None if claude => EFFORTS.map(|(id, _)| id).to_vec(),
        None => Vec::new(),
    };
    levels.retain(|level| *level != "ultracode");
    let current = live.effort.as_deref().or(chosen);
    let current = current.map(|level| if level == "ultracode" { "xhigh" } else { level });
    (levels, current)
}

/// The permission modes of a structured chat, by their names there and here.
const MODES: [(&str, &str); 5] = [
    ("default", "Ask for approval"),
    ("acceptEdits", "Accept edits"),
    ("plan", "Plan mode"),
    ("auto", "Approve for me"),
    ("bypassPermissions", "Full access"),
];

const CODEX_MODES: [(&str, &str); 4] = [
    ("ask", "Ask for approval"),
    ("auto", "Approve for me"),
    ("full-access", "Full access"),
    ("plan", "Plan mode"),
];

/// How long its question about a switch of the model is watched for.
const CONFIRMATION: Duration = Duration::from_secs(5);
const LOOK: Duration = Duration::from_millis(200);

fn description(model: &str) -> Option<&'static str> {
    Some(match model {
        "fable" => "Most capable for the hardest, longest-running tasks",
        "opus" => "Best for everyday, complex tasks",
        "sonnet" => "Efficient for routine tasks",
        "haiku" => "Fastest for quick answers",
        _ => return None,
    })
}

/// The permission mode Claude Code says it is in at the foot of its screen.
fn permission_mode(screen: &str) -> &'static str {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let foot = lines[lines.len().saturating_sub(3)..].join("\n");
    [
        ("bypass permissions on", "Full access"),
        ("accept edits on", "Accept edits"),
        ("plan mode on", "Plan mode"),
        ("auto mode on", "Approve for me"),
    ]
    .iter()
    .find(|(said, _)| foot.contains(said))
    .map_or("Ask for approval", |&(_, mode)| mode)
}

/// Whether the screen holds the question Claude Code asks before it drops what it cached for the current model.
fn asks_to_switch(screen: &str) -> bool {
    let compact: String = screen
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    compact.contains("switchmodel?")
        && compact.contains("thisconversationiscachedforthecurrentmodel")
}

impl Workbench {
    /// Whether the agent of the chat takes a command now: it waits for words, not for a choice.
    fn idle(&self, chat: &Chat, cx: &App) -> bool {
        !Self::works(chat)
            && Status::read(&chat.status_file) != Some(Status::Waiting)
            && self.agent_reads(chat.pane, Some(chat.kind()), cx)
    }

    /// Whether the model, the effort and the like can be chosen now. A structured chat takes them during a turn too,
    /// as in Orca; an agent in a terminal only when it is idle.
    fn takes_options(&self, chat: &Chat, cx: &App) -> bool {
        if !crate::structured::marker(&chat.status_file).exists() {
            return self.idle(chat, cx);
        }
        Status::read(&chat.status_file) != Some(Status::Waiting)
            && self.agent_reads(chat.pane, Some(chat.kind()), cx)
    }

    /// The pane of the chat and its agent, when that takes a command now.
    fn commanded(&self, cx: &App) -> Option<(Id, String)> {
        self.chat
            .as_ref()
            .filter(|chat| self.takes_options(chat, cx))
            .map(|chat| (chat.pane, chat.kind().to_owned()))
    }

    /// Send a command of Claude Code, as it is pasted.
    pub(super) fn send_command(&mut self, command: String, cx: &Context<Self>) {
        let Some((pane, kind)) = self.commanded(cx) else {
            return;
        };
        let writes = vec![
            (Duration::ZERO, Written::Paste(command)),
            (AFTER_PASTE, Written::Keys(b"\r".to_vec())),
        ];
        self.write_to(pane, &kind, writes, Kept::Nothing, cx);
    }

    /// Take the effort of the agent of the chat one level up or down, as far as it can be told now. `false` when it can
    /// not, so that the key keeps what it does in the field.
    pub(in crate::workbench) fn step_effort(&mut self, up: bool, cx: &Context<Self>) -> bool {
        let Some(chat) = self
            .chat
            .as_ref()
            .filter(|chat| self.takes_options(chat, cx))
        else {
            return false;
        };
        // The list of names that the composer offers has the arrows.
        if !chat.composer.offered.is_empty() || offered(&chat.status_file).is_some() {
            return false;
        }
        let structured = crate::structured::marker(&chat.status_file).exists();
        let live = structured
            .then(|| crate::structured::Live::read(&chat.status_file))
            .flatten()
            .unwrap_or_default();
        let (levels, current) = match chat.kind() {
            "claude" => scale(true, &live, chat.effort.as_deref()),
            "codex" if structured => scale(false, &live, None),
            _ => return false,
        };
        match stepped(&levels, current, up) {
            Some(Step::To(level)) => {
                let level = level.to_owned();
                self.set_effort(level, cx);
                true
            }
            // At either end the key is taken all the same.
            Some(Step::AtEnd) => true,
            None => false,
        }
    }

    /// Switch the effort of the agent of the chat with its command.
    fn set_effort(&mut self, level: String, cx: &Context<Self>) {
        self.send_command(format!("/effort {level}"), cx);
        if let Some(chat) = &mut self.chat {
            chat.effort = Some(level);
        }
    }

    /// Switch the model of Claude Code, and agree when it asks about what it cached.
    pub(in crate::workbench) fn switch_model(&mut self, model: &str, cx: &Context<Self>) {
        let structured = |chat: &Chat| crate::structured::marker(&chat.status_file).exists();
        let asks = !self.chat.as_ref().is_some_and(structured);
        let Some((pane, kind)) = self.commanded(cx) else {
            return;
        };
        self.send_command(format!("/model {model}"), cx);
        // The client of a structured chat switches without a question.
        if !asks {
            return;
        }
        // What the new model runs at is not known until a level is chosen again, as in Orca.
        if let Some(chat) = &mut self.chat {
            chat.effort = None;
        }
        cx.spawn(async move |this, cx| {
            let mut waited = Duration::ZERO;
            while waited < CONFIRMATION {
                cx.background_executor().timer(LOOK).await;
                waited += LOOK;
                let answered = this.update(cx, |this, cx| {
                    let reader = this.reader(Some(&kind));
                    let Some(held) = this.panes.get(&pane) else {
                        return true;
                    };
                    let view = held.view.read(cx);
                    let asked = asks_to_switch(&view.screen_text());
                    if asked {
                        // Not agreed to where the agent left the question behind.
                        let _ = view.type_to(&reader, &b"\r"[..]);
                    }
                    asked
                });
                if !matches!(answered, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Type a command of Codex, whose choices its own interface lists, and show that.
    pub(super) fn open_codex_choices(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pane, kind)) = self.commanded(cx) else {
            return;
        };
        // Ctrl+U takes away what was left in its field.
        let mut writes = vec![(Duration::ZERO, Written::Keys(vec![0x15]))];
        writes.extend(
            command
                .chars()
                .map(|c| (BETWEEN_KEYS, Written::Keys(c.to_string().into_bytes()))),
        );
        writes.push((BETWEEN_KEYS, Written::Keys(b"\r".to_vec())));
        self.write_to(pane, &kind, writes, Kept::Nothing, cx);
        self.leave_chat(window, cx);
    }

    /// Have Claude Code go to its next permission mode, with the key it takes for that.
    pub(super) fn next_permission_mode(&mut self, cx: &Context<Self>) {
        let Some((pane, kind)) = self.commanded(cx) else {
            return;
        };
        let writes = vec![(Duration::ZERO, Written::Keys(b"\x1b[Z".to_vec()))];
        self.write_to(pane, &kind, writes, Kept::Nothing, cx);
        // Its screen says the new mode a moment later.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// The controls of a chat over the Agent Client Protocol, of what its agent lists.
    fn acp_options(
        row: Div,
        chat: &Chat,
        models: Vec<(String, String)>,
        button: &impl Fn(&'static str, SharedString) -> Button,
        idle: bool,
        cx: &Context<Self>,
    ) -> Div {
        let row = row.child(Self::offered_menu(models, button, idle, &[], cx));
        let settings = [
            ("mode", "Mode", "option-mode"),
            ("effort", "Effort", "option-effort"),
        ];
        settings.into_iter().fold(row, |row, (name, title, id)| {
            let file = &chat.status_file;
            row.children(Self::setting_menu(file, name, title, id, button, cx))
        })
    }

    /// The menu of a setting that an agent driven over the protocol offers, the value in use on its button.
    fn setting_menu(
        status_file: &std::path::Path,
        name: &'static str,
        title: &'static str,
        id: &'static str,
        button: &impl Fn(&'static str, SharedString) -> Button,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (current, offered) = offered_setting(status_file, name)?;
        let named = offered.iter().find(|(id, _)| Some(id) == current.as_ref());
        let label = named.map_or_else(|| tr(title).into(), |(_, name)| name.clone().into());
        let workbench = cx.weak_entity();
        let menu = button(id, label).dropdown_menu(move |mut menu, _, _| {
            for (value, label) in &offered {
                let (workbench, value) = (workbench.clone(), value.clone());
                menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.send_command(format!("/{name} {value}"), cx);
                    });
                }));
            }
            menu
        });
        Some(menu.into_any_element())
    }

    /// The list of the models that an agent driven over the protocol offers.
    fn offered_menu(
        offered: Vec<(String, String)>,
        button: &impl Fn(&'static str, SharedString) -> Button,
        idle: bool,
        folds: &[Fold],
        cx: &Context<Self>,
    ) -> ModelPicker {
        let (current, offered) = (offered.first().cloned(), offered.into_iter().skip(1));
        let offered: Vec<(String, String)> = offered.collect();
        let current = current.map(|(current, _)| current);
        let label = current
            .as_ref()
            .and_then(|current| offered.iter().find(|(id, _)| id == current))
            .map_or_else(|| tr("Model").into(), |(_, name)| name.clone().into());
        ModelPicker {
            button: button("option-model", label),
            idle,
            models: offered
                .into_iter()
                .enumerate()
                .map(|(at, (id, name))| Model {
                    id,
                    name,
                    about: None,
                    fold: folds.get(at).copied().unwrap_or_default(),
                })
                .collect(),
            current,
            workbench: cx.weak_entity(),
            pick: Rc::new(|this, id, cx| this.send_command(format!("/model {id}"), cx)),
            agent: None,
        }
    }

    /// The menus of the model and the effort that the agent of a structured chat listed.
    fn listed_menus(
        row: Div,
        agent: &'static str,
        live: &crate::structured::Live,
        button: &impl Fn(&'static str, SharedString) -> Button,
        idle: bool,
        cx: &Context<Self>,
    ) -> Div {
        let current = live.model.clone().unwrap_or_default();
        let model = live.models.iter().find(|model| model.id == current);
        let efforts = model.map_or_default(|model| model.efforts.clone());
        let listed = std::iter::once((current.clone(), String::new()))
            .chain(live.models.iter().map(|m| (m.id.clone(), m.name.clone())))
            .collect();
        let rows: Vec<Listed> = live
            .models
            .iter()
            .map(|model| Listed {
                id: &model.id,
                resolved: &model.resolved,
                default: model.default,
            })
            .collect();
        let folds = model_folds(agent, &rows);
        let workbench = cx.weak_entity();
        let effort = (!efforts.is_empty()).then(|| {
            let label = live
                .effort
                .as_deref()
                .and_then(|current| EFFORTS.iter().find(|(id, _)| *id == current))
                .map_or("Effort", |&(_, name)| name);
            let beside = model.is_some_and(|model| model.ultracode);
            let on = live.ultracode == crate::structured::Ultracode::On;
            let mut label = tr(label).to_owned();
            if beside && on {
                label = format!("{label} · {}", tr("Ultracode"));
            }
            button("option-effort", label.into()).dropdown_menu(move |mut menu, _, _| {
                for level in &efforts {
                    let name = EFFORTS.iter().find(|(id, _)| id == level);
                    let name = name.map_or_else(|| level.clone(), |&(_, name)| tr(name).into());
                    let (workbench, level) = (workbench.clone(), level.clone());
                    menu = menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.set_effort(level.clone(), cx);
                        });
                    }));
                }
                if beside {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(tr("Ultracode")).checked(on);
                    menu = menu.separator().item(item.on_click(move |_, _, cx| {
                        let word = if on { "off" } else { "on" };
                        let _ = workbench.update(cx, |this, cx| {
                            this.send_command(format!("/ultracode {word}"), cx);
                        });
                    }));
                }
                menu
            })
        });
        let mut picker = Self::offered_menu(listed, button, idle, &folds, cx);
        picker.agent = Some(agent);
        row.child(picker).when_some(effort, ParentElement::child)
    }

    /// The controls of a structured chat of Claude Code, whose CLI listed its models.
    fn listed_options(
        row: Div,
        live: &crate::structured::Live,
        button: impl Fn(&'static str, SharedString) -> Button,
        idle: bool,
        cx: &Context<Self>,
    ) -> Div {
        let fast = live.model.as_deref().is_some_and(|m| m.contains("opus"));
        let fast = fast.then(|| {
            button("option-fast", tr("Fast mode").into())
                .on_click(cx.listener(|this, _, _, cx| this.send_command("/fast".to_owned(), cx)))
        });
        let mode = live.mode.as_deref().or(Some("default"));
        Self::listed_menus(row, "claude", live, &button, idle, cx)
            .when_some(fast, ParentElement::child)
            .child(Self::mode_menu(&MODES, mode, button, cx))
    }

    /// The controls of a structured chat of Codex, whose app server lists what it offers.
    fn codex_options(
        row: Div,
        chat: &Chat,
        button: impl Fn(&'static str, SharedString) -> Button,
        idle: bool,
        cx: &Context<Self>,
    ) -> Div {
        let live = crate::structured::Live::read(&chat.status_file).unwrap_or_default();
        let mode = if live.plan {
            Some("plan")
        } else {
            live.mode.as_deref()
        };
        Self::listed_menus(row, "codex", &live, &button, idle, cx).child(Self::mode_menu(
            &CODEX_MODES,
            mode,
            button,
            cx,
        ))
    }

    /// The permission modes of a structured chat, the one in use on the button.
    fn mode_menu(
        modes: &'static [(&'static str, &'static str)],
        current: Option<&str>,
        button: impl Fn(&'static str, SharedString) -> Button,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let named = modes.iter().find(|(id, _)| current == Some(id));
        // Where nothing says which it is, the configuration of the agent does.
        let label = tr(named.map_or("Permissions", |&(_, name)| name));
        let workbench = cx.weak_entity();
        button("option-permissions", label.into()).dropdown_menu(move |mut menu, _, _| {
            for &(id, name) in modes {
                let workbench = workbench.clone();
                menu = menu.item(PopupMenuItem::new(tr(name)).on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        // Plan mode of Codex is apart from its permissions.
                        let command = if id == "plan" {
                            "/plan".to_owned()
                        } else {
                            format!("/permissions {id}")
                        };
                        this.send_command(command, cx);
                    });
                }));
            }
            menu
        })
    }

    /// The levels of effort of Claude Code.
    fn effort_menu(
        button: impl Fn(&'static str, SharedString) -> Button,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let workbench = cx.weak_entity();
        button("option-effort", tr("Effort").into()).dropdown_menu(move |mut menu, _, _| {
            for (level, name) in EFFORTS
                .into_iter()
                .filter(|(level, _)| *level != "ultracode")
            {
                let workbench = workbench.clone();
                menu = menu.item(PopupMenuItem::new(tr(name)).on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.set_effort(level.to_owned(), cx);
                    });
                }));
            }
            menu
        })
    }

    /// The controls of the agent of the chat.
    pub(super) fn agent_options(&self, chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let idle = self.takes_options(chat, cx);
        let button = |id: &'static str, label: SharedString| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .xsmall()
                .label(label)
                .disabled(!idle)
                .when(!idle, |b| b.tooltip(tr("Available when chat is idle")))
        };
        let row = div()
            .debug_selector(|| "agent-options".to_owned())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .flex_1();
        if let Some(models) = offered(&chat.status_file) {
            return Some(Self::acp_options(row, chat, models, &button, idle, cx));
        }
        match chat.kind() {
            "claude" => {
                let live = crate::structured::Live::read(&chat.status_file);
                if let Some(live) = live.filter(|live| !live.models.is_empty()) {
                    return Some(Self::listed_options(row, &live, button, idle, cx));
                }
            }
            "codex" if crate::structured::marker(&chat.status_file).exists() => {
                return Some(Self::codex_options(row, chat, button, idle, cx));
            }
            "codex" => {
                return Some(
                    row.child(
                        button("option-model", tr("Model and effort").into()).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_codex_choices("/model", window, cx);
                            }),
                        ),
                    )
                    .child(
                        button("option-permissions", tr("Permissions").into()).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_codex_choices("/permissions", window, cx);
                            }),
                        ),
                    ),
                );
            }
            _ => return None,
        }
        let current = chat.model.clone().unwrap_or_default();
        let listed = models("claude");
        let named = listed.iter().find(|m| current.contains(m.id));
        let model = ModelPicker {
            button: button(
                "option-model",
                named.map_or_else(|| tr("Model").into(), |m| m.name.into()),
            ),
            idle,
            models: listed
                .iter()
                .map(|model| Model {
                    id: model.id.to_owned(),
                    name: model.name.to_owned(),
                    about: description(model.id),
                    fold: Fold::No,
                })
                .collect(),
            current: named.map(|m| m.id.to_owned()),
            workbench: cx.weak_entity(),
            pick: Rc::new(|this, id, cx| this.switch_model(id, cx)),
            agent: Some("claude"),
        };
        let effort = Self::effort_menu(button, cx);
        // Opus alone has it among the models listed.
        let fast = current.contains("opus").then(|| {
            button("option-fast", tr("Fast mode").into())
                .on_click(cx.listener(|this, _, _, cx| this.send_command("/fast".to_owned(), cx)))
        });
        let row = row
            .child(model)
            .child(effort)
            .when_some(fast, ParentElement::child);
        if crate::structured::marker(&chat.status_file).exists() {
            let live = crate::structured::Live::read(&chat.status_file);
            let mode = live.and_then(|live| live.mode);
            let mode = mode.as_deref().or(Some("default"));
            return Some(row.child(Self::mode_menu(&MODES, mode, button, cx)));
        }
        let mode = self
            .panes
            .get(&chat.pane)
            .map_or("Ask for approval", |pane| {
                permission_mode(&pane.view.read(cx).screen_text())
            });
        let permissions = button("option-permissions", tr(mode).into())
            .when(idle, |b| {
                b.tooltip(tr("Switch to the next permission mode (Shift+Tab)"))
            })
            .on_click(cx.listener(|this, _, _, cx| this.next_permission_mode(cx)));
        Some(row.child(permissions))
    }
}

/// What an agent that is driven over the protocol offers to choose from: the model in use first, then each model with
/// its name.
/// The value in use, and each choice with its name.
type Offered = (Option<String>, Vec<(String, String)>);

/// The value in use and the choices of the setting `name` that an agent over the protocol offers.
fn offered_setting(status_file: &std::path::Path, name: &str) -> Option<Offered> {
    let kept = std::fs::read_to_string(crate::acp::choices(status_file)).ok()?;
    let kept: serde_json::Value = serde_json::from_str(&kept).ok()?;
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    let choices = kept[name]["choices"].as_array()?.iter();
    let choices = choices.filter_map(|c| Some((text(&c["id"])?, text(&c["name"])?)));
    Some((text(&kept[name]["current"]), choices.collect()))
}

fn offered(status_file: &std::path::Path) -> Option<Vec<(String, String)>> {
    let kept = std::fs::read_to_string(crate::acp::choices(status_file)).ok()?;
    let kept: serde_json::Value = serde_json::from_str(&kept).ok()?;
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    let current = (text(&kept["model"]), String::new());
    let models = kept["models"].as_array()?.iter();
    let models = models.map(|model| (text(&model["id"]), text(&model["name"])));
    Some(std::iter::once(current).chain(models).collect())
}

#[cfg(test)]
mod tests {
    use super::{Step, asks_to_switch, permission_mode, scale, stepped};
    use crate::structured::Live;

    #[test]
    fn the_effort_is_stepped_from_the_agents_own_level_to_the_ends() {
        let levels = ["low", "medium", "high"];
        let to = |current, up| stepped(&levels, current, up);
        assert_eq!(to(None, true), Some(Step::To("low")));
        assert_eq!(to(None, false), Some(Step::AtEnd));
        assert_eq!(to(Some("low"), true), Some(Step::To("medium")));
        assert_eq!(to(Some("low"), false), Some(Step::AtEnd));
        assert_eq!(to(Some("high"), true), Some(Step::AtEnd));
        // A level that is not listed, and a list with nothing to step through.
        assert_eq!(stepped(&levels, Some("ultra"), true), None);
        assert_eq!(stepped(&["low"], None, true), None);
    }

    #[test]
    fn the_steps_are_the_levels_of_the_model_and_ultracode_is_none_of_them() {
        let listed = serde_json::json!({
            "models": [
                {"id": "opus", "efforts": ["low", "xhigh", "max", "ultracode"]},
                {"id": "sonnet", "efforts": ["low", "high"]},
                {"id": "haiku", "efforts": []},
            ],
            "model": "opus",
            "effort": "ultracode",
        });
        let mut live: Live = serde_json::from_value(listed).expect("read");
        let (levels, current) = scale(true, &live, None);
        assert_eq!(levels, ["low", "xhigh", "max"]);
        assert_eq!(current, Some("xhigh"));
        live.model = Some("sonnet".to_owned());
        live.effort = None;
        assert_eq!(
            scale(true, &live, Some("high")),
            (vec!["low", "high"], Some("high"))
        );
        // A model without effort is not stepped, and Ultracode is not the step above Max.
        live.model = Some("haiku".to_owned());
        assert_eq!(scale(true, &live, None).0, Vec::<&str>::new());
        // Nothing chosen yet is the default model, where one is listed.
        live.model = None;
        live.models[1].id = "default".to_owned();
        assert_eq!(scale(true, &live, None).0, ["low", "high"]);
        assert_eq!(scale(false, &live, None).0, Vec::<&str>::new());
        let none = Live::default();
        let (levels, _) = scale(true, &none, Some("max"));
        assert_eq!(stepped(&levels, Some("max"), true), Some(Step::AtEnd));
    }

    #[test]
    fn the_foot_of_the_screen_says_the_permission_mode() {
        assert_eq!(permission_mode("hi\n> \n"), "Ask for approval");
        let foot = "> \n  ⏵⏵ accept edits on (shift+tab to cycle)\n\n";
        assert_eq!(permission_mode(foot), "Accept edits");
        assert_eq!(permission_mode("plan mode on\na\nb\nc"), "Ask for approval");
    }

    #[test]
    fn only_the_question_about_the_cache_is_answered() {
        assert!(asks_to_switch(
            "Switch model?\n This conversation is cached for the current model."
        ));
        assert!(!asks_to_switch("Switch model? (y/n)"));
    }
}
