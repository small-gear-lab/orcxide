//! The conflicts of a file in its editor: coloured and walked through, as in Orca.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    EditorState, LineDecoration, LineDecorationProvider, Position, Rope,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::*;
use orcxide_core::conflict_markers::{Conflict, at_line, conflicts, neighbour};

use super::rope::unchanged;
use crate::i18n::tr;
use crate::workbench::Workbench;

/// The colours of the conflicts of one text.
struct Marks(Rc<[Conflict]>);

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

/// A text, and the conflicts in it.
type Looked = (Rope, Rc<[Conflict]>);

/// What was found in the text of each editor, and that text. The bar over an editor asks at every frame.
#[derive(Default)]
struct Found(RefCell<HashMap<EntityId, Looked>>);

impl Global for Found {}

/// Whether a line of `text` may start a conflict. Without copying it, which most texts need not be.
fn has_opening(text: &Rope) -> bool {
    const OPENING: &str = "<<<<<<<";
    // How many `<` ended what was looked at, as one run of them may stand in two chunks.
    let mut run = 0;
    text.chunks().any(|chunk| {
        let leading = chunk.len() - chunk.trim_start_matches('<').len();
        let found = run + leading >= OPENING.len() || chunk.contains(OPENING);
        let trailing = chunk.len() - chunk.trim_end_matches('<').len();
        run = if leading == chunk.len() {
            run + leading
        } else {
            trailing
        };
        found
    })
}

/// The conflicts of `text`. It is copied only when it may have one.
fn find(text: &Rope) -> Vec<Conflict> {
    if has_opening(text) {
        conflicts(&text.to_string())
    } else {
        Vec::new()
    }
}

/// Keep what was found in `text`, that of the editor `id`.
fn keep(id: EntityId, text: Rope, found: Rc<[Conflict]>, cx: &App) {
    if let Some(all) = cx.try_global::<Found>() {
        all.0.borrow_mut().insert(id, (text, found));
    }
}

/// The conflicts of the text of `editor`, which are looked for once for each text. Those of a large text are looked
/// for aside, and are those of a moment ago until that is done.
fn of(editor: &Entity<EditorState>, cx: &App) -> Rc<[Conflict]> {
    let text = editor.read(cx).text();
    let found = cx.try_global::<Found>();
    let known = found.and_then(|found| {
        let known = found.0.borrow();
        let (seen, conflicts) = known.get(&editor.entity_id())?;
        (unchanged(seen, text) || super::is_large(text.len())).then(|| conflicts.clone())
    });
    known.unwrap_or_else(|| {
        let now: Rc<[Conflict]> = find(text).into();
        keep(editor.entity_id(), text.clone(), now.clone(), cx);
        now
    })
}

/// Keep the conflicts of `editor` coloured as long as it lives.
pub(super) fn follow(editor: &Entity<EditorState>, cx: &mut Context<Workbench>) {
    cx.default_global::<Found>();
    let found = Marks(of(editor, cx));
    let marks = Rc::new(editor.update(cx, |editor, cx| {
        editor.create_line_decorations_collection(Rc::new(found), cx)
    }));
    // This is told of every move of the cursor too.
    let mut seen = editor.read(cx).text().clone();
    // Looking through a large text, which a newer one puts an end to.
    let mut looking = None;
    cx.observe(editor, move |_, editor, cx| {
        let text = editor.read(cx).text();
        if unchanged(text, &seen) {
            return;
        }
        seen = text.clone();
        if !super::is_large(seen.len()) {
            marks.set_provider(Rc::new(Marks(of(&editor, cx))), cx);
            cx.notify();
            return;
        }
        let text = seen.clone();
        let finding = cx.background_spawn({
            let text = text.clone();
            async move { find(&text) }
        });
        let marks = marks.clone();
        let editor = editor.entity_id();
        drop(looking.replace(cx.spawn(async move |this, cx| {
            let found: Rc<[Conflict]> = finding.await.into();
            let _ = this.update(cx, |_, cx| {
                keep(editor, text, found.clone(), cx);
                marks.set_provider(Rc::new(Marks(found)), cx);
                cx.notify();
            });
        })));
    })
    .detach();
    let gone = editor.entity_id();
    cx.observe_release(editor, move |_, _, cx| {
        cx.default_global::<Found>().0.borrow_mut().remove(&gone);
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
        let found = of(editor, cx);
        editor.update(cx, |editor, cx| {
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
        let found = of(editor, cx);
        let state = editor.read(cx);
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

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;

    use super::has_opening;

    #[test]
    fn a_marker_is_found_wherever_the_chunks_of_the_rope_end() {
        for before in (0..4_000).step_by(7) {
            let text = format!(
                "{}\n<<<<<<< HEAD\n{}",
                "a".repeat(before),
                "b\n".repeat(2_000)
            );
            assert!(has_opening(&Rope::from(text.as_str())), "{before}");
        }
        assert!(!has_opening(&Rope::from(
            "<<<<<< six\n".repeat(1_000).as_str()
        )));
    }
}
