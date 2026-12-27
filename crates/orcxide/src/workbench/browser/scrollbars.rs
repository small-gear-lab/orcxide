//! The scrollbars over a screen of "Viewport Size" that does not fit its room, as the pane of Orca has them.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::*;

use super::Browser;
use crate::browser::viewport::Pan;

/// How far the pane is moved over the screen, as a scrollbar reads and moves it.
#[derive(Clone)]
struct Panned {
    pan: Rc<Cell<Pan>>,
    area: Rc<Cell<Bounds<Pixels>>>,
    screen: (f32, f32),
}

/// The pan that stays on the screen: a room that grew leaves less to move over.
fn within(pan: Pan, screen: (f32, f32), room: Size<Pixels>) -> Pan {
    (
        pan.0.clamp(0., (screen.0 - f32::from(room.width)).max(0.)),
        pan.1.clamp(0., (screen.1 - f32::from(room.height)).max(0.)),
    )
}

impl ScrollbarHandle for Panned {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.area.get()
    }

    fn offset(&self) -> Point<Pixels> {
        let pan = within(self.pan.get(), self.screen, self.area.get().size);
        point(px(-pan.0), px(-pan.1))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let pan = (-f32::from(offset.x), -f32::from(offset.y));
        self.pan.set(within(pan, self.screen, self.area.get().size));
    }

    fn content_size(&self) -> Size<Pixels> {
        let room = self.area.get().size;
        size(
            px(self.screen.0).max(room.width),
            px(self.screen.1).max(room.height),
        )
    }
}

impl Browser {
    /// The scrollbars, when the screen of the picture is larger than its room.
    pub(super) fn scrollbars(&self) -> Option<Div> {
        let (screen, room) = self.screen()?;
        if screen.0 <= room.0 && screen.1 <= room.1 {
            return None;
        }
        let handle = Panned {
            pan: self.pan.clone(),
            area: self.area.clone(),
            screen,
        };
        Some(
            div()
                .debug_selector(|| "browser-scrollbars".to_owned())
                .absolute()
                .inset_0()
                .child(
                    Scrollbar::new(&handle)
                        .id("browser-scrollbars")
                        .mode(ScrollbarMode::Always),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::component::scroll::ScrollbarHandle as _;
    use gpui_kit::{Bounds, point, px, size};

    use super::Panned;

    #[test]
    fn a_scrollbar_moves_the_pane_and_not_past_its_ends() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(800.)));
        let handle = Panned {
            pan: Rc::default(),
            area: Rc::new(Cell::new(area)),
            screen: (500., 1000.),
        };
        // Across, all of it is seen; down, 200 is not.
        assert_eq!(handle.content_size(), size(px(1000.), px(1000.)));
        handle.set_offset(point(px(-40.), px(-150.)));
        assert_eq!(handle.pan.get(), (0., 150.));
        assert_eq!(handle.offset(), point(px(0.), px(-150.)));
        handle.set_offset(point(px(0.), px(-900.)));
        assert_eq!(handle.pan.get(), (0., 200.));
        // A room that grew leaves nothing to move over.
        handle
            .area
            .set(Bounds::new(area.origin, size(px(1000.), px(1200.))));
        assert_eq!(handle.offset(), point(px(0.), px(0.)));
    }
}
