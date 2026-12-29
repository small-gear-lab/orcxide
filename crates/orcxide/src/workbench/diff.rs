//! The changes of a workspace: its files on the left, the diff of the chosen one on the right.

mod base;
mod commit_menu;
mod conflict;
mod discard;
mod editing;
mod history;
mod huge;
pub(super) mod large;
mod line_total;
mod listing;
mod notes;
mod picture;
pub(in crate::workbench) use picture::PageSizes;
mod refresh;
mod sync;
#[cfg(test)]
pub(super) mod tests;
mod view;

use listing::Listing;
pub(super) use notes::{Notes, Writing};
pub(super) use refresh::{EVERY, after};
use sync::Follow;
pub(super) use view::mode as view_mode;

use crate::i18n::tr;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::*;
use orcxide_core::{
    ChangedFile, DiffLine, LineKind, Operation, Overwrite, Rebase, Resolution, Scope, Source,
    SubmoduleChanges, changed_files, commit, fast_forward, fetch, force_push, proceed, pull, push,
    rebase, resolve, source, stage, stage_all, stage_paths, submodule_changes, switch, sync,
    unstage,
};

use super::draft::Draft;
use super::{Overlay, Workbench};

/// What is shown of the changes.
/// The keys of the changes that are shown work there.
pub(super) const CONTEXT: &str = "DiffView";

#[derive(Default)]
pub(super) struct Review {
    pub(super) directory: PathBuf,
    /// The top of the checkout, which the paths of the files start at.
    top: PathBuf,
    pub(super) scope: Scope,
    pub(super) files: Vec<ChangedFile>,
    /// Set while the chosen file is one inside a submodule: whether it is of what is staged.
    pub(super) inside: Option<bool>,
    /// Whether `submodule.recurse` has restoring a submodule reset its checkout.
    recurses: bool,
    /// What is inside the submodules that are unfolded, by path and by whether it is of what is staged.
    within: Within,
    /// The path of the file whose diff is shown.
    pub(super) chosen: Option<String>,
    /// The diffs of all files are shown, not only that one.
    pub(super) all: bool,
    pub(super) shown: Vec<view::Shown>,
    /// How many files are too many to be shown with the others.
    left_out: usize,
    /// The files whose diff is too large to be drawn, by their path.
    large: std::rc::Rc<std::collections::BTreeMap<String, orcxide_core::LargeDiff>>,
    pub(super) view: Option<Entity<DiffState>>,
    /// Shown in place of the diff, for a picture.
    pictures: Option<picture::Pictures>,
    /// The pictures of the files among the diffs of all.
    among: std::rc::Rc<picture::Among>,
    /// The graph of the commits, which is kept when the changes are of another directory.
    pub(super) graph: super::graph::GraphView,
    /// Of the files of all changes, those that have nothing uncommitted.
    committed: Vec<String>,
    /// The lines that the branch changes.
    line_total: line_total::Total,
    /// The sizes that were chosen for the two sides of a picture.
    pub(super) zooms: [super::file_view::Zoom; 2],
    /// The bars that search the two sides of a PDF.
    pub(super) finds: [Option<super::file_view::Find>; 2],
    /// The side that was pressed last, which Ctrl+F searches.
    find_side: usize,
    pub(super) problem: Option<SharedString>,
    /// Why the changes could not be read the last time.
    pub(super) unreadable: Option<SharedString>,
    /// Set when there are too many changes to list: the folder that is offered to be ignored, or nothing.
    pub(super) huge: Option<String>,
    /// Where that offer was answered.
    offers_answered: std::collections::BTreeSet<PathBuf>,
    /// How many reads were started: only the last one is shown.
    reads: std::cell::Cell<u64>,
    /// Reads again while the view is shown.
    watching: Option<Task<()>>,
    pub(super) source: Source,
    pub(super) log: history::Log,
    pub(super) listing: Listing,
    /// The field of the commit message, and of the name of a new branch.
    fields: Option<Fields>,
    /// The note that is being written.
    pub(super) writing: Option<Writing>,
    /// The new side of the diff, while it is edited.
    editing: Option<editing::Editing>,
    /// The files whose diff was asked for in a directory whose changes were not read since.
    pub(super) asked: std::collections::BTreeMap<PathBuf, String>,
}

