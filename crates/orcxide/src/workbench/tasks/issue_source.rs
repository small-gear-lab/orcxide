// The switch between the two repositories and its words follow Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/github/IssueSourceSelector.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The "Issue source" switch of the Tasks page, for a fork.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

use crate::github::issue_source::IssueSource;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

impl Workbench {
    /// What the settings say was chosen for each fork.
    pub fn set_issue_sources(&mut self, chosen: BTreeMap<PathBuf, IssueSource>) {
        self.tasks.issue_sources = chosen;
    }

    pub(in crate::workbench) fn issue_source(&self, repository: &Path) -> Option<IssueSource> {
        let own = self.sidebar.repository_holding(repository);
        let repository = own.as_deref().unwrap_or(repository);
        self.tasks.issue_sources.get(repository).copied()
    }

    /// Read the issues of `chosen` from now on, and write that down.
    fn choose_issue_source(
        &mut self,
        chosen: IssueSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        if self.issue_source(&directory) == Some(chosen) {
            return;
        }
        let own = self.sidebar.repository_holding(&directory);
        let repository = own.unwrap_or(directory);
        self.tasks.issue_sources.insert(repository.clone(), chosen);
        let key = vec![
            "issue_sources".to_owned(),
            repository.to_string_lossy().into_owned(),
        ];
        self.write_settings_at(vec![(key, Some(chosen.key().into()))], window, cx);
        self.list_tasks(window, cx);
        cx.notify();
    }

    /// "Issue source: Upstream | Origin", while a fork is listed.
    pub(super) fn issue_source_row(&self, cx: &Context<Self>) -> Option<Div> {
        let directory = self.tasks.repository.as_ref()?;
        let sources = self.tasks.sources.as_ref()?;
        let chosen = self.issue_source(directory);
        let shown = sources.chosen(chosen);
        // `gh` takes the host too; it is the repository that is said.
        let shown = shown.split_once('/').map_or(shown, |(_, name)| name);
        let said: SharedString = trf("Showing issues from {}", &[shown]).into();
        let effective = chosen.unwrap_or(IssueSource::Upstream);
        let segment = |id: &'static str, label: &'static str, source: IssueSource| {
            button(id, label, effective == source, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_issue_source(source, window, cx);
                }))
        };
        let group = div()
            .id("issue-source")
            .flex()
            .gap_1()
            .child(segment(
                "issue-source-upstream",
                tr("Upstream"),
                IssueSource::Upstream,
            ))
            .child(segment(
                "issue-source-origin",
                tr("Origin"),
                IssueSource::Origin,
            ))
            .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx));
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Issue source")),
                )
                .child(group),
        )
    }
}
