// What the menu and the keys of the explorer do follows Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/right-sidebar/file-explorer/panel/file-explorer-row-context-menu.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/selection/useFileExplorerKeys.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/useFileExplorerInlineInput.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is done with the files of the explorer: its menu, its keys and the field for a name.

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::operations;
use orcxide_terminal::SpawnOptions;

use super::history::Way;
use super::selection::{Mode, Selection};
use super::undo::Op;
use super::view::folder_glob;
use super::{Row, Workbench};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::file_view::is_markdown;
use crate::workbench::removal::file_name;
use crate::workbench::settings::Section;
use crate::workbench::shortcuts;
use crate::workbench::side::Side;

pub(in crate::workbench) const CONTEXT: &str = "Explorer";
const MENU: &str = "ExplorerMenu";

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
            ExtendUp,
            ExtendDown,
            UndoFiles,
            RedoFiles,
            ShowMenu,
            FindByName,
            Leave
        ]
    );
    gpui_kit::actions!(explorer_menu, [MenuUp, MenuDown, MenuChoose, MenuDismiss]);
}
pub(in crate::workbench) use keys::{
    CopyPath, CopyRelativePath, DeleteChosen, Down, Fold, Open, RedoFiles, RenameChosen,
    ToggleDotfiles, UndoFiles, Unfold, Up,
};
use keys::{
    ExtendDown, ExtendUp, FindByName, Leave, MenuChoose, MenuDismiss, MenuDown, MenuUp, ShowMenu,
};

