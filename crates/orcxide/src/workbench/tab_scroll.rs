//! Moving along the tabs that do not fit: a button at each end of the strip and a thumb under it.
//!
//! Ported from Orca: `src/renderer/src/components/tab-bar/strip/tab-bar-surface.tsx`,
//! `tab-strip-scroll-controls.ts`, `tab-strip-scroll-metrics.ts`, `tab-strip-drag-scroll.ts` and
//! `TabStripScrollIndicator.tsx`, at commit ac959917b. Copyright (c) 2026 Lovecast Inc. See `licenses/orca-MIT.txt`.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::tabs::Dragged;
use crate::i18n::tr;
use crate::layout::Id;

const SCROLL_FRACTION: f32 = 0.75;
const MIN_STEP: f32 = 120.;
const MIN_THUMB: f32 = 18.;
/// How often the strip moves on while a dragged tab rests on one of its buttons.
const DRAG_INTERVAL: Duration = Duration::from_millis(180);

/// Whether the strip has more than it shows, before and after.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Overflow {
    pub(super) any: bool,
    pub(super) before: bool,
    pub(super) after: bool,
}

/// What a strip that is scrolled by `scrolled` of at most `most` has left.
pub(super) fn overflow(scrolled: f32, most: f32) -> Overflow {
    let any = most > 1.;
    Overflow {
        any,
        before: any && scrolled > 1.,
        after: any && scrolled < most - 1.,
    }
}

/// The width of the thumb and where it starts, on a track of the width `shown` of the strip.
pub(super) fn thumb(shown: f32, scrolled: f32, most: f32) -> (f32, f32) {
    let width = (shown / (shown + most) * shown).max(MIN_THUMB).min(shown);
    let at = if most > 1. { scrolled / most } else { 0. };
    (width, at.clamp(0., 1.) * (shown - width))
}

fn overflow_of(handle: &ScrollHandle) -> Overflow {
    overflow(
        -f32::from(handle.offset().x),
        f32::from(handle.max_offset().x),
    )
}

fn scroll_to(handle: &ScrollHandle, scrolled: f32) {
    let most = f32::from(handle.max_offset().x);
    let mut offset = handle.offset();
    offset.x = px(-scrolled.clamp(0., most.max(0.)));
    handle.set_offset(offset);
}

/// The strip that moves on while a tab is dragged onto one of its buttons.
pub(super) struct Moving {
    group: Id,
    forward: bool,
    _loop: Task<()>,
}

/// The thumb of the strip of a group while it is dragged.
struct Thumb(Id);

impl Render for Thumb {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Workbench {
    fn scroll_tabs(&self, group: Id, forward: bool, cx: &mut Context<Self>) {
        let Some(group) = self.workspace().groups.get(group) else {
            return;
        };
        let handle = &group.scroll;
        let step = (f32::from(handle.bounds().size.width) * SCROLL_FRACTION).max(MIN_STEP);
        let scrolled = -f32::from(handle.offset().x);
        scroll_to(handle, scrolled + if forward { step } else { -step });
        cx.notify();
    }