type Within = std::collections::BTreeMap<(String, bool), Result<SubmoduleChanges, String>>;

/// What is inside each of the `unfolded` submodules.
fn read_within(directory: &Path, unfolded: Vec<(String, bool)>) -> Within {
    (unfolded.into_iter())
        .map(|(root, staged)| {
            let read =
                submodule_changes(directory, &root, staged).map_err(|error| error.to_string());
            ((root, staged), read)
        })
        .collect()
}

/// The file whose diff is read: the chosen one, of a submodule while it is still among what differs there, else the
/// first. With it, whether it is in a submodule and of what is staged.
fn chosen_of<'a>(
    files: &'a [ChangedFile],
    within: &'a Within,
    chosen: Option<String>,
    inside: Option<bool>,
) -> (Option<&'a ChangedFile>, Option<bool>) {
    let held = inside.zip(chosen.as_ref()).and_then(|(staged, path)| {
        let file = (within.iter())
            .filter(|((_, of), _)| *of == staged)
            .filter_map(|(_, read)| read.as_ref().ok())
            .flat_map(|read| &read.files)
            .find(|file| &file.path == path)?;
        Some((Some(file), Some(staged)))
    });
    held.unwrap_or_else(|| {
        let file = chosen.and_then(|path| files.iter().find(|f| f.path == path));
        (file.or_else(|| files.first()), None)
    })
}

/// Among all changes, what is only committed is listed apart: those files.
fn only_committed(
    directory: &Path,
    scope: Scope,
    files: &[ChangedFile],
) -> Result<Vec<String>, orcxide_core::Error> {
    if !matches!(scope, Scope::Branch | Scope::Upstream) {
        return Ok(Vec::new());
    }
    let uncommitted = changed_files(directory, Scope::Uncommitted)?;
    Ok(files
        .iter()
        .filter(|file| !uncommitted.iter().any(|u| u.path == file.path))
        .map(|file| file.path.clone())
        .collect())
}

impl Review {
    pub(super) const fn is_read(&self) -> bool {
        self.fields.is_some()
    }

    /// What the diff of the chosen file compares.
    pub(super) const fn chosen_scope(&self) -> Scope {
        match self.inside {
            Some(staged) if !self.all => Scope::Inside { staged },
            _ => self.scope,
        }
    }
}

