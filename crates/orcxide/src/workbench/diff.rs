//! The changes of a workspace: its files on the left, the diff of the chosen one on the right.

use std::fmt::Write as _;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::{ChangedFile, DiffLine, LineKind, Scope, changed_files, file_diff};

use super::{Overlay, Workbench};

/// What is shown of the changes.
#[derive(Default)]
pub(super) struct Review {
    pub(super) directory: PathBuf,
    pub(super) scope: Scope,
    pub(super) files: Vec<ChangedFile>,
    /// The path of the file whose diff is shown.
    pub(super) chosen: Option<String>,
    pub(super) lines: Vec<DiffLine>,
    pub(super) problem: Option<SharedString>,
    /// The note that is being written.
    pub(super) writing: Option<Writing>,
}

/// Something to say about a line of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Note {
    path: String,
    /// The number of the line, in the new file unless it was removed.
    number: u32,
    removed: bool,
    code: String,
    text: String,
}

pub(super) struct Writing {
    note: Note,
    input: Entity<InputState>,
    _events: Subscription,
}

/// The notes as one message to an agent.
fn message(notes: &[Note]) -> String {
    let mut message = "Please address these notes on the changes:\n".to_owned();
    for (number, note) in (1..).zip(notes) {
        let removed = if note.removed { " (removed line)" } else { "" };
        let _ = write!(
            message,
            "\n{number}. {}:{}{removed}\n   > {}\n   {}\n",
            note.path, note.number, note.code, note.text
        );
    }
    message
}

const fn colour(kind: LineKind) -> u32 {
    match kind {
        LineKind::Added => 0x007e_c699,
        LineKind::Removed => 0x00e0_7a7a,
        LineKind::Part => 0x0079_a8d8,
        LineKind::Same => 0x00a8_a8a8,
    }
}

/// The line numbers of both sides, the sign and the text.
fn shown(line: &DiffLine) -> String {
    let number = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    let sign = match line.kind {
        LineKind::Added => '+',
        LineKind::Removed => '-',
        LineKind::Same => ' ',
        LineKind::Part => return line.text.clone(),
    };
    format!(
        "{:>5} {:>5} {sign} {}",
        number(line.old),
        number(line.new),
        line.text
    )
}

