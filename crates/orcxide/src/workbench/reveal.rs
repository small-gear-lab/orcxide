// "Reveal current" and its words follow Orca (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/sidebar/worktree-list/navigation/ScrollToCurrentWorkspaceToolbarButton.tsx
//   src/renderer/src/components/app-rail/RevealCurrentRailButton.tsx and AppRail.tsx, commit ac959917bc5a
//   src/renderer/src/components/sidebar/worktree-list/controls/sidebar-filter-actions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The button that brings the workspace that is in front into view in the sidebar.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::frame::button as rail_button;
use super::listing::lineage_key;
use crate::i18n::tr;

impl Workbench {
    /// The button on the rail, above the board's. Off, with its reason, when there is nothing to show.
    pub(super) fn reveal_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let nothing = self.workspace().path.is_none();
        rail_button("rail-reveal-current", IconName::Crosshair)
            .debug_selector(|| "reveal-current".to_owned())
            .text_color(cx.theme().muted_foreground)
            .when(nothing, |button| button.opacity(0.4).cursor_default())
            .when(!nothing, |button| {
                button.hover(|this| this.bg(cx.theme().sidebar_accent))
            })
            .tooltip(move |window, cx| {
                let said = if nothing {
                    format!("{}: {}", tr("Reveal current"), tr("Nothing is open"))
                } else {
                    tr("Reveal current").to_owned()
                };
                Tooltip::new(said).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| this.reveal_current(cx)))
    }

    /// Unfold what holds the row of the shown workspace and scroll to it. What leaves it out of the list is lifted.
    pub(super) fn reveal_current(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.workspace().path.clone() else {
            return;
        };
        if self.bot_here().is_some() {
            self.fold_bots(false);
            cx.notify();
            return;
        }
        let projects = &self.sidebar.projects;
        let Some(project) = projects
            .iter()
            .find(|p| p.worktrees.iter().any(|w| w.path == path))
        else {
            return;
        };
        // A hidden project comes back only when asked to: its list is opened for that.
        if project.repository.settings.hidden {
            self.sidebar.hidden_open = true;
            cx.notify();
            return;
        }
        if !self.listed_workspaces(cx).contains(&path) {
            self.arrange_window(
                |view| {
                    view.list.filters.on.clear();
                    view.list.filters.projects.clear();
                },
                cx,
            );
        }
        let projects = &self.sidebar.projects;
        let mut folded: Vec<String> = self
            .groups(cx)
            .iter()
            .filter(|group| {
                group
                    .entries
                    .iter()
                    .any(|e| projects[e.project].worktrees[e.place].path == path)
            })
            .map(|group| group.head.key(projects))
            .collect();
        // Those it is nested under are unfolded with its group.
        let mut above = self.parent_of(&path);
        while let Some(parent) = above {
            let key = lineage_key(&parent);
            if folded.contains(&key) {
                break;
            }
            folded.push(key);
            above = self.parent_of(&parent);
        }
        self.arrange_window(
            |view| view.list.folded.retain(|key| !folded.contains(key)),
            cx,
        );
        self.sidebar.reveal();
        cx.notify();
    }
}
