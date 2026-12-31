//! "Another browser" of the import dialog: a path that is typed or pasted, or the dialog of the desktop, and how much
//! each profile found there holds.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/renderer/src/components/browser-pane/import/BrowserDataImportFolder.tsx` and `use-browser-import-folder.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use super::super::dialog::button;
use super::{Dialog, Scope, Workbench, counted};
use crate::browser::import::folder::{self, Issue};
use crate::browser::import::sources::{self, Browser};
use crate::i18n::{tr, trf};

/// What is typed of the folder of a browser that is not listed, and what was found.
pub(super) struct Named {
    pub(super) open: bool,
    field: Entity<InputState>,
    /// What the field held before the last change, to tell a paste from typing.
    typed: String,
    issue: Option<Issue>,
    /// The pages of history of each profile, by its directory, once they are counted.
    pages: HashMap<String, Result<usize, &'static str>>,
    _typing: Subscription,
}

impl Named {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Paste its path")));
        let typing = cx.subscribe(&field, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.folder_typed(cx),
            InputEvent::PressEnter { .. } => this.use_folder_typed(cx),
            _ => {}
        });
        Self {
            open: false,
            field,
            typed: String::new(),
            issue: None,
            pages: HashMap::new(),
            _typing: typing,
        }
    }

    /// What there is to say of a profile of a folder.
    pub(super) fn said_of(&self, directory: &str) -> String {
        match self.pages.get(directory) {
            None => tr("Checking this profile…").to_owned(),
            Some(Ok(pages)) => counted(*pages, "{} recent page", "{} recent pages"),
            Some(Err(problem)) => tr(problem).to_owned(),
        }
    }
}

impl Workbench {
    fn folder_typed(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.browser.imports.dialog else {
            return;
        };
        let value = dialog.folder.field.read(cx).value().to_string();
        let before = std::mem::replace(&mut dialog.folder.typed, value.clone());
        if before == value {
            return;
        }
        dialog.folder.issue = None;
        cx.notify();
        // More than a letter at once is a paste, which is used at once.
        let pasted = value.chars().count() > before.chars().count() + 1;
        let path = value.trim_start_matches(['"', '\'']);
        if pasted && (path.starts_with('/') || path.starts_with("~/") || path.contains("://")) {
            self.use_folder_typed(cx);
        }
    }

    fn use_folder_typed(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.browser.imports.dialog else {
            return;
        };
        let value = dialog.folder.field.read(cx).value().to_string();
        let home = self.browser.imports.places.as_ref().map(|p| p.home.clone());
        match folder::pasted(&value, home.as_deref()) {
            Ok(path) => self.import_from_folder(&path, cx),
            Err(issue) => self.change_import(|dialog| dialog.folder.issue = Some(issue), cx),
        }
    }

