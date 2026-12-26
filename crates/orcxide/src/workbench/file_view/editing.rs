//! The operations of the editor beyond those of its text field, with the keys that Orca's editor has for them.

use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState, Rope};
use gpui_kit::*;

use super::super::Workbench;
use super::commands::{self, Edit, Selection};
use super::{Content, FileView, language};
use crate::i18n::trf;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        file_editing,
        [
            GoToLine,
            AddNextOccurrence,
            SelectAllOccurrences,
            ToggleLineComment,
            ToggleBlockComment,
            MoveLinesUp,
            MoveLinesDown,
            CopyLinesUp,
            CopyLinesDown,
            DeleteLines,
            InsertLineBelow,
            InsertLineAbove,
            GoToBracket,
            SelectLine,
            JoinLines,
            UndoCursor
        ]
    );
}
use keys::{
    AddNextOccurrence, CopyLinesDown, CopyLinesUp, DeleteLines, GoToBracket, GoToLine,
    InsertLineAbove, InsertLineBelow, JoinLines, MoveLinesDown, MoveLinesUp, SelectAllOccurrences,
    SelectLine, ToggleBlockComment, ToggleLineComment, UndoCursor,
};

/// Where the text of a file is edited: the text field within the view of a file.
const EDITOR: &str = "FileView > Input";

pub fn bind_keys(cx: &mut App) {
    super::navigate::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-g", GoToLine, Some(EDITOR)),
        KeyBinding::new("ctrl-d", AddNextOccurrence, Some(EDITOR)),
        KeyBinding::new("ctrl-shift-l", SelectAllOccurrences, Some(EDITOR)),
        KeyBinding::new("ctrl-/", ToggleLineComment, Some(EDITOR)),
        KeyBinding::new("alt-shift-a", ToggleBlockComment, Some(EDITOR)),
        KeyBinding::new("alt-up", MoveLinesUp, Some(EDITOR)),
        KeyBinding::new("alt-down", MoveLinesDown, Some(EDITOR)),
        KeyBinding::new("ctrl-alt-shift-up", CopyLinesUp, Some(EDITOR)),
        KeyBinding::new("ctrl-alt-shift-down", CopyLinesDown, Some(EDITOR)),
        KeyBinding::new("ctrl-shift-k", DeleteLines, Some(EDITOR)),
        // Before the window's: there Ctrl+L shows the right sidebar.
        KeyBinding::new("ctrl-l", SelectLine, Some(EDITOR)),
        // Monaco has a key for this on macOS only.
        KeyBinding::new("ctrl-j", JoinLines, Some(EDITOR)),
        KeyBinding::new("ctrl-u", UndoCursor, Some(EDITOR)),
        KeyBinding::new("ctrl-enter", InsertLineBelow, Some(EDITOR)),
        KeyBinding::new("ctrl-shift-enter", InsertLineAbove, Some(EDITOR)),
        KeyBinding::new("ctrl-shift-\\", GoToBracket, Some(EDITOR)),
        // With Shift, some keyboards report the character above the key.
        KeyBinding::new("ctrl-|", GoToBracket, Some(EDITOR)),
    ]);
}

/// The bar that asks for the line to go to.
pub(in crate::workbench) struct Goto {
    input: Entity<InputState>,
    _events: Subscription,
}

/// The most places of the cursor that are kept, as in Monaco.
const CURSORS: usize = 50;

/// Where the cursors of an editor have been since its text last changed.
#[derive(Default)]
pub(in crate::workbench) struct Cursors {
    text: Rope,
    now: Vec<Selection>,
    before: Vec<Vec<Selection>>,
}

impl Cursors {
    /// Take what the editor holds now.
    pub(in crate::workbench) fn note(&mut self, editor: &EditorState) {
        let selections = editor.selections();
        if *editor.text() != self.text {
            self.text = editor.text().clone();
            self.before.clear();
        } else if selections != self.now && !self.now.is_empty() {
            if self.before.len() == CURSORS {
                self.before.remove(0);
            }
            self.before.push(std::mem::take(&mut self.now));
        }
        self.now = selections;
    }

    /// Where the cursors were before.
    fn back(&mut self) -> Option<Vec<Selection>> {
        let selections = self.before.pop()?;
        self.now.clone_from(&selections);
        Some(selections)
    }
}

