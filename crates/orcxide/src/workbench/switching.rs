// The order in which the tabs and the workspaces are gone through follows Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/renderer/src/lib/workspace/tabs/tab-type-cycle.ts
//   src/renderer/src/lib/workspace/tabs/workspace-tab-commands.ts
//   src/renderer/src/lib/keyboard/tab-number-shortcuts.ts
//   src/renderer/src/components/tab-bar/recent-switcher/RecentTabSwitcher.tsx
//   src/renderer/src/components/sidebar/worktree-list/navigation/sidebar-shortcut-step.ts
//   src/renderer/src/components/sidebar/worktree-list/listing/visible-worktrees.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Going from one tab or workspace to another by keys.

use std::cell::RefCell;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::details::arrange;
use super::{CONTEXT as WINDOW, Overlay, Workbench, around};
use crate::layout::Id;

/// The context of the window while the recent tabs are listed.
pub(super) const CONTEXT: &str = "RecentTabs";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        workbench,
        [
            NextTabSameType,
            PreviousTabSameType,
            PreviousRecentTab,
            PreviousRecentBack,
            DismissSwitcher,
            NextTerminalTab,
            PreviousTerminalTab,
            PreviousWorkspace,
            NextWorkspace,
            HistoryBack,
            HistoryForward
        ]
    );
}
pub(super) use keys::{
    DismissSwitcher, HistoryBack, HistoryForward, NextTabSameType, NextTerminalTab, NextWorkspace,
    PreviousRecentBack, PreviousRecentTab, PreviousTabSameType, PreviousTerminalTab,
    PreviousWorkspace,
};

/// The tab at this place of the tab bar, from 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Action)]
#[action(namespace = workbench, no_json)]
pub(super) struct SelectTab(pub(super) usize);

/// The workspace at this place of the list of projects, from 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Action)]
#[action(namespace = workbench, no_json)]
pub(super) struct SelectWorkspace(pub(super) usize);

/// The recent tabs while Ctrl is held, and which of them is taken when it is let go.
struct Switcher {
    tabs: Vec<Id>,
    at: usize,
}

#[derive(Default)]
pub(super) struct Switching {
    /// The workspaces that were shown, in order, for going back and forward; and where in them.
    pub(super) history: (Vec<PathBuf>, usize),
    /// The tabs that were shown, the last first.
    recent: RefCell<Vec<Id>>,
    switcher: Option<Switcher>,
}

impl Workbench {
    /// The tabs of the workspace in the order of the tab bar: the terminals, then the files.
    fn tab_ids(&self) -> Vec<Id> {
        let terminals = self.workspace().tabs.iter().map(|tab| tab.id);
        terminals
            .chain(self.files_here().map(|file| file.id))
            .collect()
    }

    /// The tab that is in front, or was before a view took its place.
    fn front_tab(&self) -> Option<Id> {
        let file = (self.overlay == Some(Overlay::File))
            .then(|| self.files_here().find(|f| Some(f.id) == self.shown_file))
            .flatten();
        file.map(|file| file.id)
            .or_else(|| self.tab().map(|tab| tab.id))
            .or_else(|| self.shown_here())
    }

    /// Keep the order in which the tabs were shown.
    pub(super) fn note_shown_tab(&self) {
        // A view over the tabs does not show one.
        if !matches!(self.overlay, None | Some(Overlay::File)) {
            return;
        }
        let Some(shown) = self.front_tab() else {
            return;
        };
        let mut recent = self.switching.recent.borrow_mut();
        if recent.first() != Some(&shown) {
            recent.retain(|&id| id != shown);
            recent.insert(0, shown);
        }
    }

    fn go_to_tab(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.workspace().tabs.iter().position(|tab| tab.id == id) {
            self.show_tab(index, window, cx);
        } else if self.files_here().any(|file| file.id == id) {
            self.refresh_file(id, window, cx);
            self.show_file_tab(id, window, cx);
        }
    }

    /// The next or the previous of `tabs` from the one in front.
    fn step_among(
        &mut self,
        tabs: &[Id],
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self
            .front_tab()
            .and_then(|front| tabs.iter().position(|&id| id == front));
        let to = match at {
            Some(_) if tabs.len() < 2 => return,
            Some(at) => tabs.get(around(at, step, tabs.len())),
            None if step < 0 => tabs.last(),
            None => tabs.first(),
        };
        if let Some(&id) = to {
            self.go_to_tab(id, window, cx);
        }
    }

    /// Among the files while one is in front, and among the terminals otherwise.
    fn step_same_type(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<Id> = self.files_here().map(|file| file.id).collect();
        if self.front_tab().is_some_and(|id| files.contains(&id)) {
            self.step_among(&files, step, window, cx);
        } else {
            self.step_terminal(step, window, cx);
        }
    }

    fn step_terminal(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let terminals: Vec<Id> = self.workspace().tabs.iter().map(|tab| tab.id).collect();
        self.step_among(&terminals, step, window, cx);
    }

