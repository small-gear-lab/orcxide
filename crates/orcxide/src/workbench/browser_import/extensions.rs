//! The extensions of the import dialog: which of the other browser's are brought, and the question of what they ask
//! for before they are added.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/import/browser-extensions-import.ts`, `browser-extensions-staged-install.ts` and
//! `src/renderer/src/components/browser-pane/import/BrowserDataImportReview.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use super::super::dialog::button;
use super::{Dialog, Outcome, Phase, Workbench, counted};
use crate::browser::extensions::store::{self, Staged};
use crate::browser::extensions::{self, permissions};
use crate::browser::import::extensions::Found;
use crate::i18n::{tr, trf};

/// What of the extensions is chosen, and waits to be added.
#[derive(Debug, Default)]
pub(in crate::workbench) struct Choosing {
    /// Those of the source, by its profile directory, once they are read.
    pub(super) found: Option<(String, Vec<Found>)>,
    pub(super) unticked: BTreeSet<String>,
    open: bool,
    /// Downloaded and not yet said yes to.
    pub(super) staged: Vec<Staged>,
}

/// What came of the extensions.
#[derive(Debug, Clone, Default)]
pub(in crate::workbench) struct Added {
    pub(super) new: usize,
    pub(super) already: usize,
    /// The name of each that was not added, and why.
    pub(super) skipped: Vec<(String, String)>,
    /// A download or an installation that failed, which "Try again" may mend.
    pub(super) failed: bool,
}

impl Choosing {
    /// Those that can be brought of the profile in `directory`.
    fn installable<'a>(&'a self, directory: &'a str) -> impl Iterator<Item = &'a Found> {
        self.found
            .iter()
            .filter(move |(of, _)| of == directory)
            .flat_map(|(_, found)| found)
            .filter(|found| found.skipped.is_none())
    }

    pub(super) fn any_of(&self, directory: &str) -> bool {
        self.installable(directory).next().is_some()
    }

    /// What is ticked.
    pub(in crate::workbench) fn ticked(&self, directory: &str) -> Vec<Found> {
        self.installable(directory)
            .filter(|found| !self.unticked.contains(&found.id))
            .cloned()
            .collect()
    }
}

/// Download each of `wanted` for the profile in `profile`. Those it has are turned on, not downloaded.
pub(super) fn download(
    curl: &[&str],
    profile: &Path,
    version: u32,
    wanted: &[Found],
) -> (Vec<Staged>, Added) {
    let held = extensions::list(profile);
    let mut added = Added::default();
    let mut staged = Vec::new();
    for found in wanted {
        match held.iter().find(|h| h.id == found.id) {
            Some(h) if h.enabled => added.already += 1,
            Some(h) => match extensions::turn(profile, &h.id, true) {
                Ok(()) => added.new += 1,
                Err(error) => {
                    added.failed = true;
                    added.skipped.push((found.name.clone(), error));
                }
            },
            None => match store::stage(curl, profile, &found.id, version) {
                Ok(one) => staged.push(one),
                Err(error) => {
                    added.failed = true;
                    added.skipped.push((found.name.clone(), error));
                }
            },
        }
    }
    (staged, added)
}

/// What a download left: what waits for a yes, and what is already settled.
pub(super) type Downloaded = Option<Result<(Vec<Staged>, Added), String>>;

pub(super) fn discard(staged: Vec<Staged>) {
    for one in staged {
        one.discard();
    }
}

/// The row of the extensions once they are dealt with.
pub(super) fn outcome(result: &Added) -> Outcome {
    let mut said = vec![counted(
        result.new,
        "{} extension added",
        "{} extensions added",
    )];
    if result.already > 0 {
        said.push(counted(
            result.already,
            "{} already installed",
            "{} already installed",
        ));
    }
    let skipped: Vec<String> = result
        .skipped
        .iter()
        .map(|(name, why)| format!("{name}: {why}"))
        .collect();
    let skipped = (!skipped.is_empty()).then(|| skipped.join("\n"));
    let failed = result.failed && result.new + result.already == 0;
    Outcome {
        summary: (!failed).then(|| said.join(" · ")),
        error: skipped.clone().filter(|_| failed),
        warning: skipped.filter(|_| !failed),
    }
}

