// The question and its three answers follow Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/terminal/workbench/TerminalWorkspaceDialogs.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before the window goes with changes of files that are not saved, one file after the other.

use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::removal::file_name;
use crate::i18n::{tr, trf};
use crate::layout::Id;

impl Workbench {
    /// Whether the window may go at once, as the compositor or the title bar asks. When not, the user is asked.
    pub(super) fn may_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save_souls(cx);
        self.keep_open_notes(cx);
        if !self.is_secondary() && self.others_keep_the_window(cx) {
            return false;
        }
        if !self.unsaved_files(cx).is_empty() {
            self.ask_unsaved(Vec::new(), window, cx);
        } else if !self.unsaved_on_hosts(cx).is_empty() {
            self.ask_unsaved_on_hosts(Vec::new(), window, cx);
        } else if !self.noted_files(cx).is_empty() {
            self.ask_unsent_notes(Vec::new(), window, cx);
        } else {
            return true;
        }
        false
    }

    /// Ask to save a file, to discard its changes or to stay, and so on through all of them. Unless the user stays,
    /// `panes` are closed and the window goes.
    pub(super) fn ask_unsaved(
        &mut self,
        panes: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter().find(|file| file.unsaved(cx)) else {
            return;
        };
        let (id, path) = (file.id, file.path.clone());
        let said = trf(
            "“{}” has unsaved changes. Do you want to save before closing?",
            &[&file_name(&path)],
        );
        let discard = Choice::new("discard", "Don't Save", true, {
            let panes = panes.clone();
            move |this, window, cx| {
                this.drop_files(|file| file.id == id, cx);
                this.ask_or_end(panes.clone(), window, cx);
            }
        });
        let save = Choice::new("save", "Save", false, move |this, window, cx| {
            // Not formatted: the window does not wait for that.
            if this.write_file(id, window, cx) {
                this.ask_or_end(panes.clone(), window, cx);
            } else {
                // Why it could not be saved is said beside the file.
                this.show_file_tab(id, window, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(
            tr("Unsaved Changes").to_owned(),
            vec![Line::Text(said)],
            vec![discard, save],
            ticket,
            cx,
        );
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Ask about the next file, or close the window when none is left.
    pub(super) fn ask_or_end(
        &mut self,
        panes: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What was saved has no draft to come back with.
        self.keep_drafts(cx);
        if !self.unsaved_files(cx).is_empty() {
            self.ask_unsaved(panes, window, cx);
        } else if !self.unsaved_on_hosts(cx).is_empty() {
            self.ask_unsaved_on_hosts(panes, window, cx);
        } else if !self.noted_files(cx).is_empty() {
            self.ask_unsent_notes(panes, window, cx);
        } else if self.is_secondary() && panes.is_empty() {
            // Closing it ends nothing: its tabs go back.
            self.give_back(cx);
        } else {
            self.end_sessions(self.sessions_in(&panes));
            for pane in panes {
                self.close_pane(pane, window, cx);
            }
            if matches!(self.tray.leaving, super::tray_icon::Leaving::Asking { .. }) {
                self.leave_program(cx);
            } else {
                window.remove_window();
            }
        }
    }
}