    /// Move on for as long as a dragged tab is on the button.
    fn drag_over_button(&mut self, group: Id, forward: bool, on: bool, cx: &mut Context<Self>) {
        let same = self
            .drop_hint
            .strip
            .as_ref()
            .is_some_and(|moving| (moving.group, moving.forward) == (group, forward));
        if !on {
            if same {
                self.drop_hint.strip = None;
            }
            return;
        }
        if same {
            return;
        }
        self.scroll_tabs(group, forward, cx);
        let moving = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(DRAG_INTERVAL).await;
                let goes_on = this.update(cx, |this, cx| {
                    let dragging = cx.has_active_drag();
                    if dragging {
                        this.scroll_tabs(group, forward, cx);
                    }
                    dragging
                });
                if !matches!(goes_on, Ok(true)) {
                    break;
                }
            }
        });
        self.drop_hint.strip = Some(Moving {
            group,
            forward,
            _loop: moving,
        });
    }

    fn tab_scroll_button(group: Id, forward: bool, enabled: bool, cx: &Context<Self>) -> Div {
        let (name, icon, said) = if forward {
            (
                "tabs-right",
                IconName::ChevronRight,
                tr("Scroll tabs right"),
            )
        } else {
            ("tabs-left", IconName::ChevronLeft, tr("Scroll tabs left"))
        };
        div()
            .flex_none()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                    let on = event.bounds.contains(&event.event.position);
                    this.drag_over_button(group, forward, on, cx);
                }),
            )
            .child(
                Button::new(name)
                    .debug_selector(move || format!("{name}-{group}"))
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .tooltip(said)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scroll_tabs(group, forward, cx);
                    })),
            )
    }

    /// The thumb under a strip, seen while the pointer is on the tabs. It is dragged, or the track is pressed.
    fn tab_thumb(group: Id, handle: &ScrollHandle, cx: &Context<Self>) -> Stateful<Div> {
        let shown = f32::from(handle.bounds().size.width);
        let scrolled = -f32::from(handle.offset().x);
        let (width, left) = thumb(shown, scrolled, f32::from(handle.max_offset().x));
        let jump = handle.clone();
        let drag = handle.clone();
        div()
            .id(("tab-thumb", group))
            .debug_selector(move || format!("tab-thumb-{group}"))
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(4.))
            .invisible()
            .group_hover("tab-strip-area", Styled::visible)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let from_left = f32::from(event.position.x - jump.bounds().left());
                    let scrolled = f32::from(jump.offset().x).abs();
                    let (width, left) = thumb(shown, scrolled, f32::from(jump.max_offset().x));
                    // A press on the thumb only takes hold of it.
                    if from_left < left || from_left > left + width {
                        centre_thumb(&jump, from_left);
                        cx.notify();
                    }
                }),
            )
            .on_drag(Thumb(group), |dragged, _, _, cx| {
                let group = dragged.0;
                cx.new(|_| Thumb(group))
            })
            .on_drag_move(cx.listener(move |_, event: &DragMoveEvent<Thumb>, _, cx| {
                if event.drag(cx).0 == group {
                    centre_thumb(
                        &drag,
                        f32::from(event.event.position.x - drag.bounds().left()),
                    );
                    cx.notify();
                }
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(left))
                    .w(px(width))
                    .rounded_full()
                    .bg(cx.theme().muted_foreground.opacity(0.6)),
            )
    }

    /// A strip with what moves along it, when not all of it is seen.
    pub(super) fn scrolled_strip(
        group: Id,
        strip: Stateful<Div>,
        handle: &ScrollHandle,
        cx: &Context<Self>,
    ) -> Div {
        let drawn = overflow_of(handle);
        let looked = handle.clone();
        // The strip is measured when it is laid out, after what is drawn here was decided.
        let again = canvas(
            move |_, window, _| {
                if overflow_of(&looked) != drawn {
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0();
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_0p5()
            .children(
                drawn
                    .any
                    .then(|| Self::tab_scroll_button(group, false, drawn.before, cx)),
            )
            .child(
                div()
                    .group("tab-strip-area")
                    .relative()
                    .min_w_0()
                    .flex()
                    .py_1()
                    .child(strip)
                    .children(drawn.any.then(|| Self::tab_thumb(group, handle, cx)))
                    .child(again),
            )
            .children(
                drawn
                    .any
                    .then(|| Self::tab_scroll_button(group, true, drawn.after, cx)),
            )
    }
}

/// Scroll so that the middle of the thumb is `from_left` of the start of the strip.
fn centre_thumb(handle: &ScrollHandle, from_left: f32) {
    let shown = f32::from(handle.bounds().size.width);
    let most = f32::from(handle.max_offset().x);
    let (width, _) = thumb(shown, 0., most);
    let room = (shown - width).max(1.);
    scroll_to(handle, (from_left - width / 2.) / room * most);
}

#[cfg(test)]
mod tests;
