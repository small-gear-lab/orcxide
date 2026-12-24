// What the menu and the keys of the explorer do follows Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/right-sidebar/file-explorer/panel/file-explorer-row-context-menu.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/selection/useFileExplorerKeys.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerInlineInput.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileDeletion.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is done with the files of the explorer: its menu, its keys, the field for a name, and the question before
//! something is deleted.

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::operations;
use orcxide_terminal::SpawnOptions;

use super::view::folder_glob;
use super::{Row, Workbench};
use crate::i18n::{tr, trf};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::file_name;
use crate::workbench::shortcuts;
use crate::workbench::side::Side;

pub(in crate::workbench) const CONTEXT: &str = "Explorer";
const MENU: &str = "ExplorerMenu";

/// How many files of a directory that is deleted are counted.
const COUNTED: usize = 10_000;

/// Move to the trash of the desktop; injected so that tests leave that of whoever runs them alone.
pub(in crate::workbench) type Trash = fn(&Path) -> Result<(), String>;

pub(in crate::workbench) fn trash() -> Trash {
    if cfg!(test) {
        |_| Err("no-trash".to_owned())
    } else {
        |path| trash::delete(path).map_err(|error| error.to_string())
    }
}

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        explorer,
        [
            Up,
            Down,
            Fold,
            Unfold,
            Open,
            RenameChosen,
            DeleteChosen,
            CopyPath,
            CopyRelativePath,
            ToggleDotfiles,
            ShowMenu,
            Leave
        ]
    );
    gpui_kit::actions!(explorer_menu, [MenuUp, MenuDown, MenuChoose, MenuDismiss]);
}
pub(in crate::workbench) use keys::{CopyPath, CopyRelativePath, DeleteChosen};
use keys::{
    Down, Fold, Leave, MenuChoose, MenuDismiss, MenuDown, MenuUp, Open, RenameChosen, ShowMenu,
    ToggleDotfiles, Unfold, Up,
};

/// The keys of a list and a menu. Those that can be changed are with the other shortcuts.
pub(in crate::workbench) fn bind_keys(cx: &mut App) {
    let list = Some(CONTEXT);
    let menu = Some(MENU);
    cx.bind_keys([
        KeyBinding::new("up", Up, list),
        KeyBinding::new("down", Down, list),
        KeyBinding::new("left", Fold, list),
        KeyBinding::new("right", Unfold, list),
        KeyBinding::new("space", Open, list),
        KeyBinding::new("enter", RenameChosen, list),
        KeyBinding::new("shift-f10", ShowMenu, list),
        KeyBinding::new("menu", ShowMenu, list),
        KeyBinding::new("escape", Leave, list),
        KeyBinding::new("ctrl-shift-.", ToggleDotfiles, list),
        KeyBinding::new("ctrl->", ToggleDotfiles, list),
        KeyBinding::new("up", MenuUp, menu),
        KeyBinding::new("down", MenuDown, menu),
        KeyBinding::new("enter", MenuChoose, menu),
        KeyBinding::new("space", MenuChoose, menu),
        KeyBinding::new("escape", MenuDismiss, menu),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    NewFile,
    NewFolder,
    CopyPath,
    CopyRelativePath,
    Duplicate,
    OpenInTerminal,
    FindInFolder,
    OpenWithDefault,
    OpenContainingFolder,
    Rename,
    Delete,
}

impl Item {
    fn label(self) -> &'static str {
        match self {
            Self::NewFile => tr("New File"),
            Self::NewFolder => tr("New Folder"),
            Self::CopyPath => tr("Copy Path"),
            Self::CopyRelativePath => tr("Copy Relative Path"),
            Self::Duplicate => tr("Duplicate"),
            Self::OpenInTerminal => tr("Open in Terminal"),
            Self::FindInFolder => tr("Find in Folder"),
            Self::OpenWithDefault => tr("Open with Default App"),
            Self::OpenContainingFolder => tr("Open Containing Folder"),
            Self::Rename => tr("Rename"),
            Self::Delete => tr("Delete"),
        }
    }

    fn key(self, cx: &App) -> String {
        match self {
            Self::CopyPath => shortcuts::hint(&CopyPath, cx),
            Self::CopyRelativePath => shortcuts::hint(&CopyRelativePath, cx),
            Self::Rename => "Enter".to_owned(),
            Self::Delete => shortcuts::hint(&DeleteChosen, cx),
            _ => String::new(),
        }
    }
}

/// The menu of a row, or of the space under the rows.
pub(super) struct Menu {
    path: Option<String>,
    at: Point<Pixels>,
    items: Vec<Item>,
    chosen: usize,
    focus: FocusHandle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Folder,
    Rename,
}

/// The field for the name of what is made or renamed.
pub(super) struct Naming {
    pub(super) kind: Kind,
    /// The directory of what is made, or what is renamed; empty for the top.
    pub(super) at: String,
    pub(super) input: Entity<InputState>,
    _events: Subscription,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(above, _)| above)
}

