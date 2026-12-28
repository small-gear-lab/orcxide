//! The diffs in the middle of the window: of one file or of all, in one column or side by side.

use crate::look::code_colored;
use crate::workbench::keybound::{AddReviewNote, ToggleChangesView};
use crate::workbench::{NextChange, PreviousChange};
use std::path::Path;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffParseOptions, DiffState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::text_encoding::Reading;
use orcxide_core::{ChangedFile, DiffLine, Scope, file_patches, patch_lines};

use super::picture::{self, Among, Pictures};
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
    /// The sides of the one file that is shown, when it is a picture.
    pictures: Option<Pictures>,
    /// Those of the files among all.
    among: Among,
    shown: Vec<Shown>,
    files: Vec<DiffFile>,
    left_out: usize,
}

/// Read the diffs of `wanted`; this takes a while.
pub(super) fn read(
    directory: &Path,
    scope: Scope,
    wanted: &[ChangedFile],
    all: bool,
    whitespace: bool,
    reading: Reading,
) -> Result<Read, orcxide_core::Error> {
    let patches = file_patches(directory, scope, wanted, whitespace, reading)?;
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
    let pictures = match wanted {
        [file] if !all && picture::is_picture(file) => {
            Some(picture::read(directory, scope, &file.path)?)
        }
        _ => None,
    };
    let among = if all {
        picture::read_among(directory, scope, &wanted[..shown.len()])?
    } else {
        Among::new()
    };
    Ok(Read {
        pictures,
        among,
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
        // Another file starts fitted to its place.
        let path = |pictures: &Option<Pictures>| pictures.as_ref().map(|p| p.path.clone());
        if path(&self.diff.pictures) != path(&read.pictures) {
            self.diff.zooms = Default::default();
        }
        self.diff.pictures = read.pictures;
        self.diff.among = Rc::new(read.among);
        // What did not change keeps its place and what is selected in it.
        if same {
            let lines = self.diff_context();
            if let Some(view) = &self.diff.view {
                view.update(cx, |view, cx| view.set_context_lines(lines, cx));
            }
            return;
        }
        let side_by_side = self.side_by_side;
        let lines = self.diff_context();
        let view = self.diff.view.get_or_insert_with(|| {
            cx.new(|cx| DiffState::new([], cx).with_mode(mode(side_by_side)))
        });
        view.update(cx, |view, cx| {
            view.set_context_lines(lines, cx);
            view.set_files(read.files, cx);
        });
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

    /// The buttons to the change before and after, as in the header of Orca's diffs.
    fn change_buttons(&self, cx: &Context<Self>) -> Div {
        let changes = self
            .diff
            .shown
            .iter()
            .any(|shown| shown.patch.lines().any(|line| line.starts_with("@@")));
        let button = |id: &'static str, icon| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .ghost()
                .xsmall()
                .icon(icon)
                .disabled(!changes)
        };
        div()
            .flex()
            .flex_none()
            .child(
                button("previous-change", IconName::ArrowUp)
                    .tooltip_with_action(
                        tr("Previous change"),
                        &PreviousChange,
                        Some(super::CONTEXT),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_change(false, cx))),
            )
            .child(
                button("next-change", IconName::ArrowDown)
                    .tooltip_with_action(tr("Next change"), &NextChange, Some(super::CONTEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.step_change(true, cx))),
            )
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
    fn step_change(&self, forward: bool, cx: &mut Context<Self>) {
        if let Some(view) = &self.diff.view {
            view.update(cx, |view, cx| {
                if forward {
                    view.next_change(cx);
                } else {
                    view.previous_change(cx);
                }
            });
        }
    }

    /// What the tab of the diffs is called: the file that is shown, or all of them.
    pub(in crate::workbench) fn diff_title(&self) -> SharedString {
        let chosen = self.diff.chosen.as_ref().filter(|_| !self.diff.all);
        chosen.map_or_else(
            || tr("Changes").into(),
            |path| path.rsplit('/').next().unwrap_or(path).to_owned().into(),
        )
    }

    /// The diffs; their keys work in the focused group.
    pub(in crate::workbench) fn diff_view(
        &self,
        focused: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let diff = self.diff.view.as_ref().map(|view| {
            let (among, workbench) = (self.diff.among.clone(), this.clone());
            let side_by_side = self.side_by_side;
            self.styled_diff(Diff::new(view))
                .notice(move |file, _, cx| {
                    picture::among(&among, file.path(), side_by_side, &workbench, cx)
                })
                .size_full()
                .soft_wrap(self.kept.view.diff_wrap)
                .on_line_click(move |position, click, window, cx| {
                    let extend = click.modifiers().shift;
                    let _ = this.update(cx, |this, cx| {
                        this.write_note(position, extend, window, cx);
                    });
                })
        });
        let title = if self.diff.all {
            Some(tr("All changes").to_owned())
        } else {
            self.diff.chosen.clone()
        };
        let pictures = self
            .diff
            .pictures
            .as_ref()
            .map(|pictures| self.picture_diff(pictures, cx));
        let edited = self.diff_editors(cx);
        let diff = diff.filter(|_| pictures.is_none() && edited.is_none());
        let left_out = (self.diff.left_out > 0).then(|| {
            trf(
                "{} more files are too long to be shown here",
                &[&self.diff.left_out.to_string()],
            )
        });
        div()
            .id("diff")
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.step_change(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.step_change(false, cx)))
            .on_action(cx.listener(Self::toggle_word_wrap))
            .on_action(cx.listener(|this, _: &ToggleChangesView, window, cx| {
                this.toggle_changes_view(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddReviewNote, window, cx| {
                this.note_on_selection(window, cx);
            }))
            .when(focused, |view| {
                view.key_context(super::CONTEXT)
                    .track_focus(&self.overlay_focus)
            })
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
                    .children(self.edit_button(cx))
                    .children(edited.is_none().then(|| self.mode_button(cx)))
                    .children(
                        (edited.is_none() && pictures.is_none()).then(|| self.change_buttons(cx)),
                    ),
            )
            .children(left_out)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .children(
                        self.diff
                            .view
                            .as_ref()
                            .and_then(|view| self.diff_tree(view, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .children(diff.map(|diff| code_colored(diff, cx)))
                            .children(pictures)
                            .children(edited),
                    ),
            )
            .children(self.note_rows(cx))
            .children(self.note_field(cx))
    }
}
