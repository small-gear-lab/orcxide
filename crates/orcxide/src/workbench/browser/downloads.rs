//! The downloads, under the toolbar.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/navigate/browser-page-download-list.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::browser::downloads::{Download, State, Watcher, bytes, directory};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// The connection over which the browser says what it downloads.
#[derive(Clone)]
pub(super) struct Listening {
    watchers: Arc<Mutex<BTreeMap<PathBuf, Watcher>>>,
    /// Where what is downloaded is saved; nowhere without a home, and in tests.
    into: Option<PathBuf>,
    pub(super) events: (
        async_channel::Sender<Download>,
        async_channel::Receiver<Download>,
    ),
}

impl Default for Listening {
    fn default() -> Self {
        let home = std::env::home_dir().filter(|_| !cfg!(test));
        let into = home.map(|home| {
            let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
            let config = config.filter(|path| path.is_absolute());
            directory(&home, &config.unwrap_or_else(|| home.join(".config")))
        });
        Self {
            watchers: Arc::default(),
            into,
            events: async_channel::unbounded(),
        }
    }
}

impl Listening {
    /// Listen to the browser of `profile`, anew when it was started again.
    pub(super) fn to(&self, profile: &Path) {
        let Some(into) = &self.into else {
            return;
        };
        let mut watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        if !watchers.get(profile).is_some_and(Watcher::listens)
            && let Ok(watcher) = Watcher::watch(profile, into, self.events.0.clone())
        {
            watchers.insert(profile.to_owned(), watcher);
        }
    }

    /// List a file that `save` puts into the Downloads directory itself.
    pub(super) fn keep(
        &self,
        save: impl FnOnce(&Path) -> Result<Download, String>,
    ) -> Result<(), String> {
        let Some(into) = &self.into else {
            return Err(tr("there is no home directory").to_owned());
        };
        // Without a window there is no list.
        let _ = self.events.0.send_blocking(save(into)?);
        Ok(())
    }

    fn cancel(&self, id: &str) {
        let watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        // What a browser does not know it passes over.
        for watcher in watchers.values() {
            watcher.cancel(id);
        }
    }
}

/// Take what was heard of a download into the list.
fn note(list: &mut Vec<Download>, said: Download) {
    match list.iter_mut().find(|download| download.id == said.id) {
        Some(download) => *download = said,
        None => list.push(said),
    }
}

fn status(download: &Download) -> String {
    match &download.state {
        State::Running => {
            let received = bytes(download.received);
            // Without a total the server has not said how large it is.
            let progress = if download.total > 0 {
                format!("{received} / {}", bytes(download.total))
            } else {
                received
            };
            let said = format!(" • {progress}");
            trf("Downloading from {}{}", &[&download.origin, &said])
        }
        State::Done(_) => tr("Downloaded").to_owned(),
        State::Canceled => tr("Canceled").to_owned(),
        State::Failed(problem) if problem.is_empty() => tr("Download failed").to_owned(),
        State::Failed(problem) => problem.clone(),
    }
}

fn pressed(id: &'static str, at: usize, label: &str) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .flex_none()
        .px_2()
        .cursor_pointer()
        .child(label.to_owned())
}

impl Workbench {
    /// Show the downloads as the browser says of them.
    pub(super) fn listen_for_downloads(&self, window: &Window, cx: &Context<Self>) {
        let events = self.browser.listening.downloading.events.1.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(download) = events.recv().await {
                let shown = this.update(cx, |this, cx| {
                    note(&mut this.browser.downloads, download);
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn dismiss_download(&mut self, id: &str, cx: &mut Context<Self>) {
        self.browser.downloads.retain(|download| download.id != id);
        cx.notify();
    }

    fn download_row(at: usize, download: &Download, cx: &Context<Self>) -> Div {
        let id = download.id.clone();
        let row = div().flex().items_center().gap_2().px_3().py_1().child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(download.name.clone()))
                .child(
                    div()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(status(download)),
                ),
        );
        let row = match &download.state {
            State::Running => {
                return row.child(
                    pressed("browser-download-cancel", at, tr("Cancel")).on_click(cx.listener(
                        move |this, _, _, _| {
                            this.browser.listening.downloading.cancel(&id);
                        },
                    )),
                );
            }
            State::Done(path) => {
                let (opened, shown) = (path.clone(), path.clone());
                row.child(
                    pressed("browser-download-open", at, tr("Open"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&opened))),
                )
                .child(
                    pressed("browser-download-show", at, tr("Show"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&shown))),
                )
            }
            State::Canceled | State::Failed(_) => row,
        };
        row.child(
            pressed("browser-download-dismiss", at, "×").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.dismiss_download(&id, cx);
                },
            )),
        )
    }

    pub(super) fn download_list(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if self.browser.downloads.is_empty() {
            return None;
        }
        let rows = self.browser.downloads.iter().enumerate();
        let list = div()
            .id("browser-downloads")
            .flex_none()
            .max_h(px(144.))
            .overflow_y_scroll()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(rows.map(|(at, download)| Self::download_row(at, download, cx)));
        Some(list)
    }
}

#[cfg(test)]
mod tests {
    use super::{Download, State, note, status};

    #[test]
    fn a_download_has_one_row_that_says_how_far_it_is() {
        let download = |state, received| Download {
            id: "a".to_owned(),
            name: "x".to_owned(),
            origin: "http://h".to_owned(),
            received,
            total: 2048,
            state,
        };
        let mut list = Vec::new();
        note(&mut list, download(State::Running, 1024));
        assert_eq!(
            status(&list[0]),
            "Downloading from http://h • 1.0 KB / 2.0 KB"
        );
        note(&mut list, download(State::Canceled, 1024));
        assert_eq!((list.len(), status(&list[0]).as_str()), (1, "Canceled"));
    }
}
