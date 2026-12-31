// The registry on the page of the agents is ported from Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/renderer/src/components/settings/chat/AcpRegistryAgentDialog.tsx
//   src/renderer/src/components/settings/chat/AcpRegistryCatalogList.tsx
//   src/renderer/src/components/settings/chat/AcpRegistryInstallStep.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The official ACP registry on the page of the agents: its list, searched, and the step that adds one of it.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;

use super::{Kind, Workbench, acp_table_of, ids};
use crate::acp_registry::{self, Distribution, Entry, Tools};
use crate::config::{Config, CustomAcpAgent, RegistryOrigin};
use crate::custom_agents;
use crate::i18n::{tr, trf};

/// How many entries are shown at once: the rest are found by searching.
const SHOWN: usize = 50;

/// What the page keeps of the registry.
#[derive(Default)]
pub(in crate::workbench) struct Registry {
    open: Option<Catalog>,
    /// The programs that fetch and install.
    pub(in crate::workbench) tools: Tools,
    /// Where what is installed goes, when not in the data of the user.
    pub(in crate::workbench) data: Option<PathBuf>,
}

impl Registry {
    pub(in crate::workbench) fn close(&mut self) {
        self.open = None;
    }

    /// The folder for what is installed. A test writes nothing into the data of the user.
    pub(super) fn data(&self) -> Option<PathBuf> {
        let of_user = || acp_registry::data_of_user().filter(|_| !cfg!(test));
        self.data.clone().or_else(of_user)
    }
}

enum Listed {
    Loading,
    Failed(String),
    Loaded(Vec<Entry>),
}

struct Catalog {
    listed: Listed,
    search: Entity<InputState>,
    chosen: Option<Chosen>,
    _typed: Subscription,
}

/// The entry that is about to be added.
struct Chosen {
    entry: Entry,
    distribution: Distribution,
    variables: Entity<TextareaState>,
    adding: bool,
    error: Option<String>,
}

const fn distribution_label(distribution: Distribution) -> &'static str {
    match distribution {
        Distribution::Binary => "Managed binary",
        Distribution::Npx => "npx",
        Distribution::Uvx => "uvx",
    }
}

impl Workbench {
    /// For a test, which names the programs and the folder to install into.
    #[cfg(test)]
    pub(in crate::workbench) const fn registry_mut(&mut self) -> &mut Registry {
        &mut self.settings.agents.registry
    }

