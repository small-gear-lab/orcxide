// The order in which the tabs and the workspaces are gone through follows Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/renderer/src/lib/workspace/tabs/tab-type-cycle.ts
//   src/renderer/src/lib/workspace/tabs/workspace-tab-commands.ts
//   src/renderer/src/lib/keyboard/tab-number-shortcuts.ts
//   src/renderer/src/components/tab-bar/recent-switcher/RecentTabSwitcher.tsx
//   src/renderer/src/components/sidebar/worktree-list/navigation/sidebar-shortcut-step.ts
//   src/renderer/src/components/sidebar/worktree-list/listing/visible-worktrees.ts
// and, with the one list of threads, at commit b776a4d281:
//   src/renderer/src/components/sidebar/threads/unified/use-thread-list-shortcuts.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Going from one tab or workspace to another by keys.

use std::cell::RefCell;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::double_tap::Taps;
use super::{CONTEXT as WINDOW, Overlay, Visit, Workbench, around};
use crate::groups::Item;
use crate::i18n::tr;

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
    tabs: Vec<Item>,
    at: usize,
}

#[derive(Default)]
pub(super) struct Switching {
    /// The workspaces that were shown, in order, for going back and forward; and where in them.
    pub(super) history: (Vec<Visit>, usize),
    /// The tabs that were shown, the last first.
    recent: RefCell<Vec<Item>>,
    switcher: Option<Switcher>,
    /// A modifier that is pressed twice does what it is bound to.
    pub(super) taps: Taps,
    /// A pinned tab is closed without a question.
    pub(super) close_pinned_unasked: bool,
    /// No file has a tab that the next one takes over.
    pub(super) no_preview: bool,
    /// Ctrl+Tab goes as the tabs stand, not by their last use.
    pub(super) sequential: bool,
}

impl Workbench {
    /// The tabs of the focused group, in the order of its strip.
    pub(super) fn strip_items(&self) -> Vec<Item> {
        let group = self.workspace().groups.focused();
        group.map_or_default(|group| group.items.clone())
    }

    /// The tab that is in front, or was before a view took its place.
    fn front_tab(&self) -> Option<Item> {
        self.front_item()
            .or_else(|| self.tab().map(|tab| Item::Terminal(tab.id)))
            .or_else(|| self.shown_here().map(Item::File))
    }

    /// Keep the order in which the tabs were shown.
    pub(super) fn note_shown_tab(&self) {
        // A view over the tabs does not show one.
        if !matches!(
            self.overlay,
            None | Some(
                Overlay::File
                    | Overlay::Diff
                    | Overlay::Graph
                    | Overlay::Browser
                    | Overlay::Emulator
            )
        ) {
            return;
        }
        let Some(shown) = self.front_tab() else {
            return;
        };
        let mut recent = self.switching.recent.borrow_mut();
        if recent.first() != Some(&shown) {
            recent.retain(|&item| item != shown);
            recent.insert(0, shown);
        }
    }

