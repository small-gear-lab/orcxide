// Ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/plugins/dialogs/PluginMarketplaceSourceDialog.tsx, PluginRemoveDialog.tsx,
//   PluginInstallTrustDialog.tsx, src/renderer/src/components/plugins/review/PluginInstallConsent.tsx,
//   list/PluginSettingsMenu.tsx, page/PluginPageHero.tsx, src/renderer/src/store/plugins/updates/
//   plugin-auto-updates.ts, src/renderer/src/components/plugins/dialogs/PluginRollbackDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The catalogs of plugins in the settings: their sources, their plugins, and the questions before a plugin is
//! installed or anything is removed.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n::{tr, trf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use crate::config::Config;
use crate::marketplace::images::{Slot, of_package};
use crate::marketplace::release::{INTERVAL, STARTUP};
use crate::marketplace::rollback::Candidate;
use crate::marketplace::{
    Catalog, Entry, HOST, Held, Market, Reason, Source, Staged, Store, Updates,
};
use crate::plugins::{Manifest, Mode, Plugin, list};

/// What waits for a yes.
enum Asked {
    Install(Box<Staged>),
    RemovePlugin(String),
    Rollback(Box<Candidate>),
    RemoveCatalog(Source),
    /// Nothing to agree to: the pictures and words of a plugin.
    Details(String),
}