    /// List the recent tabs, or go on in the list. `back` goes through it the other way.
    fn switch_recent(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = if back { -1 } else { 1 };
        if let Some(switcher) = &mut self.switching.switcher {
            switcher.at = around(switcher.at, step, switcher.tabs.len());
        } else {
            let here = self.tab_ids();
            let front = self.front_tab();
            let mut tabs: Vec<Id> = front.into_iter().collect();
            let recent = self.switching.recent.borrow().clone();
            let others = recent.iter().chain(&here);
            for &id in others {
                if here.contains(&id) && !tabs.contains(&id) {
                    tabs.push(id);
                }
            }
            if tabs.len() < 2 {
                return;
            }
            let at = around(0, step, tabs.len());
            self.switching.switcher = Some(Switcher { tabs, at });
        }
        // A key without a modifier has nothing whose release would choose.
        if !held(window.modifiers()) {
            self.choose_recent(window, cx);
        }
        cx.notify();
    }

    fn choose_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(switcher) = self.switching.switcher.take()
            && let Some(&id) = switcher.tabs.get(switcher.at)
        {
            self.go_to_tab(id, window, cx);
            cx.notify();
        }
    }

    /// The workspaces of the list of projects, as it is shown.
    fn project_workspaces(&self) -> Vec<PathBuf> {
        let (filter, sort) = (self.sidebar.filter(), self.sidebar.sort());
        self.sidebar
            .projects
            .iter()
            .flat_map(|project| arrange(project, filter, sort))
            .map(|(_, worktree)| worktree.path.clone())
            .collect()
    }

    /// The workspace above or below the shown one in the sidebar: the bots, then the projects.
    fn step_workspace(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let bots = self.listed_bots();
        let paths: Vec<PathBuf> = bots
            .iter()
            .map(|(_, home)| home.clone())
            .chain(self.project_workspaces())
            .collect();
        let at = self
            .workspace()
            .path
            .as_ref()
            .and_then(|shown| paths.iter().position(|path| path == shown));
        let to = match at {
            Some(_) if paths.len() < 2 => return,
            Some(at) => around(at, step, paths.len()),
            None if step < 0 => paths.len().saturating_sub(1),
            None => 0,
        };
        if let Some((folder, _)) = bots.get(to) {
            self.open_bot(folder, window, cx);
        } else if let Some(path) = paths.get(to) {
            self.show_workspace(Some(path.clone()), window, cx);
        }
    }

    /// What the window adds to its key context while the recent tabs are listed.
    pub(super) fn key_context(&self) -> KeyContext {
        let mut context = KeyContext::default();
        context.add(WINDOW);
        if self.switching.switcher.is_some() {
            context.add(CONTEXT);
        }
        context
    }

    /// The actions that go from one tab or workspace to another.
    pub(super) fn switching_actions(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &NextTabSameType, window, cx| {
            this.step_same_type(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PreviousTabSameType, window, cx| {
            this.step_same_type(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NextTerminalTab, window, cx| {
            this.step_terminal(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PreviousTerminalTab, window, cx| {
            this.step_terminal(-1, window, cx);
        }))
        .on_action(cx.listener(|this, action: &SelectTab, window, cx| {
            if let Some(&id) = this.tab_ids().get(action.0) {
                this.go_to_tab(id, window, cx);
            }
        }))
        .on_action(cx.listener(|this, action: &SelectWorkspace, window, cx| {
            if let Some(path) = this.project_workspaces().into_iter().nth(action.0) {
                this.show_workspace(Some(path), window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &PreviousWorkspace, window, cx| {
            this.step_workspace(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NextWorkspace, window, cx| {
            this.step_workspace(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &HistoryBack, window, cx| this.go(-1, window, cx)))
        .on_action(cx.listener(|this, _: &HistoryForward, window, cx| this.go(1, window, cx)))
        .on_action(cx.listener(|this, _: &PreviousRecentTab, window, cx| {
            this.switch_recent(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PreviousRecentBack, window, cx| {
            this.switch_recent(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &DismissSwitcher, _, cx| {
            this.switching.switcher = None;
            cx.notify();
        }))
        .on_modifiers_changed(cx.listener(
            |this, event: &ModifiersChangedEvent, window, cx| {
                if !held(event.modifiers) {
                    this.choose_recent(window, cx);
                }
            },
        ))
    }

    /// The list of the recent tabs over the window.
    pub(super) fn switcher(&self, cx: &Context<Self>) -> Option<Div> {
        let switcher = self.switching.switcher.as_ref()?;
        let tabs = &self.workspace().tabs;
        let rows = switcher.tabs.iter().enumerate().filter_map(|(at, &id)| {
            let name = if let Some(index) = tabs.iter().position(|tab| tab.id == id) {
                self.tab_title(&tabs[index], index, cx)
            } else {
                let file = self.files_here().find(|file| file.id == id)?;
                file.path.file_name()?.to_string_lossy().into_owned()
            };
            Some(
                div()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .truncate()
                    .when(at == switcher.at, |row| {
                        row.bg(cx.theme().secondary).font_weight(FontWeight::MEDIUM)
                    })
                    .child(name),
            )
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .child(
                    div()
                        .debug_selector(|| "recent-tabs".to_owned())
                        .w(px(360.))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .p_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .shadow_lg()
                        .children(rows),
                ),
        )
    }
}

/// Whether a modifier is held whose release chooses.
const fn held(modifiers: Modifiers) -> bool {
    modifiers.control || modifiers.alt || modifiers.platform
}
