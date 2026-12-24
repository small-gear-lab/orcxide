//! The changes of a workspace: its files on the left, the diff of the chosen one on the right.

mod discard;

use crate::i18n::{tr, trf};
use std::fmt::Write as _;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    ChangedFile, DiffLine, LineKind, Scope, Source, changed_files, commit, file_diff, pull, push,
    source, stage, stage_all, switch, unstage,
};

use super::draft::Draft;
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
    pub(super) source: Source,
    /// The field of the commit message, and of the name of a new branch.
    fields: Option<Fields>,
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

/// A change that is asked of git.
#[derive(Debug, Clone)]
pub(super) enum Act {
    Stage(String),
    Unstage(String),
    StageAll,
    Commit { amend: bool },
    Push,
    Pull,
    Switch { branch: String, new: bool },
}

struct Fields {
    message: Entity<InputState>,
    branch: Entity<InputState>,
    _events: Subscription,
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

pub(super) fn colour(kind: LineKind, cx: &App) -> Hsla {
    match kind {
        LineKind::Added => crate::look::git_color('A', cx),
        LineKind::Removed => crate::look::git_color('D', cx),
        LineKind::Part => crate::look::git_color('R', cx),
        LineKind::Same => cx.theme().foreground,
    }
}

/// The line numbers of both sides, the sign and the text.
pub(super) fn shown(line: &DiffLine) -> String {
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
    /// Read the changes of the workspace; nothing when it is of no directory.
    pub(super) fn open_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let directory = self
            .workspace()
            .path
            .clone()
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(directory) = directory else {
            return false;
        };
        // What was typed stays while the sidebar is of the same directory.
        if self.diff.directory != directory || self.diff.fields.is_none() {
            self.diff = Review {
                directory,
                scope: self.diff.scope,
                ..Review::default()
            };
            let message =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("Commit message")));
            let branch = cx.new(|cx| InputState::new(window, cx).placeholder(tr("New branch")));
            let events = cx.subscribe_in(&branch, window, |this, field, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let branch = field.read(cx).value().trim().to_owned();
                    if !branch.is_empty() {
                        this.act(Act::Switch { branch, new: true }, window, cx);
                    }
                }
            });
            self.diff.fields = Some(Fields {
                message,
                branch,
                _events: events,
            });
        }
        self.read_changes(window, cx);
        true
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
            Ok::<_, orcxide_core::Error>((files, chosen, lines, source(&directory)?))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                // The scope may have been changed while git was asked.
                if this.diff.scope != scope {
                    return;
                }
                match found {
                    Ok((files, chosen, lines, source)) => {
                        this.diff.source = source;
                        this.diff.files = files;
                        this.diff.chosen = chosen;
                        this.diff.lines = lines;
                    }
                    Err(error) => this.diff.problem = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Do something with git, say what went wrong, and read again.
    pub(super) fn act(&self, act: Act, window: &Window, cx: &Context<Self>) {
        let directory = self.diff.directory.clone();
        let message = self
            .diff
            .fields
            .as_ref()
            .map_or_default(|f| f.message.read(cx).value().to_string());
        let committing = matches!(act, Act::Commit { .. });
        let acting = cx.background_spawn(async move {
            match act {
                Act::Stage(path) => stage(&directory, &path),
                Act::Unstage(path) => unstage(&directory, &path),
                Act::StageAll => stage_all(&directory),
                Act::Commit { amend } => commit(&directory, &message, amend),
                Act::Push => push(&directory),
                Act::Pull => pull(&directory),
                Act::Switch { branch, new } => switch(&directory, &branch, new),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = acting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.diff.problem = done.as_ref().err().map(|e| e.to_string().into());
                if done.is_ok()
                    && committing
                    && let Some(fields) = &this.diff.fields
                {
                    fields
                        .message
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Put a drafted commit message into its field.
    pub(super) fn set_message(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fields) = &self.diff.fields {
            let text = text.to_owned();
            fields
                .message
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    #[cfg(test)]
    pub(super) fn message(&self, cx: &App) -> String {
        let fields = self.diff.fields.as_ref();
        fields.map_or_default(|f| f.message.read(cx).value().to_string())
    }

    fn act_icon(
        id: impl Into<ElementId>,
        icon: IconName,
        act: Act,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .flex_none()
            .size_5()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .child(Icon::new(icon).size_3p5())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.act(act.clone(), window, cx);
            }))
            .into_any_element()
    }

    fn act_button(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        act: Act,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .px_2()
            .border_1()
            .rounded_md()
            .child(name.into())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.act(act.clone(), window, cx);
            }))
            .into_any_element()
    }

    /// The branch, the other branches, and what can be done with them.
    fn source_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(fields) = &self.diff.fields else {
            return Vec::new();
        };
        let source = &self.diff.source;
        let current = source
            .branch
            .clone()
            .unwrap_or_else(|| tr("(detached)").to_owned());
        let apart = source.apart.map_or_else(
            || tr("no upstream").to_owned(),
            |(here, there)| format!("↑{here} ↓{there}"),
        );
        let others = source
            .branches
            .iter()
            .enumerate()
            .filter(|(_, branch)| Some(*branch) != source.branch.as_ref())
            .map(|(index, branch)| {
                let act = Act::Switch {
                    branch: branch.clone(),
                    new: false,
                };
                Self::act_button(("branch", index), branch.clone(), act, cx)
            });
        let branches = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(Icon::new(IconName::GitBranch).size_3p5())
            .child(div().font_weight(FontWeight::BOLD).child(current))
            .child(div().text_color(cx.theme().muted_foreground).child(apart))
            .children(others);
        let primary = div()
            .flex()
            .justify_center()
            .py_0p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(Self::act_button(
                "commit",
                tr("Commit"),
                Act::Commit { amend: false },
                cx,
            ));
        let buttons = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_1()
            .child(Self::act_button(
                "amend",
                tr("Amend"),
                Act::Commit { amend: true },
                cx,
            ))
            .child(Self::draft_button(Draft::Commit, tr("Draft message"), cx))
            .child(Self::draft_button(Draft::PullRequest, tr("Draft PR"), cx))
            .child(Self::act_button("pull", tr("Pull"), Act::Pull, cx))
            .child(Self::act_button("push", tr("Push"), Act::Push, cx));
        let conflicts = (!source.conflicts.is_empty())
            .then(|| trf("In conflict: {}", &[&source.conflicts.join(", ")]));
        [
            branches.into_any_element(),
            Input::new(&fields.message).into_any_element(),
            primary.into_any_element(),
            buttons.into_any_element(),
            Input::new(&fields.branch).into_any_element(),
        ]
        .into_iter()
        .chain(conflicts.map(|text| div().child(text).into_any_element()))
        .collect()
    }

    pub(super) fn choose_file(&mut self, path: String, window: &Window, cx: &Context<Self>) {
        self.diff.chosen = Some(path);
        self.read_changes(window, cx);
    }

    /// Show the diff of a changed file where the terminals are.
    pub(super) fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(path, window, cx);
        self.overlay = Some(Overlay::Diff);
        self.focus_active(window, cx);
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
            self.diff.problem = Some(tr("Start an agent in this workspace first").into());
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
            .child(trf("Send {} to the agent", &[&notes.len().to_string()]))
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

    /// The changes in the right sidebar: what is done with them, and the files.
    pub(super) fn changes_panel(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let files = self.diff.files.iter().enumerate().map(|(index, file)| {
            let path = file.path.clone();
            let counts = file.lines.map_or_else(
                || "binary".to_owned(),
                |(added, removed)| format!("+{added} -{removed}"),
            );
            let color = crate::look::git_color(file.status, cx);
            let shown = self.overlay == Some(Overlay::Diff)
                && self.diff.chosen.as_ref() == Some(&file.path);
            let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
            div()
                .id(("changed", index))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(px(26.))
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .when(shown, |row| row.bg(cx.theme().sidebar_accent))
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(if self.diff.source.staged.contains(&file.path) {
                    Self::act_icon(
                        ("unstage", index),
                        IconName::Minus,
                        Act::Unstage(file.path.clone()),
                        cx,
                    )
                } else {
                    Self::act_icon(
                        ("stage", index),
                        IconName::Plus,
                        Act::Stage(file.path.clone()),
                        cx,
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_2()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(name.to_owned())
                        .child(div().text_xs().text_color(muted).child(folder.to_owned())),
                )
                .children(self.discard_icon(index, &file.path, cx))
                .child(div().text_xs().text_color(muted).child(counts))
                .child(
                    div()
                        .text_xs()
                        .text_color(color)
                        .child(file.status.to_string()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_file(path.clone(), window, cx);
                }))
        });
        div()
            .id("changes")
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .overflow_y_scroll()
            .children(self.source_rows(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .child(self.scope_button(Scope::Uncommitted, tr("Uncommitted"), cx))
                    .child(self.scope_button(Scope::Branch, tr("Branch"), cx))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("refresh-changes")
                            .cursor_pointer()
                            .text_color(muted)
                            .child(Icon::new(IconName::RefreshCw).size_3p5())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.read_changes(window, cx);
                            })),
                    ),
            )
            .children(self.diff.problem.clone())
            .children(
                (self.diff.files.is_empty() && self.diff.problem.is_none())
                    .then_some(tr("No changes")),
            )
            .children((!self.diff.files.is_empty()).then(|| self.changes_heading(cx)))
            .children(files)
    }

    /// The button that throws the changes of one file away; not for a conflict, which is to be solved.
    fn discard_icon(&self, index: usize, path: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let offered = self.diff.scope == Scope::Uncommitted
            && !self.diff.source.conflicts.iter().any(|c| c == path);
        let path = path.to_owned();
        offered.then(|| {
            div()
                .id(("discard", index))
                .flex_none()
                .size_5()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::Undo2).size_3p5())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_discard(Some(path.clone()), window, cx);
                }))
                .into_any_element()
        })
    }

    /// How many files are changed, and the buttons that stage them all and throw them all away.
    fn changes_heading(&self, cx: &Context<Self>) -> Div {
        let unstaged = self
            .diff
            .files
            .iter()
            .any(|file| !self.diff.source.staged.contains(&file.path));
        div()
            .flex()
            .flex_none()
            .justify_between()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("{} {}", tr("Changes"), self.diff.files.len()))
            .children((self.diff.scope == Scope::Uncommitted).then(|| {
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .id("discard-all")
                            .cursor_pointer()
                            .child(tr("Discard all"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_discard(None, window, cx);
                            })),
                    )
                    .children(unstaged.then(|| {
                        div()
                            .id("stage-all")
                            .cursor_pointer()
                            .child(tr("Stage all"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.act(Act::StageAll, window, cx);
                            }))
                    }))
            }))
    }

    /// The diff of the chosen file, with the notes on it.
    pub(super) fn diff_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let lines = self.diff.lines.iter().enumerate().map(|(index, line)| {
            div()
                .id(("line", index))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.write_note(index, window, cx);
                }))
                .whitespace_nowrap()
                .text_color(colour(line.kind, cx))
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
                    .font_weight(FontWeight::MEDIUM)
                    .children(self.diff.chosen.clone()),
            )
            .child(
                div()
                    .id("changed-lines")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .font_family(
                        self.font.family.clone().map_or_else(
                            || cx.theme().mono_font_family.clone(),
                            SharedString::from,
                        ),
                    )
                    .children(lines),
            )
            .children(self.note_rows(cx))
            .children(self.diff.writing.as_ref().map(|w| Input::new(&w.input)))
    }
}
