//! The emulator, with what kitty's protocol put left where text is written or a line is erased, as in Orca: there a
//! picture is not part of the cells it covers. Erasing the screen takes it.

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Flags, Hyperlink};
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink as Link,
    KeyboardModes, KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode,
    Rgb, ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode, cursor_icon::CursorIcon,
};

use crate::layers;

pub struct Keeping<'a, T>(pub &'a mut Term<T>);

/// Cells with the pictures they keep.
type Held = Vec<(Line, Column, Hyperlink)>;

impl<T: EventListener> Keeping<'_, T> {
    /// What the cells of `line` from `from` up to `to` keep.
    fn held(&self, line: Line, from: usize, to: usize) -> Held {
        let cells = &self.0.grid()[line];
        (from..to.min(self.0.columns()))
            .filter_map(|column| {
                let shown = cells[Column(column)].hyperlink()?;
                let uri = layers::kept(shown.uri())?;
                let id = shown.id().to_owned();
                Some((line, Column(column), Hyperlink::new(Some(id), uri)))
            })
            .collect()
    }

    fn give_back(&mut self, held: Held) {
        for (line, column, link) in held {
            let cell = &mut self.0.grid_mut()[line][column];
            // What the text links to is its own.
            if cell.hyperlink().is_none() {
                cell.set_hyperlink(Some(link));
            }
        }
    }
}

macro_rules! pass {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $kind),*) {
            Handler::$name(self.0, $($arg),*);
        })*
    };
}

impl<T: EventListener> Handler for Keeping<'_, T> {
    fn input(&mut self, c: char) {
        let cursor = &self.0.grid().cursor;
        let (mut line, mut column) = (cursor.point.line, cursor.point.column.0);
        if cursor.input_needs_wrap {
            // The next line, which is new and holds nothing where the screen is scrolled for it.
            column = 0;
            if usize::try_from(line.0).is_ok_and(|line| line + 1 < self.0.screen_lines()) {
                line += 1;
            } else {
                Handler::input(self.0, c);
                return;
            }
        }
        // Two cells, for a wide character.
        let held = self.held(line, column, column + 2);
        Handler::input(self.0, c);
        let cursor = &self.0.grid().cursor;
        let written = cursor.point.line == line;
        let end = if cursor.input_needs_wrap {
            self.0.columns()
        } else {
            cursor.point.column.0
        };
        let held = held
            .into_iter()
            .filter(|&(_, at, _)| {
                written
                    && (at.0 < end
                        || self.0.grid()[line][at]
                            .flags
                            .contains(Flags::WIDE_CHAR_SPACER))
            })
            .collect();
        self.give_back(held);
    }

    fn erase_chars(&mut self, count: usize) {
        let at = self.0.grid().cursor.point;
        let held = self.held(at.line, at.column.0, at.column.0.saturating_add(count));
        Handler::erase_chars(self.0, count);
        self.give_back(held);
    }

    fn clear_line(&mut self, mode: LineClearMode) {
        let held = self.held(self.0.grid().cursor.point.line, 0, self.0.columns());
        Handler::clear_line(self.0, mode);
        self.give_back(held);
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        // The line of the cursor keeps its picture unless it is erased from its first column, as in Orca.
        let at = self.0.grid().cursor.point;
        let keeps = match mode {
            ClearMode::Below => at.column.0 > 0,
            ClearMode::Above => true,
            _ => false,
        };
        let held = if keeps {
            self.held(at.line, 0, self.0.columns())
        } else {
            Vec::new()
        };
        Handler::clear_screen(self.0, mode);
        self.give_back(held);
    }

    pass! {
        set_title(title: Option<String>);
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);
        goto(line: i32, column: usize);
        goto_line(line: i32);
        goto_col(column: usize);
        insert_blank(count: usize);
        move_up(rows: usize);
        move_down(rows: usize);
        identify_terminal(intermediate: Option<char>);
        device_status(which: usize);
        move_forward(columns: usize);
        move_backward(columns: usize);
        move_down_and_cr(rows: usize);
        move_up_and_cr(rows: usize);
        put_tab(count: u16);
        backspace();
        carriage_return();
        linefeed();
        bell();
        substitute();
        newline();
        set_horizontal_tabstop();
        scroll_up(rows: usize);
        scroll_down(rows: usize);
        insert_blank_lines(count: usize);
        delete_lines(count: usize);
        delete_chars(count: usize);
        move_backward_tabs(count: u16);
        move_forward_tabs(count: u16);
        save_cursor_position();
        restore_cursor_position();
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        reset_state();
        reverse_index();
        terminal_attribute(attribute: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        report_mode(mode: Mode);
        set_private_mode(mode: PrivateMode);
        unset_private_mode(mode: PrivateMode);
        report_private_mode(mode: PrivateMode);
        set_scrolling_region(top: usize, bottom: Option<usize>);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        set_color(index: usize, color: Rgb);
        dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
        reset_color(index: usize);
        clipboard_store(clipboard: u8, data: &[u8]);
        clipboard_load(clipboard: u8, terminator: &str);
        decaln();
        push_title();
        pop_title();
        text_area_size_pixels();
        text_area_size_chars();
        set_hyperlink(link: Option<Link>);
        set_mouse_cursor_icon(icon: CursorIcon);
        report_keyboard_mode();
        push_keyboard_mode(mode: KeyboardModes);
        pop_keyboard_modes(count: u16);
        set_keyboard_mode(mode: KeyboardModes, behavior: KeyboardModesApplyBehavior);
        set_modify_other_keys(mode: ModifyOtherKeys);
        report_modify_other_keys();
        set_scp(path: ScpCharPath, update: ScpUpdateMode);
    }
}
