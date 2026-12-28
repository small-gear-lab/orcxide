//! What the mouse does in the pane: selecting, pasting the primary selection, opening links, the menu.

use gpui_kit::*;
use orcxide_terminal::{
    Modifiers as KeyModifiers, MouseAction, MouseButton as ReportButton, MouseReport, Position,
    SelectionKind,
};

use super::TerminalView;

impl TerminalView {
    /// The cell under a point of the window, and how far the point is above or below the screen.
    pub(super) fn position_at(&self, point: Point<Pixels>) -> Option<(Position, i32)> {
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

    /// Tell the program, if it wants the mouse. Shift keeps the mouse for the terminal.
    fn report(
        &self,
        action: MouseAction,
        button: Option<MouseButton>,
        point: Point<Pixels>,
        modifiers: Modifiers,
    ) -> bool {
        if modifiers.shift {
            return false;
        }
        let (Some(session), Some((position, _))) = (&self.session, self.position_at(point)) else {
            return false;
        };
        let button = button.and_then(|button| match button {
            MouseButton::Left => Some(ReportButton::Left),
            MouseButton::Middle => Some(ReportButton::Middle),
            MouseButton::Right => Some(ReportButton::Right),
            MouseButton::Navigate(_) => None,
        });
        session.report_mouse(MouseReport {
            action,
            button,
            position,
            modifiers: key_modifiers(modifiers),
        })
    }

    pub(super) fn press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        // The strip of the scrollbar belongs to no cell: neither the program nor the selection gets the press.
        if event.button == MouseButton::Left && self.press_scrollbar(event.position, cx) {
            return;
        }
        self.pressed_link = None;
        // Before the program hears of the press: a link is opened also when the program takes the mouse.
        if event.button == MouseButton::Left
            && event.modifiers.control
            && self.open_link(event.position, event.modifiers.shift, cx)
        {
            self.opening = true;
            return;
        }
        if self.report(
            MouseAction::Press,
            Some(event.button),
            event.position,
            event.modifiers,
        ) {
            // The program has the right button: no menu opens.
            if event.button == MouseButton::Right {
                cx.stop_propagation();
            }
            return;
        }
        match event.button {
            MouseButton::Left => {
                let plain = !event.modifiers.modified() && event.click_count <= 1;
                if plain {
                    self.pressed_link = self
                        .link_at(event.position)
                        .map(|found| (found, event.position));
                }
                self.start_selecting(event, cx);
            }
            MouseButton::Right
                if self.settings.right_click_to_paste && !event.modifiers.control =>
            {
                // No menu opens.
                cx.stop_propagation();
                if self.preedit.is_empty() {
                    self.paste_clipboard(cx);
                }
            }
            MouseButton::Middle if self.middle_click_link(event.position, cx) => {}
            MouseButton::Middle if self.settings.middle_click_paste => self.paste_primary(cx),
            _ => {}
        }
    }

    fn start_selecting(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let (Some(session), Some((position, _))) =
            (&self.session, self.position_at(event.position))
        else {
            return;
        };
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

    /// The mouse moved over the pane, with a button held or not.
    pub(super) fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag_scrollbar(event, cx) {
            return;
        }
        if !self.selecting {
            // Programs are told when the mouse enters another cell, not at every pixel.
            let cell = self
                .position_at(event.position)
                .filter(|&(_, outside)| outside == 0)
                .map(|(p, _)| (p.row, p.column));
            if cell != self.hovered {
                self.hovered = cell;
                // For the underline of a link.
                cx.notify();
                self.report(
                    MouseAction::Move,
                    event.pressed_button,
                    event.position,
                    event.modifiers,
                );
            }
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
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

    pub(super) fn release(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.release_scrollbar(cx) {
            return;
        }
        if event.button == MouseButton::Left && std::mem::take(&mut self.opening) {
            return;
        }
        if !std::mem::take(&mut self.selecting) {
            self.report(
                MouseAction::Release,
                Some(event.button),
                event.position,
                event.modifiers,
            );
            return;
        }
        self.selection_made(cx);
        self.offer_link_actions(event.position, cx);
    }

    /// Put what is selected where a selection goes.
    pub(super) fn selection_made(&self, cx: &App) {
        let Some(text) = self.copied_text() else {
            return;
        };
        if self.settings.copy_on_select {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        }
        write_primary(text, cx);
    }

    fn paste_primary(&self, cx: &mut Context<Self>) {
        if let (Some(session), Some(text)) = (&self.session, read_primary(cx)) {
            self.life.put();
            self.echo.reset();
            session.paste(&text);
            cx.notify();
        }
    }

    /// The lines that a line of the wheel counts for.
    fn scroll_speed(&self, modifiers: Modifiers) -> f32 {
        let program = self
            .session
            .as_ref()
            .is_some_and(|s| s.wheel_for_program(modifiers.shift));
        if program {
            return self.settings.tui_scroll_speed;
        }
        let fast = if modifiers.alt {
            self.settings.fast_scroll_speed
        } else {
            1.0
        };
        self.settings.scroll_speed * fast
    }

    pub(super) fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let height = self.row;
        let turned = event.delta.pixel_delta(height).y / height;
        self.scrolled = turned.mul_add(self.scroll_speed(event.modifiers), self.scrolled);
        let lines = self.scrolled.trunc();
        self.scrolled -= lines;
        let position = self.position_at(event.position);
        let (Some(session), Some((position, _))) = (&self.session, position) else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        session.wheel(lines as i32, position, key_modifiers(event.modifiers));
        cx.notify();
    }
}

const fn key_modifiers(modifiers: Modifiers) -> KeyModifiers {
    KeyModifiers {
        shift: modifiers.shift,
        alt: modifiers.alt,
        control: modifiers.control,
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
