// The default agent, the zoom and the apps of "Open in" follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/components/settings/agents/launch/DefaultAgentSetting.tsx
//   src/renderer/src/components/settings/appearance/UIZoomControl.tsx
//   src/renderer/src/components/settings/general/OpenInMenuSetting.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows of the general settings and of the appearance that are more than a switch.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::AGENTS;
use toml_edit::{Array, InlineTable, Value};

use super::super::Workbench;
use super::super::dialog::button;
use super::super::host_projects::{LOCAL, SSH};
use super::{DEFAULT_HOST, managed};
use crate::config::{Config, OPEN_IN_MAX, OPEN_IN_PRESETS, OpenInApplication, UI_ZOOM};
use crate::i18n::{tr, trf};

const AGENT: &str = "agents.default";
const ZOOM: &str = "appearance.ui_zoom";
const APPS: &str = "open_in_applications";

/// The fields of an app of one's own that is being added.
pub(super) struct App {
    name: Entity<InputState>,
    command: Entity<InputState>,
}

/// The size a zoom level gives, in percent.
fn percent(level: f32) -> f32 {
    (100. * 1.2_f32.powf(level)).round()
}

fn written(apps: &[OpenInApplication]) -> Value {
    let rows = apps.iter().map(|app| {
        let mut row = InlineTable::new();
        row.insert("label", app.label.as_str().into());
        row.insert("command", app.command.as_str().into());
        Value::InlineTable(row)
    });
    Value::Array(rows.collect::<Array>())
}

impl Workbench {
    pub(super) fn agent_control(&self, config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let chosen = config.agents.default.clone();
        let detected = self.detected_agents();
        let choices: Vec<(String, String)> = [("", "Auto"), ("blank", "Blank Terminal")]
            .into_iter()
            .map(|(id, name)| (id.to_owned(), tr(name).to_owned()))
            .chain(
                AGENTS
                    .iter()
                    // The one that was chosen stays offered where it is not installed.
                    .filter(|agent| detected.contains(&agent.id) || agent.id == chosen)
                    .map(|agent| (agent.id.to_owned(), agent.name.to_owned())),
            )
            .collect();
        let name = choices
            .iter()
            .find(|(id, _)| *id == chosen)
            .map_or_else(|| chosen.clone(), |(_, name)| name.clone());
        let button = Button::new("default-agent")
            .debug_selector(|| "default-agent".to_owned())
            .outline()
            .small()
            .label(name)
            .dropdown_caret(true);
        if fixed {
            return div().child(button);
        }
        let workbench = cx.weak_entity();
        div().child(button.dropdown_menu(move |menu, _, _| {
            choices.iter().fold(menu, |menu, (id, name)| {
                let workbench = workbench.clone();
                let (value, checked) = (id.clone(), *id == chosen);
                let item = PopupMenuItem::new(name.clone()).checked(checked);
                menu.item(item.on_click(move |_, window, cx| {
                    let value = value.clone();
                    let _ = workbench.update(cx, |this, cx| {
                        this.put_setting(AGENT, Some(value.into()), window, cx);
                    });
                }))
            })
        }))
    }

    /// "Default host for new worktrees": to follow the workspace that is shown, this computer, or a host.
    pub(super) fn default_host_control(config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let chosen = config.workspaces.default_host.clone();
        let mut hosts: Vec<String> = (config.ssh_hosts.iter().map(|host| host.label.clone()))
            .chain(config.remotes.iter().map(|remote| remote.host.clone()))
            .collect();
        hosts.sort();
        hosts.dedup();
        let automatic = format!("{} · {}", tr("Automatic"), tr("Follow active workspace"));
        let mut choices = vec![
            (String::new(), automatic),
            (LOCAL.to_owned(), tr("This computer").to_owned()),
        ];
        choices.extend(hosts.into_iter().map(|host| (format!("{SSH}{host}"), host)));
        // A host that was removed is still what was chosen.
        if !choices.iter().any(|(value, _)| *value == chosen) {
            let gone = chosen.strip_prefix(SSH).unwrap_or(&chosen);
            choices.push((chosen.clone(), trf("{} (unavailable)", &[gone])));
        }
        let name = choices
            .iter()
            .find(|(value, _)| *value == chosen)
            .map_or_default(|(_, name)| name.clone());
        let button = Button::new("default-host")
            .debug_selector(|| "default-host".to_owned())
            .outline()
            .small()
            .label(name)
            .dropdown_caret(true);
        if fixed {
            return div().child(button);
        }
        let workbench = cx.weak_entity();
        div().child(button.dropdown_menu(move |menu, _, _| {
            choices.iter().fold(menu, |menu, (value, name)| {
                let workbench = workbench.clone();
                let (value, checked) = (value.clone(), *value == chosen);
                let item = PopupMenuItem::new(name.clone()).checked(checked);
                menu.item(item.on_click(move |_, window, cx| {
                    let value = value.clone();
                    let _ = workbench.update(cx, |this, cx| {
                        this.put_setting(DEFAULT_HOST, Some(value.into()), window, cx);
                    });
                }))
            })
        }))
    }

