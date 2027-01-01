//! What a new workspace is made from, and what its agent is asked first.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Branch, NewWorktree, base_ref, branches, clean_prompt, creature_name, slug};

use super::Workbench;
use super::settings::switch;
use super::setup_choice::SetupChoice;
use super::sidebar::wanted;
use super::task_folders::MemberChoice;
use crate::emoji::has_emoji;
use crate::i18n::{tr, trf};

/// How many branches are offered at most: the list is under the field, in a dialog.
const OFFERED: usize = 6;

/// How often an agent that has to be pasted to is looked at.
pub(super) const LOOK: Duration = Duration::from_millis(200);
/// For how many looks its screen has to stay as it is: it has drawn its input by then.
pub(super) const SETTLED: u32 = 7;
/// How many looks are waited for that.
pub(super) const LOOKS: u32 = 150;

/// The fields of a new workspace besides its name and its agent.
pub(super) struct Work {
    /// What the name field searches.
    pub(super) search: super::name_search::NameSearch,
    /// The project is a folder, which has no branches.
    pub(super) folder: bool,
    /// An existing branch is checked out, rather than a new one made.
    pub(super) existing: bool,
    /// The branch to start from, or to check out.
    pub(super) branch: Entity<InputState>,
    pub(super) prompt: Entity<TextareaState>,
    /// What is kept about the workspace.
    pub(super) note: Entity<TextareaState>,
    /// The dialog stays after a workspace is made, for another one.
    pub(super) more: bool,
    pub(super) branches: Vec<Branch>,
    /// The preset of a sparse checkout that is chosen; none is a full checkout.
    pub(super) preset: Option<String>,
    /// What would run in the new workspace, once that is read.
    pub(super) setup: Option<SetupChoice>,
    /// What an empty base stands for.
    base: String,
    /// The repositories of a project that has several.
    pub(super) members: MemberChoice,
    _events: [Subscription; 3],
}

/// The names that what is typed of a branch can go on to.
pub(super) fn offered(branches: &[Branch], existing: bool, typed: &str) -> Vec<String> {
    let typed = typed.to_lowercase();
    let local = |name: &str| {
        branches
            .iter()
            .any(|b| b.of_remote.is_none() && b.name == name)
    };
    branches
        .iter()
        // To check out, what can be: not one that a worktree holds, nor one of a remote that is here too.
        .filter(|b| !existing || !(b.checked_out || b.of_remote.as_deref().is_some_and(local)))
        .filter(|b| b.name.to_lowercase().contains(&typed))
        .take(OFFERED)
        .map(|b| b.name.clone())
        .collect()
}

/// The branch to check out and where it comes from, for what was typed of an existing branch.
fn existing_branch(branches: &[Branch], typed: &str) -> Option<(String, String)> {
    let local = |name: &str| {
        branches
            .iter()
            .any(|b| b.of_remote.is_none() && b.name == name)
    };
    if local(typed) {
        return Some((typed.to_owned(), typed.to_owned()));
    }
    // `origin/fix`, or `fix` when only a remote has it, `origin` before the others.
    let remote = branches
        .iter()
        .find(|b| b.of_remote.is_some() && b.name == typed)
        .or_else(|| {
            let mut named = branches
                .iter()
                .filter(|b| b.of_remote.as_deref() == Some(typed));
            let first = named.next()?;
            Some(
                std::iter::once(first)
                    .chain(named)
                    .find(|b| b.name.starts_with("origin/"))
                    .unwrap_or(first),
            )
        })?;
    let branch = remote.of_remote.clone()?;
    let start = if local(&branch) {
        branch.clone()
    } else {
        remote.name.clone()
    };
    Some((branch, start))
}

