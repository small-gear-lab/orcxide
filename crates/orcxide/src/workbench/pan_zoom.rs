// The zoom and the pan of a picture follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/document-preview/pan-zoom-view.ts
//   src/renderer/src/components/editor/viewer-viewport/use-pan-zoom-viewport.ts
//   src/renderer/src/components/editor/viewer-viewport/use-pan-zoom-wheel.ts
//   src/renderer/src/lib/editor/view-state/image-viewer-zoom.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What of a picture is in view, and how large.

/// How much one step of a zoom is.
pub const STEP: f32 = 1.25;

const LEAST: f32 = 0.25;
const MOST: f32 = 8.0;

/// The margin that is kept around a fitted picture, which keeps it clear of the bar above it.
const PADDING: f32 = 96.0;

/// A size or a point, across and down.
pub type Pair = (f32, f32);

/// A view: the zoom against the fitted size, and the point of the picture, in its own pixels, that is in the middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub center: Pair,
}

/// A picture of its own size in a room of another.
#[derive(Debug, Clone, Copy)]
pub struct Geometry {
    pub content: Pair,
    pub room: Pair,
}

impl Geometry {
    /// The part of its size at which the whole picture is seen; it is never made larger for that.
    pub fn fit_scale(self) -> f32 {
        let across = PADDING.min(self.room.0 / 4.0).mul_add(-2.0, self.room.0);
        let down = PADDING.min(self.room.1 / 4.0).mul_add(-2.0, self.room.1);
        let (width, height) = self.content;
        if width <= 0.0 || height <= 0.0 || across <= 0.0 || down <= 0.0 {
            return 1.0;
        }
        (across / width).min(down / height).min(1.0)
    }

    pub fn fitted(self) -> View {
        View {
            zoom: 1.0,
            center: (self.content.0 / 2.0, self.content.1 / 2.0),
        }
    }

    /// The pixels of the room for one of the picture.
    pub fn scale(self, view: View) -> f32 {
        self.fit_scale() * view.zoom
    }

    /// Where the corner of the picture is in the room.
    pub fn offset(self, view: View) -> Pair {
        let scale = self.scale(view);
        (
            view.center.0.mul_add(-scale, self.room.0 / 2.0),
            view.center.1.mul_add(-scale, self.room.1 / 2.0),
        )
    }

    /// The center stays on the picture, so that it can never be dragged out of reach.
    const fn kept(self, center: Pair) -> Pair {
        (
            center.0.max(0.0).min(self.content.0),
            center.1.max(0.0).min(self.content.1),
        )
    }

    /// The view moved by `delta` pixels of the room.
    pub fn pan(self, view: View, delta: Pair) -> View {
        let scale = self.scale(view);
        View {
            zoom: view.zoom,
            center: self.kept((
                view.center.0 - delta.0 / scale,
                view.center.1 - delta.1 / scale,
            )),
        }
    }

    /// The view at the zoom `next`, with what is under `anchor` left where it is.
    pub fn zoom_at(self, view: View, next: f32, anchor: Pair) -> View {
        let fit = self.fit_scale();
        // A picture fitted far below its size needs more room to reach it.
        let zoom = next.clamp(LEAST.min(1.0 / fit), MOST.max(1.0 / fit));
        let from = (anchor.0 - self.room.0 / 2.0, anchor.1 - self.room.1 / 2.0);
        let (scale, next) = (fit * view.zoom, fit * zoom);
        View {
            zoom,
            center: self.kept((
                view.center.0 + from.0 / scale - from.0 / next,
                view.center.1 + from.1 / scale - from.1 / next,
            )),
        }
    }

    pub fn middle(self) -> Pair {
        (self.room.0 / 2.0, self.room.1 / 2.0)
    }

    pub fn can_zoom_in(self, view: View) -> bool {
        view.zoom < MOST.max(1.0 / self.fit_scale())
    }

    pub fn can_zoom_out(self, view: View) -> bool {
        view.zoom > LEAST.min(1.0 / self.fit_scale())
    }

    /// What a press on the picture does: from the fitted size to its own (twice it, when it is fitted at its own),
    /// and from any other back to fitted.
    pub fn pressed(self, view: View, at: Pair) -> Option<View> {
        if (view.zoom - 1.0).abs() >= 1e-3 {
            return None;
        }
        let fit = self.fit_scale();
        let to = if (fit - 1.0).abs() < 1e-3 {
            2.0
        } else {
            1.0 / fit
        };
        Some(self.zoom_at(view, to, at))
    }

    /// Whether `point` of the room is on the picture.
    pub fn on_content(self, view: View, point: Pair) -> bool {
        let (left, top) = self.offset(view);
        let scale = self.scale(view);
        (left..=self.content.0.mul_add(scale, left)).contains(&point.0)
            && (top..=self.content.1.mul_add(scale, top)).contains(&point.1)
    }
}

/// How much a turn of the wheel with control held zooms; `turned` is in pixels, up being more.
pub fn wheel_zoom(turned: f32) -> f32 {
    (turned.clamp(-100.0, 100.0) / 150.0).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARGE: Geometry = Geometry {
        content: (2000.0, 1000.0),
        room: (600.0, 400.0),
    };

    #[test]
    fn a_picture_is_fitted_and_never_made_larger_for_it() {
        // 600 wide less 96 on each side.
        assert!((LARGE.fit_scale() - 0.204).abs() < 1e-3);
        let small = Geometry {
            content: (10.0, 10.0),
            ..LARGE
        };
        assert!((small.fit_scale() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_press_goes_to_the_own_size_and_back() {
        let near = LARGE.pressed(LARGE.fitted(), (300.0, 200.0)).expect("in");
        assert!((LARGE.scale(near) - 1.0).abs() < 1e-3);
        assert!(LARGE.pressed(near, (300.0, 200.0)).is_none());
        let small = Geometry {
            content: (10.0, 10.0),
            ..LARGE
        };
        let twice = small.pressed(small.fitted(), (300.0, 200.0)).expect("in");
        assert!((twice.zoom - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer_and_panning_keeps_the_picture_in_reach() {
        let view = LARGE.zoom_at(LARGE.fitted(), 4.0, (300.0, 200.0));
        assert_eq!(view.center, (1000.0, 500.0));
        let under = |view: View| {
            let (left, _) = LARGE.offset(view);
            (400.0 - left) / LARGE.scale(view)
        };
        let nearer = LARGE.zoom_at(view, 5.0, (400.0, 200.0));
        assert!((under(view) - under(nearer)).abs() < 1e-2);
        let far = LARGE.pan(view, (1e6, -1e6));
        assert_eq!(far.center, (0.0, 1000.0));
        // Neither below a quarter of the fitted size nor above what reaches its own.
        assert!((LARGE.zoom_at(view, 0.0, (0.0, 0.0)).zoom - 0.25).abs() < f32::EPSILON);
        assert!(!LARGE.can_zoom_in(LARGE.zoom_at(view, 1e6, (0.0, 0.0))));
        assert!(LARGE.on_content(view, (300.0, 200.0)));
        assert!(!LARGE.on_content(LARGE.fitted(), (10.0, 10.0)));
    }
}
