// Editing the cells of a notebook and running them in a kernel, in the order and with the words of what is asked
// first, follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/notebook/document/useIpynbDocumentEditing.ts
//   src/renderer/src/components/editor/notebook/kernel/useIpynbCellExecution.ts
//   src/renderer/src/components/editor/notebook/kernel/ipynb-kernel-session.ts
//   src/renderer/src/components/editor/notebook/kernel/ipynb-kernel-store.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The notebook view of a tab. The text of the source editor stays the one truth: what is done to a cell is written
//! into it at once, so that saving, what is unsaved and what another program writes work as for any file.

mod kernel;
mod view;

use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::*;
use orcxide_core::notebook::{CellKind, NEW_NOTEBOOK, Notebook};

pub(super) use kernel::Session;

use super::{Content, FileView, language, preview::Preview};
use crate::layout::Id;
use crate::workbench::Workbench;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(notebook, [RunCell, RunCellAndNext]);
}
use keys::{RunCell, RunCellAndNext};

const CONTEXT: &str = "NotebookCell";

/// The keys of the editor of a cell, which go before those of any editor.
pub fn bind_keys(cx: &mut App) {
    let inside = Some("NotebookCell > Input");
    cx.bind_keys([
        KeyBinding::new("ctrl-enter", RunCell, inside),
        KeyBinding::new("shift-enter", RunCellAndNext, inside),
    ]);
}

/// The editor of one cell.
struct CellEditor {
    key: String,
    editor: Entity<EditorState>,
    _typed: Subscription,
}

#[derive(Default)]
pub(super) struct NotebookView {
    /// What the text of the file was read as, or why it is no notebook.
    parsed: Option<Result<Notebook, String>>,
    cells: Vec<CellEditor>,
    /// The Markdown cell whose source is shown.
    editing: Option<String>,
    session: Session,
}

impl NotebookView {
    fn book(&self) -> Option<&Notebook> {
        self.parsed.as_ref()?.as_ref().ok()
    }
}

/// The text that the notebook is read from: an empty file is a new notebook.
fn read_as(text: &str) -> &str {
    if text.trim().is_empty() {
        NEW_NOTEBOOK
    } else {
        text
    }
}

impl Workbench {
    /// The tab and its source editor, when the file of the tab is a notebook.
    fn notebook_file(&mut self, id: Id) -> Option<(&mut FileView, Entity<EditorState>)> {
        let file = self.files.iter_mut().find(|file| file.id == id)?;
        let Content::Text { editor, .. } = &file.content else {
            return None;
        };
        let editor = editor.clone();
        (Preview::of(&file.path) == Some(Preview::Notebook)).then_some((file, editor))
    }

    /// Read the cells of every notebook again where its text changed.
    pub(in crate::workbench) fn follow_notebooks(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<Id> = self.files.iter().map(|file| file.id).collect();
        for id in ids {
            self.sync_notebook(id, window, cx);
        }
    }

