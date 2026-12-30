// "Reveal current" and its words follow Orca (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/sidebar/worktree-list/navigation/ScrollToCurrentWorkspaceToolbarButton.tsx
//   src/renderer/src/components/app-rail/RevealCurrentRailButton.tsx and AppRail.tsx, commit ac959917bc5a
//   src/renderer/src/components/sidebar/worktree-list/controls/sidebar-filter-actions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The button that brings the workspace that is in front into view in the sidebar.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::frame::button as rail_button;
use super::listing::{Filter, lineage_key};
use crate::i18n::tr;

impl Workbench {
    /// The button on the rail, above the board's. Off, with its reason, when there is nothing to show.
    pub(super) fn reveal_button(&self, cx: &Context<Self>) -> Stateful<Div> {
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
            .on_click(cx.listener(|this, _, window, cx| this.reveal_current(window, cx)))
    }

    /// Unfold what holds the row of the shown workspace and scroll to it, asking first when filters leave it out.
    pub(super) fn reveal_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        // Filters are only lifted once the user agrees, as in Orca.
        if !self.listed_workspaces(cx).contains(&path) {
            self.ask_reveal(path, window, cx);
            return;
        }
        self.unfold_to(&path, cx);
    }

    fn ask_reveal(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let reveal = Choice::new(
            "adjust-reveal",
            "Adjust & reveal",
            false,
            move |this, _, cx| {
                // Another workspace in front means the question was about one that is no longer meant.
                if this.workspace().path.as_ref() != Some(&path) {
                    return;
                }
                this.lift_filters_hiding(&path, cx);
                this.unfold_to(&path, cx);
            },
        );
        let ticket = self.next_id();
        let lines = vec![Line::Text(
            tr("The active workspace is hidden in the sidebar. Revealing it will adjust only the filters hiding it.")
                .to_owned(),
        )];
        let asked = Confirmation::new(
            tr("Reveal hidden workspace?").to_owned(),
            lines,
            vec![reveal],
            ticket,
            cx,
        )
        .cancel_named("Keep filters")
        .answer_first();
        self.ask_confirmation(asked, window, cx);
    }

    /// Turn off the filters that leave the workspace at `path` out, and only those.
    fn lift_filters_hiding(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        let filters = self.kept.view.list.filters.clone();
        let repository = self.project_of_workspace(path);
        let listed_with = |this: &mut Self, on: BTreeSet<Filter>, cx: &mut Context<Self>| {
            this.kept.view.list.filters.on = on;
            this.listed_workspaces(cx).contains(path)
        };
        // Each is tried alone, with the one that widens "Hide sleeping" as it is.
        self.kept.view.list.filters.projects.clear();
        let widens = filters.on.contains(&Filter::ExceptDefaultBranch);
        let hiding: Vec<Filter> = filters
            .on
            .iter()
            .copied()
            .filter(|&filter| filter != Filter::ExceptDefaultBranch)
            .filter(|&filter| {
                let mut alone = BTreeSet::from([filter]);
                if widens {
                    alone.insert(Filter::ExceptDefaultBranch);
                }
                !listed_with(self, alone, cx)
            })
            .collect();
        self.kept.view.list.filters = filters;
        self.arrange_window(
            |view| {
                let filters = &mut view.list.filters;
                filters.on.retain(|filter| !hiding.contains(filter));
                if let Some(repository) = repository
                    && !filters.projects.is_empty()
                    && !filters.projects.contains(&repository)
                {
                    filters.projects.push(repository);
                }
            },
            cx,
        );
        // What no single filter explains: the whole lot goes, so that it is shown.
        if !self.listed_workspaces(cx).contains(path) {
            self.arrange_window(
                |view| {
                    view.list.filters.on.clear();
                    view.list.filters.projects.clear();
                },
                cx,
            );
        }
    }

    fn project_of_workspace(&self, path: &PathBuf) -> Option<PathBuf> {
        let mut projects = self.sidebar.projects.iter();
        let project = projects.find(|p| p.worktrees.iter().any(|w| &w.path == path))?;
        Some(project.repository.path.clone())
    }

    fn unfold_to(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        let projects = &self.sidebar.projects;
        let mut folded: Vec<String> = self
            .groups(cx)
            .iter()
            .filter(|group| {
                group
                    .entries
                    .iter()
                    .any(|e| &projects[e.project].worktrees[e.place].path == path)
            })
            .map(|group| group.head.key(projects))
            .collect();
        // Those it is nested under are unfolded with its group.
        let mut above = self.parent_of(path);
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
