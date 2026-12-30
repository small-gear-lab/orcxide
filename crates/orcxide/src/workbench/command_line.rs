// The row, its words and what the search of the settings finds it by follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/settings/cli/install/CliSection.tsx and CliRegistrationDialog.tsx
//   src/renderer/src/components/settings/general/general-search.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! General > the command line: orcxide in the other terminals of the user, and the skill for agents.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::uninstall::app_places;
use crate::cli::app;
use crate::i18n::{tr, trf};

const COMMAND: &str = "orcxide";

impl Workbench {
    /// Whether the search of the settings asks for the command line or its skill.
    pub(super) fn command_line_sought(sought: &str) -> bool {
        let found = |said: String| said.to_lowercase().contains(sought);
        found(trf("{} in other terminals", &[COMMAND]))
            || [
                "Register `orcxide` in ~/.local/bin.",
                "orcxide skill for agents",
                "Enables agents to use orcxide workspace, terminal, and progress commands.",
                "command line",
                "shell command",
                "agent skill",
            ]
            .iter()
            .any(|said| found(tr(said).to_owned()))
            || ["cli", "path"].iter().any(|word| found((*word).to_owned()))
    }

    /// Only where the window also changes the files of the home of the user.
    pub(super) fn command_line_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(places) = &self.hook_places else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        let installed = !app::installed(&app_places(places)).is_empty();
        let directory = places.home.join(".local/bin");
        let seen = places
            .variables
            .get("PATH")
            .is_none_or(|path| std::env::split_paths(path).any(|d| d == directory));
        let row = div()
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(trf("{} in other terminals", &[COMMAND])),
                    )
                    .child(
                        div()
                            .text_color(muted)
                            .child(tr("Register `orcxide` in ~/.local/bin.")),
                    )
                    .when(installed && !seen, |this| {
                        this.child(div().text_color(cx.theme().warning).child(format!(
                            "{} {}",
                            directory.display(),
                            tr("is not currently visible on PATH for this shell.")
                        )))
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "command-line-switch".to_owned())
                    .child(
                        Switch::new("command-line-switch")
                            .checked(installed)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_command_line(!installed, window, cx);
                            })),
                    ),
            );
        vec![
            row.into_any_element(),
            self.skill_panel(
                "cli-skill",
                "orcxide-cli",
                "orcxide skill for agents",
                "Enables agents to use orcxide workspace, terminal, and progress commands.",
                cx,
            )
            .into_any_element(),
        ]
    }

    fn ask_command_line(&mut self, install: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(places) = &self.hook_places else {
            return;
        };
        let target = places.home.join(".local/bin").join(COMMAND);
        let (title, said, label) = if install {
            (
                trf("Register `{}` in PATH?", &[COMMAND]),
                trf(
                    "orcxide will register {} so the command works from your terminal.",
                    &[&target.display().to_string()],
                ),
                "Register",
            )
        } else {
            (
                trf("Remove `{}` from PATH?", &[COMMAND]),
                tr("This removes the shell command. orcxide itself remains installed.").to_owned(),
                "Remove",
            )
        };
        let choice = Choice::new(
            "command-line-confirm",
            label,
            !install,
            move |this, _, cx| match std::env::current_exe() {
                Ok(from) => this.register_command_line(install.then_some(from), cx),
                Err(error) => this.say_in_settings(&error.to_string(), cx),
            },
        );
        let lines = vec![Line::Text(said)];
        let asked = Confirmation::new(title, lines, vec![choice], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Put the program of `from` where the user finds it, or take it away without one.
    pub(super) fn register_command_line(&self, from: Option<PathBuf>, cx: &Context<Self>) {
        let Some(places) = self.hook_places.clone() else {
            return;
        };
        let working = cx.background_spawn(async move {
            let places = app_places(&places);
            from.map_or_else(
                || app::uninstall(&places),
                |from| app::install(&from, &places),
            )
        });
        cx.spawn(async move |this, cx| {
            let done = working.await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(()) => cx.notify(),
                Err(error) => this.say_in_settings(&error, cx),
            });
        })
        .detach();
    }
}
