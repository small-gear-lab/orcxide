// The cursor of an agent over a page, its ring on a press and how long it stays follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/browser-pane/agent-cursor/agent-cursor-elements.ts
//   src/renderer/src/components/browser-pane/agent-cursor/use-browser-agent-cursor.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where an agent acts on the page that is shown.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use crate::workbench::Workbench;

/// How long it takes to move to a new place.
const GLIDE: Duration = Duration::from_millis(300);
/// How long the ring of a press grows.
const RING: Duration = Duration::from_millis(450);
/// How long it stays after the last action.
const STAYS: Duration = Duration::from_secs(5);

/// Where the cursor is, in the pixels of the page, and where it came from.
#[derive(Clone, Copy)]
pub(super) struct Cursor {
    from: (f32, f32),
    to: (f32, f32),
    press: bool,
    /// Tells one move from the next.
    move_number: u64,
}

impl Workbench {
    pub(super) fn point_of_agent(
        &mut self,
        (x, y): (f64, f64),
        press: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        #[allow(clippy::cast_possible_truncation)]
        let to = (x as f32, y as f32);
        let before = self.browser.live.agent;
        let move_number = self.next_id();
        self.browser.live.agent = Some(Cursor {
            from: before.map_or(to, |cursor| cursor.to),
            to,
            press,
            move_number,
        });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(STAYS).await;
            let _ = this.update(cx, |this, cx| {
                let agent = this.browser.live.agent;
                if agent.is_some_and(|cursor| cursor.move_number == move_number) {
                    this.browser.live.agent = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn agent_cursor(&self, cx: &Context<Self>) -> Option<Div> {
        let cursor = self.browser.live.agent?;
        let (left, top) = self.browser.placed();
        let zoom = f32::from(self.browser.zoom_percent()) / 100.;
        let on_screen = move |(x, y): (f32, f32)| (x.mul_add(zoom, left), y.mul_add(zoom, top));
        let (from, to) = (on_screen(cursor.from), on_screen(cursor.to));
        let color = cx.theme().primary;
        let ring = cursor.press.then(|| {
            div()
                .absolute()
                .rounded_full()
                .border_2()
                .border_color(color)
                .with_animation(
                    ("agent-press", cursor.move_number),
                    Animation::new(RING),
                    move |ring, at| {
                        // From a third of its size to half again, fading.
                        let size = 20.0_f32.mul_add(at, 12.);
                        ring.left(px(to.0 - size / 2.))
                            .top(px(to.1 - size / 2.))
                            .size(px(size))
                            .opacity(0.6 * (1. - at))
                    },
                )
        });
        let arrow = div()
            .debug_selector(|| "agent-cursor".to_owned())
            .absolute()
            .child(
                Icon::new(IconName::MousePointer2)
                    .size_5()
                    .text_color(color),
            )
            .with_animation(
                ("agent-cursor", cursor.move_number),
                Animation::new(GLIDE).with_easing(ease_in_out),
                move |arrow, at| {
                    // The tip of the arrow is a little in from its corner.
                    arrow
                        .left(px((to.0 - from.0).mul_add(at, from.0) - 3.))
                        .top(px((to.1 - from.1).mul_add(at, from.1) - 3.))
                },
            );
        Some(div().absolute().inset_0().children(ring).child(arrow))
    }
}
