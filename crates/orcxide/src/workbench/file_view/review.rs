// Notes on a Markdown preview, what they quote and how they are listed follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/editor/markdown-preview/review/use-markdown-preview-annotation-renderers.tsx
//   src/renderer/src/components/editor/markdown-preview/review/MarkdownPreviewReviewToolbar.tsx
//   src/renderer/src/lib/editor/markdown/review-notes/markdown-review-notes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Notes on a block of a Markdown preview. They are kept and handed to the agent as the notes on changes are.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{ReviewNote, markdown_excerpt};

use super::super::Workbench;
use crate::i18n::tr;
use crate::layout::Id;

/// The number of the line that byte `offset` of `text` is on, from 1.
fn line_of(text: &str, offset: usize) -> u32 {
    let ends = text[..offset].matches('\n').count();
    u32::try_from(ends + 1).unwrap_or(u32::MAX)
}

impl Workbench {
    /// The workspace of a file and its path there, while notes on Markdown are on.
    pub(super) fn noted_file(&self, id: Id, cx: &App) -> Option<(PathBuf, String)> {
        if !self.editing.config.markdown_review_notes {
            return None;
        }
        let file = self.files.iter().find(|file| file.id == id)?;
        // The directory that the notes on its changes are kept under.
        let workspace = file
            .workspace
            .as_ref()
            .or_else(|| self.workspace().path.as_ref());
        let directory = workspace
            .map(|workspace| self.changes_directory(workspace))
            .or_else(|| self.active_view()?.read(cx).working_directory())?;
        let path = file
            .path
            .strip_prefix(&directory)
            .ok()?
            .to_str()?
            .to_owned();
        Some((directory, path))
    }

    /// The preview with its menu: "Add note" is on the block that was pressed.
    pub(super) fn with_note_menu(
        id: Id,
        preview: Stateful<Div>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let at = Rc::new(Cell::new(Point::default()));
        let pressed = Rc::clone(&at);
        let workbench = cx.weak_entity();
        preview
            .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, _| {
                pressed.set(event.position);
            })
            .context_menu(move |menu, _, _| {
                let (at, workbench) = (Rc::clone(&at), workbench.clone());
                menu.item(
                    PopupMenuItem::new(tr("Add note")).on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.note_on_block(id, at.get(), window, cx);
                        });
                    }),
                )
            })
    }

    /// Start a note on the block of the preview that is under `point`.
    pub(in crate::workbench) fn note_on_block(
        &mut self,
        id: Id,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((directory, path)) = self.noted_file(id, cx) else {
            return;
        };
        let Some((text, block, _)) = self.block_under(id, point, cx) else {
            return;
        };
        let Some(said) = text.get(block.clone()) else {
            return;
        };
        let start = line_of(&text, block.start);
        let end = line_of(&text, block.start + said.trim_end().len());
        let note = ReviewNote {
            id: 0,
            path,
            start_line: (start != end).then_some(start),
            line: end,
            removed: false,
            body: String::new(),
            markdown: Some(markdown_excerpt(&text, start, end)),
        };
        self.open_note(directory, note, String::new(), window, cx);
    }

    /// The notes on the file of `id`, under its preview, and the field of one that is being written.
    pub(super) fn preview_notes(&self, id: Id, cx: &Context<Self>) -> Option<Div> {
        let (directory, path) = self.noted_file(id, cx)?;
        let notes = self.notes.by.get(&directory).into_iter().flatten();
        let notes: Vec<ReviewNote> = notes
            .filter(|note| note.markdown.is_some() && note.path == path)
            .cloned()
            .collect();
        let writing = self.diff.writing.as_ref().is_some_and(|writing| {
            writing.directory == directory
                && writing.note.markdown.is_some()
                && writing.note.path == path
        });
        if notes.is_empty() && !writing {
            return None;
        }
        // Why they were not sent is said here too.
        let problem = self.diff.problem.clone().filter(|_| !notes.is_empty());
        Some(
            div()
                .debug_selector(|| "preview-notes".to_owned())
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .text_xs()
                .children(Self::rows_of(&directory, notes, cx))
                .children(problem.map(|why| div().text_color(cx.theme().danger).child(why)))
                .children(self.note_field(cx).filter(|_| writing)),
        )
    }
}
