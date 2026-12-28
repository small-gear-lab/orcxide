// What a tab does when its file changes on disk, and the bar with its choices, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/editor/external-changes/ExternalFileChangeBanner.tsx
//   src/renderer/src/components/editor/external-changes/ExternalFileChangeCompareDialog.tsx
//   src/renderer/src/components/editor/external-changes/editor-clean-tab-disk-baseline.ts
//   src/renderer/src/components/editor/external-changes/editor-deleted-file-reload.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Following the files of the tabs on disk. What was typed and not saved is never replaced without being asked for.

use crate::look::code_colored;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{Diff, DiffFile, DiffParseOptions, DiffState};
use gpui_kit::*;
use orcxide_core::compare_with;

use super::{Content, FileView, Look, blame, encoding, kind, read_text};
use crate::i18n::tr;
use crate::layout::Id;
use crate::pages::What;
use crate::workbench::Workbench;
use orcxide_core::text_encoding::Form;

/// What tells that a file was written again: which one it is, how long, and when it was changed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    file: u64,
    length: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

pub(super) fn stamp(path: &Path) -> Option<Stamp> {
    let found = fs::metadata(path).ok()?;
    Some(Stamp {
        file: found.ino(),
        length: found.len(),
        changed: (found.ctime(), found.ctime_nsec()),
        modified: (found.mtime(), found.mtime_nsec()),
    })
}

/// What happened to the file of a tab that the tab has not taken over.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(in crate::workbench) enum Outside {
    #[default]
    Same,
    /// It was written while the tab holds changes that are not saved.
    Changed,
    /// It is gone; the tab keeps its text.
    Deleted,
}

impl Workbench {
    /// The text of the shown file, what happened to it on disk, and whether the two are compared.
    #[cfg(test)]
    pub(in crate::workbench) fn shown_text(&self, cx: &App) -> (String, Outside, bool) {
        let file = self.file().expect("a file");
        let Content::Text { editor, .. } = &file.content else {
            panic!("not a text");
        };
        let text = editor.read(cx).value().to_string();
        (text, file.outside, file.compare.is_some())
    }

    /// Called every second: take over what was written to the files of the tabs.
    pub(in crate::workbench) fn follow_disk(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<Id> = self.files.iter().map(|file| file.id).collect();
        for id in ids {
            self.follow_file(id, false, window, cx);
        }
    }

    /// Look at the file of one tab; with `again` also when it does not seem to have been written.
    pub(in crate::workbench) fn follow_file(
        &mut self,
        id: Id,
        again: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let now = stamp(&file.path);
        let written = now != file.stamp;
        if !written && !again {
            return;
        }
        file.stamp = now;
        match &file.content {
            Content::Text { .. } => self.follow_text(id, window, cx),
            // Why it could not be shown may no longer hold.
            Content::Other(_) if What::of(&kind(&file.path)).is_none() => {
                self.reread_file(id, window, cx);
            }
            // What was filled into a form is not thrown away for what was written meanwhile.
            _ if written && file.unsaved(cx) => {
                if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
                    file.outside = Outside::Changed;
                    cx.notify();
                }
            }
            _ if written && now.is_some() => self.reread_file(id, window, cx),
            _ => {}
        }
    }

    fn follow_text(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(how) = self.how_to_read_tab(id) else {
            return;
        };
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let unsaved = file.unsaved(cx);
        let Content::Text {
            editor, disk, form, ..
        } = &mut file.content
        else {
            return;
        };
        let before = file.outside;
        let mut take = None;
        if file.stamp.is_none() {
            file.outside = Outside::Deleted;
        } else {
            match read_text(&file.path, how) {
                // Written with another encoding, the tab does not take that over beside what was typed.
                Ok((now, read))
                    if now == **disk && (!unsaved || read.encoding == form.encoding) =>
                {
                    *form = read;
                    file.outside = Outside::Same;
                }
                Ok((now, read)) if *editor.read(cx).text() == now.as_str() => {
                    (*disk, *form) = (now.into(), read);
                    file.outside = Outside::Same;
                }
                Ok(_) | Err(_) if unsaved => file.outside = Outside::Changed,
                Ok((now, read)) => take = Some((now, read)),
                // It is no longer a text that is edited here: that is said instead of it.
                Err(_) => return self.reread_file(id, window, cx),
            }
        }
        let changed = file.outside;
        if let Some((text, read)) = take {
            self.take_in(id, text, read, window, cx);
        } else if changed == Outside::Changed {
            self.compare_again(id, cx);
        }
        if before != changed {
            cx.notify();
        }
    }

    /// Put what is on disk in the editor of a tab, where the cursor and the view stay. It can be undone.
    fn take_in(
        &mut self,
        id: Id,
        text: String,
        read: Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        file.outside = Outside::Same;
        file.compare = None;
        let Content::Text {
            editor, disk, form, ..
        } = &mut file.content
        else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let (at, scrolled) = (editor.cursor(), editor.scroll_offset());
            editor.replace_all(text.clone(), window, cx);
            let at = (0..=at.min(text.len()))
                .rev()
                .find(|&at| text.is_char_boundary(at))
                .unwrap_or_default();
            editor.set_selected_range(at..at, cx);
            editor.set_scroll_offset(scrolled, cx);
        });
        (*disk, *form) = (text.into(), read);
        if file.look == Look::Blame {
            file.blame = blame(&file.path, file.encoding()).into();
        }
        if file.diagram.is_some() {
            Self::render_pages(What::Diagram, file.path.clone(), window, cx);
        }
        self.check_file(cx);
        self.sync_notebook(id, window, cx);
        cx.notify();
    }

    /// Read the file again, as the user asked for; what was typed is given up, and Undo brings it back.
    pub(in crate::workbench) fn reload_from_disk(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(how) = self.how_to_read_tab(id) else {
            return;
        };
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        file.stamp = stamp(&file.path);
        if let Some(reading) = &file.reading {
            reading.diagrams.forget_failed();
        }
        match (&file.content, read_text(&file.path, how)) {
            (Content::Text { .. }, Ok((now, read))) => {
                self.take_in(id, now, read, window, cx);
            }
            _ => self.reload_file(id, window, cx),
        }
    }

    /// Go on with what was typed: the next save replaces what is on disk now.
    pub(in crate::workbench) fn keep_edits(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        if let Content::Text { disk, form, .. } = &mut file.content {
            // A file that cannot be read stays as it is: the bar stays too.
            let Some((now, read)) = encoding::read_keeping(&file.path, form) else {
                return;
            };
            (*disk, *form) = (now.into(), read);
            file.outside = Outside::Same;
            file.compare = None;
            file.said = None;
            cx.notify();
        }
    }

    /// Save over what was written to disk, which the bar says is lost.
    pub(in crate::workbench) fn overwrite_disk(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_edits(id, cx);
        self.write_file(id, window, cx);
    }

    /// Show what is on disk beside what was typed, or stop showing it.
    pub(in crate::workbench) fn toggle_compare(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        if file.compare.take().is_none() {
            file.compare = comparison(file, cx);
        }
        cx.notify();
    }

    fn compare_again(&mut self, id: Id, cx: &mut Context<Self>) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(file) = file.filter(|file| file.compare.is_some()) {
            file.compare = comparison(file, cx);
            cx.notify();
        }
    }
}