impl Workbench {
    /// Read the extensions of the source, away from the window.
    pub(super) fn list_import_extensions(&self, cx: &Context<Self>) {
        let Some(dialog) = &self.browser.imports.dialog else {
            return;
        };
        let Some((browser, profile)) = dialog.source().filter(|_| !dialog.files.alone) else {
            return;
        };
        let family = browser.family;
        let chromium =
            super::has_passwords(family) || family == crate::browser::import::sources::FOLDER;
        let on = self
            .browser_config()
            .map_or(true, |config| config.extensions.unwrap_or(true));
        if !chromium || !on {
            return;
        }
        let (directory, folder) = (profile.directory.clone(), profile.folder.clone());
        let ticket = dialog.ticket;
        let found = cx
            .background_spawn(async move { crate::browser::import::extensions::discover(&folder) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                let dialog = this.browser.imports.dialog.as_mut();
                let Some(dialog) = dialog.filter(|d| d.ticket == ticket) else {
                    return;
                };
                dialog.extensions.found = Some((directory, found));
                cx.notify();
            });
        })
        .detach();
    }

    /// The ticks under "Extensions".
    pub(super) fn extension_choices(dialog: &Dialog, cx: &Context<Self>) -> Option<Div> {
        let directory = dialog.source().map(|(_, p)| p.directory.clone())?;
        if !dialog.extensions.open || !dialog.effective().extensions {
            return None;
        }
        let rows = dialog
            .extensions
            .installable(&directory)
            .enumerate()
            .map(|(at, found)| {
                let id = found.id.clone();
                div()
                    .debug_selector(move || format!("import-extension-{at}"))
                    .child(
                        Checkbox::new(("import-extension", at))
                            .label(found.name.clone())
                            .checked(!dialog.extensions.unticked.contains(&found.id))
                            .on_click(cx.listener(move |this, ticked: &bool, _, cx| {
                                let (id, ticked) = (id.clone(), *ticked);
                                this.change_import(
                                    |dialog| {
                                        if ticked {
                                            dialog.extensions.unticked.remove(&id);
                                        } else {
                                            dialog.extensions.unticked.insert(id);
                                        }
                                    },
                                    cx,
                                );
                            })),
                    )
            });
        Some(div().flex().flex_col().gap_1().px_3().pb_2().children(rows))
    }

    /// How many are ticked, which opens the ticks.
    pub(super) fn extensions_summary(dialog: &Dialog, cx: &Context<Self>) -> Stateful<Div> {
        let directory = dialog.source().map_or("", |(_, p)| p.directory.as_str());
        let count = dialog.extensions.ticked(directory).len();
        div()
            .id("import-extensions-count")
            .debug_selector(|| "import-extensions-count".to_owned())
            .flex()
            .items_center()
            .gap_0p5()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(counted(count, "{} extension", "{} extensions"))
            .child(
                Icon::new(if dialog.extensions.open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_3(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.change_import(
                    |dialog| dialog.extensions.open = !dialog.extensions.open,
                    cx,
                );
            }))
    }

    /// The question before the extensions that were downloaded are added.
    pub(super) fn extension_question(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let asked =
            dialog
                .extensions
                .staged
                .iter()
                .enumerate()
                .map(|(at, one)| {
                    let held = &one.extension;
                    let warnings = permissions::warnings(&held.permissions, &held.hosts);
                    div()
                        .debug_selector(move || format!("import-asked-{at}"))
                        .flex()
                        .flex_col()
                        .px_3()
                        .py_2()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(held.name.clone()),
                        )
                        .children(warnings.into_iter().map(|said| {
                            div().text_xs().text_color(muted).child(format!("• {said}"))
                        }))
                });
        let named: Vec<&str> = dialog
            .extensions
            .staged
            .iter()
            .map(|one| one.extension.name.as_str())
            .collect();
        div()
            .debug_selector(|| "import-approval".to_owned())
            .flex()
            .flex_col()
            .gap_3()
            .child(div().font_weight(FontWeight::MEDIUM).child(trf(
                "Add {} to the profile {}?",
                &[&named.join(", "), &dialog.profile.label],
            )))
            .child(
                div()
                    .id("import-approval-list")
                    .max_h_64()
                    .overflow_y_scroll()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .children(asked),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("import-decline", tr("Cancel"), false, cx)
                            .debug_selector(|| "import-decline".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.answer_extensions(false, cx);
                            })),
                    )
                    .child(
                        button("import-approve", tr("Add"), true, cx)
                            .debug_selector(|| "import-approve".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.answer_extensions(true, cx);
                            })),
                    ),
            )
    }

    /// Add what was asked about, or throw the downloads away.
    pub(super) fn answer_extensions(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Some(dialog) = &self.browser.imports.dialog else {
            return;
        };
        let target = self.import_target(&dialog.profile.id);
        let Some(dialog) = &mut self.browser.imports.dialog else {
            return;
        };
        let staged = std::mem::take(&mut dialog.extensions.staged);
        let Some(Ok(result)) = &mut dialog.results.extensions else {
            return;
        };
        for one in staged {
            let name = one.extension.name.clone();
            if !yes {
                one.discard();
                let why = tr("Installation was canceled").to_owned();
                result.skipped.push((name, why));
                continue;
            }
            match target.clone().and_then(|target| one.commit(&target)) {
                Ok(_) => result.new += 1,
                Err(error) => {
                    result.failed = true;
                    result.skipped.push((name, error));
                }
            }
        }
        dialog.phase = Phase::Complete;
        cx.notify();
    }
}
