// What is said of updates, in the settings and in the card that comes by itself, follows Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/updater/lifecycle/updater-scheduling.ts
//   src/renderer/src/components/settings/updates/UpdateStatusRow.tsx
//   src/renderer/src/components/settings/updates/automatic-updates-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Saying that a newer version is published: the row of the settings, and a card that says it once.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::settings::Section;
use crate::cli::app::Places;
use crate::config::UpdatesConfig;
use crate::i18n::{tr, trf};
use crate::updates::{self, Answer, Release};

#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    /// Nothing was asked yet.
    #[default]
    Idle,
    Checking,
    Answered(Answer),
    Failed(String),
}

/// Where a newer version is put, for a program that `orcxide app install` installed.
struct Installer {
    places: Places,
    /// Where it is downloaded to.
    folder: PathBuf,
    curl: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
enum Install {
    #[default]
    No,
    Downloading,
    /// It is in place; it runs after a restart.
    Ready,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Updates {
    installer: Option<Installer>,
    install: Install,
    /// The same of the command line tools of the agents.
    pub(super) agents: super::agent_updates::AgentUpdates,
    /// "Report a crash", of the same menu.
    pub(super) crashes: super::crash::Crashes,
    /// The star beside the row of the updates.
    pub(super) star: super::star::Star,
    state: State,
    /// The newest release that was heard of.
    newer: Option<Release>,
    /// The version whose card was closed, and the file that keeps it.
    closed: String,
    kept: Option<PathBuf>,
    /// The checks that are not asked for, while they are wanted.
    automatic: Option<Task<()>>,
    /// Where a test asks instead.
    feed: Option<String>,
}

impl Updates {
    fn feed(&self) -> String {
        self.feed.clone().unwrap_or_else(updates::feed)
    }

    fn take(&mut self, answer: Answer) {
        self.newer = match &answer {
            Answer::Newer(release) => Some(release.clone()),
            Answer::UpToDate | Answer::NoRelease => None,
        };
        self.state = State::Answered(answer);
    }

