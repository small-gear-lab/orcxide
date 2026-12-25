// What is shown of the prompt cache follows Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/sidebar/workspace-card/activity/CacheTimer.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How long the prompt cache of a Claude that is idle is still kept, on the row of its workspace.

use std::path::Path;
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use crate::status::Status;

impl Workbench {
    /// Note since when each Claude has been idle. The first time told counts: that it is still idle is told again.
    pub(super) fn follow_cache(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.chat.cache_timer {
            self.care.idle.clear();
            return;
        }
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let idle: Vec<_> = tabs
            .filter(|tab| {
                let agent = tab.agent.as_deref().and_then(|a| a.split(':').next());
                agent == Some("claude") && tab.status == Some(Status::Done)
            })
            .filter_map(|tab| Some((tab.id, tab.status_file.clone()?)))
            .collect();
        self.care
            .idle
            .retain(|id, _| idle.iter().any(|(tab, _)| tab == id));
        for (id, file) in idle {
            self.care.idle.entry(id).or_insert_with(|| {
                file.metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or_else(|_| SystemTime::now())
            });
        }
        // The count goes down on the screen.
        if !self.care.idle.is_empty() {
            cx.notify();
        }
    }

    /// The seconds left of the cache that ends first among the agents of a workspace.
    fn cache_left(&self, path: &Path) -> Option<u64> {
        let kept = self.prefs.chat.cache_duration.seconds();
        self.workspaces
            .iter()
            .filter(|w| w.path.as_deref() == Some(path))
            .flat_map(|w| &w.tabs)
            .filter_map(|tab| self.care.idle.get(&tab.id))
            .map(|since| {
                let idle = since.elapsed().map_or(0, |elapsed| elapsed.as_secs());
                kept.saturating_sub(idle)
            })
            .min()
    }

    /// The count of a row: none without an idle Claude, and only the mark once the cache is gone.
    pub(super) fn cache_mark(&self, path: &Path, cx: &App) -> Option<Div> {
        let left = self.cache_left(path)?;
        let color = match left {
            0 => cx.theme().danger,
            1..=60 => cx.theme().warning,
            _ => cx.theme().muted_foreground,
        };
        Some(
            div()
                .debug_selector(|| "cache-timer".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(color)
                .child(Icon::new(IconName::Timer).xsmall())
                .children((left > 0).then(|| format!("{}:{:02}", left / 60, left % 60))),
        )
    }
}
