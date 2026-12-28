// Dragging in the tree and dropping files from outside follow Orca (https://github.com/stablyai/orca), commit
// 482c3f76:
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerRowDrag.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerDragDrop.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerMoveDrop.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerImport.ts
//   and, at commit ac959917b, useFileExplorerDragEdgeScroll.ts beside them
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is dropped on the tree: rows of it are moved, or copied with Ctrl, and files of other programs are copied in.
//! What has a name already is asked about.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::operations;
use orcxide_core::transfer::{self, Incoming, Links, Staged, Taken};

use super::Workbench;
use super::operations::{Trash, joined, parent};
use super::selection::{self, Selection};
use super::undo::Op;
use crate::i18n::{tr, trf};
use crate::terminal_view::DraggedFile;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};

/// How long the pointer stays on a closed folder until it unfolds.
const UNFOLD_AFTER: Duration = Duration::from_millis(500);

/// Where something is being dragged over the tree.
#[derive(Default)]
pub(super) struct Drag {
    /// The folder it would go into; empty for the top.
    over: Option<String>,
    /// The closed folder that unfolds when the pointer stays on it.
    unfolding: Option<(String, Task<()>)>,
    /// How far the list moves at each step while the pointer is near an edge of it, and where the pointer is.
    edge: Option<(f32, Point<Pixels>)>,
    /// Moving the list.
    scrolling: Option<Task<()>>,
}

/// How near an edge of the list the pointer moves it, as in Orca.
const EDGE_ZONE: f32 = 48.;
/// Orca moves the list at each frame of the screen.
const EDGE_EVERY: Duration = Duration::from_millis(16);

/// How far the list moves in one step with the pointer `y` below the top of a list `height` high.
fn edge_step(y: f32, height: f32) -> Option<f32> {
    let step = |into: f32| (into / EDGE_ZONE).mul_add(9., 1.25);
    if y < EDGE_ZONE {
        Some(-step(EDGE_ZONE - y))
    } else if y > height - EDGE_ZONE {
        Some(step(y - (height - EDGE_ZONE)))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Move,
    Copy,
    /// A copy of what is from outside, which may hold no links.
    Import,
}

/// What a drop asks for.
#[derive(Clone)]
struct Transfer {
    root: PathBuf,
    sources: Vec<PathBuf>,
    /// Where they go, from the top of the workspace.
    directory: String,
    how: How,
}

/// One entry that is now where it was dropped.
struct Arrived {
    /// Where it was, when it was moved.
    from: Option<String>,
    to: String,
    /// Something went to the trash for it.
    replaced: bool,
}

/// Where the entry goes: its own name, or that of a copy when the name is not to be had.
fn destination(
    transfer: &Transfer,
    item: &Incoming,
    replace: bool,
    claimed: &HashSet<String>,
) -> std::io::Result<String> {
    if item.taken == Taken::Free || replace && item.taken == Taken::There {
        return Ok(joined(&transfer.directory, &item.name));
    }
    transfer::free_name(
        &transfer.root,
        &transfer.directory,
        &item.name,
        item.directory,
        claimed,
    )
}

/// Bring one entry to `to`. What it replaces goes to the trash only when nothing else can go wrong before it is
/// replaced.
fn carry_one(
    transfer: &Transfer,
    item: &Incoming,
    to: &str,
    replace: bool,
    trash: Trash,
) -> Result<Arrived, String> {
    let said = |error: std::io::Error| error.to_string();
    let root = &transfer.root;
    let replaced =
        replace && item.taken == Taken::There && root.join(to).symlink_metadata().is_ok();
    let clear = || -> Result<(), String> {
        if replaced {
            trash(&operations::existing(root, to).map_err(said)?)?;
        }
        Ok(())
    };
    let from = if transfer.how == How::Move {
        // A move is only of what is in the workspace; what is not has no name there.
        let from = item.source.strip_prefix(root).ok();
        let from = from.and_then(Path::to_str).unwrap_or_default();
        operations::existing(root, from).map_err(said)?;
        clear()?;
        operations::rename(root, from, to).map_err(said)?;
        Some(from.to_owned())
    } else {
        let links = if transfer.how == How::Import {
            Links::Refuse
        } else {
            Links::Copy
        };
        let staged = Staged::new(root, &item.source, to, links).map_err(said)?;
        clear()?;
        staged.place().map_err(said)?;
        None
    };
    Ok(Arrived {
        from,
        to: to.to_owned(),
        replaced,
    })
}

/// Bring every entry: those that arrived, and what went wrong with the others.
fn carry(
    transfer: &Transfer,
    items: &[Incoming],
    replace: bool,
    trash: Trash,
) -> (Vec<Arrived>, Vec<String>) {
    let (mut arrived, mut problems) = (Vec::new(), Vec::new());
    let mut claimed = HashSet::new();
    for item in items {
        let done = destination(transfer, item, replace, &claimed)
            .map_err(|error| error.to_string())
            .and_then(|to| {
                claimed.insert(to.clone());
                carry_one(transfer, item, &to, replace, trash)
            });
        match done {
            Ok(one) => arrived.push(one),
            Err(why) => problems.push(format!("{}: {why}", item.name)),
        }
    }
    (arrived, problems)
}

/// The window does not take a file that comes from another program for the pointer: after a key was pressed it
/// finds nothing under it, and the drop would be lost. A move of the pointer puts that right.
fn wake_pointer(position: Point<Pixels>, window: &Window, cx: &mut App) {
    if window.last_input_was_keyboard() {
        move_pointer(position, window, cx);
    }
}

/// Tell the window that the pointer, with the button held, is at `position`.
fn move_pointer(position: Point<Pixels>, window: &Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let moved = MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: window.modifiers(),
        };
        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
    });
}