    fn pick_import_folder(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.import_from_folder(&folder, cx));
        })
        .detach();
    }

    /// Offer the profiles of `folder` as the source, and take the first of them.
    pub(in crate::workbench) fn import_from_folder(
        &mut self,
        folder: &Path,
        cx: &mut Context<Self>,
    ) {
        let found = folder::discover(folder);
        let mut profiles_of = Vec::new();
        self.change_import(
            |dialog| {
                let profiles = match found {
                    Ok(profiles) => profiles,
                    Err(issue) => {
                        dialog.folder.issue = Some(issue);
                        dialog.folder.open = true;
                        return;
                    }
                };
                let Some(selected) = profiles.first().map(|p| p.directory.clone()) else {
                    return;
                };
                profiles_of = profiles.iter().map(|p| p.folder.clone()).collect();
                dialog.folder.issue = None;
                dialog.folder.pages.clear();
                let browsers = dialog.browsers.get_or_insert_default();
                browsers.retain(|browser| browser.family != sources::FOLDER);
                browsers.push(Browser {
                    family: sources::FOLDER,
                    label: tr("Profile folder"),
                    profiles,
                    selected: selected.clone(),
                });
                dialog.source = Some((sources::FOLDER, selected));
                dialog.choosing = false;
                dialog.listed = None;
                dialog.files = super::files::Files::default();
                dialog.scope = Scope::All;
            },
            cx,
        );
        self.count_folder_pages(profiles_of, cx);
        self.list_import_extensions(cx);
    }

    /// Count what each profile would bring, one at a time.
    fn count_folder_pages(&self, folders: Vec<PathBuf>, cx: &Context<Self>) {
        let Some(dialog) = &self.browser.imports.dialog else {
            return;
        };
        let (ticket, target) = (dialog.ticket, self.import_target(&dialog.profile.id));
        let Ok(target) = target else {
            return;
        };
        cx.spawn(async move |this, cx| {
            for folder in folders {
                let scratch = target.parent().unwrap_or(&target).to_owned();
                let of = folder.clone();
                let counted = cx
                    .background_spawn(async move { folder::pages(&of, &scratch) })
                    .await;
                let shown = this.update(cx, |this, cx| {
                    let dialog = this.browser.imports.dialog.as_mut();
                    let dialog = dialog.filter(|d| d.ticket == ticket)?;
                    dialog
                        .folder
                        .pages
                        .insert(folder.display().to_string(), counted);
                    cx.notify();
                    Some(())
                });
                // The dialog is gone: nothing more is read.
                if !matches!(shown, Ok(Some(()))) {
                    break;
                }
            }
        })
        .detach();
    }

    /// "Another browser", which opens where its folder is named.
    pub(super) fn another_browser_row(dialog: &Dialog, cx: &Context<Self>) -> Stateful<Div> {
        let open = dialog.folder.open;
        div()
            .id("import-another")
            .debug_selector(|| "import-another".to_owned())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::Folder).size_3p5())
            .child(tr("Another browser"))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size_3(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.change_import(|dialog| dialog.folder.open = !dialog.folder.open, cx);
            }))
    }

    pub(super) fn folder_panel(dialog: &Dialog, cx: &Context<Self>) -> Option<Div> {
        if !dialog.folder.open {
            return None;
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let field = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| "import-path".to_owned())
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&dialog.folder.field).small()),
            )
            .child(
                div()
                    .id("import-path-use")
                    .debug_selector(|| "import-path-use".to_owned())
                    .cursor_pointer()
                    .text_color(muted)
                    .child(Icon::new(IconName::ArrowRight).size_4())
                    .on_click(cx.listener(|this, _, _, cx| this.use_folder_typed(cx))),
            )
            .child(
                button("import-folder", tr("Browse…"), false, cx)
                    .debug_selector(|| "import-folder".to_owned())
                    .on_click(cx.listener(|_, _, window, cx| Self::pick_import_folder(window, cx))),
            );
        let (said, color, selector) = dialog.folder.issue.map_or_else(
            || {
                (
                    tr("A folder with several profiles works too."),
                    muted,
                    "import-path-hint",
                )
            },
            |issue| (tr(issue.said()), theme.danger, "import-path-problem"),
        );
        let help = div()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .child(div().text_color(muted).child(tr("Where to find it")))
            .child(address(
                cx,
                "import-address-chromium",
                "chrome://version",
                tr("Most browsers").to_owned(),
                trf("and copy {}", &[tr("Profile Path")]),
            ))
            .child(address(
                cx,
                "import-address-firefox",
                "about:support",
                tr("Firefox, Zen and LibreWolf").to_owned(),
                trf("and copy {}", &[tr("Profile Folder")]),
            ));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Profile folder")),
                )
                .child(field)
                .child(
                    div()
                        .debug_selector(move || selector.to_owned())
                        .text_xs()
                        .text_color(color)
                        .child(said),
                )
                .child(help),
        )
    }
}

/// Where a browser says the folder of its profile: the address of the page, which a click copies.
fn address(
    cx: &App,
    selector: &'static str,
    address: &'static str,
    of: String,
    copy: String,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(div().font_weight(FontWeight::MEDIUM).child(of))
        .child(div().text_color(muted).child(tr("Open")))
        .child(
            div()
                .id(selector)
                .debug_selector(move || selector.to_owned())
                .px_1()
                .rounded_md()
                .bg(theme.secondary)
                .cursor_pointer()
                .child(address)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(address.to_owned()));
                }),
        )
        .child(div().text_color(muted).child(copy))
}
