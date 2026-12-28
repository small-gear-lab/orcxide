// Quitting with Ctrl+Q follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/menu/app-menu-quit-item.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Leaving the program: after whatever would be lost was asked about, whether or not a close of the window would only
//! hide it.

use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::tray_icon::Leaving;
use super::windows::MAIN;
use crate::backend::Backend;
use crate::i18n::tr;
use crate::layout::Id;

/// What Orca says under the question of Quit Completely.
const DETAIL: &str = "Orcxide closes every terminal tab and stops its session, including agents running in terminals, then quits. Plain Quit keeps them running so Orcxide reattaches on next launch. Terminal sessions on remote hosts may keep running there. Unsaved terminal work is lost, and the closed tabs don't come back on next launch. This can't be undone.";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(orcxide, [Quit, QuitCompletely]);
}
pub(super) use keys::{Quit, QuitCompletely};

/// Quit from any window: the main one asks what it has to.
pub(super) fn bind(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None)]);
    // A window of its own that shows no workbench, such as the dashboard popped out, leaves it to the main one.
    cx.on_action(|_: &Quit, cx| {
        if let Some(main) = super::windows::main_window(cx) {
            cx.defer(move |cx| {
                let _ = main.window.update(cx, |_, window, cx| {
                    main.workbench.update(cx, |this, cx| this.quit(window, cx));
                });
            });
        }
    });
}

impl Workbench {
    /// The entries of the application menu that leave the program.
    pub(super) fn on_quit(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &Quit, window, cx| this.quit(window, cx)))
            .on_action(cx.listener(|this, _: &QuitCompletely, window, cx| {
                this.ask_quit_completely(window, cx);
            }))
    }

    /// Ask whether every terminal session is to be stopped on the way out, naming what runs in them.
    pub(super) fn ask_quit_completely(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_secondary() {
            let Some(main) = self.window_of(MAIN, cx) else {
                return;
            };
            cx.defer(move |cx| {
                let _ = main.window.update(cx, |_, window, cx| {
                    main.workbench
                        .update(cx, |this, cx| this.ask_quit_completely(window, cx));
                });
            });
            return;
        }
        window.activate_window();
        let mut running = self.running_in(&self.all_panes(), cx);
        for other in self.other_windows(cx) {
            let other = other.workbench.read(cx);
            running.extend(other.running_in(&other.all_panes(), cx));
        }
        let mut lines = vec![
            Line::Text(tr("Stop all terminal sessions and quit Orcxide?").to_owned()),
            Line::Text(tr(DETAIL).to_owned()),
        ];
        lines.extend(listed(
            "Running programs that will be stopped: {}",
            &running,
        ));
        let stop = Choice::new("stop-and-quit", "Stop & Quit", true, |this, window, cx| {
            this.tray.leaving = Leaving::Asking { stop: true };
            if this.may_close_window(window, cx) {
                this.leave_program(cx);
            }
        });
        let ticket = self.next_id();
        let title = tr("Quit Completely").to_owned();
        let asked = Confirmation::new(title, lines, vec![stop], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn all_panes(&self) -> Vec<Id> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.flat_map(|tab| tab.layout.panes()).collect()
    }

    pub(super) fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_secondary() {
            let Some(main) = self.window_of(MAIN, cx) else {
                return;
            };
            cx.defer(move |cx| {
                let _ = main.window.update(cx, |_, window, cx| {
                    main.workbench.update(cx, |this, cx| this.quit(window, cx));
                });
            });
            return;
        }
        window.activate_window();
        self.tray.leaving = Leaving::Asking { stop: false };
        if self.may_close_window(window, cx) {
            self.leave_program(cx);
        }
    }

    /// Quit, with nothing left to ask.
    pub(super) fn leave_program(&mut self, cx: &Context<Self>) {
        let stop = self.tray.leaving == Leaving::Asking { stop: true };
        self.tray.leaving = Leaving::Gone { stop };
        if stop && let Backend::Daemon(daemon) = &self.backend {
            for session in daemon.terminals().unwrap_or_default() {
                daemon.close(session.session);
            }
        }
        self.remember();
        cx.quit();
    }
}
