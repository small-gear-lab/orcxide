// How the notes on a diff are written, changed, deleted and sent follows Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/diff-comments/DiffCommentDraftCard.tsx
//   src/renderer/src/components/diff-comments/DiffCommentCard.tsx
//   src/renderer/src/components/editor/diff/review/DiffNotesSendMenu.tsx
//   src/renderer/src/components/editor/review-note-delivery/notes-copy-clear.tsx
//   src/renderer/src/store/slices/diff-comments/diff-comment-delivery-cleanup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The notes on the changes: several lines of text on one or more lines of a file, kept until they are sent to the
//! agent, deleted, or their worktree is removed.

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::*;
use orcxide_core::{
    DiffLine, LineKind, NotesByWorkspace, ReviewNote, ReviewNotes, format_review_notes,
};

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line};
use crate::i18n::{tr, trf};
use crate::status::Status;

/// The note that is being written or changed.
pub(in crate::workbench) struct Writing {
    pub(in crate::workbench) note: ReviewNote,
    input: Entity<TextareaState>,
    _events: Subscription,
}

/// The notes of all workspaces.
#[derive(Default)]
pub(in crate::workbench) struct Notes {
    pub(in crate::workbench) by: NotesByWorkspace,
    /// The file they are kept in.
    store: Option<ReviewNotes>,
}

impl Notes {
    #[cfg(test)]
    pub(in crate::workbench) fn is_empty(&self) -> bool {
        self.by.is_empty()
    }
}

/// The number that a note gives the line `at` of one side, and the line.
fn numbered(lines: &[DiffLine], side: DiffSide, at: usize) -> Option<(u32, &DiffLine)> {
    let at = u32::try_from(at).ok();
    let line = lines.iter().find(|line| match side {
        DiffSide::Original => line.old == at,
        DiffSide::Modified => line.new == at,
    })?;
    Some((line.new.or(line.old)?, line))
}

impl Workbench {
    /// Keep the notes in a file, and take those that are in it.
    pub fn set_review_notes(&mut self, store: Option<ReviewNotes>, cx: &mut Context<Self>) {
        self.notes.store = store;
        self.read_notes(cx);
    }

    /// Read the notes again: a worktree may have been removed, here or by a command.
    pub(in crate::workbench) fn read_notes(&mut self, cx: &mut Context<Self>) {
        match self.notes.store.as_ref().map(ReviewNotes::read) {
            Some(Ok(notes)) => self.notes.by = notes,
            Some(Err(error)) => self.diff.problem = Some(error.to_string().into()),
            None => {}
        }
        cx.notify();
    }

    /// Drop from the window the notes of a workspace that is gone. The file has lost those of a removed worktree.
    pub(in crate::workbench) fn forget_notes(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.notes.store.is_none() {
            self.notes
                .by
                .retain(|directory, _| !directory.starts_with(path));
        }
        self.read_notes(cx);
    }

    /// Change the notes, here and in their file. What cannot be written stays in the window, and that is said.
    fn change_notes(&mut self, change: impl Fn(&mut NotesByWorkspace), cx: &mut Context<Self>) {
        match self.notes.store.as_ref().map(|store| store.change(&change)) {
            Some(Ok(notes)) => self.notes.by = notes,
            failed => {
                if let Some(Err(error)) = failed {
                    let error = error.to_string();
                    self.diff.problem = Some(trf("Not saved: {}", &[&error]).into());
                }
                change(&mut self.notes.by);
                self.notes.by.retain(|_, notes| !notes.is_empty());
            }
        }
        cx.notify();
    }

    /// The notes on the workspace whose changes are shown.
    pub(in crate::workbench) fn shown_notes(&self) -> &[ReviewNote] {
        self.notes
            .by
            .get(&self.diff.directory)
            .map_or(&[], Vec::as_slice)
    }

    /// The notes on `path` and on the directories in it.
    pub(in crate::workbench) fn notes_under(&self, path: &Path) -> usize {
        self.notes
            .by
            .iter()
            .filter(|(directory, _)| directory.starts_with(path))
            .map(|(_, notes)| notes.len())
            .sum()
    }

