// The control and its questions follow Orca (https://github.com/stablyai/orca), commit 219953a35:
//   src/renderer/src/components/settings/cli/install/CliSection.tsx
//   src/renderer/src/components/settings/cli/install/CliRegistrationDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "orcxide in other terminals" in the settings.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line};
use crate::cli_register::{self, State};
use crate::i18n::{tr, trf};

impl Workbench {
    /// The place of the command and the program that it is to name.
    pub fn set_command_link(&mut self, link: std::path::PathBuf, program: std::path::PathBuf) {
        self.settings.command = Some((link, program));
    }

    pub(super) fn command_control(&self, cx: &Context<Self>) -> Div {
        let Some((link, program)) = &self.settings.command else {
            return div();
        };
        let state = cli_register::state(link, program);
        let shown = link.display().to_string();
        let outside = link.parent().is_some_and(|directory| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            !std::env::split_paths(&path).any(|d| d == directory)
        });
        let note = match &state {
            State::Installed if outside => {
                let directory = link.parent().map_or_default(|d| d.display().to_string());
                Some(trf(
                    "{} is not currently visible on PATH for this shell.",
                    &[&directory],
                ))
            }
            State::Stale(target) => {
                let target = target.display().to_string();
                Some(format!("{} {target}", tr("Existing launcher target:")))
            }
            State::Conflict => Some(format!("{} {shown}", tr("Command path:"))),
            _ => None,
        };
        let installed = matches!(state, State::Installed | State::Itself);
        let label = if installed { "Remove" } else { "Register" };
        let disabled = matches!(state, State::Itself | State::Conflict);
        let button = Button::new("command-link")
            .debug_selector(|| "command-link".to_owned())
            .outline()
            .small()
            .label(tr(label))
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_command_link(installed, window, cx);
            }));
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(button)
            .children(note.map(|note| div().text_xs().text_color(muted).child(note)))
    }

    fn ask_command_link(&mut self, installed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((link, program)) = self.settings.command.clone() else {
            return;
        };
        let shown = link.display().to_string();
        let (title, said, label) = if installed {
            (
                "Remove `orcxide` from PATH?",
                tr("This removes the shell command symlink. orcxide itself remains installed.")
                    .to_owned(),
                "Remove",
            )
        } else {
            (
                "Register `orcxide` in PATH?",
                trf(
                    "orcxide will register {} so the command works from your terminal.",
                    &[&shown],
                ),
                "Register",
            )
        };
        let mut lines = vec![Line::Item(said)];
        if let State::Stale(target) = cli_register::state(&link, &program) {
            // The link that is there is replaced.
            let target = target.display().to_string();
            lines.push(Line::Item(format!(
                "{} {target}",
                tr("Existing launcher target:")
            )));
        }
        lines.push(Line::Item(format!("{} {shown}", tr("Target path:"))));
        let act = Choice::new("command-link-do", label, installed, move |this, _, cx| {
            let done = if installed {
                cli_register::remove(&link, &program)
            } else {
                cli_register::register(&link, &program)
            };
            if let Err(error) = done {
                let failed = tr("Failed to register `orcxide` in PATH.");
                this.settings.said = Some(format!("{failed} {error}").into());
            }
            cx.notify();
        });
        let asked = Confirmation::new(tr(title).to_owned(), lines, vec![act], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }
}
