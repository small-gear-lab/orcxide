// The rows that import the settings of another terminal, and their wording, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/terminal/ (the import of Ghostty and of Kitty, with its preview)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Taking over the settings of Ghostty or Kitty: a look at what would change, then the change.

use std::path::PathBuf;

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::{Workbench, write};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::terminal_import::{Imported, Places, Source, read};
use crate::workbench::confirm::{Choice, Confirmation, Line};

/// The title of the row and of the question, and what the row says.
const fn wording(source: Source) -> (&'static str, &'static str) {
    match source {
        Source::Ghostty => (
            "Import from Ghostty",
            "One-time import of supported Ghostty terminal settings.",
        ),
        Source::Kitty => (
            "Import from Kitty",
            "One-time import of supported settings from kitty.conf.",
        ),
        Source::Warp => (
            "Import from Warp",
            "Import a theme of Warp, or a YAML file in its format.",
        ),
    }
}

const fn id(source: Source) -> &'static str {
    match source {
        Source::Ghostty => "import-ghostty",
        Source::Kitty => "import-kitty",
        Source::Warp => "import-warp",
    }
}

impl Workbench {
    /// The row that starts the import of `source`.
    pub(super) fn import_row(&self, source: Source, cx: &Context<Self>) -> AnyElement {
        let (title, said) = wording(source);
        let themes = (source == Source::Warp && !self.settings.themes.is_empty())
            .then(|| self.found_themes(cx));
        let row = div()
            .debug_selector(move || format!("setting-{}", id(source)))
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr(said)),
                    ),
            )
            .child(
                Button::new(id(source))
                    .outline()
                    .small()
                    .label(tr("Import"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.find_import(source, window, cx);
                    })),
            );
        div().child(row).children(themes).into_any_element()
    }

    /// The theme files that were found, each to be looked at, and the way to another file.
    fn found_themes(&self, cx: &Context<Self>) -> Div {
        let found = self.settings.themes.iter().enumerate().map(|(at, file)| {
            let name = file.file_stem().unwrap_or_default().to_string_lossy();
            let file = file.clone();
            Button::new(("warp-theme", at))
                .debug_selector(move || format!("warp-theme-{at}"))
                .outline()
                .small()
                .label(name.into_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.offer_import(Source::Warp, std::slice::from_ref(&file), window, cx);
                }))
        });
        let other = Button::new("warp-file")
            .outline()
            .small()
            .label(tr("Choose a file…"))
            .on_click(cx.listener(|_, _, window, cx| {
                cx.stop_propagation();
                Self::pick_config(Source::Warp, window, cx);
            }));
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .px_4()
            .pb_3()
            .children(found)
            .child(other)
    }

    /// Read the config that is found; ask for its file when none is.
    fn find_import(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let places = Places::of_user();
        let files = places.found(source);
        // A config is made of all of its files; a theme is one of them.
        if source == Source::Warp && !files.is_empty() {
            self.settings.themes = files;
            cx.notify();
        } else if !files.is_empty() {
            self.offer_import(source, &files, window, cx);
        } else {
            Self::pick_config(source, window, cx);
        }
    }

    fn pick_config(source: Source, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose a config file").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = picked.await else {
                return;
            };
            // The window is gone only when there is nothing left to tell.
            let _ = this.update_in(cx, |this, window, cx| {
                this.offer_import(source, &picked, window, cx);
            });
        })
        .detach();
    }

    /// Show what the files would change, and change it when that is chosen.
    pub(in crate::workbench) fn offer_import(
        &mut self,
        source: Source,
        files: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let imported = match read(source, files, &Places::of_user()) {
            Ok(imported) if !imported.is_empty() => imported,
            read => {
                let nothing = || match source {
                    Source::Ghostty => tr("No Ghostty settings found to import").to_owned(),
                    Source::Kitty => tr("No Kitty settings found to import").to_owned(),
                    Source::Warp => {
                        tr("Not a theme of Warp: it needs a background, a foreground and a color")
                            .to_owned()
                    }
                };
                self.settings.said = Some(read.err().unwrap_or_else(nothing).into());
                cx.notify();
                return;
            }
        };
        let lines = preview(&imported);
        let apply = Choice::new("apply-import", "Import", false, move |this, window, cx| {
            this.take_import(&imported, window, cx);
            if source == Source::Ghostty {
                this.guide.looks.ghostty_imported = true;
            }
        });
        let title = tr(wording(source).0).to_owned();
        let asked = Confirmation::new(title, lines, vec![apply], 0, cx);
        self.ask_confirmation(asked, window, cx);
        cx.notify();
    }

    /// Write what was read, and use it.
    fn take_import(&mut self, imported: &Imported, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let colors = [
            ("terminal.colors", &imported.colors, &config.terminal.colors),
            (
                "terminal.colors_light",
                &imported.colors_light,
                &config.terminal.colors_light,
            ),
        ];
        // Those that were chosen before stay, unless the import names them.
        let colors = colors.into_iter().filter(|(_, new, _)| !new.is_empty());
        let mut changes: Vec<(&str, toml_edit::Value)> = colors
            .map(|(key, new, old)| {
                let mut all = old.clone();
                all.extend(new.iter().map(|(&k, v)| (k.to_owned(), v.clone())));
                let table: toml_edit::InlineTable = all.into_iter().collect();
                (key, table.into())
            })
            .collect();
        changes.extend(imported.set.iter().map(|(&key, v)| (key, v.clone())));
        let Some((last, rest)) = changes.split_last() else {
            return;
        };
        for (key, value) in rest {
            if !super::managed(&files.managed, key)
                && let Err(error) = write(&files.user, key, Some(value.clone()))
            {
                self.settings.said = Some(error.into());
                cx.notify();
                return;
            }
        }
        // The last one reads the file again and gives the window all of it.
        self.put_setting(last.0, Some(last.1.clone()), window, cx);
    }
}

/// What the question says before the import.
fn preview(imported: &Imported) -> Vec<Line> {
    let mut lines: Vec<Line> = imported
        .set
        .iter()
        .map(|(key, value)| Line::Item(format!("{key} = {}", value.to_string().trim())))
        .collect();
    let colors = imported.colors.len().max(imported.colors_light.len());
    if colors > 0 {
        lines.push(Line::Item(trf("{} colors", &[&colors.to_string()])));
    }
    if !imported.left.is_empty() {
        lines.push(Line::Text(trf(
            "Not imported: {}",
            &[&imported.left.join(", ")],
        )));
    }
    lines
}
