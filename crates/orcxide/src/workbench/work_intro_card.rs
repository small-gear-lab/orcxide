//! The one-time card on how bots work.
//!
//! Ported from Orca (`src/renderer/src/components/bot-work-intro/BotWorkIntroCard.tsx` at commit ff0a65441).
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::bots::IntroCard;
use super::settings::Section;
use crate::i18n::tr;

impl Workbench {
    /// Whether the card is owed, decided when it was never before.
    pub(super) fn read_work_intro(&mut self) {
        let owed = self.bots.shown().and_then(|bots| {
            crate::work_intro::decide(bots, || !cfg!(test) && crate::cli::bots_started_workers())
        });
        self.bots.intro_card = match owed {
            Some(intro) if intro.card => IntroCard::Owed,
            _ => IntroCard::None,
        };
    }

    fn dismiss_work_intro(&mut self, cx: &mut Context<Self>) {
        if let Some(bots) = self.bots.shown() {
            crate::work_intro::dismiss(bots);
        }
        self.bots.intro_card = IntroCard::None;
        cx.notify();
    }

    fn open_work_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_work_intro(cx);
        self.open_settings_at(Section::Bots, window, cx);
    }

    /// The card, `under` cards up from the corner.
    pub(super) fn work_intro_card(&self, under: usize, cx: &Context<Self>) -> Option<Div> {
        if self.bots.intro_card != IntroCard::Owed || self.overlay.is_some() {
            return None;
        }
        let theme = cx.theme();
        let dismiss = Button::new("work-intro-dismiss")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Dismiss"))
            .on_click(cx.listener(|this, _, _, cx| this.dismiss_work_intro(cx)));
        let open = Button::new("work-intro-open")
            .outline()
            .small()
            .label(tr("Open settings"))
            .on_click(cx.listener(|this, _, window, cx| this.open_work_settings(window, cx)));
        Some(
            div()
                .debug_selector(|| "work-intro".to_owned())
                .absolute()
                .right_4()
                .bottom(px(160.0_f32.mul_add(
                    f32::from(u8::try_from(under).unwrap_or(u8::MAX)),
                    40.,
                )))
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
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.primary)
                                .child(tr("New in Bots")),
                        )
                        .child(
                            div()
                                .debug_selector(|| "work-intro-dismiss".to_owned())
                                .child(dismiss),
                        ),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Bots’ worker agents are now optional")),
                )
                .child(div().text_color(theme.muted_foreground).child(tr(
                    "Your bots can do the code work themselves. Task tracking is optional too.",
                )))
                .child(
                    div().flex().justify_end().child(
                        div()
                            .debug_selector(|| "work-intro-open".to_owned())
                            .child(open),
                    ),
                ),
        )
    }
}