impl Workbench {
    /// Whether the row of `path` is in the folder that a drop would go into.
    pub(super) fn drop_target(&self, path: &str, cx: &App) -> bool {
        let over = self.explorer.drag.over.as_deref();
        cx.has_active_drag()
            && over.is_some_and(|folder| {
                !folder.is_empty()
                    && path
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
    }

    /// The pointer is over a place that drops into `folder`; `closed` is a folder that may unfold.
    fn drag_over_row(&mut self, folder: &str, closed: Option<&str>, cx: &mut Context<Self>) {
        if self.explorer.drag.over.as_deref() != Some(folder) {
            self.explorer.drag.over = Some(folder.to_owned());
            cx.notify();
        }
        let waiting = self.explorer.drag.unfolding.as_ref();
        if waiting.map(|(path, _)| path.as_str()) == closed {
            return;
        }
        self.explorer.drag.unfolding = closed.map(|path| {
            let path = path.to_owned();
            let unfold = path.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNFOLD_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    if cx.has_active_drag() {
                        this.explorer.open.insert(unfold);
                        cx.notify();
                    }
                });
            });
            (path, task)
        });
    }

    /// The pointer moved with something: forget the target when it left the list, and move the list near its edges.
    fn drag_over_list(
        &mut self,
        list: Bounds<Pixels>,
        pointer: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !list.contains(&pointer) {
            self.drag_left(cx);
            return;
        }
        let step = edge_step(
            f32::from(pointer.y - list.top()),
            f32::from(list.size.height),
        );
        self.explorer.drag.edge = step.map(|step| (step, pointer));
        if step.is_none() || self.explorer.drag.scrolling.is_some() {
            return;
        }
        self.explorer.drag.scrolling = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(EDGE_EVERY).await;
                let goes_on = this.update_in(cx, Self::scroll_at_edge);
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| this.explorer.drag.scrolling = None);
        }));
    }

    /// One step of the list, and whether there are more to come.
    fn scroll_at_edge(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((step, pointer)) = self.explorer.drag.edge.filter(|_| cx.has_active_drag()) else {
            return false;
        };
        let scroll = &self.explorer.scroll;
        let offset = scroll.offset();
        let y = (offset.y - px(step)).clamp(-scroll.max_offset().y, px(0.));
        if y == offset.y {
            return false;
        }
        scroll.set_offset(point(offset.x, y));
        cx.notify();
        // Another row is under the pointer now.
        move_pointer(pointer, window, cx);
        true
    }

    fn drag_left(&mut self, cx: &mut Context<Self>) {
        self.explorer.drag.edge = None;
        if self.explorer.drag.over.take().is_some() {
            self.explorer.drag.unfolding = None;
            cx.notify();
        }
    }

    /// Let `element` take what is dropped, into `folder`.
    pub(super) fn takes_drops(
        element: Stateful<Div>,
        folder: String,
        closed: Option<String>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (tree, outside) = ((folder.clone(), closed.clone()), (folder.clone(), closed));
        let dropped = folder.clone();
        element
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedFile>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        this.drag_over_row(&tree.0, tree.1.as_deref(), cx);
                    }
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        this.drag_over_row(&outside.0, outside.1.as_deref(), cx);
                    }
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &DraggedFile, window, cx| {
                let copy = window.modifiers().control;
                this.drop_from_tree(&dragged.path, folder.clone(), copy, window, cx);
            }))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                this.drop_from_outside(paths.paths(), dropped.clone(), window, cx);
            }))
    }

    /// The list itself, which is the top folder and forgets the target when the pointer leaves it.
    pub(super) fn list_takes_drops(
        &self,
        list: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let top = cx.has_active_drag() && self.explorer.drag.over.as_deref() == Some("");
        list.when(top, |list| list.bg(cx.theme().drop_target))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedFile>, window, cx| {
                    this.drag_over_list(event.bounds, event.event.position, window, cx);
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, window, cx| {
                    wake_pointer(event.event.position, window, cx);
                    this.drag_over_list(event.bounds, event.event.position, window, cx);
                }),
            )
            .on_drop(cx.listener(|this, dragged: &DraggedFile, window, cx| {
                let copy = window.modifiers().control;
                this.drop_from_tree(&dragged.path, String::new(), copy, window, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_from_outside(paths.paths(), String::new(), window, cx);
            }))
    }

    /// Move the dragged row, or all the chosen ones when it is among them; copy them with `copy`.
    pub(in crate::workbench) fn drop_from_tree(
        &mut self,
        dragged: &Path,
        directory: String,
        copy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.drag_left(cx);
        let root = self.explorer.root.clone();
        let Some(dragged) = dragged.strip_prefix(&root).ok().and_then(Path::to_str) else {
            return;
        };
        let dragged = dragged.to_owned();
        let chosen = &self.explorer.chosen.paths;
        let mut paths = if chosen.contains(&dragged) {
            selection::roots(chosen)
        } else {
            vec![dragged]
        };
        paths.retain(|path| self.on_disk(path));
        if !copy {
            // Where it is already, or inside itself: nothing to do.
            paths.retain(|path| {
                parent(path) != directory
                    && directory != *path
                    && !directory.starts_with(&format!("{path}/"))
            });
        }
        let transfer = Transfer {
            sources: paths.iter().map(|path| root.join(path)).collect(),
            root,
            directory,
            how: if copy { How::Copy } else { How::Move },
        };
        Self::plan(transfer, window, cx);
    }

    /// Copy files of another program into the folder.
    pub(in crate::workbench) fn drop_from_outside(
        &mut self,
        paths: &[PathBuf],
        directory: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.drag_left(cx);
        let transfer = Transfer {
            root: self.explorer.root.clone(),
            sources: paths.to_vec(),
            directory,
            how: How::Import,
        };
        Self::plan(transfer, window, cx);
    }

    /// Look at what has the names, and ask when something has one.
    fn plan(transfer: Transfer, window: &Window, cx: &Context<Self>) {
        if transfer.sources.is_empty() {
            return;
        }
        let looking = cx.background_spawn(async move {
            let found = transfer::incoming(&transfer.root, &transfer.sources, &transfer.directory);
            (transfer, found)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (transfer, found) = looking.await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Ok(items) => {
                    let asks = |item: &Incoming| matches!(item.taken, Taken::There | Taken::Holds);
                    if items.iter().any(asks) {
                        this.ask_transfer(transfer, items, window, cx);
                    } else {
                        this.bring(transfer, items, false, window, cx);
                    }
                }
                Err(error) => {
                    this.explorer.problem = Some(error.to_string().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The unsaved files that replacing would lose.
    fn lost_by_replacing(&self, transfer: &Transfer, items: &[Incoming], cx: &App) -> Vec<PathBuf> {
        let into = transfer.root.join(&transfer.directory);
        let replaced: Vec<PathBuf> = items
            .iter()
            .filter(|item| item.taken == Taken::There)
            .map(|item| into.join(&item.name))
            .collect();
        let mut lost = self.unsaved_anywhere(cx);
        lost.retain(|file| replaced.iter().any(|path| file.starts_with(path)));
        lost
    }

    fn ask_transfer(
        &mut self,
        transfer: Transfer,
        items: Vec<Incoming>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let there: Vec<String> = items
            .iter()
            .filter(|item| matches!(item.taken, Taken::There | Taken::Holds))
            .map(|item| item.name.clone())
            .collect();
        let title = match there.as_slice() {
            [one] => trf("“{}” already exists here", &[one]),
            several => trf("{} items already exist here", &[&several.len().to_string()]),
        };
        let into = transfer.root.join(&transfer.directory);
        let mut lines = vec![Line::Text(into.display().to_string())];
        lines.extend(listed("Already there: {}", &there));
        let warned = self.lost_by_replacing(&transfer, &items, cx);
        lines.extend(self.unsaved_under(&warned, cx));
        let replaceable = items.iter().any(|item| item.taken == Taken::There);
        let keep = Choice::new("keep-both", "Keep both", false, {
            let (transfer, items) = (transfer.clone(), items.clone());
            move |this, window, cx| {
                this.bring(transfer.clone(), items.clone(), false, window, cx);
            }
        });
        let mut choices = vec![keep];
        if replaceable {
            lines.push(Line::Warning(
                tr("Replacing moves what is there to the trash. It cannot be undone.").to_owned(),
            ));
            choices.push(Choice::new(
                "replace",
                "Replace",
                true,
                move |this, window, cx| {
                    let lost = this.lost_by_replacing(&transfer, &items, cx);
                    // Something was typed since the question was put.
                    if lost.iter().any(|file| !warned.contains(file)) {
                        this.ask_transfer(transfer.clone(), items.clone(), window, cx);
                    } else {
                        this.bring(transfer.clone(), items.clone(), true, window, cx);
                    }
                },
            ));
        }
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, choices, ticket, cx)
            .back_to(self.explorer_focus.clone());
        self.ask_confirmation(confirmation, window, cx);
    }

    fn bring(
        &self,
        transfer: Transfer,
        items: Vec<Incoming>,
        replace: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let trash = self.trash;
        let mark = self.explorer.history.mark();
        let carrying = cx.background_spawn(async move {
            let done = carry(&transfer, &items, replace, trash);
            (transfer, done)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (transfer, (arrived, problems)) = carrying.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.arrived(&transfer, &arrived, &problems, mark, window, cx);
            });
        })
        .detach();
    }

    fn arrived(
        &mut self,
        transfer: &Transfer,
        arrived: &[Arrived],
        problems: &[String],
        mark: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        for one in arrived.iter().filter(|one| one.replaced) {
            let path = transfer.root.join(&one.to);
            self.drop_files(|file| file.path.starts_with(&path), cx);
        }
        // Another workspace may be shown by now.
        let shown = self.explorer.root == transfer.root;
        // A copy, and what replaced something, cannot be undone.
        let lasting = transfer.how != How::Move || arrived.iter().any(|one| one.replaced);
        if shown && lasting && !arrived.is_empty() {
            self.explorer.history.drop_through(mark);
        }
        for one in arrived {
            let Some(from) = &one.from else { continue };
            if !shown {
                self.follow_files(&transfer.root, from, &one.to);
                continue;
            }
            self.follow_move(from, &one.to);
            if !one.replaced {
                self.explorer.history.commit(Op::Rename {
                    from: from.clone(),
                    to: one.to.clone(),
                });
            }
        }
        if !shown {
            return;
        }
        if let Some(last) = arrived.last() {
            self.reveal(&last.to);
            self.explorer.chosen = Selection::one(last.to.clone());
            let all = arrived.iter().map(|one| one.to.clone());
            self.explorer.chosen.paths.extend(all);
        }
        self.explorer.problem = (!problems.is_empty()).then(|| problems.join("; ").into());
        self.read_tree(window, cx).detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