/// What a new text changes of the old one: the range of the old, and what takes its place.
fn difference<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut same = old[start..]
        .bytes()
        .rev()
        .zip(new[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - same) {
        same -= 1;
    }
    // A single character that is put in is taken for typing by the field, which would close a bracket.
    if new[start..new.len() - same].chars().count() == 1 {
        let after = new[new.len() - same..].chars().next();
        same -= after.map_or(0, char::len_utf8);
    }
    (start..old.len() - same, &new[start..new.len() - same])
}

impl Workbench {
    /// The editor of the file that is shown.
    fn editor_shown(&self) -> Option<(&FileView, Entity<EditorState>)> {
        let file = self.file()?;
        match &file.content {
            Content::Text { editor, .. } => Some((file, editor.clone())),
            _ => None,
        }
    }

    /// Remember where the cursors of the file that is shown are.
    pub(in crate::workbench) fn note_cursors(&mut self, cx: &App) {
        let Some((_, editor)) = self.editor_shown() else {
            return;
        };
        if let Some(file) = self.file_mut() {
            file.cursors.note(editor.read(cx));
        }
    }

    /// Put the cursors back where they were before they last moved.
    fn undo_cursor(&mut self, cx: &mut Context<Self>) {
        self.note_cursors(cx);
        let Some((_, editor)) = self.editor_shown() else {
            return;
        };
        let back = self.file_mut().and_then(|file| file.cursors.back());
        if let Some(back) = back {
            editor.update(cx, |editor, cx| editor.set_selections(back, cx));
        }
    }

