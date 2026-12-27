// The feature tips are ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/feature-education/feature-tips.ts
//   src/renderer/src/components/feature-tips/feature-tip-startup-gate.ts, FeatureTipsModal.tsx, FeatureTipActions.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Feature tips: when the window opens, one card about a part that was not set up, for those who had been through the
//! first start before. Each is shown once, one in a run of the window.

#[cfg(test)]
mod tests;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::dialog::button;
use super::settings::Section;
use super::shortcuts::hint;
use super::{JumpTo, Workbench};
use crate::config::Surface;
use crate::i18n::{tr, trf};

/// The tips, in the order they are offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tip {
    ChatUi,
    Bots,
    Skills,
    JumpTo,
    Voice,
}

impl Tip {
    const ALL: [Self; 5] = [
        Self::ChatUi,
        Self::Bots,
        Self::Skills,
        Self::JumpTo,
        Self::Voice,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::ChatUi => "chat-ui-here",
            Self::Bots => "bots-teammate",
            Self::Skills => "orca-cli",
            Self::JumpTo => "cmd-j-palette",
            Self::Voice => "voice-dictation",
        }
    }

    /// `{}` stands for the key that opens the list to jump with.
    const fn title(self) -> &'static str {
        match self {
            Self::ChatUi => "Chat UI is here",
            Self::Bots => "Your AI teammate",
            Self::Skills => "Let agents drive orcxide with the orcxide CLI",
            Self::JumpTo => "Jump to a worktree with {}",
            Self::Voice => "Dictate into any pane",
        }
    }

    const fn description(self) -> &'static str {
        match self {
            Self::ChatUi => {
                "Agents can now open as a chat, with rich messages, visuals and images."
            }
            Self::Bots => {
                "Ask it in a thread. It runs the work, gets it reviewed and brings back a pull request."
            }
            Self::Skills => {
                "Enable agents to coordinate child worktrees and communicate between worktrees."
            }
            Self::JumpTo => {
                "Search worktrees, switch tabs, tweak settings, or spin up a new worktree, all without leaving the keyboard."
            }
            Self::Voice => {
                "Start voice dictation in any focused pane, then use the shortcut again to stop."
            }
        }
    }

    const fn action(self) -> &'static str {
        match self {
            Self::ChatUi => "Use Chat UI",
            Self::Bots => "Create a bot",
            Self::Skills => "Install CLI & Skills",
            Self::JumpTo => "Got it",
            Self::Voice => "Set up dictation",
        }
    }
}

#[derive(Default)]
pub(super) struct Tips {
    /// The one that is shown.
    pub(super) open: Option<Tip>,
    /// It was decided, in this run of the window, whether one is shown.
    decided: bool,
}

impl Workbench {
    /// Whether what a tip is about is already there.
    fn tip_needless(&self, tip: Tip) -> bool {
        match tip {
            Tip::ChatUi => self.agents.default_surface == Surface::Chat,
            Tip::Bots => !self.bots.enabled || !self.bots.list.is_empty(),
            Tip::Skills => self.guide.setup.skills,
            Tip::JumpTo => false,
            Tip::Voice => self.voice_enabled(),
        }
    }

    /// Show a tip, when the window was just opened and nothing else is asked or shown.
    pub(super) fn tip_advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = &self.guide.setup;
        // Not until it is known that this is not the first start, whose run has no tips.
        if self.guide.tips.decided || setup.first_start.is_none() || !setup.kept_somewhere() {
            return;
        }
        self.guide.tips.decided = true;
        if setup.first_start == Some(true)
            || self.overlay.is_some()
            || self.sidebar.field.is_some()
            || self.confirmation.is_some()
            || self.guide.tours.active.is_some()
        {
            return;
        }
        let found = Tip::ALL.into_iter().find(|&tip| {
            !self.guide.setup.kept.tips_seen.contains(tip.id()) && !self.tip_needless(tip)
        });
        if let Some(tip) = found {
            self.guide.tips.open = Some(tip);
            self.overlay_focus.focus(window, cx);
            self.remember_guidance(|kept| {
                kept.tips_seen.insert(tip.id().to_owned());
            });
        }
    }

    fn close_tip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guide.tips.open = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn take_tip(&mut self, tip: Tip, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tip(window, cx);
        match tip {
            Tip::ChatUi => {
                self.put_setting("agents.default_surface", Some("chat".into()), window, cx);
            }
            Tip::Bots => self.ask_new_bot(window, cx),
            Tip::Skills => self.install_bundled(window, cx),
            Tip::JumpTo => {}
            Tip::Voice => {
                self.put_setting("voice.enabled", Some(true.into()), window, cx);
                self.open_settings_at(Section::Voice, window, cx);
            }
        }
    }

    /// The tip as a dialog: its title and what is in it.
    pub(super) fn tip_view(&self, cx: &Context<Self>) -> Option<(String, AnyElement)> {
        let tip = self.guide.tips.open?;
        let title = if tip.title().contains("{}") {
            trf(tip.title(), &[&hint(&JumpTo, cx)])
        } else {
            tr(tip.title()).to_owned()
        };
        let later = button("tip-later", tr("Maybe Later"), false, cx)
            .debug_selector(|| "tip-later".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.close_tip(window, cx)));
        let take = button("tip-take", tr(tip.action()), true, cx)
            .debug_selector(|| "tip-take".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| this.take_tip(tip, window, cx)));
        let content = div()
            .debug_selector(move || format!("tip-{}", tip.id()))
            .track_focus(&self.overlay_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_tip(window, cx);
                }
            }))
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(tip.description())),
            )
            .child(div().flex().justify_end().gap_2().child(later).child(take));
        Some((title, content.into_any_element()))
    }
}
