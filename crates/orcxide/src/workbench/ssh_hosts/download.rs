// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/right-sidebar/file-explorer/panel/file-explorer-row-file-transfer.ts
//   src/renderer/src/lib/files/download/downloaded-file-toast.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A file of a host, saved on this machine.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_kit::*;

use super::Workbench;
use crate::i18n::{tr, trf};
use crate::remotes::{Over, quoted};

/// What is at a path, to see that it is still the same once the file has arrived.
fn version(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    let found = path.symlink_metadata().ok()?;
    Some((found.len(), found.modified().ok()))
}

/// Copy the file `file` of the host to `to`. It is written beside `to` and moved there, so that what was there stays
/// when not all of it arrives.
fn fetch(host: &Over, file: &str, to: &Path, ticket: u64) -> Result<(), String> {
    let before = version(to);
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let beside = to.with_file_name(format!(".{name}.{}.{ticket}.download", std::process::id()));
    let made = std::fs::File::create_new(&beside).map_err(|error| error.to_string())?;
    let script = "[ -f \"$1\" ] && exec cat -- \"$1\"; echo 'not a file' >&2; exit 1";
    let command = format!("sh -c {} sh {}", quoted(script), quoted(file));
    let done = host.reach.save(&host.ssh, &command, made).and_then(|()| {
        if version(to) != before {
            return Err(trf(
                "{} changed while the file was downloaded",
                &[&to.display().to_string()],
            ));
        }
        std::fs::rename(&beside, to).map_err(|error| error.to_string())
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done
}

/// Where a file is offered to be saved.
fn downloads() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(PathBuf::new, PathBuf::from);
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

impl Workbench {
    /// Ask where the file `path` of the workspace of a host goes, and save it there.
    pub(super) fn download_host_file(&mut self, path: &str, window: &Window, cx: &Context<Self>) {
        let ticket = self.next_id();
        let Some(view) = &self.hosts.view else {
            return;
        };
        let Some(file) = view.path.join(path).to_str().map(str::to_owned) else {
            return;
        };
        let name = Path::new(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let Some(host) = self.git_of(&view.remote.host) else {
            return;
        };
        let picked = cx.prompt_for_new_path(&downloads(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = picked.await else {
                return;
            };
            let done = cx
                .background_spawn({
                    let to = to.clone();
                    async move { fetch(&host, &file, &to, ticket) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(view) = &mut this.hosts.view {
                    match done {
                        Ok(()) => {
                            let saved = to.file_name().unwrap_or_default().to_string_lossy();
                            view.said = Some(trf("Downloaded '{}'", &[&saved]).into());
                            view.downloaded = Some(to);
                        }
                        Err(why) => {
                            let failed = trf("Failed to download '{}'.", &[&name]);
                            view.said = Some(format!("{failed} {why}").into());
                            view.downloaded = None;
                        }
                    }
                } else if done.is_err() {
                    this.tell(trf("Failed to download '{}'.", &[&name]), cx);
                } else {
                    this.tell(tr("Done"), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
