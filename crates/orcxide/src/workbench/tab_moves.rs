// Which tabs may move to another workspace, by a drag onto its card, and what is said when one may not follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/lib/workspace/tab-moves/move-tab-to-workspace.ts
//   src/renderer/src/components/tab-group/drag/use-tab-window-drag.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Move a tab to another workspace of this host, with its programs running.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::tabs::Dragged;
use super::{Overlay, Workbench};
use crate::groups::Item;
use crate::i18n::tr;

impl Workbench {
    /// Why the tab does not go to the workspace at `to`; none when it goes.
    fn refuses_tab_move(&self, item: Item, to: &Path, cx: &App) -> Option<&'static str> {
        let stays = "This tab belongs to its workspace.";
        match item {
            Item::Terminal(id) => {
                let (from, tab) = self.workspaces.iter().find_map(|workspace| {
                    let tab = workspace.tabs.iter().find(|tab| tab.id == id)?;
                    Some((workspace.path.as_deref(), tab))
                })?;
                if tab.host.is_some() {
                    return Some("Tabs can only move between workspaces on the same host.");
                }
                // A chat of a bot is its own.
                (self.bot_of(from).is_some()).then_some(stays)
            }
            Item::File(id) => {
                let file = self.files.iter().find(|file| file.id == id)?;
                let open = self.files.iter().any(|other| {
                    other.id != id
                        && other.path == file.path
                        && other.workspace.as_deref() == Some(to)
                });
                open.then_some("This file is already open in that workspace.")
            }
            _ => Some(stays),
        }
        .or_else(|| {
            self.elsewhere(to, cx)
                .map(|_| "Could not move the tab to that workspace.")
        })
    }

    /// The workspace that holds the tab.
    fn workspace_holding(&self, item: Item) -> Option<usize> {
        match item {
            Item::Terminal(id) => self
                .workspaces
                .iter()
                .position(|workspace| workspace.tabs.iter().any(|tab| tab.id == id)),
            Item::File(id) => {
                let of = &self.files.iter().find(|file| file.id == id)?.workspace;
                self.workspaces.iter().position(|w| w.path == *of)
            }
            _ => None,
        }
    }

    /// Let a tab be dropped on the card of the workspace at `to`.
    pub(super) fn takes_tabs(
        card: Stateful<Div>,
        to: PathBuf,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        card.drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                this.move_tab_to_workspace(dragged.item, to.clone(), window, cx);
            }))
    }

    /// Move a tab to the workspace at `to` and show it there.
    pub(super) fn move_tab_to_workspace(
        &mut self,
        item: Item,
        to: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.workspace_holding(item) else {
            return;
        };
        if self.workspaces[from].path.as_ref() == Some(&to) {
            return;
        }
        if let Some(why) = self.refuses_tab_move(item, &to, cx) {
            self.sidebar.problem = Some(tr(why).into());
            cx.notify();
            return;
        }
        let into = self.workspace_of(Some(to.clone()));
        match item {
            Item::Terminal(id) => {
                let source = &mut self.workspaces[from];
                let Some(index) = source.tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                let tab = source.tabs.remove(index);
                if index < source.current {
                    source.current -= 1;
                }
                source.current = source.current.min(source.tabs.len().saturating_sub(1));
                let target = &mut self.workspaces[into];
                target.current = target.tabs.len();
                target.tabs.push(tab);
            }
            Item::File(id) => {
                if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
                    file.workspace = Some(to.clone());
                }
            }
            _ => return,
        }
        if from == self.active {
            self.sync_groups();
        } else {
            self.workspaces[from].groups.retain(|held| held != item);
        }
        // A page over the workspace gives way to what was moved.
        if self.overlay != Some(Overlay::File) {
            self.overlay = None;
        }
        self.show_workspace(Some(to), window, cx);
        match item {
            Item::Terminal(id) => {
                let index = self.workspace().tabs.iter().position(|tab| tab.id == id);
                if let Some(index) = index {
                    self.show_tab(index, window, cx);
                }
            }
            _ => self.bring_forward(item),
        }
        self.remember();
        cx.notify();
    }
}
