//! The theme of Claude Code follows that of the terminal while the setting is on.

use std::path::PathBuf;

use gpui_kit::{Context, Window};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::claude_theme;
use crate::i18n::{tr, trf};

impl Workbench {
    /// The configuration directory of Claude Code; nothing of it is touched until it is given. The colors follow
    /// the terminal from now on, also when the desktop turns light or dark.
    pub fn follow_claude_theme(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.claude_dir = Some(dir);
        cx.observe_window_appearance(window, |this, _, cx| this.sync_claude_theme(cx))
            .detach();
        self.sync_claude_theme(cx);
    }

    /// Give Claude Code the colors of the terminal, or put back what it had.
    pub(super) fn sync_claude_theme(&mut self, cx: &mut Context<Self>) {
        let mut taken = self.kept.view.claude_theme.clone();
        let done = if self.terminal.claude_theme_sync {
            let Some(dir) = &self.prefs.claude_dir else {
                return;
            };
            let palette = crate::terminal_view::shown_palette(&self.terminal, cx);
            claude_theme::apply(dir, &claude_theme::theme(&palette), &mut taken)
        } else {
            claude_theme::restore(&mut taken)
        };
        if let Err(problem) = done {
            self.sidebar.report(problem);
        }
        self.arrange_window(|view| view.claude_theme = taken, cx);
    }

    /// Before the setting is turned on in the window, say what it replaces. Whether that is asked now.
    pub(super) fn ask_claude_theme(
        &mut self,
        new: Option<&toml_edit::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let turns_on = new.and_then(toml_edit::Value::as_bool) == Some(true);
        if !turns_on || self.terminal.claude_theme_sync || self.confirmation.is_some() {
            return false;
        }
        let Some(dir) = &self.prefs.claude_dir else {
            return false;
        };
        let file = dir.join("settings.json").display().to_string();
        let lines = vec![Line::Text(trf(
            "The theme in {} is replaced by one with the colors of the terminal, also for Claude Code run outside orcxide. The theme it had is put back when this is turned off.",
            &[&file],
        ))];
        let choice = Choice::new(
            "claude-theme",
            "Replace theme",
            false,
            |this, window, cx| {
                this.write_setting("terminal.claude_theme_sync", Some(true.into()), window, cx);
            },
        );
        let ticket = self.next_id();
        let title = tr("Match Claude Code to terminal theme?").to_owned();
        let asked = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(asked, window, cx);
        true
    }
}