    /// Start a note on a line of the diffs that are shown, on the lines that are selected around it, or make the
    /// note that is being written reach to it.
    pub(in crate::workbench) fn write_note(
        &mut self,
        position: &DiffLinePosition,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = position.path().to_string();
        let selected = self
            .diff
            .view
            .as_ref()
            .and_then(|view| view.read(cx).selected_lines())
            .filter(|range| {
                range.path() == position.path()
                    && [range.side(), range.end_side()] == [position.side(); 2]
                    && (range.start()..=range.end()).contains(&position.line())
            });
        let Some(shown) = self.diff.shown.iter().find(|shown| shown.path == path) else {
            return;
        };
        let at = |line| numbered(&shown.lines, position.side(), line);
        let Some((number, line)) = at(position.line()) else {
            return;
        };
        let removed = line.kind == LineKind::Removed;
        let (mut start, mut end) = selected
            .and_then(|range| Some((at(range.start())?.0, at(range.end())?.0)))
            .unwrap_or((number, number));
        if extend
            && let Some(writing) = &mut self.diff.writing
            && writing.note.path == path
        {
            start = start.min(writing.note.start_line.unwrap_or(writing.note.line));
            end = end.max(writing.note.line);
            writing.note.start_line = (start != end).then_some(start);
            writing.note.line = end;
            writing
                .input
                .update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        let note = ReviewNote {
            id: 0,
            path,
            start_line: (start != end).then_some(start),
            line: end,
            removed,
            body: String::new(),
        };
        // What was typed into a new note goes to the line that was chosen instead.
        let typed = self
            .diff
            .writing
            .as_ref()
            .filter(|writing| writing.note.id == 0)
            .map(|writing| writing.input.read(cx).value().to_string());
        self.open_note(note, typed.unwrap_or_default(), window, cx);
    }

    /// Start a note on the selected lines; without a selection the key goes on to what else has it.
    pub(in crate::workbench) fn note_on_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.diff.view.as_ref();
        let Some(range) = view.and_then(|view| view.read(cx).selected_lines()) else {
            return cx.propagate();
        };
        let end = DiffLinePosition::new(range.path().clone(), range.end_side(), range.end());
        self.write_note(&end, false, window, cx);
    }

    /// Change a note that was kept.
    pub(in crate::workbench) fn edit_note(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(note) = self.shown_notes().iter().find(|note| note.id == id) {
            let note = note.clone();
            self.open_note(note.clone(), note.body, window, cx);
        }
    }

