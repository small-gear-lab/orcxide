//! The conflicts of a file in its editor: coloured, walked through and resolved.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, LineDecoration, LineDecorationProvider, Position};
use gpui_kit::*;
use orcxide_core::conflict_markers::{Conflict, Keep, at_line, conflicts, neighbour, resolve};

use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// The colours of the conflicts of one text.
struct Marks(Vec<Conflict>);

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let theme = cx.theme();
        let marker = theme.warning.opacity(0.35);
        let current = theme.success.opacity(0.18);
        let base = theme.muted_foreground.opacity(0.15);
        let incoming = theme.info.opacity(0.18);
        let colour = |conflict: &Conflict, row: usize| {
            let ours = conflict.base.unwrap_or(conflict.separator);
            if row == conflict.start
                || row == ours
                || row == conflict.separator
                || row == conflict.end
            {
                marker
            } else if row < ours {
                current
            } else if row < conflict.separator {
                base
            } else {
                incoming
            }
        };
        self.0
            .iter()
            .flat_map(|conflict| {
                let shown = conflict.start.max(rows.start)..(conflict.end + 1).min(rows.end);
                shown
                    .map(move |row| LineDecoration::new(row).with_background(colour(conflict, row)))
            })
            .collect()
    }
}

/// Keep the conflicts of `editor` coloured as long as it lives.
pub(super) fn follow(editor: &Entity<EditorState>, cx: &mut Context<Workbench>) {
    let marks = editor.update(cx, |editor, cx| {
        let found = Marks(conflicts(&editor.value()));
        editor.create_line_decorations_collection(Rc::new(found), cx)
    });
    let mut seen = editor.read(cx).value();
    cx.observe(editor, move |_, editor, cx| {
        let text = editor.read(cx).value();
        if text != seen {
            marks.set_provider(Rc::new(Marks(conflicts(&text))), cx);
            seen = text;
            cx.notify();
        }
    })
    .detach();
}

impl Workbench {
    /// Put the cursor on the next or the previous conflict.
    fn step_conflict(
        editor: &Entity<EditorState>,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        editor.update(cx, |editor, cx| {
            let found = conflicts(&editor.value());
            let line = editor.cursor_position().line as usize;
            if let Some(to) = neighbour(&found, line, forward) {
                let line = u32::try_from(found[to].start).unwrap_or(u32::MAX);
                editor.set_cursor_position(Position::new(line, 0), window, cx);
            }
        });
        cx.notify();
    }

    /// Resolve the conflict the cursor stands for; Undo brings the markers back.
    fn keep_of_conflict(
        editor: &Entity<EditorState>,
        keep: Keep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        editor.update(cx, |editor, cx| {
            let text = editor.value();
            let found = conflicts(&text);
            let line = editor.cursor_position().line as usize;
            if let Some(at) = at_line(&found, line) {
                let (range, kept) = resolve(&text, found[at], keep);
                let start = range.start;
                editor.set_selected_range(range, cx);
                editor.replace(kept, window, cx);
                editor.set_selected_range(start..start, cx);
                editor.focus(window, cx);
            }
        });
        cx.notify();
    }

    /// The bar over an editor whose text has conflicts.
    pub(in crate::workbench) fn conflict_bar(
        editor: &Entity<EditorState>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let state = editor.read(cx);
        let found = conflicts(&state.value());
        let at = at_line(&found, state.cursor_position().line as usize)?;
        let step = |name: &'static str, label: &'static str, forward: bool| {
            let editor = editor.clone();
            button(name, tr(label), false, cx)
                .debug_selector(move || name.to_owned())
                .on_click(cx.listener(move |_, _, window, cx| {
                    Self::step_conflict(&editor, forward, window, cx);
                }))
        };
        let keep = |name: &'static str, label: &'static str, keep: Keep| {
            let editor = editor.clone();
            button(name, tr(label), false, cx)
                .debug_selector(move || name.to_owned())
                .on_click(cx.listener(move |_, _, window, cx| {
                    Self::keep_of_conflict(&editor, keep, window, cx);
                }))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(format!("{} / {}", at + 1, found.len()))
                .child(step("previous-conflict", "Previous conflict", false))
                .child(step("next-conflict", "Next conflict", true))
                .child(keep(
                    "accept-current",
                    "Accept Current Change",
                    Keep::Current,
                ))
                .child(keep(
                    "accept-incoming",
                    "Accept Incoming Change",
                    Keep::Incoming,
                ))
                .child(keep("accept-both", "Accept Both Changes", Keep::Both)),
        )
    }
}