/// The workspace to make from the name and the branch that were typed, or why there is none; nothing while something
/// that is needed is still empty.
fn asked(
    name: &str,
    existing: bool,
    branch: &str,
    branches: &[Branch],
    taken: &[String],
) -> Option<Result<NewWorktree, String>> {
    let mut wanted = wanted(name);
    if existing {
        if branch.is_empty() {
            return None;
        }
        let Some((branch, start)) = existing_branch(branches, branch) else {
            return Some(Err(trf("There is no branch {}", &[branch])));
        };
        if wanted.name.is_empty() {
            wanted.name.clone_from(&branch);
        }
        wanted.branch = Some(branch);
        wanted.start = Some(start);
    } else {
        // Without a name it gets that of a creature, until its first request names it.
        let creature = || creature_name(|name| taken.iter().any(|t| t.eq_ignore_ascii_case(name)));
        if wanted.name.is_empty() {
            wanted.name = creature();
        } else if slug(&wanted.name).is_empty() && has_emoji(&wanted.name) {
            // Only emoji, which it is shown by: the directory and the branch still need a name.
            wanted.name = creature();
        }
        if !branch.is_empty() {
            // It would be checked out as it is, and the base left aside.
            let made = slug(&wanted.name);
            if branch != made
                && branches
                    .iter()
                    .any(|b| b.of_remote.is_none() && b.name == made)
            {
                return Some(Err(trf("The branch {} exists already", &[&made])));
            }
            wanted.start = Some(branch.to_owned());
        }
    }
    Some(Ok(wanted))
}

