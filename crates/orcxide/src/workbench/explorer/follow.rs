//! Keeping the tree true while it is shown: files that are made and removed outside, as by an agent, come and go by
//! themselves.

use std::time::Instant;

use gpui_kit::*;

use crate::workbench::Workbench;
use crate::workbench::diff::{EVERY, after};
use crate::workbench::side::Side;

impl Workbench {
    /// Read the tree now, when it is what is shown.
    pub(in crate::workbench) fn list_again(&self, window: &Window, cx: &Context<Self>) {
        if self.side == Some(Side::Files) {
            self.read_tree(window, cx).detach();
        }
    }

    /// Ends when the window is gone, or when the tree is of another directory and the task is dropped.
    pub(super) fn keep_listing(window: &Window, cx: &Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = EVERY;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(read) = this.update_in(cx, |this, window, cx| {
                    (this.side == Some(Side::Files)).then(|| this.read_tree(window, cx))
                }) else {
                    break;
                };
                if let Some(read) = read {
                    let started = Instant::now();
                    read.await;
                    // A large tree is read less often.
                    wait = after(started.elapsed());
                }
            }
        })
    }
}
