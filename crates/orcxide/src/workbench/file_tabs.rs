// The tabs of files, the preview tab that the next file takes over, and the entries of their menu follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/tab-bar/editor-tabs/EditorFileTab.tsx
//   src/renderer/src/components/tab-bar/editor-tabs/EditorFileTabContextMenu.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerHandlers.ts
//   src/renderer/src/components/terminal/workspace-files/unsaved-close-queue.ts
//   src/renderer/src/components/terminal/workbench/TerminalWorkspaceDialogs.tsx
// and, at commit 51bdb5677fed:
//   src/renderer/src/components/tab-bar/editor-tabs/EditorFileTabContextMenu.tsx
//   src/renderer/src/lib/editor/file-operations/rename-file.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files that are open: which tab each has, and what closing one asks.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::confirm::{Choice, Confirmation, Line};
use super::file_view::{FileView, Outside};
use super::frame::pill;
use super::pane_drag::DraggedPane;
use super::pins::close_glyph;
use super::removal::file_name;
use super::tab_card::{Card, with_card};
use super::tabs::{Dragged, Named};
use super::windows::Moved;
use super::{Overlay, Workbench};
use crate::groups::{Group, Item};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::saved::{SavedFile, Untitled};

/// What is done after tabs of files were closed.
pub(super) type Then = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

impl Workbench {
    /// The tabs of files of the workspace that is shown, in order.
    pub(super) fn files_here(&self) -> impl Iterator<Item = &FileView> {
        let here = &self.workspace().path;
        self.files
            .iter()
            .filter(move |file| file.workspace == *here)
    }

    /// The files with changes that are not on disk.
    pub(super) fn unsaved_files(&self, cx: &App) -> Vec<PathBuf> {
        let unsaved = self.files.iter().filter(|file| file.unsaved(cx));
        unsaved.map(|file| file.path.clone()).collect()
    }

