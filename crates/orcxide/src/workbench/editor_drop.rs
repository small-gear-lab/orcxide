//! Files of the explorer, and of another program, that are let go on the tabs of a group, or on what it shows where
//! that takes none itself, open there as tabs, as in Orca.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a: where they can be let go and what is
//! opened, `src/renderer/src/components/editor/file-drop/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{Context, Div, ExternalPaths, InteractiveElement, Styled, Window};

use super::{Id, Workbench};
use crate::terminal_view::DraggedFile;

impl Workbench {
    /// Have `taker`, a part of the group `group`, open what is let go on it.
    pub(super) fn takes_files(taker: Div, group: Id, cx: &Context<Self>) -> Div {
        taker
            .drag_over::<DraggedFile>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &DraggedFile, window, cx| {
                this.open_dropped(dragged.paths(), group, window, cx);
            }))
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(
                cx.listener(move |this, dropped: &ExternalPaths, window, cx| {
                    this.open_dropped(dropped.paths(), group, window, cx);
                }),
            )
    }

    /// Open the files of `paths` in tabs of `group`, in their order. A folder is left out.
    fn open_dropped(
        &mut self,
        paths: &[PathBuf],
        group: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_group(group, window, cx);
        for path in paths.iter().filter(|path| !path.is_dir()) {
            self.view_file(path, window, cx);
        }
    }
}
