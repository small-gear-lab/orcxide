// What these keys do follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/sidebar/worktree-list/controls/use-projects-collapse-shortcut.ts
//   src/renderer/src/components/editor/commands/editor-shortcuts.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the shortcuts of the window that act on workspaces, sidebars and editor tabs do.

use gpui_kit::*;
use orcxide_core::Removal;

use super::listing::{GroupBy, Head};
use super::side::Side;
use super::{
    CloseAllEditorTabs, CollapseProjects, DeleteWorktree, Id, NewWorktree, Overlay,
    ToggleRightSidebar, ToggleWordWrap, Workbench,
};

impl Workbench {
    /// Take the actions of the window that are done here.
    pub(super) fn on_commands(root: Div, cx: &Context<Self>) -> Div {
        let root = Self::pane_actions(root, cx);
        root.on_action(cx.listener(|this, _: &NewWorktree, window, cx| {
            this.new_worktree(window, cx);
        }))
        .on_action(cx.listener(|this, _: &DeleteWorktree, window, cx| {
            this.delete_shown_worktree(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleRightSidebar, window, cx| {
            this.toggle_right_sidebar(window, cx);
        }))
        .on_action(cx.listener(|this, _: &CollapseProjects, _, cx| {
            this.collapse_projects(cx);
        }))
        .on_action(cx.listener(|this, _: &CloseAllEditorTabs, window, cx| {
            let workspace = this.workspace().path.clone();
            let here = this.files.iter().filter(|f| f.workspace == workspace);
            let here = here.filter(|f| !f.pinned);
            let ids: Vec<Id> = here.map(|file| file.id).collect();
            if !ids.is_empty() {
                this.close_files(ids, window, cx);
            }
        }))
    }

    /// Ask for a workspace of the project that is shown, or else of the first.
    pub(super) fn new_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.workspace().path.as_ref();
        let repository = self.sidebar.repository_of(shown).or_else(|| {
            let first = self.sidebar.projects.first()?;
            Some(first.repository.path.clone())
        });
        if let Some(repository) = repository {
            self.start_workspace(repository, window, cx);
        }
    }

    /// Ask to delete the workspace that is shown. The checkout of a project itself is not one to delete.
    fn delete_shown_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.workspace().path.clone() else {
            return;
        };
        let projects = &self.sidebar.projects;
        let found = projects.iter().find(|project| {
            project.repository.path != path && project.worktrees.iter().any(|w| w.path == path)
        });
        if let Some(repository) = found.map(|project| project.repository.path.clone()) {
            self.ask_removal(repository, path, Removal::default(), window, cx);
        }
    }

    fn toggle_right_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(side) = self.side.take() {
            self.sidebar.side_was = Some(side);
            self.keep_side_closed(true, cx);
        } else {
            self.side = Some(self.sidebar.side_was.unwrap_or(Side::Files));
            self.keep_side_closed(false, cx);
            self.refresh_side(window, cx);
        }
        self.focus_active(window, cx);
    }

    /// Fold every project, or open them all when all are folded.
    fn collapse_projects(&mut self, cx: &mut Context<Self>) {
        if self.kept.view.list.group_by != GroupBy::Project {
            return;
        }
        let projects = &self.sidebar.projects;
        let keys: Vec<String> = (0..projects.len())
            .map(|at| Head::Project(at).key(projects))
            .collect();
        self.arrange_window(
            |view| {
                let folded = &mut view.list.folded;
                let collapse = !keys.iter().all(|key| folded.contains(key));
                folded.retain(|key| !keys.contains(key));
                if collapse {
                    folded.extend(keys);
                }
            },
            cx,
        );
    }

    /// Wrap the long lines of what is shown, or no longer: of the changes, or of the files.
    pub(super) fn toggle_word_wrap(
        &mut self,
        _: &ToggleWordWrap,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay == Some(Overlay::Diff) {
            self.arrange_window(|view| view.diff_wrap = !view.diff_wrap, cx);
        } else {
            self.arrange_window(|view| view.no_wrap = !view.no_wrap, cx);
            self.set_editors_wrap(!self.kept.view.no_wrap, window, cx);
        }
    }
}
