//! Editing the new side of the diff of the working tree: the old side on the left, and on the right the editor of
//! the file itself, so that saving, autosave and what is written by others work as in its tab.

use crate::look::code_colored;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    Editor, EditorState, LineDecoration, LineDecorationCollection, LineDecorationProvider, Spacer,
    SpacerProvider,
};
use gpui_kit::*;
use orcxide_core::side_by_side::{Gap, side_by_side};
use orcxide_core::{Scope, old_text};

use crate::i18n::tr;
use crate::layout::Id;
use crate::workbench::dialog::button;
use crate::workbench::file_view::{CONTEXT, Save, external};
use crate::workbench::{Overlay, Workbench};

/// The rows of one side that differ from the other.
struct Changed {
    rows: Vec<Range<usize>>,
    old: bool,
}

impl LineDecorationProvider for Changed {
    fn line_decorations(&self, shown: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let theme = cx.theme();
        let color = if self.old {
            theme.danger
        } else {
            theme.success
        }
        .opacity(0.16);
        let rows = self
            .rows
            .iter()
            .flat_map(|changed| changed.start.max(shown.start)..changed.end.min(shown.end));
        rows.map(|row| LineDecoration::new(row).with_background(color))
            .collect()
    }
}

struct Gaps(Vec<Gap>);

impl SpacerProvider for Gaps {
    fn spacers(&self, lines: Range<usize>, _: &App) -> Vec<Spacer> {
        let spacer = |gap: &Gap| {
            if gap.line < lines.end {
                Spacer::above(gap.line, gap.rows)
            } else {
                Spacer::below(lines.end.saturating_sub(1), gap.rows)
            }
        };
        self.0.iter().map(spacer).collect()
    }
}

/// The file whose diff is being edited.
pub(in crate::workbench) struct Editing {
    path: PathBuf,
    /// The tab of the file, whose editor is the right side.
    file: Id,
    old: Entity<EditorState>,
    new: Entity<EditorState>,
    marks: [LineDecorationCollection; 2],
    /// The text the sides were last lined up for.
    seen: SharedString,
    /// Where the two were scrolled to last.
    at: Pixels,
    _follow: [Subscription; 2],
}

impl Editing {
    /// Colour what differs, and start the lines that are equal level.
    fn line_up(&mut self, cx: &mut App) {
        let old = self.old.read(cx).value();
        self.seen = self.new.read(cx).value();
        let (left, right) = side_by_side(&old, &self.seen);
        let sides = [(&self.old, left, true), (&self.new, right, false)];
        for ((editor, side, old), marks) in sides.into_iter().zip(&self.marks) {
            let rows = side.changed;
            marks.set_provider(Rc::new(Changed { rows, old }), cx);
            editor.update(cx, |editor, cx| {
                editor.set_spacer_provider(Some(Rc::new(Gaps(side.gaps))), cx);
            });
        }
    }
}

impl Workbench {
    /// The file the diff shows, when its new side can be edited: that of one file of the working tree.
    fn editable_diff(&self) -> Option<PathBuf> {
        let review = &self.diff;
        let working = !matches!(
            review.chosen_scope(),
            Scope::Commit(_) | Scope::Inside { staged: true }
        );
        let chosen = review.chosen.as_ref()?;
        let path = review.top.join(chosen);
        (working && !review.all && review.pictures.is_none() && path.is_file()).then_some(path)
    }

    /// The edited side, while it is the one the diff is of.
    fn edited_diff(&self) -> Option<&Editing> {
        let path = self.editable_diff()?;
        let editing = self.diff.editing.as_ref()?;
        let open = self.files.iter().any(|file| file.id == editing.file);
        (editing.path == path && open).then_some(editing)
    }

