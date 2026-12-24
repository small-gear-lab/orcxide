// The environment variables of a project follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/repository/project/ProjectEnvVarsSection.tsx
//   src/renderer/src/components/settings/repository/project/ProjectEnvVarRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows of the environment variables in the settings of a project.

use std::collections::BTreeMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;
use orcxide_core::{env_name_is_valid, parse_dotenv};

use super::Workbench;
use super::dialog::button;
use crate::i18n::{tr, trf};

struct Row {
    name: Entity<InputState>,
    value: Entity<InputState>,
}

/// The variables as they are edited. They are saved with the rest of the project.
pub(super) struct EnvRows {
    rows: Vec<Row>,
    /// Why they cannot be saved, or what came of an import.
    pub(super) problem: Option<SharedString>,
}

fn row(name: &str, value: &str, window: &mut Window, cx: &mut App) -> Row {
    let mut line = |text: &str, placeholder: &'static str| {
        cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(text.to_owned())
        })
    };
    Row {
        name: line(name, "KEY"),
        value: line(value, "value"),
    }
}

/// The variables of names and values that were typed, or what is wrong with them. A row without both is nothing.
fn variables(typed: &[(String, String)]) -> Result<BTreeMap<String, String>, String> {
    let mut variables = BTreeMap::new();
    for (name, value) in typed {
        let name = name.trim();
        if name.is_empty() && value.is_empty() {
            continue;
        }
        if !env_name_is_valid(name) {
            return Err(tr("Use A–Z, 0–9, and _").to_owned());
        }
        if variables.insert(name.to_owned(), value.clone()).is_some() {
            return Err(trf("{} already exists", &[name]));
        }
    }
    Ok(variables)
}

impl EnvRows {
    pub(super) fn new(env: &BTreeMap<String, String>, window: &mut Window, cx: &mut App) -> Self {
        let rows = env.iter().map(|(n, v)| row(n, v, window, cx)).collect();
        Self {
            rows,
            problem: None,
        }
    }

    fn typed(&self, cx: &App) -> Vec<(String, String)> {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let rows = self.rows.iter();
        rows.map(|row| (text(&row.name), text(&row.value)))
            .collect()
    }

    pub(super) fn read(&self, cx: &App) -> Result<BTreeMap<String, String>, String> {
        variables(&self.typed(cx))
    }

    /// Put the variables of `.env` text in the rows, over those of the same name.
    fn import(&mut self, text: &str, window: &mut Window, cx: &mut App) {
        let read = parse_dotenv(text);
        if read.entries.is_empty() {
            self.problem = Some(tr("No valid KEY=VALUE pairs found in .env text.").into());
            return;
        }
        let count = read.entries.len().to_string();
        for (name, value) in read.entries {
            let typed = self.typed(cx);
            match typed.iter().position(|(n, _)| n.trim() == name) {
                Some(at) => self.rows[at] = row(&name, &value, window, cx),
                None => self.rows.push(row(&name, &value, window, cx)),
            }
        }
        self.problem = Some(trf("Added {} variables", &[&count]).into());
    }
}

impl Workbench {
    fn env_rows(&mut self) -> Option<&mut EnvRows> {
        self.project_form.as_mut().map(|form| &mut form.env)
    }

    fn import_dotenv(window: &Window, cx: &Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx.background_spawn(async move { std::fs::read_to_string(path) });
            let text = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(env) = this.env_rows() {
                    match text {
                        Ok(text) => env.import(&text, window, cx),
                        Err(error) => env.problem = Some(error.to_string().into()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn env_section(env: &EnvRows, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = env.rows.iter().enumerate().map(|(at, row)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w_1_3().child(Input::new(&row.name)))
                .child(div().flex_1().child(Input::new(&row.value)))
                .child(
                    div()
                        .id(("env-remove", at))
                        .debug_selector(move || format!("env-remove-{at}"))
                        .px_1()
                        .cursor_pointer()
                        .child(tr("Remove"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(env) = this.env_rows() {
                                env.rows.remove(at);
                                env.problem = None;
                                cx.notify();
                            }
                        })),
                )
        });
        let add = button("env-add", tr("Add variable"), false, cx)
            .debug_selector(|| "env-add".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(env) = this.env_rows() {
                    env.rows.push(row("", "", window, cx));
                    cx.notify();
                }
            }));
        let import = button("env-import", tr("Import .env"), false, cx)
            .on_click(cx.listener(|_, _, window, cx| Self::import_dotenv(window, cx)));
        let none = env.rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Environment variables")),
                    )
                    .child(
                        div()
                            .text_color(muted)
                            .child(tr("Non-secret values for terminals, agents, and hooks.")),
                    ),
            )
            .children(none.then(|| div().text_color(muted).child(tr("No variables yet"))))
            .children(rows)
            .child(div().flex().gap_2().child(import).child(add))
            .children(
                env.problem
                    .clone()
                    .map(|said| div().text_color(muted).child(said)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::variables;

    #[test]
    fn a_bad_or_repeated_name_is_not_saved() {
        let typed = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect();
            variables(&pairs)
        };
        let kept = typed(&[("A", "1"), ("", "")]).expect("variables");
        assert_eq!(kept.len(), 1);
        assert!(typed(&[("a b", "1")]).is_err());
        assert!(typed(&[("A", "1"), ("A", "2")]).is_err());
    }
}
