//! The changes of a workspace: its files on the left, the diff of the chosen one on the right.

mod conflict;
mod discard;
mod history;
mod refresh;
#[cfg(test)]
mod tests;
mod view;

pub(super) use view::mode as view_mode;

use crate::i18n::{tr, trf};
use std::fmt::Write as _;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    ChangedFile, DiffLine, LineKind, Operation, Resolution, Scope, Source, changed_files, commit,
    fetch, proceed, pull, push, resolve, source, stage, stage_all, switch, unstage,
};

use super::draft::Draft;
use super::{Overlay, Workbench};

/// What is shown of the changes.
#[derive(Default)]
pub(super) struct Review {
    pub(super) directory: PathBuf,
    /// The top of the checkout, which the paths of the files start at.
    top: PathBuf,
    pub(super) scope: Scope,
    pub(super) files: Vec<ChangedFile>,
    /// The path of the file whose diff is shown.
    pub(super) chosen: Option<String>,
    /// The diffs of all files are shown, not only that one.
    pub(super) all: bool,
    pub(super) shown: Vec<view::Shown>,
    /// How many files are too many to be shown with the others.
    left_out: usize,
    view: Option<Entity<DiffState>>,
    pub(super) problem: Option<SharedString>,
    /// Why the changes could not be read the last time.
    pub(super) unreadable: Option<SharedString>,
    /// How many reads were started: only the last one is shown.
    reads: std::cell::Cell<u64>,
    /// Reads again while the view is shown.
    watching: Option<Task<()>>,
    pub(super) source: Source,
    pub(super) log: history::Log,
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
    Commit {
        amend: bool,
    },
    Fetch,
    Push,
    Pull,
    Switch {
        branch: String,
        new: bool,
    },
    Resolve {
        path: String,
        resolution: Resolution,
    },
    /// Go on with what is paused.
    Proceed(Operation),
}

