// When the icon of the tray is marked, and what its menu does, follow Orca (https://github.com/stablyai/orca),
// commit f1b336028:
//   src/main/tray/system-tray.ts
//   src/main/window/main-window/main-window-close-lifecycle.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The icon in the tray, seen from the window.

use std::path::PathBuf;
use std::thread;

use gpui_kit::{AppContext as _, Context, PathPromptOptions, Window};

use super::Workbench;
use super::attention::notify;
use crate::config::{AppIcon, AppearanceConfig};
use crate::i18n::tr;
use crate::status::Status;
use crate::tray::{Art, Asked, Tray};

/// How far quitting the program has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Leaving {
    #[default]
    No,
    /// What would be lost is being asked about. `stop`: every terminal session is stopped on the way out.
    Asking {
        stop: bool,
    },
    Gone {
        stop: bool,
    },
}

#[derive(Default)]
pub(super) struct TrayIcon {
    /// None where there is no bus of a session.
    tray: Option<Tray>,
    /// Whether something came to wait while the window was not looked at.
    waiting: bool,
    /// Whether the program is being quit.
    pub(super) leaving: Leaving,
    /// The setting: closing the window keeps the program running.
    keep: bool,
    /// Made when it was said once that the program keeps running.
    said: Option<PathBuf>,
    /// The chosen icon and the file of a custom one, and what is drawn for them.
    chosen: (AppIcon, String),
    art: Art,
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
                tray.set_art(this.tray.art.clone());
                tray.set_waiting(this.tray.waiting);
                this.tray.tray = Some(tray);
            });
            if kept.is_err() {
                return;
            }
            while let Ok(asked) = asked.recv().await {
                let done = this.update_in(cx, |this, window, cx| match asked {
                    Asked::Open => window.activate_window(),
                    // What is not saved is asked about first, as at the close of the window.
                    Asked::Quit => this.quit(window, cx),
                    Asked::QuitCompletely => this.ask_quit_completely(window, cx),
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

    /// Draw the icon that is chosen; the image of the user is read off the thread of the window.
    pub fn set_app_icon(&mut self, appearance: &AppearanceConfig, cx: &Context<Self>) {
        let chosen = (appearance.app_icon, appearance.app_icon_file.clone());
        if self.tray.chosen == chosen {
            return;
        }
        self.tray.chosen.clone_from(&chosen);
        let read = cx.background_spawn({
            let (icon, file) = chosen.clone();
            async move { Art::chosen(icon, std::path::Path::new(&file)) }
        });
        cx.spawn(async move |this, cx| {
            let art = read.await;
            let _ = this.update(cx, |this, _| {
                // Another may have been chosen meanwhile.
                if this.tray.chosen == chosen {
                    this.tray.art = art.clone();
                    if let Some(tray) = &this.tray.tray {
                        tray.set_art(art);
                    }
                }
            });
        })
        .detach();
    }

    /// Ask for an image and take it as the icon; what is wrong with it is said.
    pub(super) fn pick_app_icon(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose app icon").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |_, window, cx| {
                    Self::take_app_icon(path, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn take_app_icon(path: PathBuf, window: &Window, cx: &Context<Self>) {
        let read = cx.background_spawn(async move {
            crate::tray::custom(&path).map(|_| path.to_string_lossy().into_owned())
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(file) => {
                    let key = "appearance.app_icon_file";
                    this.put_setting(key, Some(file.into()), window, cx);
                    this.put_setting("appearance.app_icon", Some("custom".into()), window, cx);
                }
                Err(problem) => {
                    this.sidebar.report(tr(problem).to_owned());
                    cx.notify();
                }
            });
        })
        .detach();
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
            if let Err(error) = notify(&program, "orcxide", body, false, |_| {}) {
                eprintln!("orcxide: {}: {error}", program.display());
            }
        });
    }

    /// Whether a tab of this window waits to be looked at.
    fn waits(&self) -> bool {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.any(|tab| {
            tab.unread
                && matches!(
                    tab.status,
                    Some(Status::Waiting | Status::Done | Status::Failed)
                )
        })
    }

    /// An agent wants the user, who looks elsewhere.
    pub(super) fn mark_tray(&mut self, cx: &mut Context<Self>) {
        // The icon is the main window's, which looks at the tabs of all of them.
        if self.tell_main(Self::mark_tray, cx) {
            return;
        }
        let others = self.other_windows(cx);
        if self.waits() || others.iter().any(|other| other.workbench.read(cx).waits()) {
            self.tray_waits(cx);
        }
    }

    /// Put the mark of attention on the icon.
    pub(super) fn tray_waits(&mut self, cx: &mut Context<Self>) {
        // The icon is the main window's.
        if self.tell_main(Self::tray_waits, cx) {
            return;
        }
        self.tray.waiting = true;
        if let Some(tray) = &self.tray.tray {
            tray.set_waiting(true);
        }
    }

    #[cfg(test)]
    pub(super) const fn tray_marked(&self) -> bool {
        self.tray.waiting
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
