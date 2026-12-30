// The formatter of a project follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/editor/formatting/editor-formatter.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The formatter of the project or of the user, run after a file was saved where Format on save is on.
//!
//! What it made is taken only when both the editor and the file still hold what was saved, so that nothing that was typed, or written to the file, while it ran is lost: what it made is
//! taken only when both the editor and the file still hold what was saved.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::*;
use orcxide_core::text_encoding;

use super::{Content, encoding, kind};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::Workbench;

/// The words of the command of a project's formatter, with the paths of the file in place of their names. The paths
/// are put in after the line is split: they are arguments, never more of the command.
fn project_command(line: &str, path: &Path, from_root: &Path) -> Result<Vec<String>, String> {
    const FILE: &str = "\u{1}";
    const RELATIVE: &str = "\u{2}";
    let line = line
        .replace("${file}", FILE)
        .replace("${relativeFile}", RELATIVE);
    let words = crate::mcp::words(&line)?;
    if words.is_empty() {
        return Err(tr("Configure a formatter command in project settings.").to_owned());
    }
    if words.iter().any(|word| word == "--write" || word == "-w") {
        return Err(tr("Use a stdin/stdout formatter command, without --write or -w.").to_owned());
    }
    let (path, from_root) = (path.to_string_lossy(), from_root.to_string_lossy());
    Ok(words
        .into_iter()
        .map(|word| word.replace(FILE, &path).replace(RELATIVE, &from_root))
        .collect())
}

/// What the formatter of a project writes when it reads `bytes`, run in `root`.
fn piped(words: &[String], root: &Path, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let (program, arguments) = words.split_first().ok_or_else(String::new)?;
    let mut child = Command::new(program)
        .args(arguments)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut input = child.stdin.take();
    // Written beside the reading: a formatter may write before it has read it all.
    let writing = std::thread::spawn(move || {
        input.take().map(|mut input| input.write_all(&bytes));
    });
    let done = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    let _ = writing.join();
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(String::from_utf8_lossy(&done.stderr).into_owned())
    }
}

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

/// Where the cursor at `at` of `old` is in `new`: kept by the text after it where that did not change.
pub(super) fn kept(at: usize, old: &str, new: &str) -> usize {
    let same_end = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take_while(|(old, new)| old == new)
        .count();
    let mut at = if at >= old.len() - same_end {
        new.len() - (old.len() - at)
    } else {
        at.min(new.len())
    };
    while !new.is_char_boundary(at) {
        at -= 1;
    }
    at
}

impl Workbench {
    /// The command of the formatter of the project that holds `path`, when it formats that file, with its root.
    fn project_formatter(&self, path: &Path) -> Option<(String, PathBuf, PathBuf)> {
        let projects = self.sidebar.projects.iter();
        let (formatter, root) = projects
            .filter_map(|project| {
                let formatter = project.repository.settings.formatter.as_ref()?;
                let roots = project.worktrees.iter().map(|worktree| &worktree.path);
                Some(roots.map(move |root| (formatter, root)))
            })
            .flatten()
            .filter(|(_, root)| path.starts_with(root))
            .max_by_key(|(_, root)| root.components().count())?;
        let relative = path.strip_prefix(root).ok()?;
        formatter
            .takes(relative)
            .then(|| (formatter.command.clone(), root.clone(), relative.to_owned()))
    }

    /// Run the formatter of the project, or that of the user for this kind of file, and take what it made of it.
    pub(super) fn format_file(&self, id: Id, window: &Window, cx: &Context<Self>) {
        if !self.editing.config.format_on_save {
            return;
        }
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let Content::Text { form, .. } = &file.content else {
            return;
        };
        let (path, saved) = (file.path.clone(), form.bytes.clone());
        let (program, formatting) = if let Some((line, root, relative)) =
            self.project_formatter(&path)
        {
            let words = project_command(&line, &path, &relative);
            let program = words.as_ref().map_or_else(
                |_| line.clone(),
                |words| words.first().cloned().unwrap_or_default(),
            );
            let formatting =
                cx.background_spawn(async move { piped(&words?, &root, saved.to_vec()) });
            (program, formatting)
        } else {
            let Some((program, arguments)) = self
                .formatters
                .get(&kind(&path))
                .and_then(|command| command.split_first())
            else {
                return;
            };
            let mut command = Command::new(program);
            command.args(arguments);
            let formatting = cx.background_spawn(async move { formatted(command, &path, &saved) });
            (program.clone(), formatting)
        };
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
        let mut rewritten = None;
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
            let old = editor.read(cx).value();
            editor.update(cx, |editor, cx| {
                let (at, scrolled) = (editor.cursor(), editor.scroll_offset());
                let at = kept(at, &old, &text);
                editor.replace_all(text.clone(), window, cx);
                editor.set_selected_range(at..at, cx);
                editor.set_scroll_offset(scrolled, cx);
            });
            rewritten = Some((old, text));
        }
        file.said = Some(tr("Saved and formatted").into());
        if notebook {
            self.reread_file(id, window, cx);
        }
        if let Some((old, new)) = rewritten {
            self.follow_block(id, &old, &new, window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{piped, project_command};

    #[test]
    fn the_command_of_a_project_reads_and_writes_and_takes_the_paths_as_arguments() {
        let (path, from_root) = (Path::new("/w/a b; c.ts"), Path::new("a b; c.ts"));
        let words = project_command("fmt --path=${file} \"${relativeFile}\"", path, from_root);
        assert_eq!(
            words.expect("split"),
            ["fmt", "--path=/w/a b; c.ts", "a b; c.ts"]
        );
        for bad in ["", "fmt --write", "fmt -w", "fmt | tee"] {
            assert!(project_command(bad, path, from_root).is_err(), "{bad}");
        }
        let words = ["tr".to_owned(), "a".to_owned(), "b".to_owned()];
        let made = piped(&words, Path::new("/"), b"aaa".to_vec());
        assert_eq!(made.expect("run"), b"bbb");
    }
}
