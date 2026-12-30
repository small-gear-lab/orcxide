// What was typed and not saved is kept and put back as unsaved after a restart, with what was on disk then, as
// Orca (https://github.com/stablyai/orca) does at commit f1b33602821c:
//   src/renderer/src/lib/workspace/persistence/workspace-session.ts
//   src/renderer/src/store/slices/editor/hydration/hydrated-editor-session-state.ts
//   src/renderer/src/components/editor/external-changes/editor-restored-tab-conflict-scan.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The drafts: a file of each tab that has unsaved changes, in a directory of the user alone.
//!
//! They are not part of the layout that the daemon keeps, which is bounded in size and may be lost or set aside: a
//! draft is opened again whether or not the layout names it.

use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use gpui_kit::component::input::Rope;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::rope::unchanged;
use super::{Content, Look, Preview, Reading, Workbench};
use crate::i18n::trf;
use orcxide_core::text_encoding::Form;

#[derive(Serialize, Deserialize)]
struct Draft {
    workspace: Option<PathBuf>,
    path: PathBuf,
    text: String,
    /// What was on disk when this was typed over it: what tells that the file was written since.
    base: String,
    crlf: bool,
    /// The encoding of the file, and whether it starts with a byte order mark.
    #[serde(default)]
    encoding: String,
    #[serde(default)]
    bom: bool,
}

struct Held {
    file: PathBuf,
    /// The text of the editor that the draft was written from.
    text: Rope,
}

#[derive(Default)]
pub(in crate::workbench) struct Drafts {
    /// Nothing is kept without this.
    directory: Option<PathBuf>,
    /// The drafts that are of tabs of this window, by the path of their file. No others are ever removed.
    held: HashMap<PathBuf, Held>,
    /// The drafts of large texts that are being written aside, by the path of their file.
    writing: HashMap<PathBuf, Task<()>>,
}

/// When what was typed is looked at.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum When {
    /// It has to be on disk when this returns: tabs or the window are going.
    Now,
    /// Once a second, while the user types: a large text is written aside, so that nothing waits for it.
    Meanwhile,
}

/// Write it beside its place, for the user alone, under a name that ends in `ending`.
fn stage(file: &Path, draft: &Draft, ending: &str) -> io::Result<PathBuf> {
    if let Some(directory) = file.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    let beside = file.with_extension(ending);
    let mut written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&beside)?;
    written.write_all(&serde_json::to_vec(draft)?)?;
    written.sync_all()?;
    Ok(beside)
}

/// Write it beside its place and rename it there.
fn write(file: &Path, draft: &Draft) -> io::Result<()> {
    fs::rename(stage(file, draft, "new")?, file)
}

/// The drafts of a directory. What cannot be read is left there.
fn read(directory: &Path) -> Vec<(PathBuf, Draft)> {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|file| file.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let draft = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
            Some((file, draft))
        })
        .collect()
}

impl Workbench {
    /// Keep what is typed and not saved in this directory, and open what is there when the window starts.
    pub fn set_drafts_directory(&mut self, directory: PathBuf) {
        self.kept.drafts.directory = Some(directory);
    }

    /// Write the drafts that changed, and remove those of tabs that have none any more: saved, reloaded, or closed
    /// as the user agreed.
    pub(in crate::workbench) fn keep_drafts(&mut self, cx: &mut Context<Self>) {
        self.keep_drafts_as(When::Now, cx);
    }

    pub(in crate::workbench) fn keep_drafts_as(&mut self, when: When, cx: &mut Context<Self>) {
        let Some(directory) = self.kept.drafts.directory.clone() else {
            return;
        };
        let mut unsaved = HashSet::new();
        for file in &mut self.files {
            let Content::Text {
                editor, disk, form, ..
            } = &file.content
            else {
                continue;
            };
            // This is looked at every second, of files of many megabytes too.
            let typed = editor.read(cx).text();
            if disk.holds(typed) {
                continue;
            }
            unsaved.insert(file.path.clone());
            let held = self.kept.drafts.held.get(&file.path);
            if held.is_some_and(|held| unchanged(&held.text, typed) && held.file.exists()) {
                continue;
            }
            let later = when == When::Meanwhile && super::is_large(typed.len());
            if later && self.kept.drafts.writing.contains_key(&file.path) {
                continue;
            }
            // What is written now is newer than what is being written aside.
            self.kept.drafts.writing.remove(&file.path);
            let typed = typed.clone();
            let to = held.map_or_else(
                || {
                    let mut hasher = DefaultHasher::new();
                    file.path.hash(&mut hasher);
                    directory.join(format!("{:016x}.json", hasher.finish()))
                },
                |held| held.file.clone(),
            );
            let draft = Draft {
                workspace: file.workspace.clone(),
                path: file.path.clone(),
                text: String::new(),
                base: disk.to_string(),
                crlf: form.ends_crlf(),
                encoding: form.encoding.to_owned(),
                bom: form.bom,
            };
            if later {
                let writing = Self::write_aside(to, draft, typed, cx);
                self.kept.drafts.writing.insert(file.path.clone(), writing);
                continue;
            }
            let draft = Draft {
                text: typed.to_string(),
                ..draft
            };
            match write(&to, &draft) {
                Ok(()) => {
                    let held = Held {
                        file: to,
                        text: typed,
                    };
                    self.kept.drafts.held.insert(draft.path, held);
                }
                Err(error) => {
                    file.said = Some(trf("Not saved: {}", &[&error.to_string()]).into());
                    cx.notify();
                }
            }
        }
        // A text that was saved or given up meanwhile must not come back from what is being written.
        let writing = &mut self.kept.drafts.writing;
        writing.retain(|path, _| unsaved.contains(path));
        self.kept.drafts.held.retain(|path, held| {
            unsaved.contains(path) || fs::remove_file(&held.file).is_err() && held.file.exists()
        });
    }

