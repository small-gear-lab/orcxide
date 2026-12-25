// What can be undone, and when an undo or redo is refused, follows Orca (https://github.com/stablyai/orca), commit
// 482c3f76:
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/fileExplorerUndoRedo.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerInlineInput.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerMoveDrop.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileDeletion.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Undoing and redoing what the explorer did: renaming and moving, making, and deleting a file.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_core::{operations, transfer};

use super::Workbench;
use super::history::Way;
use super::operations::Trash;
use super::selection::Selection;
use crate::i18n::trf;
use crate::workbench::confirm::{Choice, Confirmation};
use crate::workbench::removal::file_name;

#[derive(Clone)]
pub(super) enum Op {
    Rename {
        from: String,
        to: String,
    },
    Create {
        path: String,
        folder: bool,
    },
    Delete {
        path: String,
        kept: transfer::Snapshot,
        permanent: bool,
    },
}

impl Op {
    /// What the step removes, so that unsaved changes of it would go with it.
    fn removes(&self, way: Way) -> Option<&str> {
        match (self, way) {
            (Self::Create { path, .. }, Way::Undo) | (Self::Delete { path, .. }, Way::Redo) => {
                Some(path)
            }
            _ => None,
        }
    }

    /// Do the step on disk. Nothing is written over, and nothing that changed since is removed.
    fn replay(&self, way: Way, root: &Path, trash: Trash) -> Result<(), String> {
        let said = |error: std::io::Error| error.to_string();
        match (self, way) {
            (Self::Rename { from, to }, Way::Undo) => {
                operations::rename(root, to, from).map(drop).map_err(said)
            }
            (Self::Rename { from, to }, Way::Redo) => {
                operations::rename(root, from, to).map(drop).map_err(said)
            }
            (Self::Create { path, folder }, Way::Undo) => {
                transfer::unmake(root, path, *folder).map_err(said)
            }
            (Self::Create { path, folder }, Way::Redo) => operations::create(root, path, *folder)
                .map(drop)
                .map_err(said),
            (Self::Delete { path, kept, .. }, Way::Undo) => {
                transfer::restore(root, path, kept).map_err(said)
            }
            (
                Self::Delete {
                    path,
                    kept,
                    permanent,
                },
                Way::Redo,
            ) => {
                if root.join(path).symlink_metadata().is_err() {
                    return Ok(());
                }
                if !transfer::unchanged(root, path, kept) {
                    return Err(trf("{} changed since, so it is kept", &[path]));
                }
                if *permanent {
                    operations::delete(root, path).map_err(said)
                } else {
                    trash(&operations::existing(root, path).map_err(said)?)
                }
            }
        }
    }
}

impl Workbench {
    pub(super) fn replay(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        self.replay_step(way, false, window, cx);
    }

    /// `agreed` once the loss of unsaved changes was asked about.
    fn replay_step(&mut self, way: Way, agreed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(claim) = self.explorer.history.take(way) else {
            return;
        };
        let root = self.explorer.root.clone();
        if !agreed && let Some(path) = claim.op.removes(way) {
            let lines = self.unsaved_under(&[root.join(path)], cx);
            if !lines.is_empty() {
                let title = trf("Delete “{}”?", &[&file_name(&root.join(path))]);
                self.explorer.history.settle(claim, false);
                let delete = Choice::new("delete", "Delete", true, move |this, window, cx| {
                    this.replay_step(way, true, window, cx);
                });
                let ticket = self.next_id();
                let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx)
                    .back_to(self.explorer_focus.clone());
                self.ask_confirmation(confirmation, window, cx);
                return;
            }
        }
        let (op, trash) = (claim.op.clone(), self.trash);
        let replaying = cx.background_spawn({
            let (op, root) = (op.clone(), root.clone());
            async move { op.replay(way, &root, trash) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = replaying.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Another workspace may be shown by now, with a history of its own.
                if this.explorer.root != root {
                    return;
                }
                this.explorer.history.settle(claim, done.is_ok());
                this.explorer.problem = done.as_ref().err().map(|why| why.clone().into());
                if done.is_ok() {
                    this.replayed(&op, way, &root, cx);
                }
                this.read_tree(window, cx).detach();
                cx.notify();
            });
        })
        .detach();
    }

    /// Bring the editors and the choice to where the files are now.
    fn replayed(&mut self, op: &Op, way: Way, root: &Path, cx: &mut Context<Self>) {
        if let Some(path) = op.removes(way) {
            let full: PathBuf = root.join(path);
            self.drop_files(|file| file.path.starts_with(&full), cx);
            self.explorer.chosen = Selection::default();
            return;
        }
        let path = match op {
            Op::Rename { from, to } => {
                let (old, new) = if way == Way::Undo {
                    (to, from)
                } else {
                    (from, to)
                };
                self.follow_move(old, new);
                new
            }
            Op::Create { path, .. } | Op::Delete { path, .. } => path,
        };
        self.reveal(path);
        self.explorer.chosen = Selection::one(path.clone());
    }
}