/// The diff from what is on disk to what is in the editor.
fn comparison(file: &FileView, cx: &mut Context<Workbench>) -> Option<Entity<DiffState>> {
    let Content::Text { editor, .. } = &file.content else {
        return None;
    };
    let text = editor.read(cx).value().to_string();
    let name = file.path.file_name()?.to_string_lossy().into_owned();
    let patch = compare_with(&file.path, &name, &text).ok()?;
    let options = DiffParseOptions::new().truncated_hunks(true);
    let files = DiffFile::parse_with(&patch, options).ok()?;
    Some(cx.new(|cx| DiffState::new(files, cx).with_mode(crate::workbench::diff::view_mode(true))))
}

/// The bar over a file that was written while it has changes that are not saved, or that is gone.
pub(in crate::workbench) fn bar(file: &FileView, cx: &Context<Workbench>) -> Option<Div> {
    let id = file.id;
    let said = match file.outside {
        Outside::Same => return None,
        Outside::Deleted => tr("This file was deleted from disk. Saving it makes it again."),
        Outside::Changed => tr(
            "This file changed on disk while you have unsaved edits. Overwrite replaces the newer disk content.",
        ),
    };
    let button =
        |name: &'static str,
         label: &'static str,
         act: fn(&mut Workbench, Id, &mut Window, &mut Context<Workbench>)| {
            div()
                .id((name, id))
                .debug_selector(move || name.to_owned())
                .flex_none()
                .px_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .cursor_pointer()
                .child(tr(label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    act(this, id, window, cx);
                    // The keys stay with the text.
                    this.focus_active(window, cx);
                }))
        };
    let changed = file.outside == Outside::Changed;
    let choices = changed.then(|| {
        [
            button("compare", "Compare", |this, id, _, cx| {
                this.toggle_compare(id, cx);
            }),
            button("reload-disk", "Reload from Disk", |this, id, window, cx| {
                this.reload_from_disk(id, window, cx);
            }),
            button("overwrite", "Overwrite", |this, id, window, cx| {
                this.overwrite_disk(id, window, cx);
            }),
            button("keep-edits", "Keep My Edits", |this, id, _, cx| {
                this.keep_edits(id, cx);
            }),
        ]
    });
    Some(
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_1()
            .border_color(cx.theme().warning)
            .rounded_md()
            .child(div().flex_1().min_w_64().child(said))
            .children(choices.into_iter().flatten()),
    )
}

/// What is shown in place of the editor while the two are compared.
pub(super) fn compared(file: &FileView, cx: &App) -> Option<Div> {
    let view = file.compare.as_ref()?;
    Some(
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex_none().child(tr(
                "Disk version on the left, your unsaved edits on the right.",
            )))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(code_colored(Diff::new(view).size_full(), cx)),
            ),
    )
}

impl FileView {
    /// Whether the text of the tab is that of its file, so that reading it again would change nothing.
    pub(in crate::workbench) fn same_as_disk(&self) -> bool {
        let Content::Text { disk, form, .. } = &self.content else {
            return false;
        };
        encoding::still_holds(&self.path, disk, &mut form.clone())
    }
}
