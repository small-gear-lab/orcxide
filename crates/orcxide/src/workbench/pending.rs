// The row of a workspace that is being made follows Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/sidebar/worktree-list/rows/PendingWorktreeRow.tsx
//   src/renderer/src/lib/workspace/creation/pending-worktree-creation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows of the workspaces that are being made, in the list of the sidebar.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

use super::Workbench;
use super::sidebar::small;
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
                let said = div().flex().flex_col().flex_1().min_w_0();
                // Without a name yet, the progress alone says it.
                let said = if one.name.is_empty() {
                    said.child(progress)
                } else {
                    said.child(div().truncate().child(one.name.clone()))
                        .child(div().text_xs().text_color(muted).child(progress))
                };
                let cancel = small(("cancel-pending", ticket), IconName::X)
                    .debug_selector(move || format!("cancel-pending-{ticket}"))
                    .tooltip(|window, cx| Tooltip::new(tr("Cancel")).build(window, cx))
                    .text_color(muted)
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_pending(ticket, cx)));
                div()
                    .debug_selector(move || format!("pending-workspace-{ticket}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .py_1()
                    .pl_8()
                    .pr_2()
                    .text_sm()
                    .child(said)
                    .child(cancel)
                    .into_any_element()
            })
            .collect()
    }

    /// Take the row of what was made out of the list. Whether it was cancelled meanwhile: nothing that was to follow
    /// does then.
    pub(super) fn drop_pending(&mut self, ticket: Option<u64>) -> bool {
        let Some(ticket) = ticket else {
            return false;
        };
        let before = self.sidebar.pending.len();
        self.sidebar.pending.retain(|one| one.ticket != ticket);
        self.sidebar.pending.len() == before
    }

    /// Stop waiting for a workspace that is being made: nothing follows once it is there. `git` is not stopped, so it
    /// is listed then, as any other workspace, as in Orca.
    pub(super) fn cancel_pending(&mut self, ticket: u64, cx: &mut Context<Self>) {
        self.sidebar.pending.retain(|one| one.ticket != ticket);
        cx.notify();
    }

    /// Cancel what the dialog of a workspace of `repository` waits for.
    pub(super) fn cancel_asked(&mut self, repository: &Path, cx: &mut Context<Self>) {
        let mut pending = self.sidebar.pending.iter().rev();
        let asked = pending.find(|one| one.repository == repository);
        if let Some(ticket) = asked.map(|one| one.ticket) {
            self.cancel_pending(ticket, cx);
        }
    }

    #[cfg(test)]
    pub(super) fn pending_for_test(&self) -> Vec<String> {
        let pending = self.sidebar.pending.iter();
        pending.map(|one| one.name.clone()).collect()
    }
}
