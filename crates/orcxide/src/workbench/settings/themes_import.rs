// The panel that imports themes, and its wording, follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/settings/terminal/themes/WarpThemeImportModal.tsx
//   src/renderer/src/components/settings/terminal/themes/useWarpThemeImport.ts
//   src/shared/terminal-themes/terminal-theme-selection.ts (what deleting a theme changes)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Importing themes of the terminal from YAML files: what was found, with its colors, to be chosen from. And the
//! deletion of one that was imported.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::Rgb;

use super::Workbench;
use crate::config::{Config, CustomTheme, TerminalConfig, ThemeMode};
use crate::i18n::{tr, trf};
use crate::terminal_import::Places;
use crate::terminal_themes::{MOST_KEPT, Preview, chosen, discovered};
use crate::workbench::confirm::{Choice, Confirmation, Line};

/// How many of the files that were passed over are named.
const SKIPPED_SHOWN: usize = 8;

/// What is open under the row of the import.
pub(super) struct Importing {
    /// Files of YAML were asked for, not the themes of Warp.
    yaml: bool,
    /// Absent while it is read.
    found: Option<Preview>,
    selected: HashSet<String>,
    error: Option<SharedString>,
}

/// The themes that are kept, as a value of the settings file.
fn written(themes: &[CustomTheme]) -> toml_edit::Value {
    let tables = themes.iter().map(|theme| {
        let mut table = toml_edit::InlineTable::new();
        table.insert("id", theme.id.as_str().into());
        table.insert("name", theme.name.as_str().into());
        let mode = match theme.mode {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        };
        table.insert("mode", mode.into());
        let colors: toml_edit::InlineTable = theme
            .colors
            .iter()
            .map(|(name, color)| (name.as_str(), color.as_str()))
            .collect();
        table.insert("colors", colors.into());
        if !theme.unsupported.is_empty() {
            let unsupported: toml_edit::Array =
                theme.unsupported.iter().map(String::as_str).collect();
            table.insert("unsupported", unsupported.into());
        }
        toml_edit::Value::InlineTable(table)
    });
    toml_edit::Value::Array(tables.collect())
}

/// `kept` with `taken` in it: one of the same id is replaced in place.
fn merged(kept: &[CustomTheme], taken: &[CustomTheme]) -> Vec<CustomTheme> {
    let mut all = kept.to_vec();
    for theme in taken {
        match all.iter_mut().find(|one| one.id == theme.id) {
            Some(one) => *one = theme.clone(),
            None => all.push(theme.clone()),
        }
    }
    all
}

fn swatches(theme: &CustomTheme, cx: &App) -> Div {
    let colors = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    div()
        .flex()
        .flex_none()
        .overflow_hidden()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .children(colors.map(|name| {
            let color = theme.colors.get(name).and_then(|c| Rgb::parse(c));
            div()
                .h_3()
                .w(px(10.0))
                .when_some(color, |cell, color| cell.bg(rgb(color.to_u32())))
        }))
}

impl Workbench {
    fn terminal_of_files(&self) -> TerminalConfig {
        self.settings
            .files
            .as_ref()
            .and_then(|files| Config::load_from(Some(&files.user), &files.managed).ok())
            .unwrap_or_default()
            .terminal
    }

    /// Open the panel, and look for the themes of Warp or ask for a file of YAML.
    fn open_theme_import(&mut self, yaml: bool, window: &Window, cx: &mut Context<Self>) {
        self.settings.importing = Some(Importing {
            yaml,
            found: None,
            selected: HashSet::new(),
            error: None,
        });
        if yaml {
            Self::pick_themes(false, window, cx);
        } else {
            let data = Places::of_user().data_home;
            let read = cx.background_spawn(async move {
                data.map_or_else(Preview::default, |data| discovered(&data))
            });
            cx.spawn_in(window, async move |this, cx| {
                let found = read.await;
                let _ = this.update(cx, |this, cx| this.show_themes(found, cx));
            })
            .detach();
        }
        cx.notify();
    }