impl Workbench {
    /// Add the fields of a new workspace to the dialog that asks for its name.
    pub(super) fn ask_work(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self
            .project_at(&repository)
            .is_some_and(|project| project.repository.folder);
        let branch = cx.new(|cx| InputState::new(window, cx));
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .placeholder(tr("First prompt (Ctrl+Enter creates)"))
        });
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .placeholder(tr("Add note"))
        });
        let branch_events =
            cx.subscribe_in(
                &branch,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Focus => this.offer_branches(cx),
                    InputEvent::Change => {
                        if let Some(field) = &mut this.sidebar.field {
                            field.error = None;
                        }
                        if input.read(cx).focus_handle(cx).is_focused(window) {
                            this.offer_branches(cx);
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        let chosen = this.sidebar.field.as_ref().and_then(|field| field.chosen);
                        match chosen {
                            Some(chosen) => this.take_completion(chosen, window, cx),
                            None => this.confirm_field(window, cx),
                        }
                    }
                    InputEvent::Blur => {}
                },
            );
        let prompt_events = Self::watch_lines(&prompt, window, cx);
        let note_events = Self::watch_lines(&note, window, cx);
        let project = self.project_at(&repository).map(|p| p.repository.clone());
        let members = MemberChoice::new(project.as_ref(), window, cx);
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let name = field.input.clone();
        field.work = Some(Work {
            members,
            search: super::name_search::NameSearch::default(),
            folder,
            existing: false,
            branch,
            prompt,
            note,
            more: false,
            branches: Vec::new(),
            setup: None,
            preset: None,
            base: String::new(),
            _events: [branch_events, prompt_events, note_events],
        });
        Self::watch_emoji(&name, window, cx);
        self.ready_name_search(&repository, window, cx);
        cx.subscribe(&name, |this, _, event, cx| {
            if matches!(event, InputEvent::Focus) {
                this.offer_nothing(cx);
            }
        })
        .detach();
        self.show_base(window, cx);
        self.read_setup(repository.clone(), window, cx);
        Self::read_branches(repository, name, window, cx);
    }

    /// Ctrl+Enter in a text of several lines creates; Return alone starts a new line.
    fn watch_lines(
        text: &Entity<TextareaState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(text, window, |this, _, event, window, cx| match event {
            InputEvent::Focus => this.offer_nothing(cx),
            InputEvent::PressEnter {
                secondary: true, ..
            } => this.confirm_field(window, cx),
            _ => {}
        })
    }

    /// Read the branches of `repository` for the dialog whose name field is `name`.
    fn read_branches(
        repository: PathBuf,
        name: Entity<InputState>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let reading = cx.background_spawn(async move {
            (
                branches(&repository).unwrap_or_default(),
                base_ref(&repository).unwrap_or_default(),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let (branches, base) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The dialog may have been put away meanwhile, and another one opened.
                let Some(work) = this
                    .sidebar
                    .field
                    .as_mut()
                    .filter(|field| field.input == name)
                    .and_then(|field| field.work.as_mut())
                else {
                    return;
                };
                work.branches = branches;
                work.base = base;
                this.show_base(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Say in the empty field of the branch what it is for.
    fn show_base(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(work) = self.sidebar.field.as_ref().and_then(|f| f.work.as_ref()) else {
            return;
        };
        let hint = if work.existing {
            tr("Branch to check out").to_owned()
        } else {
            trf("Base branch (default: {})", &[&work.base])
        };
        work.branch
            .update(cx, |input, cx| input.set_placeholder(hint, window, cx));
    }

    fn offer_nothing(&mut self, cx: &mut Context<Self>) {
        if let Some(field) = &mut self.sidebar.field {
            field.completions.clear();
            field.chosen = None;
            cx.notify();
        }
    }

    pub(super) fn offer_branches(&mut self, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let Some(work) = &field.work else {
            return;
        };
        let typed = work.branch.read(cx).value();
        field.completions = offered(&work.branches, work.existing, typed.trim());
        // Nothing is left to choose once the only one is written out.
        if field.completions.len() == 1 && field.completions[0] == typed.trim() {
            field.completions.clear();
        }
        field.chosen = None;
        cx.notify();
    }

    /// Choose between a new branch and an existing one.
    pub(super) fn choose_branch_kind(
        &mut self,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let Some(work) = &mut field.work else {
            return;
        };
        work.existing = existing;
        field.error = None;
        let branch = work.branch.clone();
        branch.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.show_base(window, cx);
        self.offer_branches(cx);
    }

    /// See [`asked`].
    pub(super) fn wanted_workspace(
        &self,
        name: &str,
        cx: &App,
    ) -> Option<Result<NewWorktree, String>> {
        let work = self.sidebar.field.as_ref()?.work.as_ref()?;
        let branch = work.branch.read(cx).value();
        // The branches, and the directories of the worktrees, which keep their first name.
        let directories = self.sidebar.projects.iter().flat_map(|p| &p.worktrees);
        let taken: Vec<String> = directories
            .filter_map(|w| Some(w.path.file_name()?.to_string_lossy().into_owned()))
            .chain(work.branches.iter().map(|b| b.name.clone()))
            .chain(self.sidebar.projects.iter().flat_map(|p| {
                let roots = p.task_folders.values().map(|folder| &folder.root);
                roots.filter_map(|root| Some(root.file_name()?.to_string_lossy().into_owned()))
            }))
            .collect();
        let mut wanted = asked(name, work.existing, branch.trim(), &work.branches, &taken)?;
        // Directories that were typed with the name are asked for in particular.
        let preset = self.chosen_preset(work);
        if let (Ok(wanted), Some(preset)) = (&mut wanted, preset)
            && wanted.sparse.is_empty()
        {
            wanted.sparse.clone_from(&preset.directories);
        }
        if work.setup.as_ref().is_some_and(|setup| setup.run.is_none()) {
            let said = tr("Choose whether to run setup before creating this workspace.");
            return Some(wanted.and_then(|_| Err(said.to_owned())));
        }
        if let Ok(wanted) = &mut wanted {
            work.members.fill(wanted, cx);
        }
        Some(wanted)
    }

    /// Whether the workspace that is asked for has no name of its own yet.
    pub(super) fn asks_without_name(&self, cx: &App) -> bool {
        self.sidebar.field.as_ref().is_some_and(|field| {
            let new = field.work.as_ref().is_some_and(|work| !work.existing);
            new && wanted(field.input.read(cx).value().trim()).name.is_empty()
        })
    }

    /// The note that was written for the new workspace.
    pub(super) fn note(&self, cx: &App) -> Option<String> {
        let work = self.sidebar.field.as_ref()?.work.as_ref()?;
        let note = work.note.read(cx).value().trim().to_owned();
        Some(note).filter(|note| !note.is_empty())
    }

    /// Empty the dialog that stays open for another workspace, and put the keys in its name.
    pub(super) fn reset_for_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(work) = self.sidebar.field.as_mut().and_then(|f| f.work.as_mut()) {
            work.search.picked = None;
            work.search.rows.clear();
        }
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        field.waiting = false;
        field.error = None;
        let repository = field.repository().map(Path::to_path_buf);
        let name = field.input.clone();
        let Some(work) = &field.work else {
            return;
        };
        let (branch, prompt, note) = (work.branch.clone(), work.prompt.clone(), work.note.clone());
        branch.update(cx, |input, cx| input.set_value("", window, cx));
        prompt.update(cx, |text, cx| text.set_value("", window, cx));
        note.update(cx, |text, cx| text.set_value("", window, cx));
        name.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        // The one that was just made has a branch now.
        if let Some(repository) = repository {
            Self::read_branches(repository, name, window, cx);
        }
        cx.notify();
    }

    /// Give the keys to the dialog that stays open for another workspace.
    pub(super) fn focus_next(&self, window: &mut Window, cx: &mut App) -> bool {
        let field = self.sidebar.field.as_ref();
        let Some(field) = field.filter(|f| f.work.as_ref().is_some_and(|w| w.more)) else {
            return false;
        };
        field.input.update(cx, |input, cx| input.focus(window, cx));
        true
    }

    /// The note of the new workspace.
    pub(super) fn workspace_note_field(work: &Work) -> Div {
        div().flex().flex_col().gap_1().child(tr("Note")).child(
            div()
                .debug_selector(|| "workspace-note".to_owned())
                .child(Textarea::new(&work.note)),
        )
    }

    /// The switch at the foot of the dialog that keeps it open.
    pub(super) fn create_more(work: &Work, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("create-more")
            .debug_selector(|| "create-more".to_owned())
            .mr_auto()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(switch(work.more, cx))
            .child(tr("Create more"))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(work) = this.sidebar.field.as_mut().and_then(|f| f.work.as_mut()) {
                    work.more = !work.more;
                    cx.notify();
                }
            }))
    }

    pub(super) fn first_prompt(&self, cx: &App) -> Option<String> {
        let work = self.sidebar.field.as_ref()?.work.as_ref()?;
        Some(clean_prompt(&work.prompt.read(cx).value())).filter(|prompt| !prompt.is_empty())
    }

    pub(super) fn branch_choice(work: &Work, cx: &Context<Self>) -> Div {
        let kinds = [(false, tr("New branch")), (true, tr("Existing branch"))];
        let choices = kinds.into_iter().map(|(existing, label)| {
            div()
                .id(("branch-kind", usize::from(existing)))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .when(work.existing == existing, |choice| {
                    choice
                        .bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_branch_kind(existing, window, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().gap_1().children(choices))
            .child(Input::new(&work.branch))
    }

    pub(super) fn prompt_field(work: &Work) -> impl IntoElement {
        Textarea::new(&work.prompt)
    }

    /// Type `draft` into the chat that is shown once it takes input, and leave it for the user to send.
    pub(super) fn draft_when_ready(&self, draft: String, window: &Window, cx: &Context<Self>) {
        self.enter_when_ready(draft, String::new(), false, None, window, cx);
    }

    /// Leave what a fork is about in the field of the agent of the tab just opened, unsent.
    pub(super) fn draft_of_fork(
        &self,
        draft: String,
        after: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = (self.chat.as_ref()).filter(|_| self.overlay == Some(super::Overlay::Chat));
        if let Some(chat) = chat {
            let input = chat.composer.input.clone();
            input.update(cx, |input, cx| input.set_value(draft, window, cx));
        } else {
            self.enter_when_ready(draft, String::new(), false, after, window, cx);
        }
    }

    /// Enter a prompt into the agent of the tab just opened, once it takes input and has stopped drawing.
    pub(super) fn paste_when_ready(
        &self,
        prompt: String,
        agent: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.enter_when_ready(prompt, agent, true, None, window, cx);
    }

    /// [`Self::paste_when_ready`], of an agent that starts once the setup that writes `after` succeeded.
    pub(super) fn paste_after(
        &self,
        prompt: String,
        agent: String,
        after: Option<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.enter_when_ready(prompt, agent, true, after, window, cx);
    }

    fn enter_when_ready(
        &self,
        prompt: String,
        agent: String,
        send: bool,
        after: Option<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let (Some(view), Some(pane)) = (self.active_view().cloned(), self.active_pane()) else {
            return;
        };
        let view = view.downgrade();
        // Whichever agent the tab was opened with.
        let reader = self.reader(None);
        cx.spawn_in(window, async move |this, cx| {
            let (mut screen, mut still) = (None, 0);
            let started = match &after {
                Some(marker) => {
                    super::setup_wait::succeeded(marker, cx.background_executor()).await
                }
                None => true,
            };
            for _ in 0..if started { LOOKS } else { 0 } {
                cx.background_executor().timer(LOOK).await;
                // The terminal was closed.
                let Ok(now) = view.read_with(cx, |view, _| view.prompting(&reader)) else {
                    return;
                };
                still = if now.is_some() && now == screen {
                    still + 1
                } else {
                    0
                };
                screen = now;
                if still < SETTLED {
                    continue;
                }
                let pasted = view.update(cx, |view, _| view.paste_to(&reader, &prompt));
                if !matches!(pasted, Ok(true)) {
                    break;
                }
                if !send {
                    return;
                }
                // Notes of the browser that waited for this are sent now.
                let entered_it = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.prompt_entered(&prompt, window, cx);
                };
                // Some do not take a return that arrives with the paste.
                cx.background_executor().timer(LOOK).await;
                let entered = view.update(cx, |view, _| view.type_to(&reader, &b"\r"[..]));
                if matches!(entered, Ok(true)) {
                    let _ = this.update_in(cx, entered_it);
                    return;
                }
                break;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                // Kept for the field of the chat.
                if let Some(chat) = this.chat_mut(pane) {
                    chat.composer.draft(&prompt, window, cx);
                } else {
                    this.sidebar.unsent.insert(pane, prompt);
                }
                let said = trf(
                    "The prompt was not sent: {} did not get ready for it",
                    &[&agent],
                );
                this.sidebar.report(said);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Branch, asked, existing_branch, offered};

    fn branch(name: &str, of_remote: Option<&str>, checked_out: bool) -> Branch {
        Branch {
            name: name.to_owned(),
            of_remote: of_remote.map(ToOwned::to_owned),
            checked_out,
        }
    }

    fn listed() -> Vec<Branch> {
        vec![
            branch("main", None, true),
            branch("feature/login", None, false),
            branch("origin/feature/login", Some("feature/login"), false),
            branch("upstream/fix", Some("fix"), false),
            branch("origin/fix", Some("fix"), false),
            branch("origin/main", Some("main"), false),
        ]
    }

    #[test]
    fn only_what_can_be_checked_out_is_offered_for_an_existing_branch() {
        assert_eq!(
            offered(&listed(), true, ""),
            ["feature/login", "upstream/fix", "origin/fix"]
        );
        assert_eq!(offered(&listed(), false, "MAIN"), ["main", "origin/main"]);
    }

    #[test]
    fn an_existing_branch_is_found_here_and_at_a_remote() {
        let found = |typed| existing_branch(&listed(), typed);
        let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(
            found("feature/login"),
            pair("feature/login", "feature/login")
        );
        assert_eq!(
            found("origin/feature/login"),
            pair("feature/login", "feature/login")
        );
        assert_eq!(found("fix"), pair("fix", "origin/fix"));
        assert_eq!(found("upstream/fix"), pair("fix", "upstream/fix"));
        assert_eq!(found("nothing"), None);
    }

    #[test]
    fn what_was_typed_becomes_the_workspace_to_make() {
        let branches = listed();
        let made = |name, existing, branch| asked(name, existing, branch, &branches, &[]);
        let wanted = made("", true, "fix").expect("asked").expect("made");
        assert_eq!(
            (wanted.name.as_str(), wanted.branch, wanted.start),
            ("fix", Some("fix".to_owned()), Some("origin/fix".to_owned()))
        );
        let wanted = made("work", false, "origin/fix")
            .expect("asked")
            .expect("made");
        assert_eq!(wanted.branch, None);
        assert_eq!(wanted.start.as_deref(), Some("origin/fix"));
        let unnamed = made("", false, "main").expect("asked").expect("made");
        assert_ne!(unnamed.name, "");
        assert_eq!(unnamed.start.as_deref(), Some("main"));
        assert_eq!(made("work", true, ""), None);
        assert!(made("", true, "-x").expect("asked").is_err());
        assert!(made("main", false, "origin/fix").expect("asked").is_err());
    }
}