    fn edit_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_diff_edit(window, cx);
        let (Some(path), Some(chosen)) = (self.editable_diff(), self.diff.chosen.clone()) else {
            return;
        };
        let reading = self.editing.config.reading();
        let text = match old_text(
            &self.diff.directory,
            self.diff.chosen_scope(),
            &chosen,
            reading,
        ) {
            Ok(text) => text,
            Err(error) => {
                self.diff.problem = Some(error.to_string().into());
                return;
            }
        };
        let Some((file, new)) = self.open_behind(&path, window, cx) else {
            self.diff.problem = Some(tr("Failed to load file preview").into());
            return;
        };
        // Lines that wrap would not stand level.
        new.update(cx, |new, cx| {
            new.set_soft_wrap(false, window, cx);
            // A diff has no bar of its own: its editors keep theirs.
            new.set_searchable(true, cx);
        });
        let language = Self::language_of(&path, &text);
        let old = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .searchable(true)
                .soft_wrap(false)
                .default_value(text)
        });
        let marks = [&old, &new].map(|editor| {
            editor.update(cx, |editor, cx| {
                let none = Changed {
                    rows: Vec::new(),
                    old: false,
                };
                editor.create_line_decorations_collection(Rc::new(none), cx)
            })
        });
        let follow = [
            cx.observe(&old, |this, _, cx| this.follow_diff_edit(true, cx)),
            cx.observe(&new, |this, _, cx| this.follow_diff_edit(false, cx)),
        ];
        let mut editing = Editing {
            path,
            file,
            old,
            new: new.clone(),
            marks,
            seen: SharedString::default(),
            at: px(0.),
            _follow: follow,
        };
        editing.line_up(cx);
        self.diff.editing = Some(editing);
        new.update(cx, |new, cx| new.focus(window, cx));
        cx.notify();
    }

    /// Line the sides up again after typing, and scroll the other one along.
    fn follow_diff_edit(&mut self, from_old: bool, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.diff.editing else {
            return;
        };
        if editing.new.read(cx).value() != editing.seen {
            editing.line_up(cx);
            cx.notify();
        }
        let (from, to) = if from_old {
            (&editing.old, &editing.new)
        } else {
            (&editing.new, &editing.old)
        };
        let y = from.read(cx).scroll_offset().y;
        if y != editing.at {
            editing.at = y;
            let x = to.read(cx).scroll_offset().x;
            to.update(cx, |to, cx| to.set_scroll_offset(point(x, y), cx));
        }
    }

    /// Give the editor of the file back as it was.
    pub(in crate::workbench) fn stop_diff_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editing) = self.diff.editing.take() else {
            return;
        };
        let wrap = !self.kept.view.no_wrap;
        let [_, marks] = &editing.marks;
        marks.dispose(cx);
        editing.new.update(cx, |new, cx| {
            new.set_spacer_provider(None, cx);
            new.close_search(cx);
            new.set_searchable(false, cx);
            new.set_soft_wrap(wrap, window, cx);
        });
        cx.notify();
    }

    /// Stop when the tab of the edited file came to the front, or went.
    pub(in crate::workbench) fn follow_diff_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editing) = &self.diff.editing else {
            return;
        };
        let front = self.overlay == Some(Overlay::File) && self.shown_file == Some(editing.file);
        if front || !self.files.iter().any(|file| file.id == editing.file) {
            self.stop_diff_edit(window, cx);
        }
    }

    /// The button that starts and ends editing, where the new side can be edited.
    pub(super) fn edit_button(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        self.editable_diff()?;
        let editing = self.edited_diff().is_some();
        let label = if editing { "Stop editing" } else { "Edit" };
        let button = button("edit-diff", tr(label), false, cx)
            .debug_selector(|| "edit-diff".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                if editing {
                    this.stop_diff_edit(window, cx);
                    this.focus_active(window, cx);
                } else {
                    this.edit_diff(window, cx);
                }
            }));
        Some(button)
    }

    /// The two editors, in place of the diff.
    pub(super) fn diff_editors(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let editing = self.edited_diff()?;
        let id = editing.file;
        let file = self.files.iter().find(|file| file.id == id)?;
        let unsaved = file.unsaved(cx).then_some("•");
        let status = div()
            .flex()
            .gap_2()
            .children(unsaved)
            .children(file.said.clone());
        let side = |editor: Editor, cx: &App| {
            let shown = code_colored(editor, cx);
            div().flex_1().min_w_0().h_full().child(shown)
        };
        let old = Editor::new(&editing.old).readonly(true).h(relative(1.0));
        let new = Editor::new(&editing.new).h(relative(1.0));
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap_1()
                // The keys of a file work here, as saving does.
                .key_context(CONTEXT)
                .on_action(cx.listener(move |this, _: &Save, window, cx| {
                    this.write_file(id, window, cx);
                    cx.notify();
                }))
                .child(status)
                .children(external::bar(file, cx))
                .children(Self::conflict_bar(&editing.new, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap_1()
                        .child(side(old, cx))
                        .child(side(new, cx)),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
