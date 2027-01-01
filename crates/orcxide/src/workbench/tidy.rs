//! Keeps the pack files of the projects together, while the window is open.
//!
//! When it looks, and how long it leaves a repository after working on it, is ported from Orca, at commit
//! 219953a35e: src/shared/git/maintenance/repo-ref-maintenance-policy.ts
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Context, Window};
use orcxide_core::{PACKS, PACKS_WHILE_BUSY, Repack, repack};

use super::Workbench;
use crate::status::Status;

/// Between two looks.
const EVERY: Duration = Duration::from_mins(10);
/// Before a repository that was worked on is looked at again.
const REST: Duration = Duration::from_hours(6);

impl Workbench {
    pub(super) fn watch_packs(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut rested: HashMap<PathBuf, Instant> = HashMap::new();
            loop {
                cx.background_executor().timer(EVERY).await;
                // Tidying up is done once, by the main window.
                let Ok(found) = this.update(cx, |this, _| {
                    (!this.is_secondary()).then(|| {
                        let working: Vec<PathBuf> = this
                            .workspaces
                            .iter()
                            .filter(|w| w.tabs.iter().any(|t| t.status == Some(Status::Working)))
                            .filter_map(|w| w.path.clone())
                            .collect();
                        (
                            this.backend.repositories(),
                            this.tidies_shallow_clones(),
                            working,
                        )
                    })
                }) else {
                    break;
                };
                let Some((repositories, shallow, working)) = found else {
                    continue;
                };
                rested.retain(|_, since| since.elapsed() < REST);
                let resting: Vec<PathBuf> = rested.keys().cloned().collect();
                let worked = cx
                    .background_spawn(async move {
                        let mut worked = Vec::new();
                        for project in repositories.list() {
                            let root = project.repository.path;
                            if project.repository.folder || resting.contains(&root) {
                                continue;
                            }
                            let busy = project
                                .worktrees
                                .iter()
                                .any(|worktree| working.contains(&worktree.path));
                            let at_least = if busy { PACKS_WHILE_BUSY } else { PACKS };
                            match repack(&root, shallow, at_least) {
                                Repack::Done => worked.push(root),
                                Repack::Failed(why) => {
                                    eprintln!("orcxide: {}: repack: {why}", root.display());
                                    worked.push(root);
                                }
                                _ => {}
                            }
                        }
                        worked
                    })
                    .await;
                let now = Instant::now();
                rested.extend(worked.into_iter().map(|root| (root, now)));
            }
        })
        .detach();
    }
}