fn joined(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

/// `path` with `from` at its start replaced by `to`, when it is `from` or inside it.
fn moved(path: &str, from: &str, to: &str) -> Option<String> {
    let rest = path.strip_prefix(from)?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
}

impl Workbench {
    fn row_of(&self, path: &str) -> Option<(usize, Row)> {
        let rows = self.explorer.rows().into_iter().enumerate();
        rows.into_iter().find(|(_, row)| row.path == path)
    }

    pub(in crate::workbench) fn focus_explorer(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_focus.focus(window, cx);
        cx.notify();
    }

    /// Choose a row, and bring it into view.
    pub(super) fn select(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some((index, _)) = self.row_of(&path) {
            self.explorer.scroll.scroll_to_item(index);
        }
        self.explorer.selected = Some(path);
        cx.notify();
    }

    /// Unfold the directories above `path`, so that it is seen.
    fn reveal(&mut self, path: &str) {
        let mut above = parent(path);
        while !above.is_empty() {
            self.explorer.open.insert(above.to_owned());
            above = parent(above);
        }
    }

    fn step_row(&mut self, down: bool, cx: &mut Context<Self>) {
        let rows = self.explorer.rows();
        let chosen = self.explorer.selected.as_deref();
        let at = rows
            .iter()
            .position(|row| Some(row.path.as_str()) == chosen);
        let next = match at {
            Some(at) if down => (at + 1).min(rows.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        if let Some(row) = rows.get(next) {
            self.select(row.path.clone(), cx);
        }
    }

    /// Left folds a directory or goes to the one above; right unfolds it or goes into it.
    fn fold(&mut self, unfold: bool, cx: &mut Context<Self>) {
        let Some(path) = self.explorer.selected.clone() else {
            return;
        };
        let Some((_, row)) = self.row_of(&path) else {
            return;
        };
        let open = self.explorer.open.contains(&path);
        if unfold {
            if row.directory && !open {
                self.explorer.open.insert(path);
                cx.notify();
            } else if row.directory {
                self.step_row(true, cx);
            }
        } else if row.directory && open {
            self.explorer.open.remove(&path);
            cx.notify();
        } else if !parent(&path).is_empty() {
            self.select(parent(&path).to_owned(), cx);
        }
    }

    fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.explorer.selected.as_deref();
        if let Some((index, _)) = chosen.and_then(|path| self.row_of(path)) {
            self.choose_row(index, window, cx);
            self.focus_explorer(window, cx);
        }
    }

    /// Whether the file of a row is on disk; one that git lists as removed is not.
    fn on_disk(&self, path: &str) -> bool {
        operations::existing(&self.explorer.root, path).is_ok()
    }

    fn items(&self, path: Option<&str>) -> Vec<Item> {
        let mut items = vec![Item::NewFile, Item::NewFolder];
        let Some((path, (_, row))) = path.and_then(|p| Some((p, self.row_of(p)?))) else {
            return items;
        };
        if !self.on_disk(path) {
            return vec![Item::CopyPath, Item::CopyRelativePath];
        }
        items.extend([Item::CopyPath, Item::CopyRelativePath]);
        if row.directory {
            items.extend([Item::OpenInTerminal, Item::FindInFolder]);
        } else {
            items.push(Item::Duplicate);
        }
        items.extend([Item::OpenWithDefault, Item::OpenContainingFolder]);
        items.extend([Item::Rename, Item::Delete]);
        items
    }

    pub(super) fn open_menu(
        &mut self,
        path: Option<String>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = &path {
            self.explorer.selected = Some(path.clone());
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.explorer.naming = None;
        self.explorer.menu = Some(Menu {
            items: self.items(path.as_deref()),
            path,
            at,
            chosen: 0,
            focus,
        });
        cx.notify();
    }

    /// The menu of the chosen row, under it.
    fn menu_of_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.explorer.selected.clone();
        let index = path.as_deref().and_then(|p| Some(self.row_of(p)?.0));
        let scroll = &self.explorer.scroll;
        let at = index
            .and_then(|index| scroll.bounds_for_item(index))
            .map_or_else(
                || scroll.bounds().origin,
                |row| point(row.left() + px(24.), row.bottom() + scroll.offset().y),
            );
        self.open_menu(path, at, window, cx);
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer.menu = None;
        self.focus_explorer(window, cx);
    }

    fn step_menu(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.explorer.menu {
            let count = menu.items.len();
            let step = if down { 1 } else { count - 1 };
            menu.chosen = (menu.chosen + step) % count;
            cx.notify();
        }
    }

    fn choose_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.explorer.menu else {
            return;
        };
        let (Some(&item), path) = (menu.items.get(index), menu.path.clone()) else {
            return;
        };
        self.close_menu(window, cx);
        match (item, path) {
            (Item::NewFile, path) => self.name_new(Kind::File, path.as_deref(), window, cx),
            (Item::NewFolder, path) => self.name_new(Kind::Folder, path.as_deref(), window, cx),
            (Item::CopyPath, Some(path)) => self.copy_path(&path, false, cx),
            (Item::CopyRelativePath, Some(path)) => self.copy_path(&path, true, cx),
            (Item::Duplicate, Some(path)) => self.duplicate(path, window, cx),
            (Item::Rename, Some(path)) => self.name_again(&path, window, cx),
            (Item::Delete, Some(path)) => self.ask_delete(path, window, cx),
            (Item::OpenInTerminal, Some(path)) => self.terminal_in(&path, window, cx),
            (Item::FindInFolder, Some(path)) => {
                self.find_in_folder(folder_glob(&path), window, cx);
            }
            (Item::OpenWithDefault, Some(path)) => {
                cx.open_with_system(&self.explorer.root.join(path));
            }
            (Item::OpenContainingFolder, Some(path)) => {
                cx.open_with_system(&self.explorer.root.join(parent(&path)));
            }
            (_, None) => {}
        }
    }

    /// A new terminal tab that starts in the directory.
    pub(in crate::workbench) fn terminal_in(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = SpawnOptions {
            working_directory: Some(self.explorer.root.join(path)),
            ..self.new_shell()
        };
        self.overlay = None;
        // Beside no pane: the daemon would start it where that one is.
        self.open_tab(options, None, window, cx);
    }

    fn copy_path(&self, path: &str, relative: bool, cx: &Context<Self>) {
        let text = if relative {
            path.to_owned()
        } else {
            self.explorer.root.join(path).display().to_string()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Show the field for a new file or directory, in the directory of `path`.
    fn name_new(
        &mut self,
        kind: Kind,
        path: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory =
            path.and_then(|path| self.row_of(path))
                .map_or_else(String::new, |(_, row)| {
                    if row.directory {
                        row.path
                    } else {
                        parent(&row.path).to_owned()
                    }
                });
        if !directory.is_empty() {
            self.reveal(&directory);
            self.explorer.open.insert(directory.clone());
        }
        self.show_field(kind, directory, "", window, cx);
    }

    /// Show the field for the new name of `path`, with its stem chosen.
    fn name_again(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.on_disk(path) {
            return;
        }
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        self.show_field(Kind::Rename, path.to_owned(), &name, window, cx);
    }

    fn show_field(
        &mut self,
        kind: Kind,
        at: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name.to_owned()));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.take_name(true, window, cx),
            // As in Orca, a press elsewhere keeps what was typed.
            InputEvent::Blur => this.take_name(false, window, cx),
            _ => {}
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            let stem = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
            input.set_selected_range(0..stem, cx);
        });
        self.explorer.problem = None;
        self.explorer.naming = Some(Naming {
            kind,
            at,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn drop_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer.naming = None;
        self.focus_explorer(window, cx);
    }

    /// Do what the field was shown for. `entered` is by Return, which keeps the keys in the explorer.
    fn take_name(&mut self, entered: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Naming {
            kind, at, input, ..
        }) = self.explorer.naming.take()
        else {
            return;
        };
        if entered {
            self.focus_explorer(window, cx);
        }
        cx.notify();
        let name = input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        if kind == Kind::Rename {
            let to = joined(parent(&at), &name);
            if to != at {
                self.rename_file(at, to, window, cx);
            }
            return;
        }
        let path = joined(&at, &name);
        let directory = kind == Kind::Folder;
        let made = path.clone();
        self.change_files(
            move |root| operations::create(root, &made, directory).map(drop),
            move |this, window, cx| {
                this.reveal(&path);
                this.explorer.selected = Some(path.clone());
                if !directory {
                    let file = this.explorer.root.join(&path);
                    this.view_file(&file, window, cx);
                }
            },
            window,
            cx,
        );
    }

    fn rename_file(&self, from: String, to: String, window: &Window, cx: &Context<Self>) {
        let (old, new) = (from.clone(), to.clone());
        self.change_files(
            move |root| operations::rename(root, &old, &new).map(drop),
            move |this, _, _| {
                let open = std::mem::take(&mut this.explorer.open);
                this.explorer.open = open
                    .into_iter()
                    .map(|path| moved(&path, &from, &to).unwrap_or(path))
                    .collect();
                // The editors go with their files, and keep what was typed.
                let (old, new) = (this.explorer.root.join(&from), this.explorer.root.join(&to));
                for file in &mut this.files {
                    if let Ok(rest) = file.path.strip_prefix(&old) {
                        file.path = if rest.as_os_str().is_empty() {
                            new.clone()
                        } else {
                            new.join(rest)
                        };
                    }
                }
                this.reveal(&to);
                this.explorer.selected = Some(to);
            },
            window,
            cx,
        );
    }

    fn duplicate(&self, path: String, window: &Window, cx: &Context<Self>) {
        let above = parent(&path).to_owned();
        let root = self.explorer.root.clone();
        let copying = cx.background_spawn(async move { operations::duplicate(&root, &path) });
        cx.spawn_in(window, async move |this, cx| {
            let done = copying.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(copy) => {
                        let name = file_name(&copy);
                        this.explorer.selected = Some(joined(&above, &name));
                        this.explorer.problem = None;
                    }
                    Err(error) => this.explorer.problem = Some(error.to_string().into()),
                }
                this.read_tree(window, cx).detach();
                cx.notify();
            });
        })
        .detach();
    }

    /// Run `change` aside, say what went wrong or else do `then`, and read the files again.
    fn change_files(
        &self,
        change: impl FnOnce(&Path) -> io::Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let root: PathBuf = self.explorer.root.clone();
        let changing = cx.background_spawn({
            let root = root.clone();
            async move { change(&root) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = changing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Another workspace may be shown by now.
                if this.explorer.root != root {
                    return;
                }
                this.explorer.problem = done.as_ref().err().map(|e| e.to_string().into());
                if done.is_ok() {
                    then(this, window, cx);
                }
                this.read_tree(window, cx).detach();
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask before a file or a directory goes to the trash, naming what goes with it.
    fn ask_delete(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.on_disk(&path) {
            return;
        }
        let root = self.explorer.root.clone();
        let full = root.join(&path);
        let ticket = self.next_id();
        let delete = Choice::new("delete", "Delete", true, {
            let (root, path) = (root.clone(), path.clone());
            move |this, window, cx| this.trash_file(root.clone(), path.clone(), window, cx)
        });
        let mut confirmation = Confirmation::new(
            trf("Delete “{}”?", &[&file_name(&full)]),
            vec![Line::Text(full.display().to_string())],
            vec![delete],
            ticket,
            cx,
        )
        .back_to(self.explorer_focus.clone());
        confirmation.waiting = true;
        self.ask_confirmation(confirmation, window, cx);
        let looking = cx.background_spawn(async move {
            // A link to a directory is only a link.
            let directory = full.symlink_metadata().is_ok_and(|m| m.is_dir());
            (directory, operations::contents(&root, &path, COUNTED), full)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (directory, inside, full) = looking.await;
            let _ = this.update(cx, |this, cx| {
                let mut lines = vec![Line::Text(full.display().to_string())];
                if directory && inside.is_empty() {
                    lines.push(Line::Text(tr("The folder holds no files.").to_owned()));
                }
                lines.extend(listed("Files in it that are deleted too: {}", &inside));
                for file in this.unsaved_files(cx) {
                    if file.starts_with(&full) {
                        lines.push(Line::Warning(trf(
                            "Unsaved changes of {} will be lost",
                            &[&file_name(&file)],
                        )));
                    }
                }
                lines.push(Line::Text(tr("It is moved to the trash.").to_owned()));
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

    fn trash_file(&self, root: PathBuf, path: String, window: &Window, cx: &Context<Self>) {
        let full = root.join(&path);
        let trash = self.trash;
        let trashing = cx.background_spawn({
            let (root, path) = (root.clone(), path.clone());
            async move {
                let found = operations::existing(&root, &path).map_err(|e| e.to_string())?;
                trash(&found)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = trashing.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) => this.gone(&full, window, cx),
                Err(why) => this.ask_delete_for_good(root, path, why, window, cx),
            });
        })
        .detach();
    }

    /// The trash refused: ask before it is removed for good.
    fn ask_delete_for_good(
        &mut self,
        root: PathBuf,
        path: String,
        why: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = root.join(&path);
        let name = file_name(&full);
        let ticket = self.next_id();
        let delete = Choice::new(
            "delete",
            "Delete permanently",
            true,
            move |_, window, cx| {
                let (root, path, full) = (root.clone(), path.clone(), full.clone());
                let deleting = cx.background_spawn(async move { operations::delete(&root, &path) });
                cx.spawn_in(window, async move |this, cx| {
                    let done = deleting.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        if let Err(error) = &done {
                            this.explorer.problem = Some(error.to_string().into());
                        }
                        // Part of a directory may be gone even then.
                        if done.is_ok() {
                            this.gone(&full, window, cx);
                        } else {
                            this.read_tree(window, cx).detach();
                            cx.notify();
                        }
                    });
                })
                .detach();
            },
        );
        let lines = vec![
            Line::Text(why),
            Line::Warning(tr("Deleting it for good cannot be undone.").to_owned()),
        ];
        let confirmation = Confirmation::new(
            trf("“{}” could not be moved to the trash", &[&name]),
            lines,
            vec![delete],
            ticket,
            cx,
        )
        .back_to(self.explorer_focus.clone());
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Forget what was at `full`: the editors that had it, and the choice of it.
    fn gone(&mut self, full: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_files(|file| file.path.starts_with(full), cx);
        self.explorer.selected = None;
        self.explorer.problem = None;
        self.read_tree(window, cx).detach();
        if self.side == Some(Side::Files) && self.confirmation.is_none() {
            self.focus_explorer(window, cx);
        }
        cx.notify();
    }

    /// The actions of the keys, on the list of the files.
    pub(super) fn explorer_actions(list: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        list.on_action(cx.listener(|this, _: &Up, _, cx| this.step_row(false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step_row(true, cx)))
            .on_action(cx.listener(|this, _: &Fold, _, cx| this.fold(false, cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| this.fold(true, cx)))
            .on_action(cx.listener(|this, _: &Open, window, cx| this.open_chosen(window, cx)))
            .on_action(cx.listener(|this, _: &RenameChosen, window, cx| {
                if let Some(path) = this.explorer.selected.clone() {
                    this.name_again(&path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteChosen, window, cx| {
                if let Some(path) = this.explorer.selected.clone() {
                    this.ask_delete(path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| {
                if let Some(path) = this.explorer.selected.clone() {
                    this.copy_path(&path, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyRelativePath, _, cx| {
                if let Some(path) = this.explorer.selected.clone() {
                    this.copy_path(&path, true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleDotfiles, _, cx| this.toggle_dotfiles(cx)))
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.menu_of_chosen(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.focus_active(window, cx)))
    }

    /// The field where a name is typed, as a row of the tree.
    pub(super) fn name_row(naming: &Naming, depth: usize, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .pl(px(8.) + px(16.) * depth + px(18.))
            .pr_3()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.drop_name(window, cx);
                }
            }))
            .child(div().flex_1().child(Input::new(&naming.input)))
            .into_any_element()
    }

    /// The menu, over the window where it was asked for.
    pub(super) fn explorer_menu(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.explorer.menu.as_ref()?;
        let theme = cx.theme();
        let items = menu.items.iter().enumerate().map(|(index, &item)| {
            div()
                .id(("menu-item", index))
                .flex()
                .justify_between()
                .gap_4()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                // Before the parts that belong together.
                .when(
                    index > 0 && matches!(item, Item::CopyPath | Item::Rename),
                    Styled::mt_1,
                )
                .when(menu.chosen == index, |row| row.bg(theme.secondary))
                .hover(|row| row.bg(theme.secondary))
                .child(
                    div()
                        .when(item == Item::Delete, |label| label.text_color(theme.danger))
                        .child(item.label()),
                )
                .child(div().text_color(theme.muted_foreground).child(item.key(cx)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.choose_item(index, window, cx);
                }))
        });
        let card = div()
            .id("explorer-menu")
            .key_context(MENU)
            .track_focus(&menu.focus)
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(260.))
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .on_action(cx.listener(|this, _: &MenuUp, _, cx| this.step_menu(false, cx)))
            .on_action(cx.listener(|this, _: &MenuDown, _, cx| this.step_menu(true, cx)))
            .on_action(cx.listener(|this, _: &MenuChoose, window, cx| {
                let chosen = this.explorer.menu.as_ref().map_or(0, |m| m.chosen);
                this.choose_item(chosen, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MenuDismiss, window, cx| {
                this.close_menu(window, cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_menu(window, cx)))
            .children(items);
        Some(deferred(
            anchored()
                .position(menu.at)
                .snap_to_window_with_margin(px(8.))
                .child(card),
        ))
    }
}
