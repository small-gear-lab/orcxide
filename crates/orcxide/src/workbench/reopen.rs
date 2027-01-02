// Which tabs come back follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/lib/workspace/persistence/workspace-session.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The tabs that are not terminals, across a restart: what is remembered of them, and bringing them back.

use std::path::Path;

use gpui_kit::*;

use super::file_view::When;
use super::{Tab, Workbench, Workspace};
use crate::groups::{Groups, Item};
use crate::layout::Id;
use crate::saved::{SavedBrowser, SavedFile, SavedGroups, SavedItem};

/// The longest address of a page that is remembered: the layout as a whole has a bound.
const MAX_ADDRESS: usize = 8 * 1024;

impl Workbench {
    pub(super) fn saved_files(&self, workspace: Option<&Path>) -> Vec<SavedFile> {
        let files = self.files.iter();
        files
            .filter(|file| file.workspace.as_deref() == workspace)
            .map(|file| SavedFile {
                path: file.path.clone(),
                preview: file.preview,
                pinned: file.pinned,
                untitled: file.untitled,
            })
            .collect()
    }

    /// How a tab of a group is named in what is remembered.
    pub(super) fn saved_item(&self, workspace: &Workspace, item: Item) -> Option<SavedItem> {
        match item {
            Item::Terminal(id) => {
                // Only what comes back has a place: the terminals whose panes are sessions of the daemon.
                let kept = |tab: &&Tab| {
                    let mut panes = tab.layout.panes().into_iter();
                    let session = |pane| self.panes.get(&pane).and_then(|pane| pane.session);
                    panes.any(|pane| session(pane).is_some())
                };
                let mut tabs = workspace.tabs.iter().filter(kept);
                tabs.position(|tab| tab.id == id).map(SavedItem::Terminal)
            }
            Item::File(id) => {
                let files = self.files.iter();
                let mut here = files.filter(|file| file.workspace == workspace.path);
                here.position(|file| file.id == id).map(SavedItem::File)
            }
            Item::Diff => Some(SavedItem::Diff),
            Item::Browser => Some(SavedItem::Browser),
            Item::Graph => Some(SavedItem::Graph),
            Item::Emulator => Some(SavedItem::Emulator),
        }
    }

    /// The pages of the browser, while a workspace has its tab.
    pub(super) fn saved_browser(&self) -> Option<SavedBrowser> {
        let mut workspaces = self.workspaces.iter();
        workspaces.find(|workspace| workspace.groups.of(Item::Browser).is_some())?;
        self.browser.pages_to_keep(MAX_ADDRESS)
    }

    /// Open a file in a tab of the workspace `at`, without showing it.
    pub(super) fn reopen_file(
        &mut self,
        at: usize,
        path: &Path,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Id {
        // One file has one editor.
        if let Some(open) = self.files.iter().find(|file| file.path == path) {
            return open.id;
        }
        let mut read = self.load(path.to_owned(), window, cx);
        read.workspace.clone_from(&self.workspaces[at].path);
        read.preview = preview;
        let id = read.id;
        self.files.push(read);
        id
    }

    /// Stand the tabs of a workspace in their groups again; `terminals` and `files` have the tab for each
    /// remembered place.
    pub(super) fn restore_groups(
        &mut self,
        at: usize,
        saved: &SavedGroups,
        terminals: &[Option<Id>],
        files: &[Id],
    ) {
        let workspace = &mut self.workspaces[at];
        workspace.groups = Groups::restored(saved, |item| match item {
            SavedItem::Terminal(at) => terminals.get(at).copied().flatten().map(Item::Terminal),
            SavedItem::File(at) => files.get(at).copied().map(Item::File),
            SavedItem::Diff => Some(Item::Diff),
            SavedItem::Browser => Some(Item::Browser),
            SavedItem::Graph => Some(Item::Graph),
            SavedItem::Emulator => Some(Item::Emulator),
        });
        // The tab in front is that of the focused group.
        let shown = workspace.groups.focused().and_then(|group| group.shown);
        if let Some(Item::Terminal(id)) = shown
            && let Some(current) = workspace.tabs.iter().position(|tab| tab.id == id)
        {
            workspace.current = current;
        }
    }

    /// Read what a view that is on the screen needs and was not read yet: after a restart, nothing opened it.
    pub(super) fn ready_unread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_shown(Item::Browser) && !self.browser.is_made() {
            self.make_browser(window, cx);
        }
        if self.view_shown(Item::Browser) {
            self.turn_browser(window, cx);
        }
        if self.view_shown(Item::Diff) && !self.diff.is_read() {
            self.open_changes(window, cx);
        }
        if self.view_shown(Item::Graph) {
            self.ready_graph(cx);
        }
    }

    /// Once a second: what is typed, and the layout as it is by now.
    pub(super) fn keep_for_restart(&mut self, cx: &mut Context<Self>) {
        self.keep_drafts_as(When::Meanwhile, cx);
        self.remember();
    }
}
