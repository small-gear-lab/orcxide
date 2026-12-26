// When the changes are read again follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/source-control/sync/use-worktree-git-status-observation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Keeping what the source control view shows true: it is read again while it is looked at, and on the way back to
//! the window.

use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::groups::Item;
use crate::workbench::Workbench;
use crate::workbench::side::Side;

/// The least time from the end of one read to the start of the next.
pub(in crate::workbench) const EVERY: Duration = Duration::from_secs(3);
/// The most, however long a read takes.
const AT_MOST: Duration = Duration::from_mins(5);
/// A slow read waits this many times its own length, so that `git` does not run without a break.
const SPACING: u32 = 10;

pub(in crate::workbench) fn after(took: Duration) -> Duration {
    (took * SPACING).clamp(EVERY, AT_MOST)
}

impl Workbench {
    fn changes_are_looked_at(&self, window: &Window) -> bool {
        window.is_window_active()
            && (self.side == Some(Side::Changes) || self.view_shown(Item::Diff))
    }

    /// Ends when the window is gone, or when the view is of another directory and the task is dropped.
    pub(super) fn keep_reading(window: &Window, cx: &Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = EVERY;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(read) = this.update_in(cx, |this, window, cx| {
                    this.changes_are_looked_at(window)
                        .then(|| this.reading(window, cx))
                }) else {
                    break;
                };
                if let Some(read) = read {
                    let started = Instant::now();
                    read.await;
                    wait = after(started.elapsed());
                }
            }
        })
    }

    pub(super) fn read_on_return(window: &mut Window, cx: &Context<Self>) -> Subscription {
        cx.observe_window_activation(window, |this, window, cx| {
            if this.changes_are_looked_at(window) {
                this.read_changes(window, cx);
            }
            if window.is_window_active() {
                this.ask_due_pulls(true, cx);
                this.list_again(window, cx);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{AT_MOST, EVERY, after};

    #[test]
    fn a_slow_repository_is_asked_less_often() {
        assert_eq!(after(Duration::from_millis(20)), EVERY);
        assert_eq!(after(Duration::from_secs(1)), Duration::from_secs(10));
        assert_eq!(after(Duration::from_secs(100)), AT_MOST);
    }
}