    pub(super) fn sync_notebook(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, source)) = self.notebook_file(id) else {
            return;
        };
        let value = source.read(cx).value();
        let text = read_as(&value);
        let view = file.notebook.get_or_insert_default();
        if view.book().is_some_and(|book| book.text() == text) {
            return;
        }
        let parsed = Notebook::parse(text);
        let mut before = std::mem::take(&mut view.cells);
        let mut cells = Vec::new();
        if let Ok(book) = &parsed {
            for (at, cell) in book.cells.iter().enumerate() {
                let key = book.key(at);
                // The editor of a cell stays, with its cursor and what can be undone.
                let kept = before
                    .iter()
                    .position(|old| old.key == key && *old.editor.read(cx).value() == *cell.source);
                cells.push(kept.map_or_else(
                    || Self::cell_editor(id, key.clone(), book, at, window, cx),
                    |found| before.swap_remove(found),
                ));
            }
        }
        let Some(view) = self
            .files
            .iter_mut()
            .find(|file| file.id == id)
            .and_then(|file| file.notebook.as_mut())
        else {
            return;
        };
        view.parsed = Some(parsed);
        view.cells = cells;
        cx.notify();
    }

    fn cell_editor(
        id: Id,
        key: String,
        book: &Notebook,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> CellEditor {
        let cell = &book.cells[at];
        // A file of that language, to find its colors by.
        let like = match cell.kind {
            CellKind::Code if book.language == "python" => "cell.py",
            CellKind::Code if book.language == "r" => "cell.r",
            CellKind::Code if book.language == "julia" => "cell.jl",
            CellKind::Markdown => "cell.md",
            CellKind::Code | CellKind::Raw => "cell.txt",
        };
        let grammar = language::grammar(language::detect(like, ""), like);
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(grammar)
                .line_number(false)
                .searchable(false)
                .soft_wrap(cell.kind != CellKind::Code)
                .default_value(cell.source.clone())
        });
        if !cell.editable {
            editor.update(cx, |editor, cx| editor.set_readonly(true, cx));
        }
        let typed = cx.subscribe_in(&editor, window, {
            let key = key.clone();
            move |this, editor, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = editor.read(cx).value();
                    this.cell_typed(id, &key, &value, window, cx);
                }
            }
        });
        CellEditor {
            key,
            editor,
            _typed: typed,
        }
    }

    /// Write what was typed in a cell into the text of the file.
    fn cell_typed(
        &mut self,
        id: Id,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((file, source)) = self.notebook_file(id) else {
            return;
        };
        let Some(view) = &mut file.notebook else {
            return;
        };
        // The source was changed by other means since the cells were read: read them first.
        let current = source.read(cx).value();
        let Some(book) = view.book().filter(|book| book.text() == read_as(&current)) else {
            self.sync_notebook(id, window, cx);
            return;
        };
        let Some(at) = book.position(key) else {
            return;
        };
        let text = book.set_source(at, value);
        if text == book.text() {
            return;
        }
        view.parsed = Some(Notebook::parse(&text));
        file.preview = false;
        source.update(cx, |source, cx| source.set_value(text, window, cx));
        cx.notify();
    }

    /// Do `change` to the notebook of a tab; it can be undone in the source.
    pub(super) fn change_notebook(
        &mut self,
        id: Id,
        change: impl FnOnce(&Notebook) -> String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_notebook(id, window, cx);
        let Some((file, source)) = self.notebook_file(id) else {
            return;
        };
        let Some(book) = file.notebook.as_ref().and_then(|view| view.book()) else {
            return;
        };
        let text = change(book);
        if text == book.text() {
            return;
        }
        file.preview = false;
        source.update(cx, |source, cx| source.replace_all(text, window, cx));
        self.sync_notebook(id, window, cx);
        cx.notify();
    }

    /// Show the source of a Markdown cell, with the keys in it; or show what it makes again.
    fn show_cell_source(
        &mut self,
        id: Id,
        key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self
            .files
            .iter_mut()
            .find(|file| file.id == id)
            .and_then(|file| file.notebook.as_mut())
        else {
            return;
        };
        let editor = view
            .cells
            .iter()
            .find(|cell| Some(&cell.key) == key.as_ref())
            .map(|cell| cell.editor.clone());
        view.editing = key;
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    /// The source editor of a cell, as tall as its lines.
    fn cell_source(cell: &CellEditor, cx: &App) -> Editor {
        let lines = cell.editor.read(cx).value().split('\n').count();
        let lines = u16::try_from(lines.min(2000)).unwrap_or(1);
        Editor::new(&cell.editor).h(px(f32::from(lines).mul_add(20., 14.)))
    }

    /// The text of the file of the notebook that is shown, for tests.
    #[cfg(test)]
    pub(in crate::workbench) fn notebook_text(&self, cx: &App) -> String {
        match self.file().map(|file| &file.content) {
            Some(Content::Text { editor, .. }) => editor.read(cx).value().to_string(),
            _ => String::new(),
        }
    }

    /// Type into the editor of a cell of the notebook that is shown, as a user does.
    #[cfg(test)]
    pub(in crate::workbench) fn type_in_cell(
        &self,
        at: usize,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.file().and_then(|file| file.notebook.as_ref());
        let editor = view.expect("a notebook").cells[at].editor.clone();
        editor.update(cx, |editor, cx| {
            editor.focus(window, cx);
            editor.insert(text.to_owned(), window, cx);
        });
    }
}
