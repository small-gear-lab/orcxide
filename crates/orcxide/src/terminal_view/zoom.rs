// The zoom of one terminal, its range, its keys and the note it shows follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/terminal-pane/appearance/useTerminalFontZoom.ts
//   src/shared/keybindings/definitions-core-2.ts
//   src/renderer/src/app-shell/chrome/ZoomOverlay.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The text of one terminal made larger or smaller, until it is reset.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use super::TerminalView;
use crate::i18n::tr;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(terminal, [ZoomIn, ZoomOut, ResetSize]);
}
pub use keys::{ResetSize, ZoomIn, ZoomOut};

const SMALLEST: f32 = 8.0;
const LARGEST: f32 = 32.0;
/// How long the note stays.
const SHOWN: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) struct Zoom {
    /// The size in place of that of the settings.
    size: Option<f32>,
    /// The percent that is told, while it is.
    told: Option<(u32, Task<()>)>,
}

/// The size a step of `by` pixels gives.
fn stepped(size: f32, by: f32) -> f32 {
    (size + by).clamp(SMALLEST, LARGEST)
}

impl TerminalView {
    /// The size of the text of this terminal.
    pub(super) fn size(&self) -> f32 {
        self.zoom.size.unwrap_or(self.font.size)
    }

    /// Step the size by `by` pixels, or without one go back to that of the settings.
    pub(super) fn zoom_by(&mut self, by: Option<f32>, cx: &mut Context<Self>) {
        self.zoom.size = by.map(|by| stepped(self.size(), by));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let percent = (self.size() / self.font.size * 100.0).round() as u32;
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN).await;
            // Fails only when the pane is gone.
            let _ = this.update(cx, |this, cx| {
                this.zoom.told = None;
                cx.notify();
            });
        });
        self.zoom.told = Some((percent, hide));
        cx.notify();
    }

    pub(super) fn zoom_said(&self, cx: &Context<Self>) -> Option<Div> {
        let (percent, _) = self.zoom.told.as_ref()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_5()
                        .py_2()
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .text_color(cx.theme().popover_foreground)
                        .shadow_lg()
                        .child(Icon::new(IconName::Search))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr("Terminal Zoom")),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .child(format!("{percent}%")),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::stepped;

    #[test]
    fn the_size_stays_in_its_range() {
        assert!((stepped(14.0, 1.0) - 15.0).abs() < f32::EPSILON);
        assert!((stepped(32.0, 1.0) - 32.0).abs() < f32::EPSILON);
        assert!((stepped(8.0, -1.0) - 8.0).abs() < f32::EPSILON);
    }
}
