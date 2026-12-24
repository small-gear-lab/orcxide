//! The diffs in the middle of the window: of one file or of all, in one column or side by side.

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{
    Diff, DiffFile, DiffLinePosition, DiffMode, DiffParseOptions, DiffSide, DiffState,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, DiffLine, LineKind, Scope, file_patches, patch_lines};

use super::{Note, Writing};
use crate::i18n::{tr, trf};
use crate::workbench::{Overlay, Workbench};

/// The diff of one file, as it is shown.
pub(in crate::workbench) struct Shown {
    pub(in crate::workbench) path: String,
    patch: String,
    pub(in crate::workbench) lines: Vec<DiffLine>,
}

/// What was read for the view.
pub(super) struct Read {
    shown: Vec<Shown>,
    files: Vec<DiffFile>,
    left_out: usize,
}

/// Read the diffs of `wanted`; this takes a while.
pub(super) fn read(
    directory: &Path,
    scope: Scope,
    wanted: &[ChangedFile],
) -> Result<Read, orcxide_core::Error> {
    let patches = file_patches(directory, scope, wanted)?;
    let left_out = wanted.len() - patches.len();
    // A long patch is cut where it is, inside a part.
    let options = DiffParseOptions::new().truncated_hunks(true);
    let mut files = Vec::new();
    let mut shown = Vec::new();
    for (file, patch) in wanted.iter().zip(patches) {
        match DiffFile::parse_with(&patch, options) {
            Ok(parsed) => files.extend(parsed),
            Err(error) => {
                return Err(orcxide_core::Error::Invalid(format!(
                    "{}: {}",
                    file.path,
                    error.message()
                )));
            }
        }
        shown.push(Shown {
            path: file.path.clone(),
            lines: patch_lines(&patch),
            patch,
        });
    }
    Ok(Read {
        shown,
        files,
        left_out,
    })
}

pub(in crate::workbench) const fn mode(side_by_side: bool) -> DiffMode {
    if side_by_side {
        DiffMode::Split
    } else {
        DiffMode::Unified
    }
}

impl Workbench {
    pub(super) fn show_diffs(&mut self, read: Read, cx: &mut Context<Self>) {
        let same = self.diff.view.is_some()
            && self.diff.shown.len() == read.shown.len()
            && (self.diff.shown.iter().zip(&read.shown))
                .all(|(old, new)| old.path == new.path && old.patch == new.patch);
        self.diff.left_out = read.left_out;
        // What did not change keeps its place and what is selected in it.
        if same {
            return;
        }
        let side_by_side = self.side_by_side;
        let view = self.diff.view.get_or_insert_with(|| {
            cx.new(|cx| DiffState::new([], cx).with_mode(mode(side_by_side)))
        });
        view.update(cx, |view, cx| view.set_files(read.files, cx));
        self.diff.shown = read.shown;
    }

    /// Show the diffs of all changed files, one after the other.
    pub(in crate::workbench) fn show_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff.all = true;
        self.read_changes(window, cx);
        self.overlay = Some(Overlay::Diff);
        self.focus_active(window, cx);
        cx.notify();
    }

    pub fn set_side_by_side(&mut self, side_by_side: bool, cx: &mut Context<Self>) {
        self.side_by_side = side_by_side;
        if let Some(view) = &self.diff.view {
            view.update(cx, |view, cx| view.set_mode(mode(side_by_side), cx));
        }
    }

    /// Start a note on a line of the diffs that are shown.
    pub(in crate::workbench) fn write_note(
        &mut self,
        position: &DiffLinePosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = position.path().to_string();
        let number = u32::try_from(position.line()).ok();
        let line = self
            .diff
            .shown
            .iter()
            .find(|s| s.path == path)
            .and_then(|s| {
                s.lines.iter().find(|line| match position.side() {
                    DiffSide::Original => line.old == number,
                    DiffSide::Modified => line.new == number,
                })
            });
        let Some(line) = line else {
            return;
        };
        let Some(number) = line.new.or(line.old) else {
            return;
        };
        let note = Note {
            path,
            number,
            removed: line.kind == LineKind::Removed,
            code: line.text.clone(),
            text: String::new(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Note on this line")));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.keep_note(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.diff.writing = Some(Writing {
            note,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn keep_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Writing {
            mut note, input, ..
        }) = self.diff.writing.take()
        else {
            return;
        };
        input.read(cx).value().trim().clone_into(&mut note.text);
        if !note.text.is_empty() {
            self.notes
                .entry(self.diff.directory.clone())
                .or_default()
                .push(note);
        }
        self.focus_active(window, cx);
    }

    fn mode_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let side_by_side = self.side_by_side;
        div()
            .id("side-by-side")
            .flex_none()
            .px_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .cursor_pointer()
            .child(if side_by_side {
                tr("Inline")
            } else {
                tr("Side by side")
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_side_by_side(!side_by_side, cx);
                // The next window shows them so too.
                this.put_setting(
                    "side_by_side_diff",
                    Some((!side_by_side).into()),
                    window,
                    cx,
                );
                cx.notify();
            }))
    }

    /// The diffs that are wanted, with the notes on them.
    pub(in crate::workbench) fn diff_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let font = self.font.family.clone();
        let diff = self.diff.view.as_ref().map(|view| {
            Diff::new(view)
                .size_full()
                .when_some(font, |diff, font| {
                    diff.font_family(SharedString::from(font))
                })
                .on_line_click(move |position, _, window, cx| {
                    let _ = this.update(cx, |this, cx| this.write_note(position, window, cx));
                })
        });
        let title = if self.diff.all {
            Some(tr("All changes").to_owned())
        } else {
            self.diff.chosen.clone()
        };
        let left_out = (self.diff.left_out > 0).then(|| {
            trf(
                "{} more files are too long to be shown here",
                &[&self.diff.left_out.to_string()],
            )
        });
        div()
            .id("diff")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .children(title),
                    )
                    .child(self.mode_button(cx)),
            )
            .children(left_out)
            .child(div().flex_1().min_h_0().children(diff))
            .children(self.note_rows(cx))
            .children(self.diff.writing.as_ref().map(|w| Input::new(&w.input)))
    }
}