    pub(super) fn go_to_item(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            Item::Terminal(id) => {
                let tabs = &self.workspace().tabs;
                if let Some(index) = tabs.iter().position(|tab| tab.id == id) {
                    self.show_tab(index, window, cx);
                }
            }
            Item::File(id) => {
                if self.files_here().any(|file| file.id == id) {
                    self.follow_file(id, true, window, cx);
                    self.show_file_tab(id, window, cx);
                }
            }
            Item::Diff => {
                if self.open_changes(window, cx) {
                    self.overlay = Some(Overlay::Diff);
                    self.cleanup = None;
                    self.focus_active(window, cx);
                }
            }
            Item::Graph => {
                self.open_graph(window, cx);
            }
            Item::Emulator => self.open_emulator(window, cx),
            Item::Browser => {
                if self.overlay != Some(Overlay::Browser) {
                    self.toggle_browser(window, cx);
                }
            }
        }
    }

    /// The next or the previous of `tabs` from the one in front.
    fn step_among(
        &mut self,
        tabs: &[Item],
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self
            .front_tab()
            .and_then(|front| tabs.iter().position(|&item| item == front));
        let to = match at {
            Some(_) if tabs.len() < 2 => return,
            Some(at) => tabs.get(around(at, step, tabs.len())),
            None if step < 0 => tabs.last(),
            None => tabs.first(),
        };
        if let Some(&item) = to {
            self.go_to_item(item, window, cx);
        }
    }

    /// Among the tabs of the type of the one in front.
    fn step_same_type(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(front) = self.front_tab() else {
            return;
        };
        let mut items = self.strip_items();
        items.retain(|&item| item.same_type(front));
        self.step_among(&items, step, window, cx);
    }

    fn step_terminal(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let mut terminals = self.strip_items();
        terminals.retain(|item| matches!(item, Item::Terminal(_)));
        self.step_among(&terminals, step, window, cx);
    }

    /// List the recent tabs, or go on in the list. `back` goes through it the other way.
    fn switch_recent(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = if back { -1 } else { 1 };
        if let Some(switcher) = &mut self.switching.switcher {
            switcher.at = around(switcher.at, step, switcher.tabs.len());
        } else {
            let here = self.strip_items();
            let front = self.front_tab();
            let mut tabs: Vec<Item> = if self.switching.sequential {
                here.clone()
            } else {
                front.into_iter().collect()
            };
            let recent = self.switching.recent.borrow().clone();
            let others = recent.iter().chain(&here);
            for &item in others {
                if here.contains(&item) && !tabs.contains(&item) {
                    tabs.push(item);
                }
            }
            if tabs.len() < 2 {
                return;
            }
            // Where the one in front is: first by use, and at its place in the strip.
            let shown = front.and_then(|front| tabs.iter().position(|&item| item == front));
            let at = match shown {
                Some(shown) => around(shown, step, tabs.len()),
                None if back => tabs.len() - 1,
                None => 0,
            };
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
            && let Some(&item) = switcher.tabs.get(switcher.at)
        {
            self.go_to_item(item, window, cx);
            cx.notify();
        }
    }

    /// The workspace above or below the shown one in the sidebar: the bots, then the projects.
    pub(super) fn step_workspace(
        &mut self,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.unified() {
            self.step_thread(step, window, cx);
            return;
        }
        let bots = self.listed_bots();
        let paths: Vec<PathBuf> = bots
            .iter()
            .map(|(_, home)| home.clone())
            .chain(self.listed_workspaces(cx))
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

    /// With the one list, the same keys go through its bots and its open threads, as Orca does.
    fn step_thread(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let bots = self.listed_bots();
        let threads = self.listed_open_threads(cx);
        let len = bots.len() + threads.len();
        let front = self.active_pane();
        let shown = self.workspace().path.as_ref();
        let at = (threads.iter().position(|(_, pane)| front == Some(*pane)))
            .map(|at| bots.len() + at)
            .or_else(|| shown.and_then(|shown| bots.iter().position(|(_, home)| home == shown)));
        let to = match at {
            _ if len == 0 => return,
            Some(at) => around(at, step, len),
            None if step < 0 => len - 1,
            None => 0,
        };
        if let Some((folder, _)) = bots.get(to) {
            self.open_bot(folder, window, cx);
        } else if let Some((path, pane)) = threads.get(to - bots.len()) {
            self.show_thread_pane(path.clone(), *pane, window, cx);
        }
    }

    /// What the window adds to its key context while the recent tabs are listed.
    pub(super) fn key_context(&self) -> KeyContext {
        let mut context = KeyContext::default();
        context.add(WINDOW);
        if self.dashboard_drawer().is_some() {
            context.add(super::dashboard::OPEN_CONTEXT);
        }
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
            if let Some(&item) = this.strip_items().get(action.0) {
                this.go_to_item(item, window, cx);
            }
        }))
        .on_action(cx.listener(|this, action: &SelectWorkspace, window, cx| {
            if let Some(path) = this.listed_workspaces(cx).into_iter().nth(action.0) {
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
                this.watch_taps(event.modifiers, window, cx);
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
        let rows = switcher.tabs.iter().enumerate().filter_map(|(at, &item)| {
            let name = match item {
                Item::Terminal(id) => {
                    let index = tabs.iter().position(|tab| tab.id == id)?;
                    self.tab_title(&tabs[index], index, cx)
                }
                Item::File(id) => {
                    let file = self.files_here().find(|file| file.id == id)?;
                    file.path.file_name()?.to_string_lossy().into_owned()
                }
                Item::Diff => self.diff_title().to_string(),
                Item::Graph => Self::graph_title().to_string(),
                Item::Emulator => tr("Mobile Emulator").to_owned(),
                Item::Browser => self.browser_title().to_string(),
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