impl Workbench {
    pub(super) fn toggle_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Diff);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Diff) {
            let directory = self
                .workspace()
                .path
                .clone()
                .or_else(|| self.active_view()?.read(cx).working_directory());
            let Some(directory) = directory else {
                self.overlay = None;
                return;
            };
            self.diff = Review {
                directory,
                scope: self.diff.scope,
                ..Review::default()
            };
            self.read_changes(window, cx);
        }
        self.focus_active(window, cx);
    }

    /// Ask git again for the files and for the diff of the chosen one.
    pub(super) fn read_changes(&self, window: &Window, cx: &Context<Self>) {
        let (directory, scope) = (self.diff.directory.clone(), self.diff.scope);
        let chosen = self.diff.chosen.clone();
        let reading = cx.background_spawn(async move {
            let files = changed_files(&directory, scope)?;
            let file = chosen
                .and_then(|path| files.iter().find(|f| f.path == path))
                .or_else(|| files.first());
            let lines = file.map_or_else(|| Ok(Vec::new()), |f| file_diff(&directory, scope, f))?;
            let chosen = file.map(|f| f.path.clone());
            Ok::<_, orcxide_core::Error>((files, chosen, lines))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                // The scope may have been changed while git was asked.
                if this.diff.scope != scope {
                    return;
                }
                match found {
                    Ok((files, chosen, lines)) => {
                        this.diff.files = files;
                        this.diff.chosen = chosen;
                        this.diff.lines = lines;
                        this.diff.problem = None;
                    }
                    Err(error) => this.diff.problem = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_file(&mut self, path: String, window: &Window, cx: &Context<Self>) {
        self.diff.chosen = Some(path);
        self.read_changes(window, cx);
    }

    /// Start a note on a line of the diff that is shown.
    pub(super) fn write_note(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(line)) = (self.diff.chosen.clone(), self.diff.lines.get(line)) else {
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Note on this line"));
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

    /// Hand all notes on this workspace to its agent: that of the current tab, or else the first one.
    pub(super) fn send_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace();
        let agent = std::iter::once(workspace.current)
            .chain(0..workspace.tabs.len())
            .find(|&at| workspace.tabs.get(at).is_some_and(|t| t.agent.is_some()));
        let found = agent.and_then(|at| {
            let pane = self.panes.get(&workspace.tabs[at].active)?;
            Some((at, pane.view.clone()))
        });
        let Some((at, view)) = found else {
            self.diff.problem = Some("Start an agent in this workspace first".into());
            cx.notify();
            return;
        };
        let Some(notes) = self.notes.remove(&self.diff.directory) else {
            return;
        };
        view.read(cx).say(&message(&notes));
        self.show_tab(at, window, cx);
    }

    fn note_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let notes = self.notes.get(&self.diff.directory);
        let Some(notes) = notes.filter(|n| !n.is_empty()) else {
            return Vec::new();
        };
        let send = div()
            .id("send-notes")
            .font_weight(FontWeight::BOLD)
            .child(format!("Send {} to the agent", notes.len()))
            .on_click(cx.listener(|this, _, window, cx| this.send_notes(window, cx)))
            .into_any_element();
        let rows = notes.iter().enumerate().map(|(index, note)| {
            div()
                .id(("note", index))
                .child(format!("{}:{} {} ✕", note.path, note.number, note.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(notes) = this.notes.get_mut(&this.diff.directory)
                        && index < notes.len()
                    {
                        notes.remove(index);
                    }
                    cx.notify();
                }))
                .into_any_element()
        });
        rows.chain([send]).collect()
    }

    fn scope_button(&self, scope: Scope, name: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .id(name)
            .px_2()
            .opacity(if self.diff.scope == scope { 1.0 } else { 0.5 })
            .child(name)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.diff.scope = scope;
                this.read_changes(window, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn diff_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let files = self.diff.files.iter().enumerate().map(|(index, file)| {
            let path = file.path.clone();
            let counts = file.lines.map_or_else(
                || "binary".to_owned(),
                |(added, removed)| format!("+{added} -{removed}"),
            );
            div()
                .id(("changed", index))
                .flex()
                .gap_2()
                .opacity(if self.diff.chosen.as_ref() == Some(&file.path) {
                    1.0
                } else {
                    0.6
                })
                .child(file.status.to_string())
                .child(file.path.clone())
                .child(div().opacity(0.7).child(counts))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_file(path.clone(), window, cx);
                }))
        });
        let lines = self.diff.lines.iter().enumerate().map(|(index, line)| {
            div()
                .id(("line", index))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.write_note(index, window, cx);
                }))
                .whitespace_nowrap()
                .text_color(rgb(colour(line.kind)))
                .child(shown(line))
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
                    .child(self.scope_button(Scope::Uncommitted, "Uncommitted", cx))
                    .child(self.scope_button(Scope::Branch, "Branch", cx)),
            )
            .children(self.diff.problem.clone())
            .children(
                (self.diff.files.is_empty() && self.diff.problem.is_none()).then_some("No changes"),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .id("changed-files")
                            .w(px(280.))
                            .flex_shrink_0()
                            .overflow_scroll()
                            .children(files),
                    )
                    .child(
                        div()
                            .id("changed-lines")
                            .flex_1()
                            .min_w_0()
                            .overflow_scroll()
                            .font_family(self.font.family.clone().map_or_else(
                                || cx.theme().mono_font_family.clone(),
                                SharedString::from,
                            ))
                            .children(lines),
                    ),
            )
            .children(self.note_rows(cx))
            .children(self.diff.writing.as_ref().map(|w| Input::new(&w.input)))
    }
}
