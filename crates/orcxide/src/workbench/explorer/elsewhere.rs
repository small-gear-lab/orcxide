// The entries that hand a file or folder on (copying it itself, adding it as a project, the browser, the apps of
// "Open in") and their questions follow Orca (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/right-sidebar/file-explorer/panel/file-explorer-row-context-menu.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/panel/FileExplorerToolbar.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/navigation/file-explorer-add-project-action.ts
//   src/renderer/src/components/sidebar/project-admission/dialog/AddProjectFromFolderDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is handed from the explorer to something else.

use std::path::Path;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use crate::browser::address::address;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};

impl Workbench {
    /// Whether `root` is that of a project that is not a git repository.
    pub(super) fn is_folder_project(&self, root: &Path) -> bool {
        let mut projects = self.sidebar.projects.iter();
        projects.any(|p| p.repository.folder && p.repository.path == root)
    }

    /// Put the file itself on the clipboard.
    pub(super) fn copy_file(&self, path: &str, cx: &Context<Self>) {
        let paths = std::iter::once(self.explorer.root.join(path)).collect();
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(paths))],
        });
    }

    pub(super) fn ask_add_as_project(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.explorer.root.join(path);
        let lines = vec![
            Line::Text(tr("Add this folder as a separate Orcxide project.").to_owned()),
            Line::Item(folder.display().to_string()),
        ];
        let choice = Choice::new(
            "add-project",
            "Add Project",
            false,
            move |this, window, cx| {
                this.admit(folder.clone(), window, cx);
            },
        );
        let ticket = self.next_id();
        let title = tr("Add Project").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx)
            .back_to(self.explorer_focus.clone());
        self.ask_confirmation(confirmation, window, cx);
    }

    pub(in crate::workbench) fn open_file_in_browser(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(file) = self.explorer.root.join(path).to_str() {
            self.open_in_browser(address(file), window, cx);
        }
    }

    /// The entries of the menu of the explorer that open the folder of the workspace elsewhere.
    pub(super) fn open_workspace_in(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let root = &this.explorer.root;
        let mut menu = menu.separator();
        for app in &this.prefs.open_in {
            let (of, at, command) = (workbench.clone(), root.clone(), app.command.clone());
            let item = PopupMenuItem::new(trf("Open in {}", &[&app.label]));
            menu = menu.item(item.on_click(move |_, _, cx| {
                let _ = of.update(cx, |this, cx| this.open_in_app(&command, &at, cx));
            }));
        }
        let at = root.clone();
        let manager = PopupMenuItem::new(tr("Open in File Manager"));
        menu.item(manager.on_click(move |_, _, cx| cx.open_with_system(&at)))
    }
}
