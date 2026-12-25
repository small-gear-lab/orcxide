// When the icon of the tray is marked, and what its menu does, follow Orca (https://github.com/stablyai/orca),
// commit f1b336028:
//   src/main/tray/system-tray.ts
//   src/main/window/main-window/main-window-close-lifecycle.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The icon in the tray, seen from the window.

use std::path::PathBuf;
use std::thread;

use gpui_kit::{AppContext as _, Context, Window};

use super::Workbench;
use super::attention::notify;
use super::settings::Section;
use crate::i18n::tr;
use crate::status::Status;
use crate::tray::{Asked, Tray};

#[derive(Default)]
pub(super) struct TrayIcon {
    /// None where there is no bus of a session.
    tray: Option<Tray>,
    /// Whether something came to wait while the window was not looked at.
    waiting: bool,
    /// The setting: closing the window keeps the program running.
    keep: bool,
    /// Made when it was said once that the program keeps running.
    said: Option<PathBuf>,
}

/// What a close of the window does while the setting is on.
#[derive(Debug, PartialEq, Eq)]
enum Closing {
    /// Off the screen, to come back from the icon.
    Hide,
    /// Where nothing could bring it back, or it cannot leave the screen.
    Minimize,
}

fn closing(tray_shows_it: bool, compositor: &str) -> Closing {
    if tray_shows_it && compositor == "Wayland" {
        Closing::Hide
    } else {
        Closing::Minimize
    }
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
                    Asked::Settings => {
                        window.activate_window();
                        this.open_settings_at(Section::General, window, cx);
                    }
                    Asked::CheckForUpdates => {
                        window.activate_window();
                        this.check_for_updates_in_settings(window, cx);
                    }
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

    pub const fn set_minimize_to_tray(&mut self, keep: bool) {
        self.tray.keep = keep;
    }

    /// Where it is noted that the notice of the tray was shown.
    pub fn set_tray_notice_file(&mut self, file: PathBuf) {
        self.tray.said = Some(file);
    }

    /// The window is being closed: whether it is kept, hidden or minimized, in place of that.
    pub(super) fn close_to_tray(&self, window: &Window, cx: &Context<Self>) -> bool {
        if !self.tray.keep {
            return false;
        }
        let probe = self.tray.tray.as_ref().map(crate::tray::Tray::probe);
        let asked = cx.background_spawn(async move { probe.is_some_and(|probe| probe()) });
        cx.spawn_in(window, async move |this, cx| {
            let shown = asked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match closing(shown, cx.compositor_name()) {
                    Closing::Hide => {
                        cx.hide();
                        this.say_still_running();
                    }
                    Closing::Minimize => window.minimize_window(),
                }
            });
        })
        .detach();
        true
    }

    /// The first time the window goes to the tray, say where it went.
    fn say_still_running(&self) {
        let Some(said) = &self.tray.said else {
            return;
        };
        if said.exists() {
            return;
        }
        // Where it cannot be noted, it is said again the next time.
        let _ = std::fs::write(said, "");
        let program = self.programs.notify.clone();
        let body = tr("orcxide is still running in the system tray");
        thread::spawn(move || {
            if let Err(error) = notify(&program, "orcxide", body, false) {
                eprintln!("orcxide: {}: {error}", program.display());
            }
        });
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

#[cfg(test)]
mod tests {
    use super::{Closing, closing};

    #[test]
    fn the_window_is_hidden_only_where_it_can_be_brought_back() {
        assert_eq!(closing(true, "Wayland"), Closing::Hide);
        assert_eq!(closing(false, "Wayland"), Closing::Minimize);
        assert_eq!(closing(true, "X11"), Closing::Minimize);
    }
}
