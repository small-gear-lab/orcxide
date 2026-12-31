//! The exported files of the import dialog: passwords as CSV, cookies as JSON.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/renderer/src/components/browser-pane/import/BrowserDataImportFiles.tsx` and `BrowserDataImportReview.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Dialog, Passwords, Phase, Scope, Workbench};
use crate::browser::cookies::{self, Read};
use crate::browser::import::file::{self, Chosen, Kind, Refused};
use crate::browser::passwords::{Vaults, csv};
use crate::i18n::{tr, trf};

/// The files that were chosen, one of each kind.
#[derive(Debug, Clone, Default)]
pub(super) struct Files {
    pub(super) passwords: Option<Chosen>,
    pub(super) cookies: Option<Chosen>,
    /// Nothing is read of a browser: the files are the source.
    pub(super) alone: bool,
    /// Why the last one was not taken.
    problem: Option<String>,
}

impl Files {
    pub(super) const fn any(&self) -> bool {
        self.passwords.is_some() || self.cookies.is_some()
    }

    fn chosen(&self) -> impl Iterator<Item = &Chosen> {
        self.passwords.iter().chain(&self.cookies)
    }

    /// The names of the files.
    pub(super) fn names(&self) -> Option<String> {
        let names: Vec<&str> = self.chosen().map(|file| file.name.as_str()).collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

fn expired() -> String {
    tr("Choose the exported file again to continue.").to_owned()
}

/// The cookies of a file that was chosen.
pub(super) fn cookies(chosen: &Chosen) -> Result<Read, String> {
    let text = file::read(chosen).ok_or_else(expired)?;
    cookies::read_text(&text)
}

/// Save the logins of a file that was chosen in the vault of the profile `id`.
pub(super) fn passwords(chosen: &Chosen, vaults: &Vaults, id: &str) -> Result<Passwords, String> {
    let failed = || tr("Passwords couldn't be imported").to_owned();
    let text = file::read(chosen).ok_or_else(expired)?;
    let read = csv::parse(&text).map_err(|_| failed())?;
    let mut added = vaults.import(id, &read.rows).map_err(|_| failed())?;
    added.invalid += read.invalid;
    Ok(Passwords {
        added,
        undecryptable: 0,
    })
}

impl Workbench {
    fn pick_export(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.import_export(&path, cx));
        })
        .detach();
    }

    /// Take `path` into the dialog: beside the browser that is chosen for what that does not have, else as the source.
    pub(in crate::workbench) fn import_export(&mut self, path: &Path, cx: &mut Context<Self>) {
        let chosen = file::choose(path);
        self.change_import(
            |dialog| {
                let chosen = match chosen {
                    Ok(chosen) => chosen,
                    Err(refused) => {
                        dialog.files.problem = Some(match refused {
                            Refused::Invalid(name) => {
                                trf("No passwords or cookies in {}.", &[&name])
                            }
                            Refused::TooLarge => {
                                tr("This export is too large. Choose a smaller file.").to_owned()
                            }
                            Refused::Unreadable => {
                                tr("Couldn’t import this file. Check the format and try again.")
                                    .to_owned()
                            }
                        });
                        return;
                    }
                };
                dialog.files.problem = None;
                // A file of what the browser can be read for itself is a source of its own.
                let added = dialog.source().is_some()
                    && !dialog.files.alone
                    && !dialog.browser_has(chosen.kind);
                if !added && !dialog.files.alone {
                    dialog.files = Files {
                        alone: true,
                        ..Files::default()
                    };
                    dialog.scope = Scope::All;
                }
                match chosen.kind {
                    Kind::Passwords => {
                        dialog.wanted.passwords = true;
                        dialog.files.passwords = Some(chosen);
                    }
                    Kind::Cookies => {
                        dialog.wanted.cookies = true;
                        dialog.files.cookies = Some(chosen);
                    }
                }
                dialog.choosing = false;
                dialog.sites_open = false;
            },
            cx,
        );
    }

    /// "Exported file…" at the foot of the dialog.
    pub(super) fn exported_file_link(importing: bool, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("import-file")
            .debug_selector(|| "import-file".to_owned())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::FileUp).size_3p5())
            .child(tr("Exported file…"))
            .when(!importing, |link| {
                link.on_click(cx.listener(|_, _, window, cx| Self::pick_export(window, cx)))
            })
    }

    /// Where the source is chosen, while it is exported files.
    pub(super) fn file_source_row(dialog: &Dialog, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let back = dialog.browsers.as_ref().is_some_and(|b| !b.is_empty());
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(tr("From")),
            )
            .child(
                div()
                    .debug_selector(|| "import-from-file".to_owned())
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Exported file")),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .children(dialog.files.names()),
                    ),
            )
            .children(back.then(|| {
                div()
                    .id("import-from-browser")
                    .debug_selector(|| "import-from-browser".to_owned())
                    .cursor_pointer()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::X).size_3p5())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_import(|dialog| dialog.files = Files::default(), cx);
                    }))
            }))
    }

    /// What kept the last file from being taken.
    pub(super) fn export_problem(dialog: &Dialog, cx: &Context<Self>) -> Option<Div> {
        let problem = dialog.files.problem.clone()?;
        Some(
            div()
                .debug_selector(|| "import-file-problem".to_owned())
                .text_color(cx.theme().danger)
                .child(problem),
        )
    }

    /// What a browser lacks that a file can bring, and what to do with a file that was read.
    pub(super) fn export_notes(dialog: &Dialog, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let done = matches!(dialog.phase, Phase::Complete);
        let note = |selector: &'static str, icon: IconName, text: String| {
            div()
                .debug_selector(move || selector.to_owned())
                .flex()
                .items_start()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(Icon::new(icon).size_3p5())
                .child(div().flex_1().min_w_0().child(text))
        };
        let mut notes = Vec::new();
        notes.extend(Self::add_export(dialog, cx));
        for file in dialog.files.chosen() {
            let name = file.name.as_str();
            let template = match (file.kind, done) {
                (Kind::Passwords, false) => {
                    "Anyone who opens {} can read your passwords. Delete it after importing."
                }
                (Kind::Passwords, true) => {
                    "Delete {} now. Anyone who opens it can read your passwords."
                }
                (Kind::Cookies, false) => {
                    "Anyone who opens {} can read your sign-ins. Delete it after importing."
                }
                (Kind::Cookies, true) => {
                    "Delete {} now. Anyone who opens it can read your sign-ins."
                }
            };
            notes.push(note(
                "import-file-note",
                IconName::Lock,
                trf(template, &[name]),
            ));
        }
        notes
    }

    fn add_export(dialog: &Dialog, cx: &Context<Self>) -> Option<Div> {
        let (browser, _) = dialog.source()?;
        let passwords = !dialog.browser_has(Kind::Passwords) && dialog.files.passwords.is_none();
        let cookies = !dialog.browser_has(Kind::Cookies) && dialog.files.cookies.is_none();
        let complete = matches!(dialog.phase, Phase::Complete);
        if complete || dialog.files.alone || !(passwords || cookies) {
            return None;
        }
        let text = if browser.family == crate::browser::import::sources::FOLDER {
            tr("Passwords and cookies can’t be read from a folder.").to_owned()
        } else if passwords {
            trf("{} passwords need a CSV export.", &[browser.label])
        } else {
            trf("{} cookies need a JSON file.", &[browser.label])
        };
        Some(
            div()
                .debug_selector(|| "import-needs-export".to_owned())
                .flex()
                .flex_wrap()
                .gap_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::KeyRound).size_3p5())
                .child(text)
                .child(
                    div()
                        .id("import-add-export")
                        .debug_selector(|| "import-add-export".to_owned())
                        .cursor_pointer()
                        .underline()
                        .child(tr("Add an exported file"))
                        .on_click(cx.listener(|_, _, window, cx| Self::pick_export(window, cx))),
                ),
        )
    }
}

impl Dialog {
    /// Whether the browser that is chosen can be read for this kind itself.
    fn browser_has(&self, kind: Kind) -> bool {
        self.source().is_some_and(|(browser, _)| match kind {
            Kind::Passwords => super::has_passwords(browser.family),
            Kind::Cookies => browser.family != crate::browser::import::sources::FOLDER,
        })
    }
}
