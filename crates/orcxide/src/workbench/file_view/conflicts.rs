//! The conflicts of a file in its editor: coloured and walked through, as in Orca.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, LineDecoration, LineDecorationProvider, Position};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::*;
use orcxide_core::conflict_markers::{Conflict, at_line, conflicts, neighbour};

use crate::i18n::tr;
use crate::workbench::Workbench;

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
    // Kept as a rope, which is not copied: this is told of every move of the cursor too.
    let mut seen = editor.read(cx).text().clone();
    cx.observe(editor, move |_, editor, cx| {
        if *editor.read(cx).text() != seen {
            let text = editor.read(cx).value();
            marks.set_provider(Rc::new(Marks(conflicts(&text))), cx);
            seen = editor.read(cx).text().clone();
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

    /// The bar over an editor whose text has conflicts.
    pub(in crate::workbench) fn conflict_bar(
        editor: &Entity<EditorState>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let state = editor.read(cx);
        let found = conflicts(&state.value());
        let at = at_line(&found, state.cursor_position().line as usize)?;
        let step = |name: &'static str, icon: IconName, label: &'static str, forward: bool| {
            let editor = editor.clone();
            Button::new(name)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(label))
                .debug_selector(move || name.to_owned())
                .on_click(cx.listener(move |_, _, window, cx| {
                    Self::step_conflict(&editor, forward, window, cx);
                }))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(format!("{} / {}", at + 1, found.len()))
                .child(step(
                    "previous-conflict",
                    IconName::ChevronUp,
                    "Previous conflict",
                    false,
                ))
                .child(step(
                    "next-conflict",
                    IconName::ChevronDown,
                    "Next conflict",
                    true,
                )),
        )
    }
}
