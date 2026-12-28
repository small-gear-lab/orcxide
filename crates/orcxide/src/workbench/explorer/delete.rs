// The question before something is deleted follows Orca (https://github.com/stablyai/orca), commit 482c3f76:
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileDeletion.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/file-explorer-batch-deletion.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Deleting one file or folder, or several at once: the question, the trash, and removing for good.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_core::{operations, transfer};

use super::undo::Op;
use super::{Workbench, selection};
use crate::i18n::{tr, trf};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::file_name;
use crate::workbench::side::Side;

/// How many files of a directory that is deleted are counted.
const COUNTED: usize = 10_000;

/// What is gone, with what an undo could write back.
type Gone = (String, Option<transfer::Snapshot>);

/// Delete each of `paths` with `remove`: what is gone, and what was refused with the reason.
fn remove_each(
    root: &Path,
    paths: Vec<String>,
    remove: impl Fn(&str) -> Result<(), String>,
) -> (Vec<Gone>, Vec<(String, String)>) {
    let (mut gone, mut kept) = (Vec::new(), Vec::new());
    for path in paths {
        let snapshot = transfer::snapshot(root, &path);
        match remove(&path) {
            Ok(()) => gone.push((path, snapshot)),
            Err(why) => kept.push((path, why)),
        }
    }
    (gone, kept)
}

