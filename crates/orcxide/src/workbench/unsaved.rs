// The question and its three answers follow Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/terminal/workbench/TerminalWorkspaceDialogs.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before the window goes with changes of a file that are not saved.

use gpui_kit::*;

use super::confirm::{Choice, Confirmation, Line};
use super::removal::file_name;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};
use crate::layout::Id;

impl Workbench {
    /// Whether the window may go at once, as the compositor or the title bar asks. When not, the user is asked.
    pub(super) fn may_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.unsaved_file(cx).is_none() {
            return true;
        }
        self.ask_unsaved(Vec::new(), window, cx);
        false
    }

    /// Ask to save the file, to discard its changes or to stay. Unless the user stays, `panes` are closed and the
    /// window goes.
    pub(super) fn ask_unsaved(
        &mut self,
        panes: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.unsaved_file(cx) else {
            return;
        };
        let said = trf(
            "“{}” has unsaved changes. Do you want to save before closing?",
            &[&file_name(path)],
        );
        let discard = Choice::new("discard", "Don't Save", true, {
            let panes = panes.clone();
            move |this, window, cx| {
                this.file = None;
                this.end_window(&panes, window, cx);
            }
        });
        let save = Choice::new("save", "Save", false, move |this, window, cx| {
            // Not formatted: the window does not wait for that.
            if this.write_file(cx) {
                this.end_window(&panes, window, cx);
            } else {
                // Why it could not be saved is said beside the file.
                this.show_editor(window, cx);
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

    pub(super) fn show_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::File);
        self.cleanup = None;
        self.focus_active(window, cx);
    }

    fn end_window(&mut self, panes: &[Id], window: &mut Window, cx: &mut Context<Self>) {
        for &pane in panes {
            self.close_pane(pane, window, cx);
        }
        window.remove_window();
    }
}