#[derive(Default)]
pub(super) struct PluginMarket {
    /// The fields of the address and the ref, while the settings are open.
    fields: Option<(Entity<InputState>, Entity<InputState>)>,
    store: Store,
    plugins: Vec<Plugin>,
    /// By id: the versions that can be rolled back to.
    kept: BTreeMap<String, Candidate>,
    /// Whether git is at work; one thing at a time.
    busy: bool,
    error: Option<String>,
    asked: Option<Asked>,
    /// Whether updates that ask for nothing install on their own.
    auto: bool,
    /// The updates that the last look left for the user, and those that were told about.
    held: Vec<Held>,
    told: Vec<String>,
    /// The looks for updates, at the start and then on a clock.
    updater: Option<Task<()>>,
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
        self.plugin_market.auto = self.plugins_update_unasked();
        self.plugin_market.error = None;
        self.read_plugin_market();
    }

    fn plugins_update_unasked(&self) -> bool {
        self.settings_files().is_some_and(|files| {
            let config = Config::load_from(Some(&files.user), &files.managed);
            config.is_ok_and(|config| config.updates_plugins_unasked())
        })
    }

    /// Look for updates of plugins a while after the start, and then on a clock, as Orca does.
    pub fn start_plugin_updates(&mut self, cx: &Context<Self>) {
        self.plugin_market.updater = Some(cx.spawn(async move |this, cx| {
            let mut wait = STARTUP;
            loop {
                cx.background_executor().timer(wait).await;
                wait = INTERVAL;
                let Ok(look) = this.update(cx, |this, cx| this.update_plugins(cx)) else {
                    return;
                };
                look.await;
            }
        }));
    }

    /// Install the updates that ask for nothing new, if that is wanted, and say what was done.
    pub(super) fn update_plugins(&self, cx: &Context<Self>) -> Task<()> {
        let (Some(market), Some(files)) = (self.market(), self.settings_files()) else {
            return Task::ready(());
        };
        if !self.plugins_update_unasked() || self.plugin_market.busy {
            return Task::ready(());
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs());
        let looked = cx.background_spawn(async move {
            // Read at each install, so that turning it off stops a look that is under way.
            let wanted = || {
                let config = Config::load_from(Some(&files.user), &files.managed);
                config.is_ok_and(|config| config.updates_plugins_unasked())
            };
            market.auto_update(now, &wanted)
        });
        cx.spawn(async move |this, cx| match looked.await {
            Ok(done) => {
                let _ = this.update(cx, |this, cx| this.take_plugin_updates(done, cx));
            }
            Err(error) => eprintln!("orcxide: plugin updates: {error}"),
        })
    }

    fn take_plugin_updates(&mut self, done: Updates, cx: &mut Context<Self>) {
        if self.plugin_market.fields.is_some() {
            self.read_plugin_market();
        }
        // One notification at most for a look, however many it updated.
        match done.updated.as_slice() {
            [] => {}
            [one] => self.say_on_desktop(trf("{} updated to {}", &[&one.id, &one.version]), cx),
            all => self.say_on_desktop(trf("{} plugins updated", &[&all.len().to_string()]), cx),
        }
        // Each held version is told once.
        let told = &mut self.plugin_market.told;
        let fresh: Vec<String> = done
            .held
            .iter()
            .map(|held| format!("{}@{}", held.id, held.version))
            .filter(|held| !told.contains(held))
            .collect();
        told.extend(fresh.iter().cloned());
        if !fresh.is_empty() {
            let said = trf("Update needs review: {}", &[&fresh.join(", ")]);
            self.say_on_desktop(said, cx);
        }
        self.plugin_market.held = done.held;
        cx.notify();
    }

    fn say_on_desktop(&self, said: String, cx: &Context<Self>) {
        let program = self.programs.notify.clone();
        cx.background_spawn(async move {
            let shown = super::attention::notify(&program, "orcxide", &said, true, |_| {});
            if let Err(error) = shown {
                eprintln!("orcxide: {said}: {error}");
            }
        })
        .detach();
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
        let store = &self.plugin_market.store;
        self.plugin_market.kept = (store.installed.keys())
            .filter_map(|id| {
                let candidate = market.rollback_candidate(store, id)?;
                Some((id.clone(), candidate))
            })
            .collect();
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
                Asked::Rollback(candidate) => market.roll_back(&candidate.id),
                Asked::RemoveCatalog(source) => market.remove_catalog(&source),
                Asked::Details(_) => Ok(()),
            },
            |_, (), _, _| {},
        );
    }

    /// The dialog that asks before a plugin is installed, or a plugin or a catalog is removed.
    pub(super) fn plugin_question(&self, cx: &Context<Self>) -> Option<(String, AnyElement)> {
        let asked = self.plugin_market.asked.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let (title, said, confirm) = match asked {
            Asked::Details(id) => (id.clone(), self.plugin_details(id, cx), "Close"),
            Asked::Install(staged) => {
                let update = self.plugin_market.store.installed.contains_key(&staged.id);
                let (title, confirm) = if update {
                    ("Update {}?", "Update")
                } else {
                    ("Install {}?", "Install")
                };
                (
                    trf(title, &[&staged.id]),
                    Self::consent(
                        &staged.manifest,
                        &format!("{} @ {}", staged.source.url, staged.source.git_ref),
                        &staged.commit,
                        &staged.text,
                        cx,
                    ),
                    confirm,
                )
            }
            Asked::RemovePlugin(id) => (
                trf("Remove {}?", &[id]),
                div().child(tr("Its files are removed.")),
                "Remove",
            ),
            Asked::Rollback(candidate) => {
                let restores = if candidate.version.is_empty() {
                    tr("Restores the previous version.").to_owned()
                } else {
                    trf("Restores version {}.", &[&candidate.version])
                };
                let agreed = candidate.asks.then(|| {
                    Self::consent(
                        &candidate.manifest,
                        &candidate.url,
                        &candidate.commit,
                        &candidate.text,
                        cx,
                    )
                });
                (
                    trf("Roll back {}?", &[&candidate.id]),
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(restores)
                        .children(agreed),
                    "Roll back",
                )
            }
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
                    .when(!matches!(asked, Asked::Details(_)), |row| {
                        row.child(act("plugin-cancel".into(), "Cancel", false, cx).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.drop_plugin_question(window, cx);
                            }),
                        ))
                    })
                    .child(act("plugin-confirm".into(), confirm, true, cx).on_click(
                        cx.listener(|this, _, window, cx| this.do_what_was_asked(window, cx)),
                    )),
            );
        Some((title, content.into_any_element()))
    }

    /// What is agreed to: where it comes from, what it may do, and its `plugin.toml` as it is.
    fn consent(
        manifest: &Manifest,
        from: &str,
        commit: &str,
        text: &str,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        // A server that a command starts runs like any other command.
        let runs = !manifest.commands.is_empty()
            || !manifest.panels.is_empty()
            || manifest.mcp_servers.iter().any(|s| s.command.is_some());
        let (lead, said) = if runs {
            (
                "Full access, like any app you install",
                "Its commands can read your files, use your saved logins, SSH keys and the network, and run other programs. Updates can change its code.",
            )
        } else if !manifest.mcp_servers.is_empty() {
            (
                "Adds MCP servers",
                "The agents that are started connect to them and can use their tools.",
            )
        } else if manifest.new_files.is_empty() {
            ("Adds colors only", "It runs nothing.")
        } else {
            ("Adds new file types", "It runs nothing.")
        };
        let commit = commit.get(..12).unwrap_or(commit);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(lead)))
            .child(tr(said))
            .child(div().text_color(muted).child(format!("{from} ({commit})")))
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
                    .children(text.lines().map(|line| div().child(line.to_owned()))),
            )
    }

    fn entry_of(&self, id: &str) -> Option<&Entry> {
        let catalogs = self.plugin_market.store.catalogs.iter();
        catalogs
            .flat_map(|catalog| &catalog.index.plugins)
            .find(|entry| entry.id == id)
    }

    /// The icon that the catalog of `entry` gives it.
    fn icon_of(&self, entry: &Entry) -> Option<PathBuf> {
        let images = entry.release()?.images.as_ref()?;
        self.market()?.picture(images.icon.as_ref()?)
    }

    /// The cover and the screenshots of a plugin with what each shows: those of the catalog, else those of the
    /// installed files.
    fn pictures_of(&self, id: &str, dark: bool) -> Vec<(PathBuf, String)> {
        let Some(market) = self.market() else {
            return Vec::new();
        };
        let listed = self.entry_of(id).and_then(Entry::release);
        if let Some(images) = listed.and_then(|release| release.images.as_ref()) {
            let all = images.all().filter(|(slot, _)| *slot != Slot::Icon);
            return all
                .filter_map(|(_, image)| Some((market.picture(image)?, image.alt.clone())))
                .collect();
        }
        let found = self.plugin_market.plugins.iter().find(|p| p.name == id);
        let Some(plugin) = found else {
            return Vec::new();
        };
        let directory = market.plugins().join(id);
        let cover = plugin
            .manifest
            .cover
            .iter()
            .map(|image| (Slot::Cover, image));
        let shots = plugin.manifest.screenshots.iter();
        let shots = shots.take(crate::marketplace::images::SCREENSHOTS);
        cover
            .chain(shots.map(|image| (Slot::Screenshot, image)))
            // One that names a theme is shown only with it.
            .filter(|(_, image)| {
                image
                    .theme
                    .is_none_or(|theme| (theme == Mode::Dark) == dark)
            })
            .filter_map(|(slot, image)| {
                let said = image.caption.clone().unwrap_or_else(|| image.alt.clone());
                Some((of_package(&directory, image, slot)?, said))
            })
            .collect()
    }

    fn plugin_details(&self, id: &str, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let entry = self.entry_of(id);
        let installed = self.plugin_market.plugins.iter().find(|p| p.name == id);
        let said = entry.map(|entry| entry.description.clone());
        let said = said.or_else(|| installed.map(|p| p.manifest.description.clone()));
        let pictures = self.pictures_of(id, cx.theme().is_dark());
        let shown = pictures.into_iter().enumerate().map(|(at, (file, said))| {
            div()
                .debug_selector(move || format!("plugin-picture-{at}"))
                .flex()
                .flex_col()
                .gap_1()
                .child(img(file).w_full().h(px(270.)).flex_none().rounded_md())
                .child(div().text_xs().text_color(muted).child(said))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(said.map(|said| div().child(said)))
            .children(self.plugin_market.kept.get(id).and_then(|candidate| {
                let version = &candidate.version;
                (!version.is_empty()).then(|| {
                    div()
                        .text_color(muted)
                        .child(trf("Previous: {}", &[version]))
                })
            }))
            .child(
                div()
                    .id("plugin-pictures")
                    .flex()
                    .flex_col()
                    .gap_2()
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(shown),
            )
    }

    /// The name and the words of a plugin, which open what there is to see of it.
    fn plugin_name(
        id: &str,
        said: String,
        icon: Option<PathBuf>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let name = id.to_owned();
        let selector = format!("plugin-details-{id}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .children(icon.map(|icon| img(icon).size_8().flex_none().rounded_md()))
            .child(about(id.to_owned(), said, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_about_plugin(Asked::Details(name.clone()), window, cx);
            }))
    }

    fn set_auto_updates(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let policy = if on { "auto" } else { "manual" };
        self.write_setting("plugin_update_policy", Some(policy.into()), window, cx);
        self.plugin_market.auto = self.plugins_update_unasked();
    }

    fn auto_row(&self, cx: &Context<Self>) -> Stateful<Div> {
        let on = self.plugin_market.auto;
        row("plugin-auto")
            .debug_selector(|| "plugin-auto".to_owned())
            .cursor_pointer()
            .child(about(
                tr("Update plugins automatically").to_owned(),
                tr("Asks again only for new access").to_owned(),
                cx,
            ))
            .child(super::settings::switch(on, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_auto_updates(!on, window, cx);
            }))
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
                let mut said = format!("{} · {}", plugin.manifest.description, tr(state));
                if !plugin.manifest.version.is_empty() {
                    said = format!("{said} · {}", plugin.manifest.version);
                }
                let held = self.plugin_market.held.iter().find(|held| held.id == name);
                if let Some(held) = held {
                    let why = match held.reason {
                        Reason::Access => "Asks for more access",
                        Reason::Repository => "Its repository moved",
                    };
                    said = format!("{said} · {} ({})", tr("Update needs review"), tr(why));
                }
                let icon = self.entry_of(&name).and_then(|entry| self.icon_of(entry));
                let remove = store.installed.contains_key(&name).then(|| {
                    let id = name.clone();
                    act(format!("plugin-remove-{name}"), "Remove", false, cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.ask_about_plugin(Asked::RemovePlugin(id.clone()), window, cx);
                        },
                    ))
                });
                let back = self.plugin_market.kept.get(&name).map(|candidate| {
                    let label = if candidate.version.is_empty() {
                        tr("Roll back…").to_owned()
                    } else {
                        trf("Roll back to {}…", &[&candidate.version])
                    };
                    let selector = format!("plugin-rollback-{name}");
                    let candidate = candidate.clone();
                    button(SharedString::from(selector.clone()), label, false, cx)
                        .debug_selector(move || selector)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let asked = Asked::Rollback(Box::new(candidate.clone()));
                            this.ask_about_plugin(asked, window, cx);
                        }))
                });
                row(SharedString::from(format!("plugin-{name}")))
                    .child(Self::plugin_name(&name, said, icon, cx))
                    .children(back)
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
        let release = entry.release();
        if let Some(release) = release {
            said = format!("{said} · {}", release.version);
        }
        // A release for a newer orcxide is listed, and cannot be installed.
        let newer = release.filter(|release| !release.fits(HOST));
        let needs = newer.and_then(|release| release.minimum.clone());
        let label = label.filter(|_| needs.is_none());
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
                .child(needs.map_or_else(
                    || tr("Installed").to_owned(),
                    |minimum| trf("Needs orcxide {}", &[&minimum]),
                ))
                .into_any_element(),
        };
        let icon = self.icon_of(entry);
        row(SharedString::from(format!("entry-{id}")))
            .child(Self::plugin_name(&id, said, icon, cx))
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
                .child(card(vec![self.auto_row(cx).into_any_element()], cx))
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
