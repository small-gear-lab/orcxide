//! A look at the screen of a terminal from elsewhere, drawn small.
//!
//! It shows the colors, the cursor and what is being composed, and leaves the size of the terminal as it is.

use gpui_kit::*;

use super::{Frame, TerminalView, cursor::Caret, paint_screen};

impl TerminalView {
    /// The screen in letters `height` points high, which takes what `focus` is given from the input method.
    pub fn mirror(
        view: &Entity<Self>,
        focus: FocusHandle,
        height: f32,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let this = view.read(cx);
        let session = this.session.as_ref()?;
        let grid = session.size();
        let style = this.cell_font(height, cx);
        let text = cx.text_system();
        let font = text.resolve_font(&style.font);
        let width = text
            .em_advance(font, style.size)
            .unwrap_or_else(|_| style.size * 0.6);
        let natural = text.ascent(font, style.size) + text.descent(font, style.size).abs();
        let cell = size(width, px(f32::from(natural).ceil()));
        let view = view.clone();
        let painted = canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
                let focused = focus.is_focused(window);
                let this = view.read(cx);
                let Some(session) = &this.session else {
                    return;
                };
                let palette = this.palette(cx);
                let snapshot = session.snapshot_in(&palette);
                let caret = snapshot
                    .cursor
                    .map(|_| Caret::steady(snapshot.shape, focused, this.settings.cursor_opacity));
                let frame = Frame {
                    palette,
                    caret,
                    preedit: this.preedit.clone(),
                    pictures: Vec::new(),
                    snapshot,
                };
                let background = rgb(frame.palette.background().to_u32());
                window.paint_quad(fill(bounds, background));
                paint_screen(&frame, bounds.origin, cell, &style, window, cx);
            },
        );
        Some(
            painted
                .w(cell.width * f32::from(grid.columns))
                .h(cell.height * f32::from(grid.rows))
                .flex_none(),
        )
    }
}