    fn open_note(
        &mut self,
        note: ReviewNote,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr("Add note for the AI"))
                .auto_grow(2, 10)
                .submit_on_enter(true)
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.keep_note(window, cx);
            }
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            // Typed in, so that the cursor is at its end.
            if !body.is_empty() {
                input.replace(body, window, cx);
            }
        });
        self.diff.writing = Some(Writing {
            note,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn keep_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = &self.diff.writing else {
            return;
        };
        let body = writing.input.read(cx).value().trim().to_owned();
        // An empty note is not kept, and does not take the place of one.
        if body.is_empty() {
            return;
        }
        let note = ReviewNote {
            body,
            ..writing.note.clone()
        };
        let directory = self.diff.directory.clone();
        self.diff.writing = None;
        self.change_notes(
            move |notes| {
                let next = notes.values().flatten().map(|n| n.id).max().unwrap_or(0) + 1;
                let notes = notes.entry(directory.clone()).or_default();
                match notes.iter_mut().find(|kept| kept.id == note.id) {
                    Some(kept) => kept.clone_from(&note),
                    None => notes.push(ReviewNote {
                        id: next,
                        ..note.clone()
                    }),
                }
            },
            cx,
        );
        self.focus_active(window, cx);
    }

    fn cancel_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff.writing = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn delete_notes(&mut self, directory: &Path, ids: &[u64], cx: &mut Context<Self>) {
        self.change_notes(
            |notes| {
                if let Some(notes) = notes.get_mut(directory) {
                    notes.retain(|note| !ids.contains(&note.id));
                }
            },
            cx,
        );
    }

    /// Ask before all notes on the workspace are deleted. Those written while the question is open stay.
    pub(in crate::workbench) fn ask_clear_notes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<u64> = self.shown_notes().iter().map(|note| note.id).collect();
        if ids.is_empty() {
            return;
        }
        let said = trf(
            "Clear {} notes from this workspace?",
            &[&ids.len().to_string()],
        );
        let directory = self.diff.directory.clone();
        let clear = Choice::new("clear-notes", "Clear Notes", true, move |this, _, cx| {
            this.delete_notes(&directory, &ids, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(
            tr("Clear Notes").to_owned(),
            vec![Line::Text(said)],
            vec![clear],
            ticket,
            cx,
        );
        self.ask_confirmation(confirmation, window, cx);
    }

    fn copy_notes(&self, cx: &Context<Self>) {
        let text = format_review_notes(self.shown_notes());
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Hand all notes on this workspace to its agent: that of the current tab, or else the first one. What was
    /// sent is not kept.
    pub(in crate::workbench) fn send_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace();
        let agent = std::iter::once(workspace.current)
            .chain(0..workspace.tabs.len())
            .find(|&at| workspace.tabs.get(at).is_some_and(|t| t.agent.is_some()));
        let found = agent.and_then(|at| {
            let pane = self.panes.get(&workspace.tabs[at].active)?;
            let asks = pane.status == Some(Status::Waiting)
                || pane.status_file.as_deref().and_then(Status::read) == Some(Status::Waiting);
            Some((at, pane.view.clone(), asks))
        });
        let Some((at, view, asks)) = found else {
            self.diff.problem = Some(tr("Start an agent in this workspace first").into());
            cx.notify();
            return;
        };
        let notes = self.shown_notes();
        if notes.is_empty() {
            return;
        }
        // The notes go only where it is known that they arrive, as in Orca: not to the shell that is left when the
        // agent ended, and not to a question of the agent, which Enter would answer.
        let ids: Vec<u64> = notes.iter().map(|note| note.id).collect();
        let refused = if asks {
            Some(tr("The agent asks something: the notes are kept"))
        } else if view
            .read(cx)
            .say(&self.reader(None), &format_review_notes(notes))
        {
            None
        } else {
            Some(tr("The agent takes no input now: the notes are kept"))
        };
        if let Some(why) = refused {
            self.diff.problem = Some(why.into());
            cx.notify();
            return;
        }
        self.diff.problem = None;
        self.delete_notes(&self.diff.directory.clone(), &ids, cx);
        self.show_tab(at, window, cx);
    }

    /// The notes under the diffs, with what is done with them.
    pub(in crate::workbench) fn note_rows(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let notes = self.shown_notes();
        if notes.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let button = |id: ElementId, name: &'static str, label: String| {
            div()
                .id(id)
                .debug_selector(move || name.to_owned())
                .flex_none()
                .px_1()
                .cursor_pointer()
                .child(label)
        };
        let rows = notes.iter().map(|note| {
            let id = note.id;
            let removed = if note.removed {
                tr(" (removed)").to_owned()
            } else {
                String::new()
            };
            div()
                .flex()
                .gap_2()
                .child(div().flex_none().text_color(muted).child(format!(
                    "{}:{}{removed}",
                    note.path,
                    note.lines()
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .children(note.body.lines().map(|line| div().child(line.to_owned()))),
                )
                .child(
                    button(("edit-note", id).into(), "edit-note", "✎".to_owned()).on_click(
                        cx.listener(move |this, _, window, cx| this.edit_note(id, window, cx)),
                    ),
                )
                .child(
                    button(("delete-note", id).into(), "delete-note", "✕".to_owned()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.delete_notes(&this.diff.directory.clone(), &[id], cx);
                        }),
                    ),
                )
        });
        let send = trf("Send {} to the agent", &[&notes.len().to_string()]);
        let actions = div()
            .flex()
            .gap_3()
            .child(
                button("send-notes".into(), "send-notes", send)
                    .font_weight(FontWeight::BOLD)
                    .on_click(cx.listener(|this, _, window, cx| this.send_notes(window, cx))),
            )
            .child(
                button(
                    "copy-notes".into(),
                    "copy-notes",
                    tr("Copy notes").to_owned(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.copy_notes(cx))),
            )
            .child(
                button(
                    "clear-notes".into(),
                    "clear-notes",
                    tr("Clear notes…").to_owned(),
                )
                .on_click(cx.listener(|this, _, window, cx| this.ask_clear_notes(window, cx))),
            );
        Some(
            div()
                .id("notes")
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .max_h(px(240.))
                .overflow_y_scroll()
                .children(rows)
                .child(actions),
        )
    }

    /// The field of the note that is being written.
    pub(in crate::workbench) fn note_field(&self, cx: &Context<Self>) -> Option<Div> {
        let writing = self.diff.writing.as_ref()?;
        let note = &writing.note;
        let label = if note.start_line.is_some() {
            trf("Lines {}", &[&note.lines()])
        } else {
            trf("Line {}", &[&note.lines()])
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                // Before the field takes the key for itself.
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.cancel_note(window, cx);
                    }
                }))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}: {label}", note.path)),
                )
                .child(Textarea::new(&writing.input)),
        )
    }
}
