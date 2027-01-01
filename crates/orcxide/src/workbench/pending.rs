// The row of a workspace that is being made follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/sidebar/worktree-list/rows/PendingWorktreeRow.tsx
//   src/renderer/src/lib/workspace/creation/pending-worktree-creation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows of the workspaces that are being made, in the list of the sidebar.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::Workbench;
use crate::i18n::tr;

/// A workspace that is being made.
pub(super) struct Pending {
    pub(super) ticket: u64,
    pub(super) repository: PathBuf,
    pub(super) name: String,
}

impl Workbench {
    /// The rows of what is being made in `repository`, or in all of them.
    pub(super) fn pending_rows(
        &self,
        repository: Option<&Path>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let pending = self.sidebar.pending.iter();
        pending
            .filter(|one| repository.is_none_or(|repository| one.repository == repository))
            .map(|one| {
                let ticket = one.ticket;
                let progress = tr("Creating worktree…");
                let row = div()
                    .debug_selector(move || format!("pending-workspace-{ticket}"))
                    .flex()
                    .flex_col()
                    .flex_none()
                    .py_1()
                    .pl_8()
                    .pr_2()
                    .text_sm();
                // Without a name yet, the progress alone says it.
                if one.name.is_empty() {
                    return row.child(progress).into_any_element();
                }
                row.child(div().truncate().child(one.name.clone()))
                    .child(div().text_xs().text_color(muted).child(progress))
                    .into_any_element()
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn pending_for_test(&self) -> Vec<String> {
        let pending = self.sidebar.pending.iter();
        pending.map(|one| one.name.clone()).collect()
    }
}