/// A change that is asked of git.
#[derive(Debug, Clone)]
pub(super) enum Act {
    Stage(String),
    Unstage(String),
    StageAll,
    StageMany(Vec<String>),
    UnstageMany(Vec<String>),
    Commit {
        amend: bool,
    },
    /// A commit, and then more when that went through.
    CommitThen(Follow),
    Fetch,
    Push,
    Pull,
    FastForward,
    Sync,
    ForcePush(Overwrite),
    Rebase(Rebase),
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
    /// Filters the changed files.
    files: Entity<InputState>,
    _events: [Subscription; 5],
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
        // The folder of several repositories is no checkout: how those stand is shown instead.
        if self.open_overview(window, cx) {
            return true;
        }
        let path = self.workspace().path.as_deref();
        let directory = path
            .map(|path| self.changes_directory(path))
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(directory) = directory else {
            return false;
        };
        // What was typed stays while the sidebar is of the same directory.
        if self.diff.directory != directory || self.diff.fields.is_none() {
            self.diff = Review {
                directory,
                asked: std::mem::take(&mut self.diff.asked),
                // A commit is of the directory it was picked in.
                scope: match self.diff.scope {
                    Scope::Commit(_) => Scope::Uncommitted,
                    other => other,
                },
                graph: std::mem::take(&mut self.diff.graph),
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
            let files = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter files…")));
            let narrowing = cx.subscribe(&files, |_, _, _: &InputEvent, cx| cx.notify());
            let returning = Self::read_on_return(window, cx);
            self.diff.fields = Some(Fields {
                message,
                branch,
                filter,
                files,
                _events: [events, committing, returning, filtering, narrowing],
            });
        }
        if let Some(path) = self.diff.asked.remove(&self.diff.directory) {
            self.diff.inside = None;
            self.diff.chosen = Some(path);
            self.diff.all = false;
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
        let inside = self.diff.inside.filter(|_| !all);
        let unfolded = self.unfolded_submodules();
        let whitespace = self.editing.config.diff_whitespace;
        let encoded = self.editing.config.reading();
        let requested = chosen.clone();
        let requested_inside = inside;
        let listing = self.diff.log.wanted();
        let reading = cx.background_spawn({
            let directory = directory.clone();
            async move {
                let source = source(&directory)?;
                let top = orcxide_core::top_of(&directory)?;
                let recurses =
                    !source.submodules.is_empty() && orcxide_core::restores_submodules(&directory);
                let mut files = changed_files(&directory, scope)?;
                let mut huge = None;
                if scope == Scope::Uncommitted {
                    conflict::with_conflicts(&mut files, &source.conflicts);
                    let must_stay = |file: &ChangedFile| {
                        source.staged.contains(&file.path)
                            || source.conflicts.iter().any(|one| one.path == file.path)
                    };
                    if orcxide_core::cap(&mut files, orcxide_core::CHANGES_LIMIT, must_stay) {
                        huge = orcxide_core::huge_folders(&top).into_iter().next();
                        huge = Some(huge.unwrap_or_default());
                    }
                }
                let within = read_within(&directory, unfolded);
                let (file, inside) = chosen_of(&files, &within, chosen, inside);
                let chosen = file.map(|f| f.path.clone());
                let wanted = if all {
                    files.as_slice()
                } else {
                    file.map_or_else(Default::default, std::slice::from_ref)
                };
                let shown = inside.map_or(scope, |staged| Scope::Inside { staged });
                let read = view::read(&directory, shown, wanted, all, whitespace, encoded)?;
                let committed = only_committed(&directory, scope, &files)?;
                let total = line_total::Total::of_branch(&directory);
                let listed = listing.then(|| {
                    orcxide_core::history(&directory)
                        .map_err(|error| SharedString::from(error.to_string()))
                });
                Ok::<_, orcxide_core::Error>((
                    (files, committed, within, huge),
                    (chosen, inside, total),
                    read,
                    (source, top, recurses),
                    listed,
                ))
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
                    || this.diff.inside.filter(|_| !all) != requested_inside
                    || this.diff.reads.get() != number
                {
                    return;
                }
                match found {
                    Ok(((files, committed, within, huge), shown, read, at, listed)) => {
                        let (chosen, inside, total) = shown;
                        this.diff.line_total = total;
                        this.diff.huge = huge;
                        let (source, top, recurses) = at;
                        this.diff.recurses = recurses;
                        this.diff.within = within;
                        this.diff.inside = inside;
                        this.diff.committed = committed;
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
        let committing = matches!(act, Act::Commit { .. } | Act::CommitThen(_));
        let follow = match act {
            Act::CommitThen(follow) => Some(follow),
            _ => None,
        };
        let attempt = self.attempt(&act, &message);
        let acting = cx.background_spawn(async move {
            match act {
                Act::Stage(path) => stage(&directory, &path),
                Act::Unstage(path) => unstage(&directory, &path),
                Act::StageAll => stage_all(&directory),
                Act::StageMany(paths) => stage_paths(&directory, &paths),
                Act::UnstageMany(paths) => {
                    paths.iter().try_for_each(|path| unstage(&directory, path))
                }
                Act::Commit { amend } => commit(&directory, &message, amend),
                Act::CommitThen(_) => commit(&directory, &message, false),
                Act::Sync => sync(&directory),
                Act::ForcePush(plan) => force_push(&directory, &plan),
                Act::Rebase(plan) => rebase(&directory, &plan),
                Act::Fetch => fetch(&directory),
                Act::Push => push(&directory),
                Act::Pull => pull(&directory),
                Act::FastForward => fast_forward(&directory),
                Act::Switch { branch, new } => switch(&directory, &branch, new),
                Act::Resolve { path, resolution } => resolve(&directory, &path, resolution),
                Act::Proceed(operation) => proceed(&directory, operation),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = acting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let carded = attempt.is_some_and(|attempt| this.ai.note(attempt, done.as_ref()));
                this.diff.problem = done
                    .as_ref()
                    .err()
                    .filter(|_| !carded)
                    .map(|e| e.to_string().into());
                if done.is_ok()
                    && committing
                    && let Some(fields) = &this.diff.fields
                {
                    fields
                        .message
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
                match follow.filter(|_| done.is_ok()) {
                    Some(Follow::Push) => this.act(Act::Push, window, cx),
                    Some(Follow::Sync) => this.ask_pull(true, window, cx),
                    None => this.read_changes(window, cx),
                }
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
            .children(line_total::chip(self.diff.line_total, cx))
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
            .child(
                div()
                    .id("amend")
                    .debug_selector(|| "amend".to_owned())
                    .px_2()
                    .border_1()
                    .rounded_md()
                    .child(tr("Amend"))
                    .on_click(cx.listener(|this, _, window, cx| this.ask_amend(window, cx))),
            )
            .children(
                self.ai_offered()
                    .then(|| {
                        [
                            Self::draft_button(Draft::Commit, tr("Draft message"), cx),
                            Self::draft_button(Draft::PullRequest, tr("Draft PR"), cx),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .children(self.remote_buttons(cx));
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
        self.diff.inside = None;
        self.diff.chosen = Some(path);
        self.diff.all = false;
        self.read_changes(window, cx);
    }

    /// Show the diff of a file inside a submodule where the terminals are.
    fn show_inside(
        &mut self,
        path: String,
        staged: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.diff.inside = Some(staged);
        self.diff.chosen = Some(path);
        self.diff.all = false;
        self.read_changes(window, cx);
        self.overlay = Some(Overlay::Diff);
        self.focus_active(window, cx);
    }

    /// Show the diff of a changed file where the terminals are.
    pub(super) fn show_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(path, window, cx);
        self.overlay = Some(Overlay::Diff);
        self.focus_active(window, cx);
    }

    /// The changes in the right sidebar: what is done with them, and the files.
    pub(super) fn changes_panel(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        if let Some(overview) = self.overview_panel(cx) {
            return overview;
        }
        div()
            .id("changes")
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .overflow_y_scroll()
            .children(self.missing_secrets_banner(cx))
            .children(self.member_picker(cx))
            .children(self.source_rows(cx))
            .child(self.scope_menu(cx))
            .children(self.failure_cards(cx))
            .children(self.diff.problem.clone())
            .children(self.diff.unreadable.clone())
            .children(self.huge_banner(cx))
            .children(
                (self.diff.files.is_empty()
                    && self.diff.problem.is_none()
                    && self.diff.unreadable.is_none())
                .then_some(tr("No changes")),
            )
            .children((!self.diff.files.is_empty()).then(|| self.changes_heading(cx)))
            .children(self.listing_rows(cx))
            .into_any_element()
    }

    /// The button that throws the changes of one file away; not for a conflict, which is to be solved.
    fn discard_icon(
        &self,
        index: usize,
        path: &str,
        keeps_staged: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        // A submodule that restoring would not change has nothing to discard.
        let kept = (self.diff.source.submodules.iter())
            .any(|sub| sub.path == path && !sub.removed() && !self.diff.recurses);
        let offered = self.diff.scope == Scope::Uncommitted
            && !kept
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
                    if keeps_staged {
                        this.ask_discard_unstaged(vec![path.clone()], window, cx);
                    } else {
                        this.ask_discard(Some(vec![path.clone()]), window, cx);
                    }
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
