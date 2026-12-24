//! Putting the pictures of the output on the screen of the emulator.

use std::fmt::Write as _;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

use crate::graphics::{self, DEVICE, Gallery, Put, SCHEME, Scanner, Seen};
use crate::session::Size;

/// The cell that is taken when the size of a cell in pixels is not known.
const CELL: (u16, u16) = (8, 16);
/// The most rows one picture takes.
const ROWS: f32 = 500.0;

/// The pictures of one terminal, and the look through its output for them.
pub struct Pictures<L> {
    /// Their sequences are taken.
    pub on: bool,
    pub size: Size,
    /// Where answers go.
    answers: L,
    scanner: Scanner,
    pub gallery: Gallery,
}

impl<L: EventListener> Pictures<L> {
    pub fn new(size: Size, answers: L, on: bool) -> Self {
        Self {
            on,
            size,
            answers,
            scanner: Scanner::default(),
            gallery: Gallery::default(),
        }
    }

    /// Give the emulator the output, and put its pictures where they are in it.
    pub fn advance<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Processor<StdSyncHandler>,
        bytes: &[u8],
    ) {
        let Self {
            on,
            size,
            answers,
            scanner,
            gallery,
        } = self;
        let cell = (
            Some(size.cell_width).filter(|&w| w > 0).unwrap_or(CELL.0),
            Some(size.cell_height).filter(|&h| h > 0).unwrap_or(CELL.1),
        );
        let answer = |said: String| answers.send_event(TermEvent::PtyWrite(said));
        scanner.feed(bytes, *on, |seen| match seen {
            Seen::Text(text) => parser.advance(term, text),
            Seen::Device => answer(DEVICE.to_owned()),
            Seen::Kitty(body) => {
                let (said, put) = gallery.kitty(body);
                said.map(answer);
                if let Some(put) = put {
                    place(term, parser, gallery, put, cell, false);
                }
            }
            Seen::Sixel(body) => {
                if let Some(picture) = graphics::sixel(body) {
                    let put = Put {
                        picture: picture.into(),
                        wanted: graphics::Wanted::default(),
                        named: None,
                        stay: false,
                    };
                    place(term, parser, gallery, put, cell, true);
                }
            }
            Seen::Iterm(body) => {
                if let Some(put) = graphics::iterm(body, (size.columns, size.rows), cell) {
                    place(term, parser, gallery, put, cell, false);
                }
            }
        });
    }
}

/// How many columns and rows a picture is drawn over, in a room of `room` columns.
fn cells(put: &Put, cell: (u16, u16), room: f32) -> (f32, f32) {
    #[allow(clippy::cast_precision_loss)]
    let (wide, high) = (
        put.picture.width as f32 / f32::from(cell.0),
        put.picture.height as f32 / f32::from(cell.1),
    );
    let (columns, rows) = match (put.wanted.columns, put.wanted.rows) {
        (Some(columns), Some(rows)) if put.wanted.stretch => (columns, rows),
        (Some(columns), Some(rows)) => {
            let scale = (columns / wide).min(rows / high);
            (wide * scale, high * scale)
        }
        (Some(columns), None) => (columns, columns * high / wide),
        (None, Some(rows)) => (rows * wide / high, rows),
        (None, None) => (wide, high),
    };
    // No wider than the room, and no higher than a screen is scrolled for.
    let scale = (room / columns).min(ROWS / rows).min(1.0);
    (columns * scale, rows * scale)
}

/// Write the cells that a picture covers, from where the cursor is.
fn place<T: EventListener>(
    term: &mut Term<T>,
    parser: &mut Processor<StdSyncHandler>,
    gallery: &mut Gallery,
    put: Put,
    cell: (u16, u16),
    below: bool,
) {
    // Where the cursor is, is not known while the screen is held back.
    if parser.sync_timeout().sync_timeout().is_some() {
        parser.stop_sync(term);
    }
    let column = term.grid().cursor.point.column.0;
    let room = term.columns().saturating_sub(column).max(1);
    #[allow(clippy::cast_precision_loss)]
    let (columns, rows) = cells(&put, cell, room as f32);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (wide, high) = (
        (columns.ceil() as usize).clamp(1, room),
        rows.ceil().max(1.0) as usize,
    );
    let (stay, named) = (put.stay, put.named);
    let id = gallery.place(put.picture, columns, rows, named);
    let mut text = String::new();
    // The cursor is saved, to come back to it.
    if stay {
        text.push_str("\x1b7");
    }
    let next = format!("\x1bD\x1b[{}G", column + 1);
    let blank = " ".repeat(wide);
    for row in 0..high {
        if row > 0 {
            text.push_str(&next);
        }
        let _ = write!(
            text,
            "\x1b]8;id=i{id}r{row};{SCHEME}{id}/{row}/{column}\x1b\\{blank}\x1b]8;;\x1b\\"
        );
    }
    if stay {
        text.push_str("\x1b8");
    } else if below {
        // As modern terminals do after Sixel: on its last row, where it starts.
        let _ = write!(text, "\x1b[{}G", column + 1);
    }
    parser.advance(term, text.as_bytes());
}
