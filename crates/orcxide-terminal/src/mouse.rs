//! The bytes that tell a program about the mouse, as xterm does it.

use alacritty_terminal::term::TermMode;

use crate::keys::Modifiers;
use crate::selection::Position;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseReport {
    pub action: MouseAction,
    /// The button pressed or released, or held while moving.
    pub button: Option<MouseButton>,
    pub position: Position,
    pub modifiers: Modifiers,
}

/// `None` when the mode of the program does not ask for this event, or cannot express it.
pub fn encode(report: MouseReport, mode: TermMode) -> Option<Vec<u8>> {
    let MouseReport {
        action,
        button,
        position,
        modifiers,
    } = report;
    if action == MouseAction::Move {
        let dragged = button.is_some() && mode.contains(TermMode::MOUSE_DRAG);
        if !dragged && !mode.contains(TermMode::MOUSE_MOTION) {
            return None;
        }
    }
    let mut code: u8 = match button {
        Some(MouseButton::Left) => 0,
        Some(MouseButton::Middle) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::WheelUp) => 64,
        Some(MouseButton::WheelDown) => 65,
        None => 3,
    };
    if action == MouseAction::Move {
        code += 32;
    }
    code += 4 * u8::from(modifiers.shift)
        + 8 * u8::from(modifiers.alt)
        + 16 * u8::from(modifiers.control);
    let column = u32::from(position.column) + 1;
    let row = u32::from(position.row) + 1;

    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{code};{column};{row}{end}").into_bytes());
    }

    // The old form cannot say which button was released.
    if action == MouseAction::Release {
        code = (code & !3) | 3;
    }
    let mut bytes = b"\x1b[M".to_vec();
    bytes.push(32 + code);
    for value in [column + 32, row + 32] {
        if mode.contains(TermMode::UTF8_MOUSE) && value < 2048 {
            let character = char::from_u32(value)?;
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            bytes.push(u8::try_from(value).ok()?);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(action: MouseAction, column: u16) -> MouseReport {
        MouseReport {
            action,
            button: Some(MouseButton::Left),
            position: Position {
                row: 1,
                column,
                right_half: false,
            },
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn the_sgr_form_names_the_button_and_the_cell() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(
            encode(report(MouseAction::Press, 4), mode),
            Some(b"\x1b[<0;5;2M".to_vec())
        );
        assert_eq!(
            encode(report(MouseAction::Release, 4), mode),
            Some(b"\x1b[<0;5;2m".to_vec())
        );
        assert_eq!(encode(report(MouseAction::Move, 4), mode), None);
    }

    #[test]
    fn the_old_form_cannot_reach_far_columns() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            encode(report(MouseAction::Release, 0), mode),
            Some(b"\x1b[M#!\"".to_vec())
        );
        assert_eq!(encode(report(MouseAction::Press, 300), mode), None);
        assert!(encode(report(MouseAction::Press, 300), mode | TermMode::UTF8_MOUSE).is_some());
    }
}
