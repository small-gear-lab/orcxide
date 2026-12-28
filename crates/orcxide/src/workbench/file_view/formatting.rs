//! The formatter of the user, run after a file was saved.
//!
//! It works on a copy, so that nothing that was typed, or written to the file, while it ran is lost: what it made is
//! taken only when both the editor and the file still hold what was saved.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::*;
use orcxide_core::text_encoding;

use super::{Content, encoding, kind};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::Workbench;

/// What `command` makes of `bytes`, as a file that has the name of `path`. The copy is in a folder of its own beside
/// the file, where the settings of the formatter for the project are found.
fn formatted(mut command: Command, path: &Path, bytes: &[u8]) -> Result<Vec<u8>, String> {
    static COPIES: AtomicUsize = AtomicUsize::new(0);
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(path.display().to_string());
    };
    let number = COPIES.fetch_add(1, Ordering::Relaxed);
    let folder: PathBuf =
        directory.join(format!(".orcxide-format-{}-{number}", std::process::id()));
    fs::create_dir(&folder).map_err(|error| error.to_string())?;
    let copy = folder.join(name);
    let made = fs::write(&copy, bytes)
        .and_then(|()| {
            command.arg(&copy).stdin(Stdio::null());
            command.current_dir(directory).output()
        })
        .map_err(|error| error.to_string())
        .and_then(|done| {
            if done.status.success() {
                fs::read(&copy).map_err(|error| error.to_string())
            } else {
                Err(String::from_utf8_lossy(&done.stderr).into_owned())
            }
        });
    // Only what was made here is removed.
    let _ = fs::remove_file(&copy);
    let _ = fs::remove_dir(&folder);
    made
}

impl Workbench {
    /// Run the formatter of the user for this kind of file, and take what it made of it.
    pub(super) fn format_file(&self, id: Id, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let Content::Text { form, .. } = &file.content else {
            return;
        };
        let Some((program, arguments)) = self
            .formatters
            .get(&kind(&file.path))
            .and_then(|command| command.split_first())
        else {
            return;
        };
        let mut command = Command::new(program);
        command.args(arguments);
        let (path, saved, program) = (file.path.clone(), form.bytes.clone(), program.clone());
        let formatting = cx.background_spawn(async move { formatted(command, &path, &saved) });
        cx.spawn_in(window, async move |this, cx| {
            let done = formatting.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(made) => this.take_formatted(id, &made, window, cx),
                Err(error) => {
                    if let Some(file) = this.files.iter_mut().find(|file| file.id == id) {
                        file.said = Some(trf("Saved; {}: {}", &[&program, &error]).into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Write what the formatter made and show it, with the cursor kept by the text after it.
    fn take_formatted(&mut self, id: Id, made: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        // What was typed while it ran stays, and is formatted when it is saved.
        if file.unsaved(cx) {
            return;
        }
        let notebook = file.notebook.is_some();
        let Content::Text {
            editor, disk, form, ..
        } = &mut file.content
        else {
            return;
        };
        if made != &*form.bytes {
            if !encoding::still_holds(&file.path, disk, form) {
                return;
            }
            let Some((text, now)) = text_encoding::decode_as(made, form.encoding) else {
                return;
            };
            if let Err(error) = fs::write(&file.path, made) {
                file.said = Some(trf("Not saved: {}", &[&error.to_string()]).into());
                cx.notify();
                return;
            }
            *form = now;
            *disk = text.clone().into();
            editor.update(cx, |editor, cx| {
                let (at, scrolled) = (editor.cursor(), editor.scroll_offset());
                let old = editor.value();
                let same_end = old
                    .bytes()
                    .rev()
                    .zip(text.bytes().rev())
                    .take_while(|(old, new)| old == new)
                    .count();
                let mut at = if at >= old.len() - same_end {
                    text.len() - (old.len() - at)
                } else {
                    at.min(text.len())
                };
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                editor.replace_all(text, window, cx);
                editor.set_selected_range(at..at, cx);
                editor.set_scroll_offset(scrolled, cx);
            });
        }
        file.said = Some(tr("Saved and formatted").into());
        if notebook {
            self.reread_file(id, window, cx);
        }
        cx.notify();
    }
}
