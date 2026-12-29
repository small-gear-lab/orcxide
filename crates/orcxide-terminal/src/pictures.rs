//! Putting the pictures of the output on the screen of the emulator.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::Arc;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Hyperlink;
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

use crate::graphics::{self, DEVICE, Gallery, Picture, Put, SCHEME, Scanner, Seen};
use crate::keeping::Keeping;
use crate::layers::{self, Layer};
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
            // What kitty's protocol put stays where text is written over it.
            Seen::Text(text) if gallery.has_kitty() => parser.advance(&mut Keeping(term), text),
            Seen::Text(text) => parser.advance(term, text),
            Seen::Device => answer(DEVICE.to_owned()),
            Seen::Kitty(body) => {
                let (said, put) = gallery.kitty(body, || on_screen(term));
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
                        kitty: None,
                        unplaced: false,
                        offset: (0, 0),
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

/// The pictures that the screen shows.
fn on_screen<T>(term: &Term<T>) -> HashSet<u32> {
    let mut shown = HashSet::new();
    for line in 0..term.screen_lines() {
        let line = Line(i32::try_from(line).unwrap_or(i32::MAX));
        for column in 0..term.columns() {
            if let Some(link) = term.grid()[line][Column(column)].hyperlink() {
                shown.extend(layers::read(link.uri()).map(|layer| layer.id));
            }
        }
    }
    shown
}

/// The picture with `left` and `top` clear pixels before it: as large as before and cut off where `clip`, else
/// larger by them.
fn shifted(picture: &Picture, (left, top): (usize, usize), clip: bool) -> Picture {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let (wide, high) = if clip {
        (width, height)
    } else {
        (width + left, height + top)
    };
    let mut rgba = vec![0; wide * high * 4];
    let taken = width.min(wide.saturating_sub(left)) * 4;
    for row in 0..height.min(high.saturating_sub(top)) {
        let to = ((row + top) * wide + left) * 4;
        let from = row * width * 4;
        rgba[to..to + taken].copy_from_slice(&picture.rgba[from..from + taken]);
    }
    Picture {
        width: u32::try_from(wide).unwrap_or(u32::MAX),
        height: u32::try_from(high).unwrap_or(u32::MAX),
        rgba,
    }
}

/// Move what begins inside the first cell, as the sequence asked.
fn offset(put: &mut Put, cell: (u16, u16)) {
    let x = put.offset.0.min(u32::from(cell.0) - 1);
    let y = put.offset.1.min(u32::from(cell.1) - 1);
    if (x, y) == (0, 0) {
        return;
    }
    // Pixels of the screen as pixels of the picture, where the sequence says how large it is drawn.
    let scaled = |pixels: u32, size: u32, cells: Option<f32>, cell: u16| {
        cells.map_or(pixels as usize, |cells| {
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let scaled = (pixels as f32 * size as f32 / (cells * f32::from(cell))) as usize;
            scaled
        })
    };
    let by = (
        scaled(x, put.picture.width, put.wanted.columns, cell.0),
        scaled(y, put.picture.height, put.wanted.rows, cell.1),
    );
    let clip = put.wanted.columns.is_some() || put.wanted.rows.is_some();
    put.picture = Arc::new(shifted(&put.picture, by, clip));
}

/// Write the cells that a picture covers, from where the cursor is.
fn place<T: EventListener>(
    term: &mut Term<T>,
    parser: &mut Processor<StdSyncHandler>,
    gallery: &mut Gallery,
    mut put: Put,
    cell: (u16, u16),
    below: bool,
) {
    // Where the cursor is, is not known while the screen is held back.
    if parser.sync_timeout().sync_timeout().is_some() {
        parser.stop_sync(term);
    }
    offset(&mut put, cell);
    if put.unplaced {
        let (columns, rows) = cells(&put, cell, f32::from(u16::MAX));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (columns, rows) = (columns.ceil() as u16, rows.ceil() as u16);
        if let Some(kitty) = put.kitty {
            gallery.place_virtual(put.picture, columns.max(1), rows.max(1), kitty);
        }
        return;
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
    let (stay, kitty) = (put.stay, put.kitty);
    let id = gallery.place(put.picture, columns, rows, kitty);
    // The cursor is saved, to come back to it.
    if stay {
        parser.advance(term, b"\x1b7");
    }
    let next = format!("\x1bD\x1b[{}G", column + 1);
    let blank = " ".repeat(wide);
    for row in 0..high {
        if row > 0 {
            parser.advance(term, next.as_bytes());
        }
        let layer = Layer {
            id,
            line: u16::try_from(row).unwrap_or(u16::MAX),
            start: u16::try_from(column).unwrap_or(u16::MAX),
            z: kitty.map(|kitty| kitty.z),
        };
        if kitty.is_some() {
            // The text of the cells stays: the picture is over it or below it.
            let line = term.grid().cursor.point.line;
            let end = (column + wide).min(term.columns());
            for at in column..end {
                let cell = &mut term.grid_mut()[line][Column(at)];
                let uri = layers::added(cell.hyperlink().as_ref().map(Hyperlink::uri), layer);
                cell.set_hyperlink(Some(Hyperlink::new(Some(format!("i{id}r{row}")), uri)));
            }
        } else {
            let text = format!("\x1b]8;id=i{id}r{row};{SCHEME}{layer}\x1b\\{blank}\x1b]8;;\x1b\\");
            parser.advance(term, text.as_bytes());
        }
    }
    let mut text = String::new();
    if stay {
        text.push_str("\x1b8");
    } else if below {
        // As modern terminals do after Sixel: on its last row, where it starts.
        let _ = write!(text, "\x1b[{}G", column + 1);
    } else if kitty.is_some() {
        // Past the picture, as if it had been written.
        let _ = write!(text, "\x1b[{}G", column + wide + 1);
    }
    parser.advance(term, text.as_bytes());
}
