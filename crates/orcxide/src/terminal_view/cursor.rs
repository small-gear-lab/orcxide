// The shapes of the cursor, and that only a block is outlined when the pane has no focus, follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/lib/pane-manager/pane-terminal-options.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The cursor: its shape, and its blinking.

use std::time::Duration;

use gpui_kit::*;
use orcxide_terminal::{Cursor, Options, Snapshot};

use super::TerminalView;
use crate::config::{CursorStyle, TerminalConfig};

/// How long the cursor is shown, and then hidden, as in xterm.js.
const BLINK: Duration = Duration::from_millis(600);

/// What the settings say, as the session takes it.
pub(super) fn options(settings: &TerminalConfig) -> Options {
    Options {
        scrollback: settings.rows() as usize,
        cursor: match settings.cursor_style {
            CursorStyle::Bar => Cursor::Bar,
            CursorStyle::Block => Cursor::Block,
            CursorStyle::Underline => Cursor::Underline,
        },
        blink: settings.cursor_blink,
        word_separators: settings.word_separators.clone(),
        images: settings.inline_images,
        scroll_on_input: settings.scroll_on_input,
    }
}

/// Where the blinking of the cursor is.
#[derive(Default)]
pub(super) struct Blink {
    /// The cursor is in the dark half.
    off: bool,
    /// Turns it off and on, while it blinks.
    task: Option<Task<()>>,
}

/// The cursor as it is drawn in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Caret {
    pub(super) shape: Cursor,
    /// A block in a pane without the focus.
    pub(super) outline: bool,
    opacity: f32,
}

impl Caret {
    /// The cursor of a look at the screen from elsewhere, which does not blink.
    pub(super) const fn steady(shape: Cursor, focused: bool, opacity: f32) -> Self {
        Self {
            shape,
            outline: !focused && matches!(shape, Cursor::Block),
            opacity,
        }
    }

    /// It fills its cell, so that the character on it is drawn in the other color.
    pub(super) fn covers(self) -> bool {
        self.shape == Cursor::Block && !self.outline && self.opacity > 0.0
    }

    pub(super) fn paint(self, cell: Bounds<Pixels>, color: u32, window: &mut Window) {
        let mut color: Hsla = rgb(color).into();
        color.a = self.opacity;
        let one = px(1.0);
        match self.shape {
            Cursor::Block if self.outline => {
                window.paint_quad(outline(cell, color, BorderStyle::Solid));
            }
            Cursor::Block => window.paint_quad(fill(cell, color)),
            Cursor::Bar => {
                let bar = Bounds::new(cell.origin, size(one, cell.size.height));
                window.paint_quad(fill(bar, color));
            }
            Cursor::Underline => {
                let line = Bounds::new(
                    point(cell.left(), cell.bottom() - one),
                    size(cell.size.width, one),
                );
                window.paint_quad(fill(line, color));
            }
        }
    }
}

impl TerminalView {
    /// The cursor of this frame, and the blinking that goes on while the pane has the focus.
    pub(super) fn caret(
        &mut self,
        snapshot: &Snapshot,
        focused: bool,
        cx: &Context<Self>,
    ) -> Option<Caret> {
        snapshot.cursor?;
        if !(focused && snapshot.blinks) {
            self.blink = Blink::default();
        } else if self.blink.task.is_none() {
            self.blink.task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(BLINK).await;
                    let turned = this.update(cx, |this, cx| {
                        this.blink.off = !this.blink.off;
                        cx.notify();
                    });
                    if turned.is_err() {
                        break;
                    }
                }
            }));
        }
        (!self.blink.off).then(|| Caret {
            shape: snapshot.shape,
            outline: !focused && snapshot.shape == Cursor::Block,
            opacity: self.settings.cursor_opacity,
        })
    }

    /// Show the cursor at once, as it does when a key is pressed, and blink from there.
    pub(super) fn show_cursor(&mut self, cx: &mut Context<Self>) {
        self.blink = Blink::default();
        cx.notify();
    }
}
