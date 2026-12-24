// When the icon of the tray is marked, and what its menu does, follow Orca (https://github.com/stablyai/orca),
// commit f1b336028:
//   src/main/tray/system-tray.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The icon in the tray, seen from the window.

use gpui_kit::{AppContext as _, Context, Window};

use super::Workbench;
use crate::status::Status;
use crate::tray::{Asked, Tray};

#[derive(Default)]
pub(super) struct TrayIcon {
    /// None where there is no bus of a session.
    tray: Option<Tray>,
    /// Whether something came to wait while the window was not looked at.
    waiting: bool,
}

impl Workbench {
    /// Put the icon in the tray, and do what is chosen there.
    pub fn show_in_tray(window: &mut Window, cx: &Context<Self>) {
        // The mark goes when the window is looked at.
        cx.observe_window_activation(window, |this, window, _| {
            if window.is_window_active() {
                this.tray.waiting = false;
                if let Some(tray) = &this.tray.tray {
                    tray.set_waiting(false);
                }
            }
        })
        .detach();
        let starting = cx.background_spawn(async move { Tray::start(None) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok((tray, asked)) = starting.await else {
                return;
            };
            let kept = this.update(cx, |this, _| {
                tray.set_waiting(this.tray.waiting);
                this.tray.tray = Some(tray);
            });
            if kept.is_err() {
                return;
            }
            while let Ok(asked) = asked.recv().await {
                let done = this.update_in(cx, |this, window, cx| match asked {
                    Asked::Open => window.activate_window(),
                    Asked::Quit => {
                        // What is not saved is asked about first, as at the close of the window.
                        window.activate_window();
                        if this.may_close_window(window, cx) {
                            window.remove_window();
                        }
                    }
                });
                if done.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// An agent wants the user, who looks elsewhere.
    pub(super) fn mark_tray(&mut self) {
        let waits = self
            .workspaces
            .iter()
            .flat_map(|workspace| &workspace.tabs)
            .any(|tab| {
                tab.unread
                    && matches!(
                        tab.status,
                        Some(Status::Waiting | Status::Done | Status::Failed)
                    )
            });
        if waits {
            self.tray.waiting = true;
            if let Some(tray) = &self.tray.tray {
                tray.set_waiting(true);
            }
        }
    }
}
