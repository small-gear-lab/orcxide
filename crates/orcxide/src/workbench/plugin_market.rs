// Ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/plugins/dialogs/PluginMarketplaceSourceDialog.tsx, PluginRemoveDialog.tsx,
//   PluginInstallTrustDialog.tsx, src/renderer/src/components/plugins/review/PluginInstallConsent.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The catalogs of plugins in the settings: their sources, their plugins, and the questions before a plugin is
//! installed or anything is removed.

use crate::i18n::{tr, trf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use crate::marketplace::{Catalog, Entry, Market, Source, Staged, Store};
use crate::plugins::{Plugin, list};

/// What waits for a yes.
enum Asked {
    Install(Box<Staged>),
    RemovePlugin(String),
    RemoveCatalog(Source),
}

#[derive(Default)]
pub(super) struct PluginMarket {
    /// The fields of the address and the ref, while the settings are open.
    fields: Option<(Entity<InputState>, Entity<InputState>)>,
    store: Store,
    plugins: Vec<Plugin>,
    /// Whether git is at work; one thing at a time.
    busy: bool,
    error: Option<String>,
    asked: Option<Asked>,
}

fn row(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).flex().items_center().gap_2().px_4().py_2()
}

fn about(name: String, said: String, cx: &Context<Workbench>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().font_weight(FontWeight::MEDIUM).child(name))
        .child(div().text_color(cx.theme().muted_foreground).child(said))
}

fn card(rows: Vec<AnyElement>, cx: &Context<Workbench>) -> Div {
    let border = cx.theme().border;
    div()
        .flex()
        .flex_col()
        .rounded_xl()
        .border_1()
        .border_color(border)
        .children(rows.into_iter().enumerate().map(move |(at, row)| {
            div()
                .when(at > 0, |line| line.border_t_1().border_color(border))
                .child(row)
        }))
}

fn heading(text: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(tr(text))
}

fn act(id: String, label: &'static str, primary: bool, cx: &Context<Workbench>) -> Stateful<Div> {
    button(SharedString::from(id.clone()), tr(label), primary, cx).debug_selector(move || id)
}

impl Workbench {
    fn market(&self) -> Option<Market> {
        let user = self.settings_files()?.user;
        Some(Market::new(user.parent()?.to_path_buf()))
    }