    pub(super) fn open_registry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder(tr("Search Official ACP Registry")));
        let typed = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        search.update(cx, |input, cx| input.focus(window, cx));
        self.settings.agents.form = None;
        self.settings.agents.registry.open = Some(Catalog {
            listed: Listed::Loading,
            search,
            chosen: None,
            _typed: typed,
        });
        let tools = self.settings.agents.registry.tools.clone();
        let fetched = cx.background_spawn(async move { acp_registry::fetch(&tools) });
        cx.spawn(async move |this, cx| {
            let fetched = fetched.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(catalog) = &mut this.settings.agents.registry.open {
                    catalog.listed = match fetched {
                        Ok(entries) => Listed::Loaded(entries),
                        Err(why) => Listed::Failed(why),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Show the step that adds the entry `id`.
    fn choose_listed(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(catalog) = &self.settings.agents.registry.open else {
            return;
        };
        let Listed::Loaded(entries) = &catalog.listed else {
            return;
        };
        let Some(entry) = entries.iter().find(|entry| entry.id == id).cloned() else {
            return;
        };
        let Some(&distribution) = entry.distributions().first() else {
            return;
        };
        // An update keeps the variables that the user gave it.
        let config = self.settings_config().unwrap_or_default();
        let kept = config.agents.acp.into_iter().find(|agent| {
            let origin = agent.registry.as_ref();
            origin.is_some_and(|origin| origin.id == entry.id)
        });
        let mut env = entry.environment(distribution).cloned().unwrap_or_default();
        env.extend(kept.into_iter().flat_map(|agent| agent.env));
        let lines = custom_agents::joined_variables(&env);
        let variables = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder("MISTRAL_API_KEY=...\nLOG_LEVEL=info");
            input.set_value(lines, window, cx);
            input
        });
        if let Some(catalog) = &mut self.settings.agents.registry.open {
            catalog.chosen = Some(Chosen {
                entry,
                distribution,
                variables,
                adding: false,
                error: None,
            });
        }
        cx.notify();
    }

    fn choose_distribution(
        &mut self,
        distribution: Distribution,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = self.settings.agents.registry.open.as_mut();
        let Some(chosen) = chosen.and_then(|catalog| catalog.chosen.as_mut()) else {
            return;
        };
        chosen.distribution = distribution;
        chosen.error = None;
        let lines = chosen.entry.environment(distribution);
        let lines = lines.map_or_default(custom_agents::joined_variables);
        chosen
            .variables
            .update(cx, |input, cx| input.set_value(lines, window, cx));
        cx.notify();
    }

    /// Install the chosen entry and write it into the settings.
    fn add_entry(&mut self, window: &Window, cx: &mut Context<Self>) {
        let data = self.settings.agents.registry.data();
        let tools = self.settings.agents.registry.tools.clone();
        let chosen = self.settings.agents.registry.open.as_mut();
        let Some(chosen) = chosen.and_then(|catalog| catalog.chosen.as_mut()) else {
            return;
        };
        if chosen.adding {
            return;
        }
        let env = match custom_agents::variables(&chosen.variables.read(cx).value()) {
            Ok(env) => env,
            Err(line) => {
                chosen.error = Some(trf(
                    "Invalid environment variable line: {}. Use KEY=value.",
                    &[&line],
                ));
                cx.notify();
                return;
            }
        };
        let Some(data) = data else {
            return;
        };
        chosen.adding = true;
        chosen.error = None;
        let (entry, distribution) = (chosen.entry.clone(), chosen.distribution);
        let installed = cx.background_spawn(async move {
            let command = acp_registry::install(&tools, &data, &entry, distribution);
            command.map(|command| (entry, command))
        });
        cx.spawn_in(window, async move |this, cx| {
            let installed = installed.await;
            let _ = this.update_in(cx, |this, window, cx| match installed {
                Ok((entry, command)) => {
                    this.keep_entry(&entry, distribution, command, env, window, cx);
                }
                Err(why) => {
                    let chosen = this.settings.agents.registry.open.as_mut();
                    if let Some(chosen) = chosen.and_then(|catalog| catalog.chosen.as_mut()) {
                        chosen.adding = false;
                        chosen.error = Some(why);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Write what was installed: over the agent that came from the same entry, which keeps what the user set.
    fn keep_entry(
        &mut self,
        entry: &Entry,
        distribution: Distribution,
        command: Vec<String>,
        env: std::collections::BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = self.settings_config().unwrap_or_default();
        let old = config.agents.acp.iter();
        let old = old
            .into_iter()
            .find(|a| a.registry.as_ref().is_some_and(|r| r.id == entry.id));
        let id = old.map_or_else(
            || {
                let taken = ids(&config).cloned().collect();
                custom_agents::id_from_name(&entry.id, &taken)
            },
            |old| old.id.clone(),
        );
        let new = CustomAcpAgent {
            id,
            name: old.map_or_else(|| entry.name.clone(), |old| old.name.clone()),
            command,
            env,
            full_access_args: old.map_or_default(|old| old.full_access_args.clone()),
            permission_modes: old.and_then(|old| old.permission_modes.clone()),
            login: old.map_or_default(|old| old.login.clone()),
            registry: Some(RegistryOrigin {
                id: entry.id.clone(),
                version: entry.version.clone(),
                distribution: distribution.name().to_owned(),
            }),
            icon: old.and_then(|old| old.icon.clone()),
        };
        let edited = old.map(|old| old.id.clone());
        self.settings.agents.registry.close();
        let table = acp_table_of(&new);
        self.keep_custom_agent(Kind::Acp, edited.as_deref(), Some(table), window, cx);
    }

    /// The open registry: its list, or the step that adds one of it.
    pub(super) fn registry_panel(&self, config: &Config, cx: &Context<Self>) -> Option<Div> {
        let catalog = self.settings.agents.registry.open.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let close = Button::new("registry-close")
            .debug_selector(|| "registry-close".to_owned())
            .outline()
            .small()
            .label(tr("Cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.agents.registry.close();
                cx.notify();
            }));
        let panel = div()
            .debug_selector(|| "registry".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Add an ACP agent")),
            );
        if let Some(chosen) = &catalog.chosen {
            return Some(panel.child(Self::install_step(chosen, cx)));
        }
        let body =
            match &catalog.listed {
                Listed::Loading => div()
                    .text_color(muted)
                    .child(tr("Loading Official ACP Registry…")),
                Listed::Failed(why) => div()
                    .debug_selector(|| "registry-error".to_owned())
                    .text_color(cx.theme().danger)
                    .child(tr("Could not load the Official ACP Registry."))
                    .child(div().text_xs().child(why.clone())),
                Listed::Loaded(entries) => {
                    let query = catalog.search.read(cx).value().trim().to_lowercase();
                    let found: Vec<&Entry> = entries
                        .iter()
                        .filter(|entry| {
                            [&entry.name, &entry.id, &entry.description]
                                .iter()
                                .any(|text| text.to_lowercase().contains(&query))
                        })
                        .collect();
                    if found.is_empty() {
                        div()
                            .text_color(muted)
                            .child(trf("No ACP agent matches “{}”.", &[&query]))
                    } else {
                        let more = found.len().saturating_sub(SHOWN);
                        div()
                            .flex()
                            .flex_col()
                            .children(
                                found
                                    .into_iter()
                                    .take(SHOWN)
                                    .map(|entry| Self::registry_row(entry, config, cx)),
                            )
                            .children((more > 0).then(|| {
                                div().text_xs().text_color(muted).child(format!("+{more}"))
                            }))
                    }
                }
            };
        Some(
            panel
                .child(
                    div()
                        .debug_selector(|| "registry-search".to_owned())
                        .child(Input::new(&catalog.search)),
                )
                .child(body)
                .child(div().flex().justify_end().child(close)),
        )
    }

    fn registry_row(entry: &Entry, config: &Config, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let added = config.agents.acp.iter().find_map(|agent| {
            let origin = agent.registry.as_ref()?;
            (origin.id == entry.id).then(|| origin.version.clone())
        });
        let id = entry.id.clone();
        let label = match &added {
            _ if entry.built_in.is_some() => tr("Built in").to_owned(),
            None => tr("Add agent").to_owned(),
            Some(version) if *version != entry.version => trf("Update to v{}", &[&entry.version]),
            Some(_) => tr("Added").to_owned(),
        };
        let done = entry.built_in.is_some() || added.is_some_and(|v| v == entry.version);
        let selector = format!("registry-add-{}", entry.id);
        let add = Button::new(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .outline()
            .xsmall()
            .label(label)
            .disabled(done)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.choose_listed(&id, window, cx);
            }));
        div()
            .flex()
            .items_center()
            .gap_3()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(entry.name.clone()),
                            )
                            .child(div().text_color(muted).child(format!("v{}", entry.version))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(entry.description.clone()),
                    ),
            )
            .child(add)
    }

    /// One line of what is about to be installed.
    fn install_fact(label: &'static str, text: String, cx: &Context<Self>) -> Div {
        let named = div().w(px(120.)).flex_none();
        let named = named
            .text_color(cx.theme().muted_foreground)
            .child(tr(label));
        div()
            .flex()
            .gap_3()
            .text_xs()
            .child(named)
            .child(div().flex_1().min_w_0().truncate().child(text))
    }

    /// A button for each of what the entry can be installed from, when there is more than one.
    fn distribution_choices(chosen: &Chosen, cx: &Context<Self>) -> Option<Div> {
        let distributions = chosen.entry.distributions();
        if distributions.len() < 2 {
            return None;
        }
        let buttons = distributions.into_iter().map(|kind| {
            let id = format!("registry-{}", kind.name());
            let selector = id.clone();
            let button = Button::new(SharedString::from(id))
                .debug_selector(move || selector)
                .xsmall()
                .label(tr(distribution_label(kind)))
                .disabled(chosen.adding)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_distribution(kind, window, cx);
                }));
            if kind == chosen.distribution {
                button.primary()
            } else {
                button.outline()
            }
        });
        Some(div().flex().gap_1().children(buttons))
    }

    fn step_buttons(adding: bool, cx: &Context<Self>) -> Div {
        let back = Button::new("registry-back")
            .debug_selector(|| "registry-back".to_owned())
            .outline()
            .small()
            .label(tr("Cancel"))
            .disabled(adding)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(catalog) = &mut this.settings.agents.registry.open {
                    catalog.chosen = None;
                    cx.notify();
                }
            }));
        let add = Button::new("registry-install")
            .debug_selector(|| "registry-install".to_owned())
            .primary()
            .small()
            .label(tr(if adding { "Adding…" } else { "Add agent" }))
            .disabled(adding)
            .on_click(cx.listener(|this, _, window, cx| this.add_entry(window, cx)));
        div().flex().justify_end().gap_2().child(back).child(add)
    }

    fn install_step(chosen: &Chosen, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let (entry, distribution) = (&chosen.entry, chosen.distribution);
        let choices = Self::distribution_choices(chosen, cx);
        let binary = entry
            .binary
            .as_ref()
            .filter(|_| distribution == Distribution::Binary);
        let origin = binary.map_or_else(
            || {
                let package = match distribution {
                    Distribution::Uvx => entry.uvx.as_ref(),
                    _ => entry.npx.as_ref(),
                };
                let package = package.map_or_default(|p| p.spec.clone());
                Self::install_fact("Package", package, cx)
            },
            |binary| {
                let checksum = binary.sha256.clone();
                let checksum =
                    checksum.unwrap_or_else(|| tr("Verified from .sha256 sidecar").to_owned());
                Self::install_fact("SHA-256", checksum, cx)
            },
        );
        let notice = match (distribution, binary) {
            (Distribution::Binary, Some(binary)) => binary.sha256.is_none().then(|| {
                tr("This publisher does not list an inline SHA-256 in the registry. orcxide will check for a .sha256 sidecar before adding and cancel if none is published.").to_owned()
            }),
            _ => Some(trf(
                "Installs an isolated managed {} package on {} pinned to v{}. Only add packages from publishers you trust.",
                &[distribution.name(), tr("This computer"), &entry.version],
            )),
        };
        let buttons = Self::step_buttons(chosen.adding, cx);
        div()
            .debug_selector(|| "registry-step".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .child(format!("{} v{}", entry.name, entry.version))
            .child(div().text_color(muted).child(entry.description.clone()))
            .children(choices)
            .child(Self::install_fact("Host", acp_registry::target(), cx))
            .child(Self::install_fact("Command", entry.preview(distribution), cx))
            .child(origin)
            .children(notice.map(|notice| {
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(notice)
            }))
            .child(div().child(tr("Environment variables (optional)")))
            .child(Textarea::new(&chosen.variables).disabled(chosen.adding))
            .child(div().text_xs().text_color(muted).child(tr(
                "Optional KEY=value pairs passed on launch. Leave empty if the agent uses its own sign-in.",
            )))
            .children(chosen.error.clone().map(|why| {
                div()
                    .debug_selector(|| "registry-failed".to_owned())
                    .text_color(cx.theme().danger)
                    .child(why)
            }))
            .child(buttons)
    }
}
