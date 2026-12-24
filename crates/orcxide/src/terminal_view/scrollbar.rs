// The width of the scrollbar and the colors of its thumb follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/lib/pane-manager/pane-terminal-options.ts
//   src/renderer/src/components/terminal-pane/appearance/terminal-view-attributes-startup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The scrollbar of the history, at the right edge of the screen.

use gpui_kit::*;
use orcxide_terminal::Snapshot;

use super::TerminalView;

pub(super) const WIDTH: Pixels = px(7.0);
/// A thumb of a long history stays large enough to be taken.
const SHORTEST: f32 = 20.0;

/// The thumb as it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Thumb {
    pub(super) bounds: Bounds<Pixels>,
    /// Of the color of the text, how much is seen.
    opacity: f32,
}

#[derive(Default)]
pub(super) struct State {
    track: Option<Bounds<Pixels>>,
    history: usize,
    offset: usize,
    rows: u16,
    /// While the thumb is dragged: how far below its top it was taken.
    held: Option<Pixels>,
    /// The pointer is on the strip.
    hovered: bool,
}

impl State {
    /// Take what the frame that is drawn shows.
    pub(super) fn place(&mut self, bounds: Bounds<Pixels>, snapshot: &Snapshot, rows: u16) {
        self.track = Some(Bounds::new(
            point(bounds.right() - WIDTH, bounds.top()),
            size(WIDTH, bounds.size.height),
        ));
        (self.history, self.offset, self.rows) = (snapshot.history, snapshot.offset, rows);
    }

    /// Where the thumb is; none without history.
    fn span(&self) -> Option<(Bounds<Pixels>, Pixels, Pixels)> {
        let track = self.track.filter(|_| self.history > 0)?;
        let (top, length) = thumb_span(
            f32::from(track.size.height),
            self.history,
            usize::from(self.rows),
            self.offset,
        );
        Some((track, px(top), px(length)))
    }
}

/// The top and the length of the thumb on a track, for a view `offset` lines above the newest one.
#[allow(clippy::cast_precision_loss)]
fn thumb_span(track: f32, history: usize, rows: usize, offset: usize) -> (f32, f32) {
    let length = (track * rows as f32 / (history + rows).max(1) as f32)
        .max(SHORTEST)
        .min(track);
    let above = history.saturating_sub(offset) as f32 / history.max(1) as f32;
    ((track - length) * above, length)
}

/// The offset of the view that has the top of its thumb at `top`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn offset_at(top: f32, track: f32, length: f32, history: usize) -> usize {
    let free = track - length;
    if free <= 0.0 {
        return 0;
    }
    let above = (top / free).clamp(0.0, 1.0);
    history - (above * history as f32).round() as usize
}

impl TerminalView {
    /// The thumb to draw: while the pointer is over the pane, while the history is looked at, and while it is held.
    pub(super) fn thumb(&self) -> Option<Thumb> {
        let (track, top, length) = self.bar.span()?;
        let held = self.bar.held.is_some();
        if !(self.over || held || self.bar.offset > 0) {
            return None;
        }
        let bounds = Bounds::new(
            point(track.left(), track.top() + top),
            size(track.size.width, length),
        );
        let opacity = if held {
            0.7
        } else if self.bar.hovered {
            0.55
        } else {
            0.35
        };
        Some(Thumb { bounds, opacity })
    }

    /// A press on the strip takes the thumb, or first brings it under the pointer. Returns whether it was there.
    pub(super) fn press_scrollbar(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((track, top, length)) = self.bar.span() else {
            return false;
        };
        if !track.contains(&at) {
            return false;
        }
        let within = at.y - track.top() - top;
        let held = if within >= px(0.0) && within <= length {
            within
        } else {
            length / 2.0
        };
        self.bar.held = Some(held);
        self.drag_thumb_to(at.y, cx);
        true
    }

    fn drag_thumb_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let (Some((track, _, length)), Some(held)) = (self.bar.span(), self.bar.held) else {
            return;
        };
        let offset = offset_at(
            f32::from(y - track.top() - held),
            f32::from(track.size.height),
            f32::from(length),
            self.bar.history,
        );
        if let Some(session) = &self.session {
            session.scroll_to_offset(offset);
            self.bar.offset = offset;
            cx.notify();
        }
    }

    /// Returns whether the movement was that of the held thumb.
    pub(super) fn drag_scrollbar(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let over = self
            .bar
            .track
            .is_some_and(|track| track.contains(&event.position));
        if over != self.bar.hovered {
            self.bar.hovered = over;
            cx.notify();
        }
        if self.bar.held.is_none() {
            return false;
        }
        if event.pressed_button == Some(MouseButton::Left) {
            self.drag_thumb_to(event.position.y, cx);
        } else {
            self.bar.held = None;
        }
        true
    }

    pub(super) fn release_scrollbar(&mut self, cx: &mut Context<Self>) -> bool {
        let held = self.bar.held.take().is_some();
        if held {
            cx.notify();
        }
        held
    }
}

pub(super) fn paint(thumb: Thumb, foreground: u32, window: &mut Window) {
    let mut color: Hsla = rgb(foreground).into();
    color.a = thumb.opacity;
    window.paint_quad(fill(thumb.bounds, color));
}

#[cfg(test)]
mod tests {
    use super::{offset_at, thumb_span};

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn the_thumb_shows_where_the_view_is_in_the_history() {
        // 30 of 120 lines are seen, at the bottom and at the top.
        let (top, length) = thumb_span(400.0, 90, 30, 0);
        assert!(near(length, 100.0) && near(top, 300.0));
        let (top, _) = thumb_span(400.0, 90, 30, 90);
        assert!(near(top, 0.0));
        // A long history leaves a thumb that can be taken.
        let (_, length) = thumb_span(400.0, 50_000, 30, 0);
        assert!(near(length, 20.0));
    }

    #[test]
    fn dragging_the_thumb_gives_the_lines_it_passes() {
        assert_eq!(offset_at(300.0, 400.0, 100.0, 90), 0);
        assert_eq!(offset_at(0.0, 400.0, 100.0, 90), 90);
        assert_eq!(offset_at(150.0, 400.0, 100.0, 90), 45);
        assert_eq!(offset_at(-50.0, 400.0, 100.0, 90), 90);
        assert_eq!(offset_at(900.0, 400.0, 100.0, 90), 0);
    }
}