    /// Make the fields and read what is there, as the settings open.
    pub(super) fn open_plugin_market(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://git.example.com/team/plugins.git")
        });
        let git_ref = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value("main", window, cx);
            input
        });
        self.plugin_market.fields = Some((url, git_ref));
        self.plugin_market.error = None;
        self.read_plugin_market();
    }

    fn read_plugin_market(&mut self) {
        let Some(market) = self.market() else {
            return;
        };
        match market.load() {
            Ok(store) => self.plugin_market.store = store,
            Err(error) => self.plugin_market.error = Some(error),
        }
        self.plugin_market.plugins = list(&market.plugins()).0;
    }

    /// Run `work` away from the window, and then `after` with what it gave.
    fn work_on_plugins<T: Send + 'static>(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(Market) -> Result<T, String> + Send + 'static,
        after: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(market) = self.market() else {
            return;
        };
        if self.plugin_market.busy {
            return;
        }
        self.plugin_market.busy = true;
        self.plugin_market.error = None;
        cx.notify();
        let done = cx.background_spawn(async move { work(market) });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.plugin_market.busy = false;
                this.read_plugin_market();
                match done {
                    Ok(value) => after(this, value, window, cx),
                    Err(error) => this.plugin_market.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_catalog(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((url, git_ref)) = &self.plugin_market.fields else {
            return;
        };
        let source = Source {
            url: url.read(cx).value().trim().to_owned(),
            git_ref: git_ref.read(cx).value().trim().to_owned(),
        };
        if source.url.is_empty() || source.git_ref.is_empty() {
            return;
        }
        let url = url.clone();
        self.work_on_plugins(
            window,
            cx,
            move |market| market.refresh(&source),
            move |_, (), window, cx| {
                url.update(cx, |url, cx| url.set_value("", window, cx));
            },
        );
    }

    fn refresh_catalog(&mut self, source: Source, window: &Window, cx: &mut Context<Self>) {
        self.work_on_plugins(
            window,
            cx,
            move |market| market.refresh(&source),
            |_, (), _, _| {},
        );
    }

    /// Read the files of a plugin, then ask whether it may be installed.
    fn stage_plugin(
        &mut self,
        catalog: String,
        entry: Entry,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.work_on_plugins(
            window,
            cx,
            move |market| {
                let staged = market.stage(&catalog, &entry)?;
                Ok((market.wants_consent(&staged), staged))
            },
            |this, (ask, staged), window, cx| {
                if ask {
                    this.ask_about_plugin(Asked::Install(Box::new(staged)), window, cx);
                } else {
                    this.work_on_plugins(
                        window,
                        cx,
                        move |market| market.install(&staged),
                        |_, (), _, _| {},
                    );
                }
            },
        );
    }

    fn ask_about_plugin(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_market.asked = Some(asked);
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    fn drop_plugin_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_market.asked = None;
        self.focus_settings(window, cx);
        cx.notify();
    }

    fn do_what_was_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asked) = self.plugin_market.asked.take() else {
            return;
        };
        self.focus_settings(window, cx);
        self.work_on_plugins(
            window,
            cx,
            move |market| match asked {
                Asked::Install(staged) => market.install(&staged),
                Asked::RemovePlugin(id) => market.remove(&id),
                Asked::RemoveCatalog(source) => market.remove_catalog(&source),
            },
            |_, (), _, _| {},
        );
    }

    /// The dialog that asks before a plugin is installed, or a plugin or a catalog is removed.
    pub(super) fn plugin_question(&self, cx: &Context<Self>) -> Option<(String, AnyElement)> {
        let asked = self.plugin_market.asked.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let (title, said, confirm) = match asked {
            Asked::Install(staged) => {
                let update = self.plugin_market.store.installed.contains_key(&staged.id);
                let (title, confirm) = if update {
                    ("Update {}?", "Update")
                } else {
                    ("Install {}?", "Install")
                };
                (
                    trf(title, &[&staged.id]),
                    Self::consent(staged, cx),
                    confirm,
                )
            }
            Asked::RemovePlugin(id) => (
                trf("Remove {}?", &[id]),
                div().child(tr("Its files are removed.")),
                "Remove",
            ),
            Asked::RemoveCatalog(source) => (
                tr("Remove this catalog?").to_owned(),
                div().child(source.url.clone()).child(
                    div()
                        .text_color(muted)
                        .child(tr("Plugins installed from it stay.")),
                ),
                "Remove",
            ),
        };
        let content = div()
            .id("plugin-question")
            .track_focus(&self.overlay_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.drop_plugin_question(window, cx);
                }
            }))
            .flex()
            .flex_col()
            .gap_3()
            .child(said)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(act("plugin-cancel".into(), "Cancel", false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.drop_plugin_question(window, cx)),
                    ))
                    .child(act("plugin-confirm".into(), confirm, true, cx).on_click(
                        cx.listener(|this, _, window, cx| this.do_what_was_asked(window, cx)),
                    )),
            );
        Some((title, content.into_any_element()))
    }

    /// What is agreed to: where it comes from, what it may do, and its `plugin.toml` as it is.
    fn consent(staged: &Staged, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let runs = !staged.manifest.commands.is_empty() || !staged.manifest.panels.is_empty();
        let (lead, said) = if runs {
            (
                "Full access, like any app you install",
                "Its commands can read your files, use your saved logins, SSH keys and the network, and run other programs. Updates can change its code.",
            )
        } else if staged.manifest.new_files.is_empty() {
            ("Adds colors only", "It runs nothing.")
        } else {
            ("Adds new file types", "It runs nothing.")
        };
        let commit = staged.commit.get(..12).unwrap_or(&staged.commit);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(lead)))
            .child(tr(said))
            .child(div().text_color(muted).child(format!(
                "{} @ {} ({commit})",
                staged.source.url, staged.source.git_ref
            )))
            .child(
                div()
                    .id("plugin-manifest")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .children(staged.text.lines().map(|line| div().child(line.to_owned()))),
            )
    }

    fn installed_rows(&self, sought: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = &self.plugin_market.store;
        self.plugin_market
            .plugins
            .iter()
            .filter(|plugin| plugin.name.to_lowercase().contains(sought))
            .map(|plugin| {
                let name = plugin.name.clone();
                let state = if plugin.enabled {
                    "enabled"
                } else {
                    "not enabled"
                };
                let said = format!("{} · {}", plugin.manifest.description, tr(state));
                let remove = store.installed.contains_key(&name).then(|| {
                    let id = name.clone();
                    act(format!("plugin-remove-{name}"), "Remove", false, cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.ask_about_plugin(Asked::RemovePlugin(id.clone()), window, cx);
                        },
                    ))
                });
                row(SharedString::from(format!("plugin-{name}")))
                    .child(about(name, said, cx))
                    .children(remove)
                    .into_any_element()
            })
            .collect()
    }

    /// The button of a plugin of a catalog: install, update, or that it is installed.
    fn offer_row(&self, catalog: &Catalog, entry: &Entry, cx: &Context<Self>) -> AnyElement {
        let id = entry.id.clone();
        let installed = self.plugin_market.store.installed.get(&id);
        let label = match installed {
            None => Some(("plugin-install", "Install")),
            Some(installed) if installed.catalog != catalog.source.url => None,
            Some(installed) => catalog
                .latest
                .get(&id)
                .filter(|latest| **latest != installed.commit)
                .map(|_| ("plugin-update", "Update")),
        };
        let mut said = entry.description.clone();
        if !entry.categories.is_empty() {
            said = format!("{said} · {}", entry.categories.join(", "));
        }
        let control = match label {
            Some((selector, label)) => {
                let (url, entry) = (catalog.source.url.clone(), entry.clone());
                act(format!("{selector}-{id}"), label, true, cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.stage_plugin(url.clone(), entry.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            None => div()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Installed"))
                .into_any_element(),
        };
        row(SharedString::from(format!("entry-{id}")))
            .child(about(id, said, cx))
            .child(control)
            .into_any_element()
    }

    fn source_row(at: usize, catalog: &Catalog, cx: &Context<Self>) -> AnyElement {
        let said = format!(
            "{} @ {} · {} · {}",
            catalog.source.url,
            catalog.source.git_ref,
            trf("Owner: {}", &[&catalog.index.owner]),
            trf("{} plugins", &[&catalog.index.plugins.len().to_string()]),
        );
        let (again, gone) = (catalog.source.clone(), catalog.source.clone());
        row(("catalog", at))
            .child(about(catalog.index.name.clone(), said, cx))
            .child(
                act(format!("catalog-refresh-{at}"), "Refresh", false, cx).on_click(cx.listener(
                    move |this, _, window, cx| this.refresh_catalog(again.clone(), window, cx),
                )),
            )
            .child(
                act(format!("catalog-remove-{at}"), "Remove", false, cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_about_plugin(Asked::RemoveCatalog(gone.clone()), window, cx);
                    },
                )),
            )
            .into_any_element()
    }

    fn source_form(&self, cx: &Context<Self>) -> Option<Div> {
        let (url, git_ref) = self.plugin_market.fields.as_ref()?;
        let adding = if self.plugin_market.busy {
            "Working…"
        } else {
            "Add source"
        };
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .child(div().child(tr("Git URL")))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("HTTPS or SSH, with an orcxide-marketplace.json")),
                )
                .child(
                    div()
                        .debug_selector(|| "catalog-url".to_owned())
                        .child(Input::new(url)),
                )
                .child(div().child(tr("Git ref")))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(git_ref)))
                        .child(act("catalog-add".into(), adding, true, cx).on_click(
                            cx.listener(|this, _, window, cx| this.add_catalog(window, cx)),
                        )),
                ),
        )
    }

    /// The page "Plugins" of the settings.
    pub(super) fn plugin_cards(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let state = &self.plugin_market;
        let installed = self.installed_rows(sought, cx);
        let entries: Vec<AnyElement> = state
            .store
            .catalogs
            .iter()
            .flat_map(|catalog| catalog.index.plugins.iter().map(move |e| (catalog, e)))
            .filter(|(_, entry)| {
                let text = format!(
                    "{} {} {}",
                    entry.id,
                    entry.description,
                    entry.categories.join(" ")
                );
                text.to_lowercase().contains(sought)
            })
            .map(|(catalog, entry)| self.offer_row(catalog, entry, cx))
            .collect();
        let found = !installed.is_empty() || !entries.is_empty();
        if !found && !tr("Plugins").to_lowercase().contains(sought) {
            return None;
        }
        let none = |text: &'static str| {
            div()
                .p_4()
                .text_color(cx.theme().muted_foreground)
                .child(tr(text))
                .into_any_element()
        };
        let mut sources: Vec<AnyElement> = self
            .source_form(cx)
            .map(IntoElement::into_any_element)
            .into_iter()
            .collect();
        if state.store.catalogs.is_empty() {
            sources.push(none("No sources yet"));
        }
        let catalogs = state.store.catalogs.iter().enumerate();
        sources.extend(catalogs.map(|(at, catalog)| Self::source_row(at, catalog, cx)));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(
                    state
                        .error
                        .clone()
                        .map(|error| div().text_color(cx.theme().danger).child(error)),
                )
                .child(heading("Browse"))
                .child(card(
                    if entries.is_empty() {
                        vec![none("No plugins to show")]
                    } else {
                        entries
                    },
                    cx,
                ))
                .child(heading("Installed"))
                .child(card(
                    if installed.is_empty() {
                        vec![none("No plugins installed")]
                    } else {
                        installed
                    },
                    cx,
                ))
                .child(heading("Catalog sources"))
                .child(card(sources, cx)),
        )
    }
}
