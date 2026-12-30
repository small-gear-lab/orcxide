// The notices of a blocked clipboard write and of panes that now share the space, their wording and when they come
// follow Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/terminal-pane/clipboard/osc52-clipboard-toast.ts
//   src/renderer/src/components/terminal-pane/layout/split/TerminalSplitNotice.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A card that tells once of something that happened in a terminal and offers what to do about it.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::settings::Section;
use crate::config::Surface;
use crate::i18n::tr;

/// How long the notice of a blocked write stays.
const BLOCKED_FOR: Duration = Duration::from_secs(12);
const OSC52_SETTING: &str = "Allow clipboard writes (OSC 52)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hint {
    ClipboardBlocked,
    SplitsEqualized,
}

#[derive(Default)]
pub(super) struct Hints {
    pub(super) shown: Option<Hint>,
    told_blocked: bool,
    leaving: Option<Task<()>>,
}

impl Workbench {
    /// A program asked to write the clipboard while the setting forbids it: said once a session.
    pub(super) fn clipboard_write_blocked(&mut self, cx: &mut Context<Self>) {
        if self.notices.hints.told_blocked {
            return;
        }
        self.notices.hints.told_blocked = true;
        self.notices.hints.shown = Some(Hint::ClipboardBlocked);
        self.notices.hints.leaving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BLOCKED_FOR).await;
            let _ = this.update(cx, Self::close_hint);
        }));
        cx.notify();
    }

    /// Panes were given equal shares after a split or a closed pane: who knew them otherwise is told once, in the
    /// terminal interface.
    pub(super) fn splits_equalized(&mut self, cx: &mut Context<Self>) {
        if self.agents.default_surface != Surface::Terminal || !self.notices.take_splits_notice() {
            return;
        }
        self.keep_ledger();
        self.notices.hints.shown = Some(Hint::SplitsEqualized);
        self.notices.hints.leaving = None;
        cx.notify();
    }

    pub(super) fn close_hint(&mut self, cx: &mut Context<Self>) {
        self.notices.hints.shown = None;
        self.notices.hints.leaving = None;
        cx.notify();
    }

    /// What the button of the hint does.
    fn act_on_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hint = self.notices.hints.shown;
        self.close_hint(cx);
        match hint {
            Some(Hint::ClipboardBlocked) => {
                self.open_settings_at(Section::Terminal, window, cx);
                self.seek_setting(tr(OSC52_SETTING), window, cx);
            }
            Some(Hint::SplitsEqualized) => {
                self.put_setting("terminal.equalize_splits", Some(false.into()), window, cx);
            }
            None => {}
        }
    }

    /// The card of the hint, above the `under` cards that stand below it.
    pub(super) fn hint_card(&self, under: usize, cx: &Context<Self>) -> Option<Div> {
        let hint = self.notices.hints.shown?;
        let (title, said, action) = match hint {
            Hint::ClipboardBlocked => (
                tr("Terminal clipboard write blocked"),
                tr(
                    "Enable TUI clipboard writes in Terminal settings to copy from SSH, Zellij, tmux, Neovim, fzf, or Grok.",
                ),
                tr("Open Setting"),
            ),
            Hint::SplitsEqualized => (
                tr("Panes now share space equally"),
                tr("Split or close one and the rest adjust."),
                tr("Turn off"),
            ),
        };
        let close = Button::new("hint-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| this.close_hint(cx)));
        let act = Button::new("hint-act")
            .outline()
            .small()
            .label(action)
            .on_click(cx.listener(|this, _, window, cx| this.act_on_hint(window, cx)));
        let theme = cx.theme();
        Some(
            div()
                .debug_selector(|| "hint".to_owned())
                .absolute()
                .right_4()
                .bottom(px([40., 200., 360., 520.][under.min(3)]))
                .w(px(320.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
                        .child(
                            div()
                                .debug_selector(|| "hint-close".to_owned())
                                .child(close),
                        ),
                )
                .child(said)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(div().debug_selector(|| "hint-act".to_owned()).child(act)),
                ),
        )
    }
}
