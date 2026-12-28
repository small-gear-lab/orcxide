// The words for a binary file are those of Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/panel/EditorEditFileSurface.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The encoding of the file of a tab: how it is read, the one the user picks, and what stops a save.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::{
    Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Window, div, px,
};
use orcxide_core::text_encoding::{self, ENCODINGS, Form, Unmappable};

use super::{Content, FileView, LARGEST, LARGEST_NOTEBOOK, Preview};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::Workbench;

/// How the file of a tab is read.
#[derive(Clone, Copy)]
pub(super) enum How {
    /// In the encoding the user picked for it.
    Chosen(&'static str),
    Read(text_encoding::Reading),
}

/// A size above a megabyte, with one decimal, as Orca writes one that is over a limit.
#[allow(clippy::cast_precision_loss)]
fn file_size(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// The text of a file with `\n` for every line end, and how the file holds it.
pub(super) fn read_text(path: &Path, how: How) -> Result<(String, Form), String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    let largest = if Preview::of(path) == Some(Preview::Notebook) {
        LARGEST_NOTEBOOK
    } else {
        LARGEST
    };
    if size > largest {
        return Err(trf(
            "File too large: {} exceeds {} limit",
            &[&file_size(size), &file_size(largest)],
        ));
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    match how {
        How::Chosen(encoding) => text_encoding::decode_as(&bytes, encoding)
            .ok_or_else(|| trf("not a text in {}", &[text_encoding::label(encoding)])),
        How::Read(reading) => text_encoding::decode(&bytes, reading).ok_or_else(|| {
            if bytes.contains(&0) {
                tr("Binary file — cannot display").to_owned()
            } else {
                tr("not a text in UTF-8").to_owned()
            }
        }),
    }
}

/// Whether the file still holds the text that was read. A file that was written again with the same text, as with
/// other line ends, is taken over in `form`.
pub(super) fn still_holds(path: &Path, disk: &str, form: &mut Form) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    // The text decides, not the bytes of the form: those of a text that was put back after a restart may be of
    // what was written since.
    match text_encoding::decode_as(&bytes, form.encoding) {
        Some((text, now)) if text == disk => {
            *form = now;
            true
        }
        _ => false,
    }
}

/// What is on disk now, for a save that replaces it: the tab keeps its own encoding, whatever the file is in.
pub(super) fn read_keeping(path: &Path, form: &Form) -> Option<(String, Form)> {
    let bytes = fs::read(path).ok()?;
    Some(
        text_encoding::decode_as(&bytes, form.encoding)
            // None of its lines is kept then.
            .unwrap_or_else(|| {
                let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
                (text, Form::new(form.encoding, form.bom))
            }),
    )
}

/// Put the line end that a save adds in the editor too, where the cursor and the view stay.
pub(in crate::workbench) fn append_line_end(
    editor: &Entity<EditorState>,
    ended: &str,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    editor.update(cx, |editor, cx| {
        let (at, scrolled) = (editor.cursor(), editor.scroll_offset());
        editor.replace_all(ended.to_owned(), window, cx);
        editor.set_selected_range(at..at, cx);
        editor.set_scroll_offset(scrolled, cx);
    });
}

/// Why a save was not made.
pub(in crate::workbench) fn cannot_hold(lost: Unmappable, form: &Form) -> String {
    trf(
        "Not saved: {} cannot hold “{}”, in line {}",
        &[
            text_encoding::label(form.encoding),
            &lost.character.to_string(),
            &lost.line.to_string(),
        ],
    )
}

impl Workbench {
    pub(super) fn how_to_read(&self, path: &Path) -> How {
        self.editing.encodings.get(path).map_or_else(
            || How::Read(self.editing.config.reading()),
            |&encoding| How::Chosen(encoding),
        )
    }

    pub(super) fn how_to_read_tab(&self, id: Id) -> Option<How> {
        let file = self.files.iter().find(|file| file.id == id)?;
        Some(self.how_to_read(&file.path))
    }

    /// Read the file of a tab again in another encoding. What was typed is not thrown away for that.
    pub(in crate::workbench) fn reopen_in(
        &mut self,
        id: Id,
        encoding: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        if file.unsaved(cx) {
            file.said = Some(tr("Save or reload the file before changing its encoding").into());
            cx.notify();
            return;
        }
        let path: PathBuf = file.path.clone();
        self.editing.encodings.insert(path, encoding);
        self.reload_file(id, window, cx);
    }

    /// The encoding of a text, which is picked from a menu.
    pub(super) fn encoding_button(file: &FileView, cx: &Context<Self>) -> Option<impl IntoElement> {
        let now = match &file.content {
            Content::Text { form, .. } => Some(form.encoding),
            // It may be a text in an encoding that was not guessed.
            Content::Other(_) => None,
            Content::Image { .. } | Content::Pages(_) | Content::Media(_) => return None,
        };
        let workbench = cx.weak_entity();
        let id = file.id;
        Some(
            Button::new(("encoding", id))
                .debug_selector(|| "encoding".to_owned())
                .label(now.map_or_else(|| tr("File encoding"), text_encoding::label))
                .ghost()
                .xsmall()
                .dropdown_menu(move |menu, _, _| {
                    let menu = menu.scrollable(true).max_h(px(320.0)).min_w(px(220.0));
                    ENCODINGS.iter().fold(menu, |menu, &(encoding, label)| {
                        let workbench = workbench.clone();
                        let item = PopupMenuItem::new(label).checked(now == Some(encoding));
                        menu.item(item.on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.reopen_in(id, encoding, window, cx);
                            });
                        }))
                    })
                }),
        )
    }

    /// The menu of the settings with every encoding.
    pub(in crate::workbench) fn encoding_control(
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let chosen = text_encoding::known(&config.editor.file_encoding);
        let button = Button::new("file-encoding")
            .debug_selector(|| "file-encoding".to_owned())
            .outline()
            .small()
            .label(text_encoding::label(chosen))
            .dropdown_caret(true);
        if fixed {
            return div().child(button);
        }
        let workbench = cx.weak_entity();
        div().child(button.dropdown_menu(move |menu, _, _| {
            let menu = menu.scrollable(true).max_h(px(320.0)).min_w(px(220.0));
            ENCODINGS.iter().fold(menu, |menu, &(encoding, label)| {
                let workbench = workbench.clone();
                let item = PopupMenuItem::new(label).checked(encoding == chosen);
                menu.item(item.on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.put_setting("editor.file_encoding", Some(encoding.into()), window, cx);
                    });
                }))
            })
        }))
    }
}