/// The keys of a list and a menu. Those that can be changed are with the other shortcuts.
pub(in crate::workbench) fn bind_keys(cx: &mut App) {
    let list = Some(CONTEXT);
    let menu = Some(MENU);
    cx.bind_keys([
        KeyBinding::new("up", Up, list),
        KeyBinding::new("down", Down, list),
        KeyBinding::new("shift-up", ExtendUp, list),
        KeyBinding::new("shift-down", ExtendDown, list),
        KeyBinding::new("left", Fold, list),
        KeyBinding::new("right", Unfold, list),
        KeyBinding::new("space", Open, list),
        KeyBinding::new("enter", RenameChosen, list),
        KeyBinding::new("shift-f10", ShowMenu, list),
        KeyBinding::new("menu", ShowMenu, list),
        KeyBinding::new("ctrl-f", FindByName, list),
        KeyBinding::new("escape", Leave, list),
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
    /// The file itself, to be pasted by a file manager.
    Copy,
    CopyPath,
    CopyRelativePath,
    Duplicate,
    AddAsProject,
    OpenInTerminal,
    OpenInBrowser,
    MarkdownPreview,
    CollapseFolder,
    FindInFolder,
    /// The list of apps, in place of the menu.
    OpenIn,
    /// An app of that list, by its place.
    App(usize),
    CustomizeApps,
    OpenWithDefault,
    OpenContainingFolder,
    Rename,
    Delete,
}

impl Item {
    fn label(self, several: bool) -> &'static str {
        match self {
            Self::CopyPath if several => tr("Copy Paths"),
            Self::CopyRelativePath if several => tr("Copy Relative Paths"),
            Self::NewFile => tr("New File"),
            Self::NewFolder => tr("New Folder"),
            Self::Copy => tr("Copy"),
            Self::AddAsProject => tr("Add as Project..."),
            Self::OpenInBrowser => tr("Open in Orcxide Browser"),
            Self::MarkdownPreview => tr("Open Markdown Preview"),
            Self::OpenIn => tr("Open in"),
            // Its name is that of the app, which the menu has.
            Self::App(_) => "",
            Self::CustomizeApps => tr("Customize apps..."),
            Self::CopyPath => tr("Copy Path"),
            Self::CopyRelativePath => tr("Copy Relative Path"),
            Self::Duplicate => tr("Duplicate"),
            Self::OpenInTerminal => tr("Open in Terminal"),
            Self::CollapseFolder => tr("Collapse Folder"),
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
            Self::OpenIn => "▸".to_owned(),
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
    /// Whether it acts on several chosen rows.
    several: bool,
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

pub(super) fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(above, _)| above)
}

pub(super) fn joined(directory: &str, name: &str) -> String {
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
    /// The row that shows `path`, as the row of `path` also where folders share it.
    pub(super) fn row_of(&self, path: &str) -> Option<(usize, Row)> {
        let mut rows = self.explorer.rows().into_iter().enumerate();
        let (index, mut row) = rows.find(|(_, row)| row.holds(path))?;
        if row.path != path {
            path.clone_into(&mut row.path);
            path.rsplit('/')
                .next()
                .unwrap_or_default()
                .clone_into(&mut row.name);
        }
        Some((index, row))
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
        self.explorer.chosen = Selection::one(path);
        cx.notify();
    }

    /// A press with Ctrl or Shift, which only chooses.
    pub(super) fn choose_more(&mut self, path: String, mode: Mode, cx: &mut Context<Self>) {
        let rows = self.explorer.rows();
        let ordered: Vec<String> = rows.iter().flat_map(|r| r.paths().to_vec()).collect();
        self.explorer.chosen.press(&ordered, path, mode);
        cx.notify();
    }

    /// The rows that are acted on.
    pub(super) fn chosen_paths(&self) -> Vec<String> {
        let chosen = &self.explorer.chosen;
        if chosen.paths.is_empty() {
            return chosen.active.iter().cloned().collect();
        }
        chosen.paths.iter().cloned().collect()
    }

    /// Show what is at `target` chosen in the file list, a directory unfolded; what is outside of the workspace in
    /// the file manager.
    pub(in crate::workbench) fn show_in_explorer(
        &mut self,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown_side() != Some(Side::Files) {
            self.toggle_side(Side::Files, window, cx);
        }
        let root = &self.explorer.root;
        // The paths of git start at the real top, and the workspace may be reached by a link.
        let resolved = root.canonicalize().ok();
        let inside = target
            .strip_prefix(root)
            .ok()
            .or_else(|| target.strip_prefix(resolved.as_ref()?).ok())
            .and_then(Path::to_str)
            .filter(|_| self.shown_side() == Some(Side::Files))
            .map(str::to_owned);
        let Some(path) = inside else {
            let folder = if target.is_dir() {
                Some(target)
            } else {
                target.parent()
            };
            if let Some(folder) = folder {
                cx.open_with_system(folder);
            }
            return;
        };
        if !path.is_empty() {
            // The name filter may hide it.
            self.explorer.filter = None;
            self.reveal(&path);
            if target.is_dir() {
                self.explorer.open.insert(path.clone());
            }
        }
        let read = self.read_tree(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            read.await;
            let _ = this.update(cx, |this, cx| this.select(path, cx));
        })
        .detach();
    }

    /// Unfold the directories above `path`, so that it is seen.
    pub(super) fn reveal(&mut self, path: &str) {
        let mut above = parent(path);
        while !above.is_empty() {
            self.explorer.open.insert(above.to_owned());
            above = parent(above);
        }
    }

    fn step_row(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let rows = self.explorer.rows();
        let chosen = self.explorer.chosen.active.as_deref();
        let at = rows
            .iter()
            .position(|row| chosen.is_some_and(|chosen| row.holds(chosen)));
        let next = match at {
            Some(at) if down => (at + 1).min(rows.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        if let Some(row) = rows.get(next) {
            if extend {
                self.explorer.scroll.scroll_to_item(next);
                self.choose_more(row.path.clone(), Mode::Range, cx);
            } else {
                self.select(row.path.clone(), cx);
            }
        }
    }

    /// Left folds a directory or goes to the one above; right unfolds it or goes into it.
    fn fold(&mut self, unfold: bool, cx: &mut Context<Self>) {
        let Some(path) = self.explorer.chosen.active.clone() else {
            return;
        };
        let Some((_, row)) = self.row_of(&path) else {
            return;
        };
        // In a shared row Left and Right first go from folder to folder.
        let at = row.chain.iter().position(|held| held == &path);
        let beside = at.and_then(|at| {
            let beside = if unfold {
                Some(at + 1)
            } else {
                at.checked_sub(1)
            };
            row.chain.get(beside?).cloned()
        });
        if let Some(beside) = beside {
            self.select(beside, cx);
            return;
        }
        let above = row.chain.first().unwrap_or(&path);
        let open = self.explorer.open.contains(&path);
        if unfold {
            if row.directory && !open {
                self.explorer.open.insert(path);
                cx.notify();
            } else if row.directory {
                self.step_row(true, false, cx);
            }
        } else if row.directory && open {
            self.explorer.open.remove(&path);
            cx.notify();
        } else if !parent(above).is_empty() {
            self.select(parent(above).to_owned(), cx);
        }
    }

    fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.explorer.chosen.active.as_deref();
        if let Some((index, row)) = chosen.and_then(|path| self.row_of(path)) {
            if row.directory {
                self.toggle_folder(row.path, cx);
            } else {
                self.choose_row(index, window, cx);
            }
            self.focus_explorer(window, cx);
        }
    }

    /// Whether the file of a row is on disk; one that git lists as removed is not.
    pub(super) fn on_disk(&self, path: &str) -> bool {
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
        // As in Orca, one file or folder at a time is copied itself.
        if self.explorer.chosen.paths.len() <= 1 {
            items.push(Item::Copy);
        }
        items.extend([Item::CopyPath, Item::CopyRelativePath]);
        if row.directory {
            if self.is_folder_project(&self.explorer.root) {
                items.push(Item::AddAsProject);
            }
            items.push(Item::OpenInTerminal);
            if self.explorer.open.contains(path) {
                items.push(Item::CollapseFolder);
            }
            items.push(Item::FindInFolder);
        } else {
            items.extend([Item::Duplicate, Item::OpenInBrowser]);
            if is_markdown(Path::new(path)) {
                items.push(Item::MarkdownPreview);
            }
        }
        items.extend([
            Item::OpenIn,
            Item::OpenWithDefault,
            Item::OpenContainingFolder,
        ]);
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
        // A press on one of the chosen rows keeps them all.
        if let Some(path) = &path
            && !self.explorer.chosen.paths.contains(path)
        {
            self.explorer.chosen = Selection::one(path.clone());
        }
        let several = path.is_some() && self.explorer.chosen.paths.len() > 1;
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.explorer.naming = None;
        self.explorer.menu = Some(Menu {
            items: self.items(path.as_deref()),
            path,
            at,
            chosen: 0,
            focus,
            several,
        });
        cx.notify();
    }

    /// The menu of the chosen row, under it.
    fn menu_of_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.explorer.chosen.active.clone();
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
        let several = menu.several;
        if item == Item::OpenIn {
            self.list_apps(cx);
            return;
        }
        self.close_menu(window, cx);
        match (item, path) {
            (Item::NewFile, path) => self.name_new(Kind::File, path.as_deref(), window, cx),
            (Item::NewFolder, path) => self.name_new(Kind::Folder, path.as_deref(), window, cx),
            (Item::CopyPath, Some(path)) => self.copy_paths(&self.acted(path, several), false, cx),
            (Item::CopyRelativePath, Some(path)) => {
                self.copy_paths(&self.acted(path, several), true, cx);
            }
            (Item::Duplicate, Some(path)) => {
                self.duplicate(self.acted(path, several), window, cx);
            }
            (Item::Rename, Some(path)) => self.name_again(&path, window, cx),
            (Item::Delete, Some(path)) => {
                self.ask_delete(&self.acted(path, several), window, cx);
            }
            (Item::Copy, Some(path)) => self.copy_file(&path, cx),
            (Item::AddAsProject, Some(path)) => self.ask_add_as_project(&path, window, cx),
            (Item::OpenInBrowser, Some(path)) => self.open_file_in_browser(&path, window, cx),
            (Item::MarkdownPreview, Some(path)) => {
                let file = self.explorer.root.join(path);
                self.preview_markdown(&file, window, cx);
            }
            (Item::App(at), Some(path)) => {
                if let Some(app) = self.prefs.open_in.get(at) {
                    let command = app.command.clone();
                    let path = self.explorer.root.join(path);
                    self.open_in_app(&command, &path, cx);
                }
            }
            (Item::CustomizeApps, _) => self.open_settings_at(Section::General, window, cx),
            (Item::OpenInTerminal, Some(path)) => self.terminal_in(&path, window, cx),
            (Item::CollapseFolder, Some(path)) => self.collapse_folder(&path, cx),
            (Item::FindInFolder, Some(path)) => {
                self.find_in_folder(folder_glob(&path), window, cx);
            }
            (Item::OpenWithDefault, Some(path)) => {
                cx.open_with_system(&self.explorer.root.join(path));
            }
            (Item::OpenContainingFolder, Some(path)) => {
                cx.open_with_system(&self.explorer.root.join(parent(&path)));
            }
            (_, None) | (Item::OpenIn, _) => {}
        }
    }

    /// Fold the folder `path` and all that is unfolded under it.
    fn collapse_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        let under = format!("{path}/");
        self.explorer
            .open
            .retain(|open| open != path && !open.starts_with(&under));
        cx.notify();
    }

    /// The apps of "Open in" take the place of the menu.
    fn list_apps(&mut self, cx: &mut Context<Self>) {
        let count = self.prefs.open_in.len();
        if let Some(menu) = &mut self.explorer.menu {
            menu.items = (0..count).map(Item::App).collect();
            menu.items.push(Item::CustomizeApps);
            menu.chosen = 0;
            cx.notify();
        }
    }

    /// What an entry of the menu of `path` acts on.
    fn acted(&self, path: String, several: bool) -> Vec<String> {
        if several {
            self.chosen_paths()
        } else {
            vec![path]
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

    /// Put the paths on the clipboard, one to a line.
    fn copy_paths(&self, paths: &[String], relative: bool, cx: &Context<Self>) {
        let text: Vec<String> = paths
            .iter()
            .map(|path| {
                if relative {
                    path.clone()
                } else {
                    self.explorer.root.join(path).display().to_string()
                }
            })
            .collect();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.join("\n")));
        }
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
                this.explorer.history.commit(Op::Create {
                    path: path.clone(),
                    folder: directory,
                });
                this.reveal(&path);
                this.explorer.chosen = Selection::one(path.clone());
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
                this.follow_move(&from, &to);
                this.reveal(&to);
                this.explorer.history.commit(Op::Rename {
                    from,
                    to: to.clone(),
                });
                this.explorer.chosen = Selection::one(to);
            },
            window,
            cx,
        );
    }

    /// Rename the file of the tab `id` to `typed`, never over another file.
    pub(in crate::workbench) fn rename_file_tab(
        &mut self,
        id: Id,
        typed: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let path = file.path.clone();
        let (Some(folder), Some(old)) = (path.parent(), path.file_name()) else {
            return;
        };
        let old = old.to_string_lossy().into_owned();
        if typed.is_empty() || typed == old {
            return;
        }
        match operations::rename(folder, &old, typed) {
            Ok(_) => {
                let root = self.explorer.root.clone();
                let new = folder.join(typed);
                // What the explorer shows follows, and can be undone there.
                if let (Ok(from), Ok(to)) = (path.strip_prefix(&root), new.strip_prefix(&root)) {
                    let (from, to) = (from.display().to_string(), to.display().to_string());
                    self.follow_move(&from, &to);
                    self.explorer.history.commit(Op::Rename { from, to });
                } else {
                    self.follow_files(folder, &old, typed);
                }
                self.keep_drafts(cx);
                self.remember();
                self.read_tree(window, cx).detach();
            }
            Err(error) => {
                let failed = trf("Failed to rename '{}'.", &[&old]);
                self.sidebar.report(format!("{failed} {error}"));
            }
        }
        cx.notify();
    }

    /// What was at `from` is at `to` now: the unfolded folders, the choice and the editors go with it.
    pub(super) fn follow_move(&mut self, from: &str, to: &str) {
        let open = std::mem::take(&mut self.explorer.open);
        self.explorer.open = open
            .into_iter()
            .map(|path| moved(&path, from, to).unwrap_or(path))
            .collect();
        self.explorer
            .chosen
            .follow(|path| Some(moved(path, from, to).unwrap_or_else(|| path.to_owned())));
        self.follow_files(&self.explorer.root.clone(), from, to);
    }

    /// The editors go with their files, and keep what was typed.
    pub(in crate::workbench) fn follow_files(&mut self, root: &Path, from: &str, to: &str) {
        let (old, new) = (root.join(from), root.join(to));
        for file in &mut self.files {
            // A file that is given a name has one; one that only goes elsewhere with its folder does not.
            if file.path == old {
                file.untitled = None;
            }
            if let Ok(rest) = file.path.strip_prefix(&old) {
                file.path = if rest.as_os_str().is_empty() {
                    new.clone()
                } else {
                    new.join(rest)
                };
            }
        }
    }

    /// Copy each file beside itself. A copy cannot be undone, as in Orca.
    fn duplicate(&self, paths: Vec<String>, window: &Window, cx: &Context<Self>) {
        let root = self.explorer.root.clone();
        let mark = self.explorer.history.mark();
        let copying = cx.background_spawn({
            let root = root.clone();
            async move {
                let (mut copies, mut problem) = (Vec::new(), None);
                for path in paths {
                    // Folders that are chosen with the files are left.
                    if root
                        .join(&path)
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_dir())
                    {
                        continue;
                    }
                    match operations::duplicate(&root, &path) {
                        Ok(copy) => copies.push(joined(parent(&path), &file_name(&copy))),
                        Err(error) => problem = Some(error.to_string()),
                    }
                }
                (copies, problem)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (copies, problem) = copying.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.explorer.root != root {
                    return;
                }
                if !copies.is_empty() {
                    this.explorer.history.drop_through(mark);
                    this.explorer.chosen = Selection::default();
                    this.explorer.chosen.paths.extend(copies.iter().cloned());
                    this.explorer.chosen.active = copies.last().cloned();
                }
                this.explorer.problem = problem.map(Into::into);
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

    /// The actions of the keys, on the list of the files.
    pub(super) fn explorer_actions(list: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        list.on_action(cx.listener(|this, _: &Up, _, cx| this.step_row(false, false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step_row(true, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.step_row(false, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.step_row(true, true, cx)))
            .on_action(cx.listener(|this, _: &UndoFiles, window, cx| {
                this.replay(Way::Undo, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RedoFiles, window, cx| {
                this.replay(Way::Redo, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Fold, _, cx| this.fold(false, cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| this.fold(true, cx)))
            .on_action(cx.listener(|this, _: &Open, window, cx| this.open_chosen(window, cx)))
            .on_action(cx.listener(|this, _: &RenameChosen, window, cx| {
                if let Some(path) = this.explorer.chosen.active.clone() {
                    this.name_again(&path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteChosen, window, cx| {
                this.ask_delete(&this.chosen_paths(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| {
                this.copy_paths(&this.chosen_paths(), false, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyRelativePath, _, cx| {
                this.copy_paths(&this.chosen_paths(), true, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDotfiles, _, cx| this.toggle_dotfiles(cx)))
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.menu_of_chosen(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindByName, window, cx| {
                this.find_by_name(None, window, cx);
            }))
            // A character that is typed in the tree starts a search for it, and `/` an empty one.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                let held = stroke.modifiers;
                if this.explorer.naming.is_some()
                    || held.control
                    || held.alt
                    || held.platform
                    || stroke.key == "space"
                {
                    return;
                }
                let typed = stroke.key_char.as_deref().unwrap_or(&stroke.key);
                let mut characters = typed.chars();
                if let (Some(character), None) = (characters.next(), characters.next())
                    && !character.is_control()
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    let start = (character != '/').then(|| character.to_string());
                    this.find_by_name(start, window, cx);
                }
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
            let label: SharedString = match item {
                Item::App(at) => {
                    (self.prefs.open_in.get(at)).map_or_default(|app| app.label.clone().into())
                }
                _ => item.label(menu.several).into(),
            };
            div()
                .id(("menu-item", index))
                .debug_selector(move || format!("menu-item-{index}"))
                .flex()
                .justify_between()
                .gap_4()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                // Before the parts that belong together.
                .when(
                    index > 0
                        && (matches!(item, Item::Copy | Item::Rename | Item::CustomizeApps)
                            || item == Item::CopyPath && !menu.items.contains(&Item::Copy)),
                    Styled::mt_1,
                )
                .when(menu.chosen == index, |row| row.bg(theme.secondary))
                .hover(|row| row.bg(theme.secondary))
                .child(
                    div()
                        .when(item == Item::Delete, |label| label.text_color(theme.danger))
                        .child(label),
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