impl Workbench {
    /// Ask before files and directories go to the trash, naming what goes with them.
    pub(super) fn ask_delete(
        &mut self,
        paths: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut paths = selection::roots(paths);
        paths.retain(|path| self.on_disk(path));
        let root = self.explorer.root.clone();
        let (title, first) = match paths.as_slice() {
            [] => return,
            [one] => (
                trf("Delete “{}”?", &[&file_name(&root.join(one))]),
                Line::Text(root.join(one).display().to_string()),
            ),
            several => (
                trf("Delete {} items?", &[&several.len().to_string()]),
                Line::Text(root.display().to_string()),
            ),
        };
        let ticket = self.next_id();
        let delete = Choice::new("delete", "Delete", true, {
            let (root, paths) = (root.clone(), paths.clone());
            move |this, window, cx| this.trash_files(root.clone(), paths.clone(), window, cx)
        });
        let mut confirmation = Confirmation::new(title, vec![first], vec![delete], ticket, cx)
            .back_to(self.explorer_focus.clone());
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        let looking = cx.background_spawn(async move {
            let inside = |path: &String| {
                // A link to a directory is only a link.
                let directory = root.join(path).symlink_metadata().is_ok_and(|m| m.is_dir());
                (directory, operations::contents(&root, path, COUNTED))
            };
            let found: Vec<(bool, Vec<String>)> = paths.iter().map(inside).collect();
            (root, paths, found)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (root, paths, found) = looking.await;
            let _ = this.update(cx, |this, cx| {
                let lines = this.delete_lines(&root, &paths, &found, cx);
                if let Some(confirmation) =
                    this.confirmation.as_mut().filter(|c| c.ticket == ticket)
                {
                    confirmation.lines = lines;
                    confirmation.waiting = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn delete_lines(
        &self,
        root: &Path,
        paths: &[String],
        found: &[(bool, Vec<String>)],
        cx: &App,
    ) -> Vec<Line> {
        let mut lines = Vec::new();
        if let ([one], [(directory, inside)]) = (paths, found) {
            lines.push(Line::Text(root.join(one).display().to_string()));
            if *directory && inside.is_empty() {
                lines.push(Line::Text(tr("The folder holds no files.").to_owned()));
            }
            lines.extend(listed("Files in it that are deleted too: {}", inside));
        } else {
            lines.extend(listed("Items that are deleted: {}", paths));
            let inside: Vec<String> = paths
                .iter()
                .zip(found)
                .flat_map(|(path, (_, inside))| {
                    inside.iter().map(move |name| format!("{path}/{name}"))
                })
                .collect();
            lines.extend(listed("Files in them that are deleted too: {}", &inside));
        }
        let full: Vec<PathBuf> = paths.iter().map(|path| root.join(path)).collect();
        lines.extend(self.unsaved_under(&full, cx));
        lines.push(Line::Text(
            tr(if paths.len() == 1 {
                "It is moved to the trash."
            } else {
                "They are moved to the trash."
            })
            .to_owned(),
        ));
        lines
    }

    /// A warning for every unsaved file that is at or under one of `paths`.
    pub(in crate::workbench) fn unsaved_under(&self, paths: &[PathBuf], cx: &App) -> Vec<Line> {
        let unsaved = self.unsaved_anywhere(cx);
        let lost = unsaved
            .iter()
            .filter(|file| paths.iter().any(|path| file.starts_with(path)));
        let noted = self.noted_anywhere(cx);
        let noted = noted
            .iter()
            .filter(|file| paths.iter().any(|path| file.starts_with(path)));
        lost.map(|file| {
            Line::Warning(trf(
                "Unsaved changes of {} will be lost",
                &[&file_name(file)],
            ))
        })
        .chain(
            noted.map(|file| {
                Line::Warning(trf("Unsent notes on {} will be lost", &[&file_name(file)]))
            }),
        )
        .collect()
    }

    fn trash_files(&self, root: PathBuf, paths: Vec<String>, window: &Window, cx: &Context<Self>) {
        let trash = self.trash;
        let mark = self.explorer.history.mark();
        let trashing = cx.background_spawn({
            let root = root.clone();
            async move {
                remove_each(&root, paths, |path| {
                    let found = operations::existing(&root, path).map_err(|e| e.to_string())?;
                    trash(&found)
                })
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (gone, kept) = trashing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.gone(&root, gone, mark, false, window, cx);
                if !kept.is_empty() {
                    this.ask_delete_for_good(root, kept, window, cx);
                }
            });
        })
        .detach();
    }

    /// The trash refused: ask before it is removed for good.
    fn ask_delete_for_good(
        &mut self,
        root: PathBuf,
        kept: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<String> = kept.iter().map(|(path, _)| path.clone()).collect();
        let why = kept.into_iter().next().map_or_else(String::new, |k| k.1);
        let title = match paths.as_slice() {
            [one] => trf(
                "“{}” could not be moved to the trash",
                &[&file_name(&root.join(one))],
            ),
            several => trf(
                "{} items could not be moved to the trash",
                &[&several.len().to_string()],
            ),
        };
        let mut lines = vec![Line::Text(why)];
        if paths.len() > 1 {
            lines.extend(listed("Items that are deleted: {}", &paths));
        }
        lines.push(Line::Warning(
            tr("Deleting it for good cannot be undone.").to_owned(),
        ));
        let ticket = self.next_id();
        let delete = Choice::new(
            "delete",
            "Delete permanently",
            true,
            move |this, window, cx| {
                this.remove_for_good(root.clone(), paths.clone(), window, cx);
            },
        );
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx)
            .back_to(self.explorer_focus.clone());
        self.ask_confirmation(confirmation, window, cx);
    }

    fn remove_for_good(
        &self,
        root: PathBuf,
        paths: Vec<String>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let mark = self.explorer.history.mark();
        let deleting = cx.background_spawn({
            let root = root.clone();
            async move {
                remove_each(&root, paths, |path| {
                    operations::delete(&root, path).map_err(|e| e.to_string())
                })
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (gone, kept) = deleting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.gone(&root, gone, mark, true, window, cx);
                if let Some((_, why)) = kept.into_iter().next() {
                    this.explorer.problem = Some(why.into());
                    // Part of a directory may be gone even then.
                    this.read_tree(window, cx).detach();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Forget what was deleted: the editors that had it, and the choice of it. What can be written back again is
    /// remembered for undo; anything else ends the history before it.
    fn gone(
        &mut self,
        root: &Path,
        gone: Vec<Gone>,
        mark: u64,
        permanent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if gone.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = gone.iter().map(|(path, _)| root.join(path)).collect();
        self.drop_files(
            |file| paths.iter().any(|path| file.path.starts_with(path)),
            cx,
        );
        // Another workspace may be shown by now.
        if self.explorer.root == root {
            for (path, snapshot) in gone {
                match snapshot {
                    Some(kept) => self.explorer.history.commit(Op::Delete {
                        path,
                        kept,
                        permanent,
                    }),
                    None => self.explorer.history.drop_through(mark),
                }
            }
            self.explorer.chosen = selection::Selection::default();
            self.explorer.problem = None;
        }
        self.read_tree(window, cx).detach();
        if self.side == Some(Side::Files) && self.confirmation.is_none() {
            self.focus_explorer(window, cx);
        }
        cx.notify();
    }
}