    /// Write the draft of a large text, and put it in place unless it was given up by then, which drops the task.
    fn write_aside(to: PathBuf, draft: Draft, typed: Rope, cx: &Context<Self>) -> Task<()> {
        let path = draft.path.clone();
        let staging = cx.background_spawn({
            let (to, typed) = (to.clone(), typed.clone());
            async move {
                let draft = Draft {
                    text: typed.to_string(),
                    ..draft
                };
                stage(&to, &draft, "writing")
            }
        });
        cx.spawn(async move |this, cx| {
            let staged = staging.await;
            let _ = this.update(cx, |this, cx| {
                this.kept.drafts.writing.remove(&path);
                match staged.and_then(|staged| fs::rename(staged, &to)) {
                    Ok(()) => {
                        let held = Held {
                            file: to,
                            text: typed,
                        };
                        this.kept.drafts.held.insert(path, held);
                    }
                    Err(error) => {
                        let file = this.files.iter_mut().find(|file| file.path == path);
                        if let Some(file) = file {
                            file.said = Some(trf("Not saved: {}", &[&error.to_string()]).into());
                            cx.notify();
                        }
                    }
                }
            });
        })
    }

    /// Put what was typed and not saved back in tabs, unsaved as it was.
    pub(in crate::workbench) fn recover_drafts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.kept.drafts.directory.clone() else {
            return;
        };
        for (file, draft) in read(&directory) {
            if self.kept.drafts.held.contains_key(&draft.path) {
                continue;
            }
            let open = self.files.iter().find(|open| open.path == draft.path);
            let id = open.map(|open| open.id);
            let id = id.unwrap_or_else(|| {
                let at = self.workspace_of(draft.workspace.clone());
                self.reopen_file(at, &draft.path, false, window, cx)
            });
            self.put_back(id, &draft, window, cx);
            let editor = self.files.iter().find(|open| open.id == id);
            let text = editor.and_then(|open| match &open.content {
                Content::Text { editor, .. } => Some(editor.read(cx).text().clone()),
                _ => None,
            });
            let held = Held {
                file,
                text: text.unwrap_or_default(),
            };
            self.kept.drafts.held.insert(draft.path, held);
            // Written or removed meanwhile: that is said, and what is on disk stays.
            self.follow_file(id, true, window, cx);
        }
    }

    fn put_back(
        &mut self,
        id: crate::layout::Id,
        draft: &Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self.new_file_editor(&draft.path, &draft.text, window, cx);
        let document = self.attend(&draft.path, &editor, window, cx);
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        // What was just read of the file, where that was in the same encoding.
        let form = match &file.content {
            Content::Text { form, disk, .. }
                if **disk == draft.base
                    && form.encoding == Form::new(&draft.encoding, false).encoding =>
            {
                form.clone()
            }
            _ => Form::of_lost(&draft.encoding, draft.bom, draft.crlf),
        };
        // The file may be gone or no text any more: the tab holds the text all the same.
        file.content = Content::Text {
            editor,
            document,
            disk: draft.base.clone().into(),
            form,
        };
        file.preview = false;
        file.look = Look::Source;
        file.reading = (Preview::of(&draft.path) == Some(Preview::Markdown))
            .then(|| Reading::new(draft.text.clone(), cx));
        let Some(at) = self.files.iter().position(|file| file.id == id) else {
            return;
        };
        let mut file = self.files.remove(at);
        self.make_table(&mut file, window, cx);
        self.files.insert(at, file);
    }
}