struct Fields {
    /// Of several lines, as tall as what is in it, up to twelve.
    message: Entity<TextareaState>,
    branch: Entity<InputState>,
    /// Filters the commits of the history.
    filter: Entity<InputState>,
    _events: [Subscription; 4],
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
                // A commit is of the directory it was picked in.
                scope: match self.diff.scope {
                    Scope::Commit(_) => Scope::Uncommitted,
                    other => other,
                },
                ..Review::default()
            };
            let message = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 12)
                    .placeholder(tr("Message"))
            });
            // Ctrl and Return commit, as in Orca; Return alone starts a new line.
            let committing = cx.subscribe_in(&message, window, |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.act(Act::Commit { amend: false }, window, cx);
                }
            });
            let branch = cx.new(|cx| InputState::new(window, cx).placeholder(tr("New branch")));
            let events = cx.subscribe_in(&branch, window, |this, field, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let branch = field.read(cx).value().trim().to_owned();
                    if !branch.is_empty() {
                        this.act(Act::Switch { branch, new: true }, window, cx);
                    }
                }
            });
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter commits")));
            let filtering = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
            let returning = Self::read_on_return(window, cx);
            self.diff.fields = Some(Fields {
                message,
                branch,
                filter,
                _events: [events, committing, returning, filtering],
            });
        }
        self.read_changes(window, cx);
        if self.diff.watching.is_none() {
            self.diff.watching = Some(Self::keep_reading(window, cx));
        }
        true
    }

    /// Ask git again for the files and for the diffs that are shown.
    pub(super) fn read_changes(&self, window: &Window, cx: &Context<Self>) {
        self.reading(window, cx).detach();
    }

    /// [`Self::read_changes`], to be waited for.
    fn reading(&self, window: &Window, cx: &Context<Self>) -> Task<()> {
        let number = self.diff.reads.get() + 1;
        self.diff.reads.set(number);
        let (directory, scope) = (self.diff.directory.clone(), self.diff.scope);
        let (chosen, all) = (self.diff.chosen.clone(), self.diff.all);
        let requested = chosen.clone();
        let listing = self.diff.log.wanted();
        let reading = cx.background_spawn({
            let directory = directory.clone();
            async move {
                let source = source(&directory)?;
                let top = orcxide_core::top_of(&directory)?;
                let mut files = changed_files(&directory, scope)?;
                if scope == Scope::Uncommitted {
                    conflict::with_conflicts(&mut files, &source.conflicts);
                }
                let file = chosen
                    .and_then(|path| files.iter().find(|f| f.path == path))
                    .or_else(|| files.first());
                let chosen = file.map(|f| f.path.clone());
                let wanted = if all {
                    files.as_slice()
                } else {
                    file.map_or_else(Default::default, std::slice::from_ref)
                };
                let read = view::read(&directory, scope, wanted)?;
                let listed = listing.then(|| {
                    orcxide_core::history(&directory)
                        .map_err(|error| SharedString::from(error.to_string()))
                });
                Ok::<_, orcxide_core::Error>((files, chosen, read, (source, top), listed))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // What is wanted may have been changed while git was asked.
                if this.diff.directory != directory
                    || this.diff.scope != scope
                    || this.diff.all != all
                    || this.diff.chosen != requested
                    || this.diff.reads.get() != number
                {
                    return;
                }
                match found {
                    Ok((files, chosen, read, (source, top), listed)) => {
                        this.diff.source = source;
                        this.diff.top = top;
                        this.diff.files = files;
                        this.diff.chosen = chosen;
                        this.diff.unreadable = None;
                        this.show_diffs(read, cx);
                        if let Some(listed) = listed {
                            this.take_history(listed, window, cx);
                        }
                    }
                    Err(error) => this.diff.unreadable = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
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
                Act::Fetch => fetch(&directory),
                Act::Push => push(&directory),
                Act::Pull => pull(&directory),
                Act::Switch { branch, new } => switch(&directory, &branch, new),
                Act::Resolve { path, resolution } => resolve(&directory, &path, resolution),
                Act::Proceed(operation) => proceed(&directory, operation),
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
    pub(super) fn focus_message(&self, window: &mut Window, cx: &mut App) {
        if let Some(fields) = &self.diff.fields {
            fields
                .message
                .update(cx, |input, cx| input.focus(window, cx));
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
            .child(Self::act_button("fetch", tr("Fetch"), Act::Fetch, cx))
            .child(Self::act_button("pull", tr("Pull"), Act::Pull, cx))
            .child(Self::act_button("push", tr("Push"), Act::Push, cx));
        self.conflict_rows(cx)
            .into_iter()
            .chain([
                branches.into_any_element(),
                Textarea::new(&fields.message).into_any_element(),
                primary.into_any_element(),
                buttons.into_any_element(),
                Input::new(&fields.branch).into_any_element(),
            ])
            .collect()
    }

    pub(super) fn choose_file(&mut self, path: String, window: &Window, cx: &Context<Self>) {
        self.diff.chosen = Some(path);
        self.diff.all = false;
        self.read_changes(window, cx);
    }

    /// Show the diff of a changed file where the terminals are.
    pub(super) fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(path, window, cx);
        self.overlay = Some(Overlay::Diff);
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
                && !self.diff.all
                && self.diff.chosen.as_ref() == Some(&file.path);
            let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
            let conflict = self.conflict_of(&file.path);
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
                .children(
                    (!matches!(self.diff.scope, Scope::Commit(_)) && conflict.is_none()).then(
                        || {
                            if self.diff.source.staged.contains(&file.path) {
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
                            }
                        },
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_2()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(name.to_owned())
                        .child(div().text_xs().text_color(muted).child(folder.to_owned()))
                        .children(conflict.map(|c| Self::conflict_label(c, cx))),
                )
                .children(conflict.map_or_default(|c| Self::resolution_buttons(index, c, cx)))
                .children(self.discard_icon(index, &file.path, cx))
                .child(div().text_xs().text_color(muted).child(counts))
                .child(
                    div()
                        .text_xs()
                        .text_color(color)
                        .child(file.status.to_string()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.conflict_of(&path).is_some() {
                        this.open_conflict(path.clone(), window, cx);
                    } else {
                        this.show_file(path.clone(), window, cx);
                    }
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
            .child(self.scope_menu(cx))
            .children(self.diff.problem.clone())
            .children(self.diff.unreadable.clone())
            .children(
                (self.diff.files.is_empty()
                    && self.diff.problem.is_none()
                    && self.diff.unreadable.is_none())
                .then_some(tr("No changes")),
            )
            .children((!self.diff.files.is_empty()).then(|| self.changes_heading(cx)))
            .children(files)
    }

    /// The button that throws the changes of one file away; not for a conflict, which is to be solved.
    fn discard_icon(&self, index: usize, path: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let offered = self.diff.scope == Scope::Uncommitted
            && !self.diff.source.conflicts.iter().any(|c| c.path == path);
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
            .child(div().flex_1())
            .child(
                div()
                    .id("view-all")
                    .cursor_pointer()
                    .mr_3()
                    .child(tr("View all"))
                    .on_click(cx.listener(|this, _, window, cx| this.show_all(window, cx))),
            )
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
}