    fn said(&self) -> Option<String> {
        Some(match &self.state {
            State::Idle => return None,
            State::Checking => tr("Checking…").to_owned(),
            State::Answered(Answer::UpToDate) => tr("Up to date").to_owned(),
            State::Answered(Answer::NoRelease) => tr("No release is published yet").to_owned(),
            State::Answered(Answer::Newer(release)) => {
                trf("Version {} is available.", &[&release.version])
            }
            State::Failed(why) => trf("Check failed: {}", &[why]),
        })
    }
}

impl Workbench {
    /// Look for newer versions by itself, or stop doing so.
    pub fn set_updates(&mut self, config: UpdatesConfig, cx: &Context<Self>) {
        if !config.check_automatically {
            self.updates.automatic = None;
            return;
        }
        if self.updates.automatic.is_some() {
            return;
        }
        let feed = self.updates.feed();
        self.updates.automatic = Some(cx.spawn(async move |this, cx| {
            loop {
                let feed = feed.clone();
                let answer = cx
                    .background_spawn(
                        async move { updates::check("curl", &feed, updates::CURRENT) },
                    )
                    .await;
                let wait = if answer.is_ok() {
                    updates::INTERVAL
                } else {
                    updates::RETRY
                };
                // A check that nobody asked for says nothing of its failure.
                let taken = this.update(cx, |this, cx| {
                    if let Ok(answer) = answer {
                        this.updates.take(answer);
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    /// Let a newer version be installed from the window, where `running` is the program that was installed at
    /// `places`.
    pub fn set_update_installer(&mut self, places: Places, running: &Path, folder: PathBuf) {
        self.updates.installer = places.holds(running).then(|| Installer {
            places,
            folder,
            curl: "curl".to_owned(),
        });
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let package = self.updates.newer.as_ref().and_then(|r| r.package.clone());
        let (Some(installer), Some(package)) = (&self.updates.installer, package) else {
            return;
        };
        if self.updates.install == Install::Downloading {
            return;
        }
        let (places, folder) = (installer.places.clone(), installer.folder.clone());
        let curl = installer.curl.clone();
        self.updates.install = Install::Downloading;
        cx.notify();
        let installing = cx.background_spawn(async move {
            let program = updates::fetch(&curl, &package, &folder)?;
            crate::cli::app::install(&program, &places)?;
            // Without the removal the next download only replaces it.
            let _ = fs::remove_dir_all(&folder);
            Ok::<_, String>(())
        });
        cx.spawn(async move |this, cx| {
            let done = installing.await;
            // Fails only when the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.updates.install = match done {
                    Ok(()) => Install::Ready,
                    Err(why) => Install::Failed(why),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Start the version that was installed.
    fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        if let Some(installer) = &self.updates.installer {
            // The running program was renamed over, so its own path no longer says which to start.
            cx.set_restart_path(installer.places.program().to_owned());
        }
        self.restart(cx);
    }

    /// "Update", and what comes of it; nothing where the release or this installation cannot be installed over.
    fn install_actions(&self, id: &'static str, cx: &Context<Self>) -> Option<Div> {
        let release = self.updates.newer.as_ref()?;
        release.package.as_ref()?;
        self.updates.installer.as_ref()?;
        let action = |suffix: &str, label: &'static str| {
            let id = format!("{id}-{suffix}");
            let selector = id.clone();
            Button::new(SharedString::from(id))
                .debug_selector(move || selector)
                .small()
                .label(tr(label))
        };
        let install = cx.listener(|this, _, _, cx| this.install_update(cx));
        let muted = cx.theme().muted_foreground;
        let said = |text: String| div().text_color(muted).child(text);
        Some(match &self.updates.install {
            Install::No => div()
                .flex()
                .child(action("install", "Update").on_click(install)),
            Install::Downloading => said(tr("Downloading Update").to_owned()),
            Install::Ready => div().flex().child(
                action("restart", "Restart to Update")
                    .on_click(cx.listener(|this, _, _, cx| this.restart_to_update(cx))),
            ),
            Install::Failed(why) => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(said(trf("Update Error: {}", &[why])))
                .child(
                    div()
                        .flex()
                        .child(action("retry", "Retry Download").on_click(install)),
                ),
        })
    }

    /// The file that keeps which version's card was closed.
    pub fn set_update_file(&mut self, file: PathBuf) {
        let closed = fs::read_to_string(&file).unwrap_or_default();
        closed.trim().clone_into(&mut self.updates.closed);
        self.updates.kept = Some(file);
    }

    /// Check as the button of the settings does, and show the row that says what came of it.
    pub(super) fn check_for_updates_in_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_at(Section::General, window, cx);
        self.check_for_updates(cx);
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.updates.state == State::Checking {
            return;
        }
        self.updates.state = State::Checking;
        let feed = self.updates.feed();
        let asking =
            cx.background_spawn(async move { updates::check("curl", &feed, updates::CURRENT) });
        cx.spawn(async move |this, cx| {
            let answer = asking.await;
            // Fails only when the window is gone.
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(answer) => this.updates.take(answer),
                    Err(why) => this.updates.state = State::Failed(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_update_card(&mut self, cx: &mut Context<Self>) {
        let Some(release) = &self.updates.newer else {
            return;
        };
        self.updates.closed.clone_from(&release.version);
        if let Some(file) = &self.updates.kept {
            // Without the mark the card only comes once more.
            let _ = file
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(file, &release.version));
        }
        cx.notify();
    }

    fn release_notes(page: String) -> Button {
        Button::new("release-notes")
            .ghost()
            .small()
            .label(tr("Release notes"))
            .on_click(move |_, _, cx| cx.open_url(&page))
    }

    /// The row of the settings: the version that runs, and what was heard of newer ones.
    pub(super) fn update_row(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let page = self
            .updates
            .newer
            .as_ref()
            .map(|release| release.page.clone());
        div()
            .debug_selector(|| "setting-updates".to_owned())
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr("Updates")))
                    .child(
                        div()
                            .text_color(muted)
                            .child(format!("orcxide {}", updates::CURRENT)),
                    )
                    .children(self.updates.said().map(|said| {
                        div()
                            .debug_selector(|| "update-status".to_owned())
                            .text_color(muted)
                            .child(said)
                    }))
                    // Under the words, where it does not squeeze them.
                    .children(self.install_actions("settings-update", cx)),
            )
            .children(self.star_action(cx))
            .children(page.map(Self::release_notes))
            .child(
                div()
                    .debug_selector(|| "check-for-updates".to_owned())
                    .child(
                        Button::new("check-for-updates")
                            .outline()
                            .small()
                            .label(tr("Check for Updates"))
                            .disabled(self.updates.state == State::Checking)
                            .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx))),
                    ),
            )
            .into_any_element()
    }

    /// The card that says once that a newer version is there.
    pub(super) fn update_card(&self, cx: &Context<Self>) -> Option<Div> {
        let release = self.updates.newer.as_ref()?;
        if release.version == self.updates.closed {
            return None;
        }
        Some(
            div()
                .absolute()
                .right_4()
                .bottom_10()
                .w(px(320.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .text_sm()
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::BOLD)
                                .child(tr("Update available")),
                        )
                        .child(
                            div()
                                .debug_selector(|| "update-card-close".to_owned())
                                .child(
                                    Button::new("update-card-close")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::X)
                                        .tooltip(tr("Close"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_update_card(cx);
                                        })),
                                ),
                        ),
                )
                .child(trf("Version {} is available.", &[&release.version]))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Self::release_notes(release.page.clone()))
                        .children(self.install_actions("card-update", cx)),
                ),
        )
    }

    /// Download with `curl` instead of the real one.
    #[cfg(test)]
    pub(super) fn download_updates_with(&mut self, curl: String) {
        if let Some(installer) = &mut self.updates.installer {
            installer.curl = curl;
        }
    }

    /// Ask `feed` instead of the real one.
    #[cfg(test)]
    pub(super) fn ask_releases_of(&mut self, feed: String) {
        self.updates.feed = Some(feed);
    }
}
