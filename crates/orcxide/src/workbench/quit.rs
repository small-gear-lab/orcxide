// Quitting with Ctrl+Q follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/menu/app-menu-quit-item.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Leaving the program: after whatever would be lost was asked about, whether or not a close of the window would only
//! hide it.

use gpui_kit::*;

use super::Workbench;
use super::tray_icon::Leaving;
use super::windows::MAIN;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(orcxide, [Quit]);
}
pub(super) use keys::Quit;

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
        self.tray.leaving = Leaving::Asking;
        if self.may_close_window(window, cx) {
            self.leave_program(cx);
        }
    }

    /// Quit, with nothing left to ask.
    pub(super) fn leave_program(&mut self, cx: &Context<Self>) {
        self.remember();
        self.tray.leaving = Leaving::Gone;
        cx.quit();
    }
}