    fn show_themes(&mut self, found: Preview, cx: &mut Context<Self>) {
        if let Some(importing) = &mut self.settings.importing {
            importing.selected = found.themes.iter().map(|t| t.id.clone()).collect();
            importing.error = None;
            importing.found = Some(found);
            cx.notify();
        }
    }

    /// Ask for theme files, or for a folder of them.
    fn pick_themes(folder: bool, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: !folder,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            // What was shown stays when nothing is chosen.
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update_in(cx, |_, _, cx| Self::read_themes(paths, cx));
        })
        .detach();
    }

    /// Read the themes of `paths` and show them.
    pub(in crate::workbench) fn read_themes(paths: Vec<PathBuf>, cx: &Context<Self>) {
        let read = cx.background_spawn(async move { chosen(&paths) });
        cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |this, cx| this.show_themes(found, cx));
        })
        .detach();
    }

    /// Keep the themes that are selected, after asking where one that differs would be replaced.
    fn take_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self.terminal_of_files().custom_themes;
        let Some(importing) = &mut self.settings.importing else {
            return;
        };
        let Some(found) = &importing.found else {
            return;
        };
        let taken: Vec<CustomTheme> = found
            .themes
            .iter()
            .filter(|theme| importing.selected.contains(&theme.id))
            .cloned()
            .collect();
        let all = merged(&kept, &taken);
        if all.len() > MOST_KEPT {
            importing.error = Some(
                trf(
                    "Importing these themes would exceed the {} custom terminal theme limit. Deselect {} new themes and try again.",
                    &[&MOST_KEPT.to_string(), &(all.len() - MOST_KEPT).to_string()],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let replaced: Vec<Line> = taken
            .iter()
            .filter(|theme| kept.iter().any(|one| one.id == theme.id && one != *theme))
            .map(|theme| Line::Item(theme.name.clone()))
            .collect();
        let count = taken.len();
        if replaced.is_empty() {
            self.keep_themes(&all, count, window, cx);
            return;
        }
        let mut lines = vec![Line::Warning(
            tr("The colors of these imported themes are replaced:").to_owned(),
        )];
        lines.extend(replaced);
        let apply = Choice::new(
            "replace-themes",
            "Replace",
            true,
            move |this, window, cx| {
                this.keep_themes(&all, count, window, cx);
            },
        );
        let title = tr("Replace imported themes?").to_owned();
        let asked = Confirmation::new(title, lines, vec![apply], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn keep_themes(
        &mut self,
        themes: &[CustomTheme],
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.importing = None;
        self.settings.said = Some(trf("Imported {} themes", &[&count.to_string()]).into());
        self.put_setting("terminal.custom_themes", Some(written(themes)), window, cx);
    }

    /// Ask before an imported theme is deleted; the modes that showed it go back to their usual theme.
    pub(in crate::workbench) fn delete_theme(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let terminal = self.terminal_of_files();
        let Some(theme) = terminal.custom_themes.iter().find(|t| t.id == id) else {
            return;
        };
        let title = trf("Delete {}", &[&theme.name]);
        let selection = theme.selection();
        let mut lines = vec![Line::Warning(
            tr("The imported theme and its colors are lost.").to_owned(),
        )];
        let showing = [
            (&terminal.theme_dark, &terminal.colors, "Dark theme"),
            (&terminal.theme_light, &terminal.colors_light, "Light theme"),
        ];
        for (chosen, changed, slot) in showing {
            if *chosen != selection {
                continue;
            }
            lines.push(Line::Text(trf(
                "{} goes back to its default, and {} changed colors are dropped.",
                &[tr(slot), &changed.len().to_string()],
            )));
        }
        let id = id.to_owned();
        let delete = Choice::new("delete-theme", "Delete", true, move |this, window, cx| {
            this.forget_theme(&id, window, cx);
        });
        let asked = Confirmation::new(title, lines, vec![delete], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn forget_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let terminal = self.terminal_of_files();
        let selection = CustomTheme::selection_of(id);
        let mut rest = terminal.custom_themes.clone();
        rest.retain(|theme| theme.id != id);
        for (chosen, theme, colors) in [
            (
                &terminal.theme_dark,
                "terminal.theme_dark",
                "terminal.colors",
            ),
            (
                &terminal.theme_light,
                "terminal.theme_light",
                "terminal.colors_light",
            ),
        ] {
            if *chosen == selection {
                self.put_setting(theme, None, window, cx);
                self.put_setting(colors, None, window, cx);
            }
        }
        self.put_setting("terminal.custom_themes", Some(written(&rest)), window, cx);
    }

    /// The row of the import of themes of Warp, and the panel under it.
    pub(super) fn theme_import_row(&self, cx: &Context<Self>) -> AnyElement {
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .label(tr(label))
        };
        let row = div()
            .debug_selector(|| "setting-import-warp".to_owned())
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Import from Warp")),
            )
            .child(
                button("import-warp", "Import").on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_theme_import(false, window, cx);
                })),
            )
            .child(
                button("import-yaml", "Import from YAML").on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_theme_import(true, window, cx);
                    },
                )),
            );
        let panel = self
            .settings
            .importing
            .as_ref()
            .map(|importing| Self::theme_import_panel(importing, cx));
        div().child(row).children(panel).into_any_element()
    }

    /// The buttons that ask for theme files or a folder of them.
    fn theme_sources(cx: &Context<Self>) -> Div {
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .label(tr(label))
        };
        div()
            .flex()
            .gap_2()
            .child(button("themes-file", "Choose file").on_click(cx.listener(
                |_, _, window, cx| {
                    cx.stop_propagation();
                    Self::pick_themes(false, window, cx);
                },
            )))
            .child(
                button("themes-folder", "Choose folder").on_click(cx.listener(
                    |_, _, window, cx| {
                        cx.stop_propagation();
                        Self::pick_themes(true, window, cx);
                    },
                )),
            )
    }

    /// What was passed over, and why.
    fn skipped_files(found: &Preview, cx: &App) -> Option<Div> {
        if found.skipped.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let more = found.skipped.len().saturating_sub(SKIPPED_SHOWN);
        let files = found.skipped.iter().take(SKIPPED_SHOWN).map(|(file, why)| {
            div()
                .flex()
                .gap_2()
                .child(file.clone())
                .child(div().text_color(muted).child(why.clone()))
        });
        Some(
            div()
                .debug_selector(|| "themes-skipped".to_owned())
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Skipped files")),
                )
                .children(files)
                .children((more > 0).then(|| trf("{} more skipped files.", &[&more.to_string()]))),
        )
    }

    /// "Cancel" and the import of what is selected.
    fn theme_footer(importing: &Importing, cx: &Context<Self>) -> Div {
        let button = |id: &'static str, label: SharedString| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .label(label)
        };
        let count = importing.selected.len();
        let none = importing
            .found
            .as_ref()
            .is_none_or(|found| found.themes.is_empty());
        let take = if count > 0 {
            trf("Import {} Themes", &[&count.to_string()])
        } else {
            tr("Import themes").to_owned()
        };
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("themes-cancel", tr("Cancel").into()).on_click(cx.listener(
                    |this, _, _, cx| {
                        cx.stop_propagation();
                        this.settings.importing = None;
                        cx.notify();
                    },
                )),
            )
            .child(
                button("themes-import", take.into())
                    .primary()
                    .disabled(none || count == 0)
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.take_themes(window, cx);
                    })),
            )
    }

    fn theme_import_panel(importing: &Importing, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let yaml = importing.yaml;
        let (title, said) = if yaml {
            (
                "Import theme YAML",
                "Import theme YAML files (Warp format) as Orcxide terminal themes.",
            )
        } else {
            (
                "Import from Warp",
                "Import Warp themes as Orcxide terminal themes.",
            )
        };
        let sources = Self::theme_sources(cx);
        let body = match &importing.found {
            // A file of YAML is waited for without a word.
            None => div().children((!yaml).then(|| tr("Loading Warp themes..."))),
            Some(found) if found.themes.is_empty() => {
                let hints: &[&'static str] = if yaml {
                    &[
                        "No themes found in the selected files.",
                        "Choose a theme YAML file or folder to import manually.",
                    ]
                } else {
                    &[
                        "No custom Warp themes found.",
                        "Warp's preloaded themes are part of the Warp app and can't be read from disk. Orcxide already includes most of them, like Dracula, Gruvbox, Solarized, and Tokyo Night.",
                        "Custom and community themes need to exist as YAML files in a Warp themes folder before auto-import can find them. If you cloned Warp's public themes repo, use Choose Folder to import that checkout.",
                        "Choose a theme YAML file or folder to import manually.",
                    ]
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_color(muted)
                    .children(hints.iter().map(|hint| tr(hint)))
            }
            Some(found) => Self::found_themes(found, &importing.selected, cx),
        };
        let skipped = importing
            .found
            .as_ref()
            .and_then(|found| Self::skipped_files(found, cx));
        let footer = Self::theme_footer(importing, cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .px_4()
            .pb_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
            .child(div().text_xs().text_color(muted).child(tr(said)))
            .child(sources)
            .child(body)
            .children(skipped)
            .children(
                importing
                    .error
                    .clone()
                    .map(|error| div().text_color(cx.theme().danger).child(error)),
            )
            .child(footer)
    }

    /// One of the themes that were found; a press selects it, or no longer.
    fn found_theme(
        at: usize,
        theme: &CustomTheme,
        taken: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let id = theme.id.clone();
        let mode = match theme.mode {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        };
        let features = if theme.unsupported.is_empty() {
            tr("Colors only").to_owned()
        } else {
            theme.unsupported.join(", ")
        };
        div()
            .id(("found-theme", at))
            .debug_selector(move || format!("found-theme-{at}"))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .when(taken, |row| row.bg(cx.theme().secondary))
            .hover(|row| row.bg(cx.theme().secondary))
            .child(
                div()
                    .size_4()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(taken.then(|| Icon::new(IconName::Check).size_3())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().truncate().child(theme.name.clone()))
                            .child(div().text_xs().text_color(muted).child(mode)),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(features)),
            )
            .child(swatches(theme, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(importing) = &mut this.settings.importing {
                    if !importing.selected.remove(&id) {
                        importing.selected.insert(id.clone());
                    }
                    cx.notify();
                }
            }))
    }

    /// The themes that were found, each with its colors, to be chosen.
    fn found_themes(found: &Preview, selected: &HashSet<String>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let all = found.themes.iter().all(|t| selected.contains(&t.id));
        let mut said = trf("Found {} themes", &[&found.themes.len().to_string()]);
        if !found.label.is_empty() {
            said.push_str(&trf(" in {}", &[&found.label]));
        }
        let toggle = Button::new("themes-all")
            .debug_selector(|| "themes-all".to_owned())
            .ghost()
            .xsmall()
            .label(tr(if all { "Clear all" } else { "Select all" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(importing) = &mut this.settings.importing {
                    let themes = importing.found.iter().flat_map(|f| &f.themes);
                    importing.selected = if all {
                        HashSet::new()
                    } else {
                        themes.map(|t| t.id.clone()).collect()
                    };
                    cx.notify();
                }
            }));
        let rows = found
            .themes
            .iter()
            .enumerate()
            .map(|(at, theme)| Self::found_theme(at, theme, selected.contains(&theme.id), cx));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .text_xs()
                    .text_color(muted)
                    .child(said)
                    .child(toggle),
            )
            .child(
                div()
                    .id("found-themes")
                    .max_h_72()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}
