//! What a press of the right button on the number of a line offers.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/editor/monaco/MonacoGutterContextMenu.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::input::{EditorState, GutterColumn, InputHit, InputHitArea, RopeExt as _};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{AppContext as _, ClipboardItem, Context, Div, InteractiveElement as _, Stateful};

use super::{Content, FileView};
use crate::i18n::tr;
use crate::workbench::Workbench;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        gutter,
        [CopyPathToLine, CopyRelativePathToLine, CopyRemoteUrlToLine]
    );
}
pub(super) use keys::{CopyPathToLine, CopyRelativePathToLine, CopyRemoteUrlToLine};

/// The number of the line whose number was pressed, from 1.
pub(super) type Pressed = Rc<Cell<usize>>;

/// The menu of the gutter, where the press was on the number of a line; else `menu` as it was.
pub(super) fn menu(
    menu: NativeMenu,
    state: &EditorState,
    pressed: &Pressed,
) -> Result<NativeMenu, NativeMenu> {
    let Some(InputHit {
        area:
            InputHitArea::Gutter {
                column: Some(GutterColumn::LineNumbers),
                ..
            },
        row: Some(row),
        ..
    }) = state.context_menu_hit()
    else {
        return Err(menu);
    };
    pressed.set(row + 1);
    let menu = menu
        .menu(tr("Copy Path to Line"), Box::new(CopyPathToLine))
        .menu(
            tr("Copy Rel. Path to Line"),
            Box::new(CopyRelativePathToLine),
        )
        .menu(tr("Copy Remote URL"), Box::new(CopyRemoteUrlToLine));
    Ok(menu)
}

/// What is copied of the line.
#[derive(Clone, Copy)]
enum Copied {
    Path,
    Relative,
    Remote,
}

impl Workbench {
    /// Have the items of the gutter done where the keys are in `view`.
    pub(super) fn gutter_actions(view: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        view.on_action(cx.listener(|this, _: &CopyPathToLine, _, cx| {
            this.copy_of_line(Copied::Path, cx);
        }))
        .on_action(cx.listener(|this, _: &CopyRelativePathToLine, _, cx| {
            this.copy_of_line(Copied::Relative, cx);
        }))
        .on_action(cx.listener(|this, _: &CopyRemoteUrlToLine, _, cx| {
            this.copy_of_line(Copied::Remote, cx);
        }))
    }

    fn copy_of_line(&self, what: Copied, cx: &Context<Self>) {
        let Some(FileView {
            path,
            content: Content::Text { editor, .. },
            ..
        }) = self.file()
        else {
            return;
        };
        let line = self.editing.pressed_line.get();
        let root = self.workspace().path.clone();
        let relative = root
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path);
        let relative = relative.to_string_lossy().into_owned();
        let text = match what {
            Copied::Path => format!("{}:{line}", path.display()),
            Copied::Relative => format!("{relative}:{line}"),
            Copied::Remote => {
                let Some(root) = root else {
                    return;
                };
                // What is selected around the line is what is meant.
                let state = editor.read(cx);
                let chosen = state.selected_range();
                let row_of = |at| state.text().offset_to_point(at).row + 1;
                let (first, last) = (row_of(chosen.start), row_of(chosen.end));
                let (line, end) = if !chosen.is_empty() && (first..=last).contains(&line) {
                    (first, last)
                } else {
                    (line, line)
                };
                let asking = cx.background_spawn(async move {
                    orcxide_core::file_url(&root, &relative, line, end)
                });
                cx.spawn(async move |_, cx| {
                    if let Some(url) = asking.await {
                        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(url)));
                    }
                })
                .detach();
                return;
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}
