//! The dialog that starts an agent with a model, an effort, a permission and a first prompt of its own. What it
//! offers first is what the settings start the agent with, and none of them is changed by it.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::*;
use orcxide_core::{
    AGENTS, Permissions, effort_name, efforts, models, names_a_model, names_an_effort,
};

use super::Workbench;
use super::bot_settings::permission_label;
use super::dialog::button;
use super::quick::chip;
use crate::i18n::tr;
use crate::launch::{launches_of, permissions_of};

/// What the dialog has chosen.
pub(super) struct Picker {
    pub(super) agent: &'static str,
    /// Empty for the agent's own choice.
    pub(super) model: String,
    pub(super) effort: String,
    pub(super) permissions: Permissions,
    /// The first prompt, or the template of it for an action of source control.
    pub(super) prompt: Entity<TextareaState>,
    /// Set when the dialog starts an agent for an action of source control.
    pub(super) action: Option<super::source_ai::Chosen>,
}

impl Workbench {
    pub(super) fn open_launch_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.launches().into_iter().find_map(|l| l.id) else {
            return;
        };
        let prompt = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10));
        self.quick.picker = Some(Picker {
            agent,
            model: String::new(),
            effort: String::new(),
            permissions: Permissions::default(),
            prompt,
            action: None,
        });
        self.pick_agent(agent, cx);
        self.focus_launch_picker(window, cx);
    }

    /// Choose `agent`, with what the settings start it with.
    pub(super) fn pick_agent(&mut self, agent: &'static str, cx: &mut Context<Self>) {
        let own = self.agents.settings.get(agent);
        let model = own.and_then(|own| own.model.clone()).unwrap_or_default();
        let effort = own.and_then(|own| own.effort.clone()).unwrap_or_default();
        let permissions = AGENTS
            .iter()
            .find(|one| one.id == agent)
            .map_or(self.agents.permissions, |one| {
                permissions_of(&self.agents, one, &[])
            });
        if let Some(picker) = &mut self.quick.picker {
            picker.agent = agent;
            picker.model = model;
            picker.effort = effort;
            picker.permissions = permissions;
            cx.notify();
        }
    }

    /// Give the keys to the dialog, when it is open.
    pub(super) fn focus_launch_picker(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(picker) = &self.quick.picker else {
            return false;
        };
        picker
            .prompt
            .update(cx, |prompt, cx| prompt.focus(window, cx));
        true
    }

    pub(super) fn close_launch_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.picker = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn start_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .quick
            .picker
            .as_ref()
            .is_some_and(|picker| picker.action.is_some())
        {
            self.start_chosen(window, cx);
            return;
        }
        let Some(picker) = self.quick.picker.take() else {
            return;
        };
        let mut agents = self.agents.clone();
        let own = agents.settings.entry(picker.agent.to_owned()).or_default();
        let chosen = |said: &str| (!said.is_empty()).then(|| said.to_owned());
        own.model = chosen(&picker.model);
        own.effort = chosen(&picker.effort);
        own.permissions = Some(picker.permissions);
        let found = launches_of(&agents, &self.agent_search_path())
            .into_iter()
            .find(|launch| launch.id == Some(picker.agent));
        self.focus_active(window, cx);
        cx.notify();
        let Some(mut launch) = found else {
            return;
        };
        let prompt = picker.prompt.read(cx).value().trim().to_owned();
        launch.prompt = chosen(&prompt);
        self.start_launch_with(launch, false, Some(&agents), window, cx);
    }

    pub(super) fn launch_picker_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let picker = self.quick.picker.as_ref()?;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let row = || div().flex().flex_wrap().gap_1();
        let agents = self
            .launches()
            .into_iter()
            .filter_map(|l| Some((l.id?, l.name)));
        let agents = row().children(agents.enumerate().map(|(at, (id, name))| {
            chip(("pick-agent", at), name.into(), id == picker.agent, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_agent(id, cx)))
        }));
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
            .child(heading("Agent"))
            .child(agents)
            .children(self.picked_model(picker, cx))
            .child(heading("Permissions"))
            .child(permissions)
            .child(heading("First prompt"))
            .child(Textarea::new(&picker.prompt))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("pick-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_launch_picker(window, cx)),
                    ))
                    .child(
                        button("pick-start", tr("Start"), true, cx)
                            .debug_selector(|| "pick-start".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_picked(window, cx);
                            })),
                    ),
            );
        Some(body.into_any_element())
    }

    /// The model and the effort, of an agent whose models are known.
    pub(super) fn picked_model(&self, picker: &Picker, cx: &Context<Self>) -> Option<Div> {
        let agent = picker.agent;
        let known = models(agent);
        if known.is_empty() {
            return None;
        }
        let own = self.agents.settings.get(agent);
        let arguments = own.map_or(&[][..], |own| own.args.as_slice());
        let said = |text: &'static str| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr(text))
        };
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let model = div().flex().flex_col().gap_2().child(heading("Model"));
        // Arguments of the user that name one stand, whatever is chosen here.
        if names_a_model(agent, arguments) {
            return Some(model.child(said("Set by your Arguments")));
        }
        let mut choices = vec![(String::new(), tr("Agent’s own choice").to_owned())];
        choices.extend(known.iter().map(|m| (m.id.to_owned(), m.name.to_owned())));
        // One that was written in the file stays in sight.
        if !choices.iter().any(|(id, _)| *id == picker.model) {
            choices.push((picker.model.clone(), picker.model.clone()));
        }
        let row = || div().flex().flex_wrap().gap_1();
        let chips = choices.into_iter().enumerate().map(|(at, (id, name))| {
            chip(("pick-model", at), name.into(), id == picker.model, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(picker) = &mut this.quick.picker {
                        picker.model.clone_from(&id);
                        picker.effort.clear();
                        cx.notify();
                    }
                },
            ))
        });
        let model = model.child(row().children(chips));
        let levels = efforts(agent, &picker.model);
        if picker.model.is_empty() || levels.is_empty() {
            return Some(model);
        }
        let model = model.child(heading("Effort"));
        if names_an_effort(agent, arguments) {
            return Some(model.child(said("Set by your Arguments")));
        }
        let offered = std::iter::once("").chain(levels.iter().copied());
        let chips = offered.enumerate().map(|(at, level)| {
            let name = if level.is_empty() {
                tr("Agent’s own choice")
            } else {
                tr(effort_name(level))
            };
            chip(("pick-effort", at), name.into(), level == picker.effort, cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(picker) = &mut this.quick.picker {
                        level.clone_into(&mut picker.effort);
                        cx.notify();
                    }
                }),
            )
        });
        Some(model.child(row().children(chips)))
    }
}
