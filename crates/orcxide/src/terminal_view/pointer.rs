//! What the mouse does in the pane: selecting, pasting the primary selection, opening links.

use gpui_kit::*;
use orcxide_terminal::{Position, SelectionKind};

use super::TerminalView;

impl TerminalView {
    /// The cell under a point of the window, and how far the point is above or below the screen.
    fn position_at(&self, point: Point<Pixels>) -> Option<(Position, i32)> {
        let layout = self.layout?;
        let x = ((point.x - layout.origin.x) / layout.cell.width).max(0.0);
        let y = (point.y - layout.origin.y) / layout.cell.height;
        let rows = self.session.as_ref()?.size().rows;
        let outside = if y < 0.0 {
            1
        } else {
            -i32::from(y >= f32::from(rows))
        };
        let position = Position {
            row: super::whole(y),
            column: super::whole(x),
            right_half: x.fract() > 0.5,
        };
        Some((position, outside))
    }

    pub(super) fn press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let Some((position, _)) = self.position_at(event.position) else {
            return;
        };
        let Some(session) = &self.session else { return };
        if event.modifiers.control
            && let Some(link) = session.link_at(position)
        {
            cx.open_url(&link);
            return;
        }
        if event.modifiers.shift && session.selected_text().is_some() {
            session.update_selection(position);
        } else {
            let kind = match event.click_count {
                0 | 1 => SelectionKind::Characters,
                2 => SelectionKind::Words,
                _ => SelectionKind::Lines,
            };
            session.start_selection(kind, position);
        }
        self.selecting = true;
        cx.notify();
    }

    pub(super) fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((position, outside)) = self.position_at(event.position) else {
            return;
        };
        let Some(session) = &self.session else { return };
        // Dragging past an edge goes on into the history.
        session.scroll(outside);
        session.update_selection(position);
        cx.notify();
    }

    pub(super) fn release(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.selecting) {
            return;
        }
        if let Some(text) = self
            .session
            .as_ref()
            .and_then(orcxide_terminal::Session::selected_text)
        {
            write_primary(text, cx);
        }
    }

    pub(super) fn paste_primary(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(session), Some(text)) = (&self.session, read_primary(cx)) {
            session.paste(&text);
            cx.notify();
        }
    }
}

// The primary selection is a thing of Linux and the BSDs.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn write_primary(text: String, cx: &App) {
    cx.write_to_primary(ClipboardItem::new_string(text));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn read_primary(cx: &App) -> Option<String> {
    cx.read_from_primary().and_then(|item| item.text())
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn write_primary(_: String, _: &App) {}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn read_primary(_: &App) -> Option<String> {
    None
}
