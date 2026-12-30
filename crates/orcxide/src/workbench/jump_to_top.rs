// When "Jump to top" is offered, its limits and its wording follow Orca (https://github.com/stablyai/orca), commit
// ff0a65441:
//   src/renderer/src/components/sidebar/worktree-list/viewport/hard-scroll-up.ts
//   src/renderer/src/components/sidebar/worktree-list/viewport/use-scroll-to-top.ts
//   src/renderer/src/components/sidebar/worktree-list/viewport/WorktreeListScrollToTopButton.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A button over the list of workspaces that goes back to its top, offered after a hard scroll upward.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use super::Workbench;
use crate::i18n::tr;

/// Only what was scrolled within this time tells the intent.
const WINDOW: Duration = Duration::from_millis(480);
/// How far the list must be able to scroll, and how far down it must be.
const MIN_SCROLLABLE: f32 = 480.;
const MIN_DEPTH: f32 = 280.;
const NEAR_TOP: f32 = 56.;
const MIN_UP_EVENTS: usize = 3;
/// Sustained travel upward, and a burst with one large step in it.
const HARD_TOTAL: f32 = 720.;
const BURST_PEAK: f32 = 90.;
const BURST_TOTAL: f32 = 320.;
/// This much downward takes the intent back.
const DOWN: f32 = 48.;
const MAX_SAMPLES: usize = 32;
const HIDE_AFTER: Duration = Duration::from_millis(2600);

#[derive(Default)]
pub(super) struct JumpToTop {
    /// The steps upward of the last moment, in pixels.
    up: Vec<(Instant, f32)>,
    down: f32,
    pub(super) shown: bool,
    hiding: Option<Task<()>>,
}

impl JumpToTop {
    /// A step of the wheel, `up` toward the top, with the list `depth` down of at most `most`. Whether it tells that
    /// the person wants the top.
    fn wheel(&mut self, up: f32, depth: f32, most: f32, now: Instant) -> bool {
        if most < MIN_SCROLLABLE || depth <= NEAR_TOP {
            self.forget();
            return false;
        }
        if up < 0. {
            self.down -= up;
            if self.down >= DOWN {
                self.forget();
            }
            self.up.clear();
            return false;
        }
        if up == 0. {
            return false;
        }
        self.down = 0.;
        self.up.retain(|(at, _)| now.duration_since(*at) <= WINDOW);
        self.up.push((now, up));
        if self.up.len() > MAX_SAMPLES {
            self.up.remove(0);
        }
        let total: f32 = self.up.iter().map(|(_, up)| up).sum();
        let peak = self.up.iter().map(|(_, up)| *up).fold(0., f32::max);
        depth >= MIN_DEPTH
            && self.up.len() >= MIN_UP_EVENTS
            && (total >= HARD_TOTAL || (peak >= BURST_PEAK && total >= BURST_TOTAL))
    }

    fn forget(&mut self) {
        self.up.clear();
        self.down = 0.;
        self.shown = false;
        self.hiding = None;
    }
}

impl Workbench {
    /// The wheel turned over the list of workspaces.
    pub(super) fn list_wheeled(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let up = f32::from(event.delta.pixel_delta(px(16.)).y);
        let scroll = &self.sidebar.scroll;
        let depth = -f32::from(scroll.offset().y);
        let most = f32::from(scroll.max_offset().y);
        let was = self.sidebar.jump.shown;
        if self.sidebar.jump.wheel(up, depth, most, Instant::now()) {
            self.sidebar.jump.shown = true;
            // Each new intent starts the time again; other scrolling does not.
            self.sidebar.jump.hiding = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HIDE_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    this.sidebar.jump.forget();
                    cx.notify();
                });
            }));
        }
        if was != self.sidebar.jump.shown {
            cx.notify();
        }
    }

    fn jump_to_top(&mut self, cx: &mut Context<Self>) {
        self.sidebar.jump.forget();
        let mut offset = self.sidebar.scroll.offset();
        offset.y = px(0.);
        self.sidebar.scroll.set_offset(offset);
        cx.notify();
    }

    /// The button, over the top of the list.
    pub(super) fn jump_to_top_button(&self, cx: &Context<Self>) -> Option<Div> {
        let shown =
            self.sidebar.jump.shown && -f32::from(self.sidebar.scroll.offset().y) > NEAR_TOP;
        shown.then(|| {
            let button = Button::new("jump-to-top")
                .ghost()
                .xsmall()
                .icon(IconName::ChevronsUp)
                .tooltip(tr("Jump to top"))
                .on_click(cx.listener(|this, _, _, cx| this.jump_to_top(cx)));
            div()
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .debug_selector(|| "jump-to-top".to_owned())
                        .occlude()
                        .child(button),
                )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::JumpToTop;

    #[test]
    fn a_hard_scroll_upward_offers_the_top_and_a_gentle_one_does_not() {
        let now = Instant::now();
        let step = |jump: &mut JumpToTop, up, depth| jump.wheel(up, depth, 2000., now);
        let mut jump = JumpToTop::default();
        assert!(!step(&mut jump, 40., 900.));
        assert!(!step(&mut jump, 40., 860.));
        assert!(!step(&mut jump, 40., 820.), "too little");
        assert!(!step(&mut jump, 100., 720.));
        assert!(step(&mut jump, 120., 600.), "a burst");
        // Downward takes it back.
        assert!(!step(&mut jump, -60., 660.));
        assert!(!step(&mut jump, 100., 560.));
        assert!(!step(&mut jump, 100., 460.), "two steps are not enough");
        // Near the top and in a short list there is nothing to offer.
        let mut near = JumpToTop::default();
        assert!((0..9).all(|_| !step(&mut near, 200., 50.)));
        let mut short = JumpToTop::default();
        assert!((0..9).all(|_| !short.wheel(200., 300., 400., now)));
    }

    #[test]
    fn old_steps_are_not_counted() {
        let start = Instant::now();
        let mut jump = JumpToTop::default();
        for n in 0..12 {
            let now = start + Duration::from_secs(n);
            assert!(!jump.wheel(100., 1000., 2000., now));
        }
    }
}