    /// Change the text of the file that is shown as one step of undo.
    fn edit_lines(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        operation: impl FnOnce(&str, &[Selection], &str) -> Option<Edit>,
    ) {
        let Some((file, editor)) = self.editor_shown() else {
            return;
        };
        let name = file
            .path
            .file_name()
            .map_or_default(|n| n.to_string_lossy());
        let (old, selections) = {
            let editor = editor.read(cx);
            (editor.value().to_string(), editor.selections())
        };
        let language = language::detect(&name, &old);
        let Some(edit) = operation(&old, &selections, language) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.begin_undo_group();
            if edit.text != old {
                let (range, new) = difference(&old, &edit.text);
                editor.set_selected_range(range, cx);
                editor.replace(new.to_owned(), window, cx);
            }
            editor.set_selections(edit.selections, cx);
            editor.end_undo_group();
        });
    }

    /// Select the word at the cursor, or take the next place where the selection stands as one more.
    fn add_next_occurrence(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some((file, editor)) = self.editor_shown() else {
            return;
        };
        let (text, selections, cursor) = {
            let editor = editor.read(cx);
            (
                editor.value().to_string(),
                editor.selections(),
                editor.cursor(),
            )
        };
        let Some((first, _)) = selections.first().cloned() else {
            return;
        };
        let mut word = file.word == Some(first.clone());
        let mut chosen = first.clone();
        if first.is_empty() {
            let Some(found) = commands::word_at(&text, cursor) else {
                return;
            };
            (chosen, word) = (found.clone(), true);
            editor.update(cx, |editor, cx| editor.set_selected_range(found, cx));
        }
        let kept = word.then(|| chosen.clone());
        if let Some(file) = self.file_mut() {
            file.word = kept;
        }
        let Some((_, editor)) = self.editor_shown() else {
            return;
        };
        if all {
            let mut found = commands::occurrences(&text, &text[chosen.clone()], word);
            // The one that was selected stays the active one.
            found.sort_by_key(|range| *range != chosen);
            let found = found.into_iter().map(|range| (range, false)).collect();
            editor.update(cx, |editor, cx| editor.set_selections(found, cx));
        } else if !first.is_empty() {
            let selections = editor.read(cx).selections();
            let next = commands::next_occurrence(&text, &selections, chosen.end, word);
            if let Some(next) = next {
                editor.update(cx, |editor, cx| editor.add_selection(next, cx));
            }
        }
    }

    /// What the editor of the file that is shown holds.
    #[cfg(test)]
    pub(in crate::workbench) fn text_of_file(&self, cx: &App) -> String {
        self.editor_shown()
            .map_or_default(|(_, editor)| editor.read(cx).value().to_string())
    }

    fn go_to_bracket(&self, cx: &mut Context<Self>) {
        let Some((_, editor)) = self.editor_shown() else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let text = editor.value();
            if let Some(at) = commands::matching_bracket(&text, editor.cursor()) {
                editor.set_selected_range(at..at, cx);
            }
        });
    }

    /// Ask for the line to go to.
    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, editor)) = self.editor_shown() else {
            return;
        };
        if file.goto.is_none() {
            let lines = editor.read(cx).value().split('\n').count();
            let hint = trf(
                "Type a line number to go to (from 1 to {})",
                &[&lines.to_string()],
            );
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.go_to_typed(window, cx);
                }
            });
            if let Some(file) = self.file_mut() {
                file.goto = Some(Goto {
                    input,
                    _events: events,
                });
            }
        }
        if let Some(goto) = self.file().and_then(|file| file.goto.as_ref()) {
            goto.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn go_to_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self
            .file()
            .and_then(|file| file.goto.as_ref())
            .map(|goto| goto.input.read(cx).value().to_string());
        if let (Some(typed), Some((_, editor))) = (typed, self.editor_shown()) {
            editor.update(cx, |editor, cx| {
                if let Some(at) = commands::line_offset(&editor.value(), &typed) {
                    editor.set_selected_range(at..at, cx);
                }
            });
        }
        self.close_goto(window, cx);
    }

    fn close_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.file_mut() {
            file.goto = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn goto_bar(file: &FileView, cx: &Context<Self>) -> Option<Div> {
        let goto = file.goto.as_ref()?;
        Some(
            div()
                .debug_selector(|| "go-to-line".to_owned())
                .max_w(px(420.0))
                .px_2()
                .py_1()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_goto(window, cx);
                    }
                }))
                .child(Input::new(&goto.input).small().appearance(false)),
        )
    }

    /// What the view of a file does when these keys are pressed in its editor.
    pub(super) fn editing_actions(view: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        macro_rules! lines {
            ($view:expr, $action:ty, $operation:expr) => {
                $view.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.edit_lines(window, cx, $operation);
                }))
            };
        }
        let view = view
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| this.open_goto(window, cx)))
            .on_action(cx.listener(|this, _: &AddNextOccurrence, _, cx| {
                this.add_next_occurrence(false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAllOccurrences, _, cx| {
                this.add_next_occurrence(true, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToBracket, _, cx| this.go_to_bracket(cx)))
            .on_action(cx.listener(|this, _: &UndoCursor, _, cx| this.undo_cursor(cx)));
        let view = lines!(view, SelectLine, |text, at, _| Some(
            commands::select_lines(text, at)
        ));
        let view = lines!(view, JoinLines, |text, at, _| Some(commands::join_lines(
            text, at
        )));
        let view = lines!(view, ToggleLineComment, |text, at, language| {
            commands::comments(language).map(|with| commands::toggle_line_comment(text, at, with))
        });
        let view = lines!(view, ToggleBlockComment, |text, at, language| {
            commands::comments(language).map(|with| commands::toggle_block_comment(text, at, with))
        });
        let view = lines!(view, MoveLinesUp, |text, at, _| Some(commands::move_lines(
            text, at, false
        )));
        let view = lines!(view, MoveLinesDown, |text, at, _| Some(
            commands::move_lines(text, at, true)
        ));
        let view = lines!(view, CopyLinesUp, |text, at, _| Some(commands::copy_lines(
            text, at, false
        )));
        let view = lines!(view, CopyLinesDown, |text, at, _| Some(
            commands::copy_lines(text, at, true)
        ));
        let view = lines!(view, DeleteLines, |text, at, _| Some(
            commands::delete_lines(text, at)
        ));
        let view = lines!(view, InsertLineBelow, |text, at, _| Some(
            commands::insert_line(text, at, true)
        ));
        lines!(view, InsertLineAbove, |text, at, _| Some(
            commands::insert_line(text, at, false)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::difference;

    #[test]
    fn only_what_changed_is_replaced() {
        assert_eq!(difference("abc", "abXYc"), (2..2, "XY"));
        assert_eq!(difference("a\nb", "b\na"), (0..3, "b\na"));
        assert_eq!(difference("abc", "ac"), (1..2, ""));
        // Never one character alone.
        assert_eq!(difference("ac", "a(c"), (1..2, "(c"));
        assert_eq!(difference("é", "è"), (0..2, "è"));
    }
}