    /// Open a file in a tab that stays.
    pub(super) fn view_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.open_in_tab(path, false, window, cx);
    }

    /// Open a file to look at it: its tab goes to the next one that is only looked at, unless it was kept by then.
    pub(super) fn preview_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_in_tab(path, true, window, cx);
    }

    fn open_in_tab(
        &mut self,
        path: &Path,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.workspace().path.clone();
        // One file has one editor, which comes to where it is asked for; a note of the floating terminal stays there.
        let note = self.files.iter().find(|file| file.path == path);
        if let Some(id) = note
            .map(|file| file.id)
            .filter(|&id| self.is_floating_note(id))
        {
            return self.show_floating_note(id, window, cx);
        }
        if let Some(file) = self.files.iter_mut().find(|file| file.path == path) {
            file.workspace = here;
            file.preview &= preview;
            let id = file.id;
            self.follow_file(id, true, window, cx);
            self.show_file_tab(id, window, cx);
            return;
        }
        let mut read = self.load(path.to_owned(), window, cx);
        read.preview = preview;
        let id = read.id;
        // What was typed in a preview keeps it. Each group has its own preview.
        self.sync_groups();
        let group = self.workspace().groups.focused();
        let beside = group.map_or_default(|group| group.items.clone());
        let replaced = (preview && !self.switching.no_preview)
            .then(|| {
                self.files.iter().position(|file| {
                    file.preview && beside.contains(&Item::File(file.id)) && !file.unsaved(cx)
                })
            })
            .flatten();
        match replaced {
            Some(at) => {
                let old = Item::File(self.files[at].id);
                self.files[at] = read;
                self.workspace_mut().groups.replace(old, Item::File(id));
            }
            None => self.files.push(read),
        }
        self.show_file_tab(id, window, cx);
    }

    /// Show the file of a tab.
    pub(super) fn show_file_tab(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.floating.blur();
        self.shown_file = Some(id);
        self.overlay = Some(Overlay::File);
        self.cleanup = None;
        self.note_recent(id, cx);
        self.follow_diff_tabs(window, cx);
        self.check_file(cx);
        self.follow_notebooks(window, cx);
        self.focus_active(window, cx);
        // After the cursor was put where it is asked for.
        cx.defer_in(window, Self::moved);
    }

    /// The root that quick open lists, of the workspace that is shown.
    pub(super) fn files_root(&self, cx: &App) -> Option<PathBuf> {
        let here = self.workspace().path.clone();
        here.or_else(|| self.active_view()?.read(cx).working_directory())
    }

    /// Keep that the file of a tab was shown, for quick open to list it first.
    fn note_recent(&mut self, id: Id, cx: &App) {
        let root = self.files_root(cx);
        let Some((file, root)) = self.files.iter().find(|file| file.id == id).zip(root) else {
            return;
        };
        let within = file.path.strip_prefix(&root).ok();
        if let Some(name) = within.and_then(Path::to_str)
            && file.path.is_file()
        {
            self.editing.recent.visit(None, &root, name);
        }
    }

    /// Keep the tab of a preview.
    pub(super) fn keep_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter_mut().find(|file| file.path == path) {
            file.preview = false;
            cx.notify();
        }
    }

    /// The file that was just opened is a new one that has no name of its own yet.
    pub(super) fn mark_untitled(&mut self, made: Untitled) {
        if let Some(file) = self.file_mut() {
            file.untitled = Some(made);
            self.remember();
        }
    }

    pub(super) fn restore_untitled(&mut self, id: Id, saved: &SavedFile) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.untitled = saved.untitled;
        }
    }

    /// Close the tabs of `ids`, whose changes are saved or given up. A new file that nothing was ever put into goes
    /// with its tab, as in Orca.
    pub(super) fn close_tabs_of(&mut self, ids: &[Id], window: &Window, cx: &mut Context<Self>) {
        self.drop_floating_notes(ids);
        let untouched: Vec<PathBuf> = self
            .files
            .iter()
            .filter(|file| ids.contains(&file.id) && file.untitled == Some(Untitled::Empty))
            .map(|file| file.path.clone())
            .collect();
        self.drop_files(|file| ids.contains(&file.id), cx);
        let mut removed = false;
        for path in untouched {
            // Another window may have it open.
            let others = self.other_windows(cx);
            let elsewhere = others.iter().any(|other| {
                let files = &other.workbench.read(cx).files;
                files.iter().any(|file| file.path == path)
            });
            // Only what is still an empty file: an agent or another editor may have written to it.
            let empty = std::fs::symlink_metadata(&path)
                .is_ok_and(|found| found.is_file() && found.len() == 0);
            if !elsewhere && empty {
                removed |= std::fs::remove_file(&path).is_ok();
            }
        }
        if removed {
            self.read_tree(window, cx).detach();
        }
    }

    /// Take the tabs away that `gone` names, with what was typed there. A neighbor is shown in place of the one
    /// that was.
    pub(super) fn drop_files(&mut self, gone: impl Fn(&FileView) -> bool, cx: &mut Context<Self>) {
        let here: Vec<Id> = self.files_here().map(|file| file.id).collect();
        let shown = self
            .shown_file
            .and_then(|id| here.iter().position(|&tab| tab == id));
        let before = self.files.len();
        let pins = self.files.iter().filter(|file| file.pinned).count();
        self.files.retain(|file| !gone(file));
        if pins != self.files.iter().filter(|file| file.pinned).count() {
            self.remember();
        }
        if self.files.len() == before {
            return;
        }
        let stays = |id: &&Id| self.files.iter().any(|file| file.id == **id);
        if let Some(at) = shown
            && !stays(&&here[at])
        {
            let next = here[at..].iter().find(stays);
            self.shown_file = next
                .or_else(|| here[..at].iter().rev().find(stays))
                .copied();
            if self.shown_file.is_none() && self.overlay == Some(Overlay::File) {
                self.overlay = None;
            }
        }
        // What was given up has no draft to come back with.
        self.keep_drafts(cx);
        // Before anything else is chosen: the neighbor in the group takes the place of a tab that went.
        self.sync_groups();
        cx.notify();
    }

    /// Where the window goes when the workspace that is shown has neither terminals nor files left: the main one
    /// stays on its landing page, as Orca does, and another goes to what it still has, or away.
    fn leave_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().is_some() || self.files_here().next().is_some() {
            self.focus_active(window, cx);
        } else if !self.is_secondary() {
            self.overlay = None;
            self.refresh_side(window, cx);
            self.focus_active(window, cx);
        } else if let Some(other) = self.workspaces.iter().position(|w| !w.tabs.is_empty()) {
            self.active = other;
            self.overlay = None;
            self.sidebar.reveal();
            self.refresh_side(window, cx);
            self.focus_active(window, cx);
        } else if let Some(file) = self.files.first() {
            let (id, workspace) = (file.id, file.workspace.clone());
            self.active = self.workspace_of(workspace);
            self.show_file_tab(id, window, cx);
        } else {
            window.remove_window();
        }
    }

    /// Close the tabs of files, as the user asked for: those without changes at once, the others once each was asked
    /// about. Cancelling one leaves it and those after it.
    pub(super) fn close_files(
        &mut self,
        ids: Vec<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_files_then(ids, Rc::new(Self::leave_empty), window, cx);
    }

    /// [`Self::close_files`], with what is done once none of them is left.
    pub(super) fn close_files_then(
        &mut self,
        mut ids: Vec<Id>,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for file in &self.files {
            if ids.contains(&file.id) {
                file.keep_open_note(cx);
            }
        }
        let clean: Vec<Id> = self
            .files
            .iter()
            .filter(|file| ids.contains(&file.id) && !file.unsaved(cx) && !file.has_notes(cx))
            .map(|file| file.id)
            .collect();
        self.close_tabs_of(&clean, window, cx);
        ids.retain(|id| self.files.iter().any(|file| file.id == *id));
        if ids.is_empty() {
            then(self, window, cx);
        } else {
            self.ask_close_file(ids, then, window, cx);
        }
    }

    fn ask_close_file(
        &mut self,
        ids: Vec<Id>,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter().find(|file| file.id == ids[0]) else {
            return;
        };
        let (id, path, workspace) = (file.id, file.path.clone(), file.workspace.clone());
        let file_has_notes = file.has_notes(cx);
        // The one that is asked about is seen.
        if self.is_floating_note(id) {
            self.show_floating_note(id, window, cx);
        } else if workspace == self.workspace().path {
            self.show_file_tab(id, window, cx);
        }
        if file_has_notes {
            return self.ask_drop_notes(ids, &file_name(&path), then, window, cx);
        }
        let said = trf(
            "“{}” has unsaved changes. Do you want to save before closing?",
            &[&file_name(&path)],
        );
        let discard = Choice::new("discard", "Don't Save", true, {
            let (ids, then) = (ids.clone(), then.clone());
            move |this, window, cx| {
                this.close_tabs_of(&[id], window, cx);
                this.close_files_then(ids[1..].to_vec(), then.clone(), window, cx);
            }
        });
        let save = Choice::new("save", "Save", false, move |this, window, cx| {
            if this.write_file(id, window, cx) {
                this.close_tabs_of(&[id], window, cx);
                this.close_files_then(ids[1..].to_vec(), then.clone(), window, cx);
            } else {
                // Why it could not be saved is said beside the file.
                this.show_file_tab(id, window, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(
            tr("Unsaved Changes").to_owned(),
            vec![Line::Text(said)],
            vec![discard, save],
            ticket,
            cx,
        );
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Closing the tab of `ids[0]`, a video, would lose the notes on it.
    fn ask_drop_notes(
        &mut self,
        ids: Vec<Id>,
        name: &str,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = ids[0];
        let said = trf(
            "“{}” has notes on it that were not sent. Closing it discards them.",
            &[name],
        );
        let discard = Choice::new("discard", "Discard", true, move |this, window, cx| {
            this.drop_files(|file| file.id == id, cx);
            this.close_files_then(ids[1..].to_vec(), then.clone(), window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(
            tr("Discard your notes?").to_owned(),
            vec![Line::Text(said)],
            vec![discard],
            ticket,
            cx,
        );
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The name of the tab of a file: with its folder when another tab has the same name.
    fn file_title(&self, file: &FileView) -> String {
        let name = file_name(&file.path);
        let twice = self
            .files_here()
            .any(|other| other.id != file.id && file_name(&other.path) == name);
        match file.path.parent() {
            Some(folder) if twice => format!("{}/{name}", file_name(folder)),
            _ => name,
        }
    }

    /// The files of the group that has the file `id`, that one among them.
    fn files_beside(&self, id: Id) -> Vec<Id> {
        let groups = &self.workspace().groups;
        let group = groups
            .of(Item::File(id))
            .and_then(|group| groups.get(group));
        let items = group.map_or_default(|group| group.items.as_slice());
        items
            .iter()
            .filter_map(|&item| match item {
                Item::File(file) => Some(file),
                Item::Terminal(_) | Item::Diff | Item::Graph | Item::Browser | Item::Emulator => {
                    None
                }
            })
            .collect()
    }

    /// What the menu of a right click on the tab of the file `id` offers, in Orca's order.
    fn file_menu(
        workbench: &WeakEntity<Self>,
        id: Id,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let menu = Self::split_entries(workbench, Item::File(id), menu, window, cx);
        let menu = Self::moved_entries(workbench, Moved::File(id), menu, window, cx);
        let menu = Self::move_entry(workbench, Item::File(id), menu, cx);
        let here = this.read(cx);
        let Some(file) = here.files.iter().find(|file| file.id == id) else {
            return menu;
        };
        let pinned = file.pinned;
        let pin = if pinned { "Unpin Tab" } else { "Pin Tab" };
        let markdown = file.is_markdown();
        // A file that is gone has no name to change.
        let gone = file.outside == Outside::Deleted;
        // What closes many passes over the pinned ones.
        let beside = here.files_beside(id);
        let alone = (here.files.iter()).all(|f| f.id == id || f.pinned || !beside.contains(&f.id));
        let one = |label: &'static str, run: fn(&mut Self, Id, &mut Window, &mut Context<Self>)| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                // The window is gone with its last tab.
                let _ = workbench.update(cx, |this, cx| run(this, id, window, cx));
            })
        };
        let many = |label: &'static str, which: fn(Id, Id) -> bool| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                // The window is gone with its last tab.
                let _ = workbench.update(cx, |this, cx| {
                    let ids = this.files_beside(id).into_iter();
                    let kept = |other: &Id| this.files.iter().any(|f| f.id == *other && f.pinned);
                    let ids = ids
                        .filter(|&other| which(id, other) && !kept(&other))
                        .collect();
                    this.close_files(ids, window, cx);
                });
            })
        };
        let menu = menu
            .separator()
            .item(one("Rename", Self::rename_file_from_menu).disabled(gone))
            .separator()
            .item(one(pin, |this, id, _, cx| this.toggle_file_pin(id, cx)))
            .item(one("Copy Tab ID", Self::copy_file_tab_id))
            .separator()
            .item(one("Close", Self::request_close_file))
            .item(many("Close Others", |id, other| other != id).disabled(alone))
            .item(many("Close All Editor Tabs", |_, _| true))
            .separator();
        let menu = if markdown {
            menu.item(one("Open Markdown Preview", Self::open_markdown_preview))
                .separator()
        } else {
            menu
        };
        menu.item(one("Copy Path", |this, id, _, cx| {
            this.copy_file_path(id, false, cx);
        }))
        .item(one("Copy Relative Path", |this, id, _, cx| {
            this.copy_file_path(id, true, cx);
        }))
        .separator()
        .item(one("Open Containing Folder", |this, id, _, cx| {
            let file = this.files.iter().find(|file| file.id == id);
            if let Some(folder) = file.and_then(|file| file.path.parent()) {
                cx.open_with_system(folder);
            }
        }))
    }

    /// Take the name of the file into a field on its tab, with its stem chosen.
    fn rename_file_from_menu(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let name = file_name(&file.path);
        let stem = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
        self.type_name(Named::File(id), name, window, cx);
        if let Some(rename) = &self.renaming {
            rename.input.clone().update(cx, |input, cx| {
                input.set_selected_range(0..stem, cx);
            });
        }
    }

    fn copy_file_tab_id(&mut self, id: Id, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter().find(|file| file.id == id) {
            let path = file.path.display();
            let id = self.copied_tab_id(id);
            let reference = format!("orcxideTabId: {id}\ntabKind: editor\nfilePath: {path}");
            self.copy_tab_reference(reference, cx);
        }
    }

    /// Put the path of the file on the clipboard, whole or from the top of its workspace.
    fn copy_file_path(&self, id: Id, relative: bool, cx: &Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let inside = file
            .workspace
            .as_deref()
            .filter(|_| relative)
            .and_then(|workspace| file.path.strip_prefix(workspace).ok());
        let path = inside.unwrap_or(&file.path).display().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(path));
    }

    /// The tab of a file.
    pub(super) fn file_pill(
        &self,
        file: &FileView,
        (group, place): (&Group, usize),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = file.id;
        let shown = group.shown == Some(Item::File(id));
        let group = group.id;
        let unsaved = file.unsaved(cx);
        let deleted = file.outside == Outside::Deleted;
        let mut title = self.file_title(file);
        if unsaved {
            title.push_str(" •");
        }
        let workbench = cx.weak_entity();
        let renaming = self.renaming.as_ref().filter(|r| r.of == Named::File(id));
        let over = SharedString::from(format!("file-tab-{id}"));
        let dragged = Dragged {
            item: Item::File(id),
            title: title.clone().into(),
        };
        let within = file
            .workspace
            .as_deref()
            .and_then(|workspace| file.path.strip_prefix(workspace).ok());
        let card = Card {
            title: file_name(&file.path).into(),
            description: Some(within.unwrap_or(&file.path).display().to_string().into()),
            program: tr("Editor").into(),
        };
        pill()
            .id(("file-tab", id))
            .group(over.clone())
            .max_w_64()
            .overflow_hidden()
            .cursor_pointer()
            .map(|pill| self.pill_look(pill, shown, group, cx))
            .map(|pill| Self::takes_pages(pill, cx))
            // While its name is typed, a tab does not move or close.
            .when(renaming.is_none(), |pill| {
                pill.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2
                        && let Some(file) = this.files.iter_mut().find(|file| file.id == id)
                    {
                        file.preview = false;
                    }
                    this.follow_file(id, true, window, cx);
                    this.show_file_tab(id, window, cx);
                }))
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                .on_aux_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        let pinned = this.files.iter().any(|file| file.id == id && file.pinned);
                        if event.is_middle_click() && !pinned {
                            this.request_close_file(id, window, cx);
                        }
                    },
                ))
            })
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                if !this.brought_over(dragged.item, window, cx) {
                    this.move_item(dragged.item, group, place, window, cx);
                }
            }))
            .drag_over::<DraggedPane>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                this.pane_to_new_tab(dragged.pane, group, place, window, cx);
            }))
            .child(Icon::new(IconName::File).size_3p5().flex_none())
            .child(renaming.map_or_else(
                || {
                    div()
                        .overflow_hidden()
                        .when(
                            file.preview && !unsaved && !self.switching.no_preview,
                            Styled::italic,
                        )
                        .when(deleted, Styled::line_through)
                        .child(title)
                },
                |rename| Self::name_field(rename, cx).w_40(),
            ))
            .child(
                div()
                    .id(("close-file", id))
                    .flex_none()
                    .cursor_pointer()
                    .child(close_glyph(file.pinned, over))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.request_close_file(id, window, cx);
                    })),
            )
            .map(|pill| match renaming {
                None => with_card(pill, card, IconName::File),
                Some(_) => pill,
            })
            .context_menu(move |menu, window, cx| Self::file_menu(&workbench, id, menu, window, cx))
    }
}