    pub(super) fn zoom_control(config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let level = config.appearance.ui_zoom;
        let (lowest, highest, step) = UI_ZOOM;
        let to = |id: &'static str, label: &'static str, new: f32| {
            let new = new.clamp(lowest, highest);
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .tooltip(tr(label))
                .disabled(fixed || (new - level).abs() < f32::EPSILON)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.put_setting(ZOOM, Some(f64::from(new).into()), window, cx);
                }))
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(to("zoom-out", "Zoom out", level - step).icon(IconName::Minus))
            .child(format!("{}%", percent(level)))
            .child(to("zoom-in", "Zoom in", level + step).icon(IconName::Plus))
            .child(to("zoom-reset", "Reset", 0.).label(tr("Reset")))
    }

    fn keep_apps(
        &mut self,
        apps: &[OpenInApplication],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.custom_app = None;
        self.put_setting(APPS, Some(written(apps)), window, cx);
    }

    fn ask_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field =
            |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(tr(hint)));
        let (name, command) = (field("App name"), field("Command"));
        name.update(cx, |input, cx| input.focus(window, cx));
        self.settings.custom_app = Some(App { name, command });
        cx.notify();
    }

    fn add_custom_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(files), Some(app)) = (&self.settings.files, &self.settings.custom_app) else {
            return;
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let (label, command) = (text(&app.name), text(&app.command));
        if label.is_empty() || command.is_empty() {
            return;
        }
        let mut apps = Config::load_from(Some(&files.user), &files.managed)
            .unwrap_or_default()
            .open_in_applications
            .0;
        apps.push(OpenInApplication { label, command });
        self.keep_apps(&apps, window, cx);
    }

    /// The button that adds a preset, or asks for another app.
    fn add_app_button(apps: &[OpenInApplication], cx: &Context<Self>) -> impl IntoElement {
        let added = apps.to_vec();
        let workbench = cx.weak_entity();
        Button::new("add-app")
            .debug_selector(|| "add-app".to_owned())
            .outline()
            .small()
            .label(tr("Add app"))
            .dropdown_caret(true)
            .disabled(apps.len() >= OPEN_IN_MAX)
            .dropdown_menu(move |mut menu, _, _| {
                for (label, command) in OPEN_IN_PRESETS {
                    let has = added
                        .iter()
                        .any(|a| a.command.eq_ignore_ascii_case(command));
                    let (workbench, apps) = (workbench.clone(), added.clone());
                    let item = PopupMenuItem::new(tr(label)).checked(has).disabled(has);
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let mut apps = apps.clone();
                        apps.push(OpenInApplication {
                            label: label.to_owned(),
                            command: command.to_owned(),
                        });
                        let _ = workbench.update(cx, |this, cx| {
                            this.keep_apps(&apps, window, cx);
                        });
                    }));
                }
                let workbench = workbench.clone();
                let own = PopupMenuItem::new(tr("Custom app"));
                menu.item(own.on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| this.ask_app(window, cx));
                }))
            })
    }

    /// The apps of the "Open in" menu, under the general settings.
    pub(super) fn open_in_card(&self, cx: &Context<Self>) -> Option<Div> {
        let files = self.settings.files.as_ref()?;
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let apps = config.open_in_applications.0;
        let fixed = managed(&files.managed, APPS);
        let muted = cx.theme().muted_foreground;
        let rows = apps.iter().enumerate().map(|(at, app)| {
            let mut others = apps.clone();
            others.remove(at);
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(app.label.clone())
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(muted)
                        .child(app.command.clone()),
                )
                .children((!fixed).then(|| {
                    button(("remove-app", at), tr("Remove"), false, cx)
                        .debug_selector(move || format!("remove-app-{at}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.keep_apps(&others, window, cx);
                        }))
                }))
        });
        let own = self.settings.custom_app.as_ref().map(|app| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w_40().child(Input::new(&app.name)))
                .child(div().flex_1().child(Input::new(&app.command)))
                .child(
                    button("add-custom-app", tr("Add"), true, cx)
                        .debug_selector(|| "add-custom-app".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_custom_app(window, cx);
                        })),
                )
        });
        let heading = div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Open in apps")),
                    )
                    .child(
                        div()
                            .text_color(muted)
                            .child(tr("Choose apps for the workspace’s Open in menu.")),
                    ),
            )
            .children((!fixed).then(|| Self::add_app_button(&apps, cx)));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .py_3()
                .child(heading)
                .children(rows)
                .children(own),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn a_zoom_level_is_a_step_of_a_fifth() {
        assert!((percent(0.) - 100.).abs() < f32::EPSILON);
        assert!((percent(1.) - 120.).abs() < f32::EPSILON);
    }
}
