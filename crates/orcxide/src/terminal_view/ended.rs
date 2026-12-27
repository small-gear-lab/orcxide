// What is kept of a terminal whose program ended at once, and its wording, follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/terminal-pane/process-exit/TerminalProcessExitOverlay.tsx
//   src/renderer/src/components/terminal-pane/pty-connection/lifecycle/pane-pty-exit.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The card over a terminal whose program ended before anything was typed into it: Close or Restart.

use std::cell::Cell;
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::{PaneEvent, TerminalView};
use crate::i18n::tr;

#[derive(Default)]
pub(super) struct Life {
    /// The user put something into the program.
    pub typed: Cell<bool>,
    /// When text was last put in, which may still be in the field of the program.
    drafted: Cell<Option<SystemTime>>,
    /// The program ended and the pane stays, to be closed or restarted.
    ended: bool,
}

impl Life {
    /// The user put something into the program.
    pub fn put(&self) {
        self.typed.set(true);
        self.draft();
    }

    pub fn draft(&self) {
        self.drafted.set(Some(SystemTime::now()));
    }
}

impl TerminalView {
    /// When text was last put into the program.
    pub const fn drafted(&self) -> Option<SystemTime> {
        self.life.drafted.get()
    }

    /// Whether the user put something into the program.
    pub const fn typed(&self) -> bool {
        self.life.typed.get()
    }

    /// Keep what is shown of the program that ended, with a card that says so.
    pub fn keep_ended(&mut self, cx: &mut Context<Self>) {
        self.life.ended = true;
        cx.notify();
    }

    /// Whether the program ended and the pane stayed.
    #[cfg(test)]
    pub const fn ended(&self) -> bool {
        self.life.ended
    }

    pub(super) fn ended_card(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.life.ended {
            return None;
        }
        let close = Button::new("ended-close")
            .debug_selector(|| "ended-close".to_owned())
            .ghost()
            .small()
            .icon(IconName::Close)
            .label(tr("Close"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Close)));
        let restart = Button::new("ended-restart")
            .debug_selector(|| "ended-restart".to_owned())
            .primary()
            .small()
            .icon(IconName::RefreshCw)
            .label(tr("Restart"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Restart)));
        let card = div()
            .w_full()
            .max_w(px(448.0))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .occlude()
            .child(div().text_sm().child(tr("Terminal exited")))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("The terminal is no longer running.")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(close)
                    .child(restart),
            );
        Some(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .p_4()
                .child(card),
        )
    }
}
