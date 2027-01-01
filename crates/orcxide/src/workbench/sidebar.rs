// The button that folds every project follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/sidebar/worktree-list/controls/SectionCollapseAllButton.tsx
//   src/renderer/src/components/sidebar/worktree-list/rows/header-event-guards.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The list of repositories and their worktrees beside the terminals.

use crate::config::BoardConfig;
use crate::i18n::tr;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Details, Hooks, Naming, NewWorktree, Project, Removal, Step, environment, is_place_shown,
    model_arguments, names_a_model, place_of,
};
use orcxide_terminal::SpawnOptions;

use super::admission::Review;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::emoji_field::EmojiField;
use super::listing::{Entry, Head, lineage_key, pruned, unfolded};
use super::new_project::{Kind, NewProject};
use super::new_workspace::Work;
use super::palette::Kind as Kind_;
use super::project_groups::{Naming as GroupNaming, fold_key};
use super::sections::Section;
use super::setup_choice::usual;
use super::sparse_presets::PresetForm;
use super::ssh_hosts::HostAsked;
use super::task_folders::source::Overview;
use super::task_folders::{Before, Companion};
use super::tours::TourTarget;
use super::{CollapseProjects, Workbench};
use crate::backend::Change;
use crate::emoji::has_emoji;
use crate::launch::Launch;

/// What the field at the foot of the list is for.
#[derive(Clone)]
pub(super) enum Question {
    Repository,
    /// The name of a group of projects.
    ProjectGroup(GroupNaming),
    Worktree(PathBuf),
    Bot,
    /// A bot that takes one over from another app.
    Import,
    /// The name of the chat of the shown bot with this id.
    RenameChat(String),
    /// What a folder of bots is asked for.
    Folder(super::bot_folders::FolderAsk),
    /// The members of a new group chat, or of the one of this id.
    Group(Option<u64>),
    /// The name of a thread of a group chat, by the ids of both.
    ThreadName(u64, u64),
    /// Which bot takes over the workspace at this path, and what it should do with it.
    HandOver(PathBuf),
    /// Which bot takes this task, and what it should do with it.
    SendToBot(super::bot_send::Task),
}

pub(super) struct Field {
    pub(super) question: Question,
    pub(super) input: Entity<InputState>,
    /// The directories that what is typed of a path can go on to.
    pub(super) completions: Vec<String>,
    /// The one of them the arrow keys are on.
    pub(super) chosen: Option<usize>,
    /// What else is asked for a new project.
    pub(super) project: Option<NewProject>,
    /// What else is asked for a new workspace.
    pub(super) work: Option<Work>,
    /// Why what was asked for could not be done.
    pub(super) error: Option<SharedString>,
    /// What was asked for is being done.
    pub(super) waiting: bool,
    _events: Subscription,
}

impl Field {
    /// The repository a new workspace is asked for.
    pub(super) fn repository(&self) -> Option<&Path> {
        match &self.question {
            Question::Worktree(repository) => Some(repository),
            _ => None,
        }
    }
}

/// What accepting the commands of a repository leads to.
#[derive(Clone)]
pub(super) enum Purpose {
    /// Run them in a new worktree.
    Start,
    /// Run the setup script in another checkout of the task folder at `workspace`.
    Companion {
        workspace: PathBuf,
        setup: String,
    },
    /// Run the archive script and remove the worktree.
    Removal(Removal),
    Environment(Step),
    /// The setup of another repository of the task folder that is about to be made.
    Before,
}

/// Commands the user has not seen, waiting for an answer.
#[derive(Clone)]
pub(super) struct Prompt {
    pub(super) repository: PathBuf,
    pub(super) path: PathBuf,
    pub(super) hooks: Hooks,
    pub(super) purpose: Purpose,
    /// Set when the repository is on an SSH host.
    pub(super) host: Option<HostAsked>,
    /// An agent that waits for the setup, which is what is asked about.
    pub(super) agent: Option<Box<Launch>>,
}

#[derive(Default)]
pub(super) struct Sidebar {
    /// The open picker of branches, and what came of its last switch.
    pub(super) branches: Option<super::branch_picker::BranchList>,
    pub(super) branch_notice: Option<super::branch_picker::SwitchNotice>,
    /// How the list was sorted before a drop made the order the user's own, and which drop that was.
    pub(super) resorted: Option<(super::listing::SortBy, u64)>,
    /// The issue a workspace that is being made is for, until its command is run.
    pub(super) issue: Option<super::issue_command::Issue>,
    /// The waiting message of the chat whose grip was taken hold of.
    pub(super) queue_grip: super::chat::queue::Grip,
    /// When each fork was last synced.
    pub(super) fork_syncs: std::collections::BTreeMap<PathBuf, std::time::Instant>,
    /// The required secrets of the project in front that Source Control says can not be had.
    pub(super) missing_secrets: super::project_secrets::Missing,
    /// What is known of the daemon, which the bars at the foot say.
    pub(super) daemon: super::daemon_service::DaemonCare,
    /// The setup scripts that are offered to projects without one.
    pub(super) setup: super::setup_prompt::SetupPrompt,
    /// What is missing of git and the GitHub CLI.
    pub(super) preflight: super::preflight::Preflight,
    /// Where the setup that is about to run says how it ended, for the agent that waits for it.
    pub(super) after_setup: Option<PathBuf>,
    /// Which folders of a sparse checkout are there, as last looked for on the cards.
    pub(super) sparse: super::card::Sparse,
    /// What the agent is given, unsent, once it starts in the workspace at this path: the transcript of a forked
    /// session, or the work item that the workspace was made for.
    pub(super) fork_draft: Option<(PathBuf, String)>,
    /// The worktrees made outside that are left out.
    pub(super) outside: super::outside::Outside,
    /// What is said of the base of a workspace that was just made.
    pub(super) base_card: Option<super::base_notice::BaseCard>,
    /// When "Not now" was answered to keeping a local base up to date.
    pub(super) base_suggestion_deferred: Option<std::time::Instant>,
    /// The branches that outlived their worktrees, while that is said.
    pub(super) kept: super::kept_branches::KeptBranches,
    /// The workspaces that are being named after their first request, and those that could not be.
    pub(super) naming: HashSet<PathBuf>,
    pub(super) unnamed: HashMap<PathBuf, super::first_work::Unnamed>,
    pub(super) prompt: Option<Prompt>,
    /// The repositories under a folder, to choose which are added.
    pub(super) review: Option<Review>,
    pub(super) hidden: bool,
    /// The project that was hidden last, while its notice is shown.
    pub(super) hid: Option<super::hidden_projects::Hid>,
    /// The list of hidden projects is unfolded.
    pub(super) hidden_open: bool,
    /// The tabs whose agent rows were dismissed, until their state changes.
    pub(super) dismissed: std::collections::HashSet<super::Id>,
    /// The workspaces whose "Minimal" card shows its agents line by line.
    pub(super) unfolded_agents: std::collections::HashSet<PathBuf>,
    /// The rows of workspaces that are picked, and the one a range starts at.
    pub(super) selected: std::collections::BTreeSet<PathBuf>,
    pub(super) anchor: Option<PathBuf>,
    /// What the right sidebar showed before it was hidden.
    pub(super) side_was: Option<super::side::Side>,
    /// What waits in the field of a chat that is not shown, by the pane of its agent.
    pub(super) unsent: std::collections::HashMap<super::Id, String>,
    /// What the message box of each pane holds, unsent.
    pub(super) drafts: std::collections::HashMap<super::Id, crate::saved::Draft>,
    /// The layout is about to be written for a draft.
    pub(super) draft_save: Option<gpui_kit::Task<()>>,
    /// What waits for the turn of an agent to end, by its pane.
    pub(super) queued: std::collections::HashMap<super::Id, super::chat::queue::Queue>,
    /// The usage limits the agents of the panes wait for.
    pub(super) projects: Vec<Project>,
    /// The subagents and workers of the agent of each tab.
    pub(super) children: std::collections::BTreeMap<super::Id, Vec<super::children::Child>>,
    /// The task of each worker, by the number of its terminal.
    pub(super) tasks: std::collections::BTreeMap<u64, String>,
    /// The terminals of the workers that close by themselves, or were kept open.
    pub(super) lifetimes: std::collections::BTreeMap<u64, crate::cli::Lifetime>,
    /// The workspace a parent is being chosen for.
    pub(super) parenting: Option<PathBuf>,
    pub(super) tab_moves: super::tab_moves::Moving,
    /// The workspace that the one being asked for is made under.
    pub(super) child_of: Option<PathBuf>,
    /// The status that the one being asked for starts with, when a column of the board asked.
    /// What the board holds while it is open.
    pub(super) board: super::board::BoardView,
    pub(super) status_for_new: Option<orcxide_core::Status>,
    /// The preset of a sparse checkout that is being made or edited.
    pub(super) preset: Option<PresetForm>,
    /// The picker and the suggestions of emoji under a name field.
    pub(super) emoji: EmojiField,
    /// The panel that chooses the projects of the list.
    pub(super) project_filter: Option<super::project_filter::Panel>,
    /// The dialog of a workspace that the project being added was asked for from.
    pub(super) returning: Option<Box<super::name_search::Returning>>,
    pub(super) unified: super::unified_sidebar::Unified,
    pub(super) field: Option<Field>,
    /// The agent that starts in the workspace being made.
    pub(super) agent: Option<String>,
    /// The model it starts with, when not its own choice.
    pub(super) model: Option<&'static str>,
    /// What went wrong last.
    pub(super) problem: Option<SharedString>,
    /// The message about hooks that can be tried again, for as long as it is the one that is shown.
    hooks_problem: Option<SharedString>,
    /// A change is being made.
    busy: bool,
    /// The workspaces that are being made.
    pub(super) pending: Vec<super::pending::Pending>,
    /// A removal that was refused and can be forced: the repository, the worktree and whether without the archive
    /// script.
    refused: Option<(PathBuf, PathBuf, bool)>,
    /// The other checkouts of a new task folder whose setup scripts are still to be seen to.
    pub(super) companions: Vec<Companion>,
    /// The other repositories of a task folder whose setup is asked about before it is made.
    pub(super) before: Option<Before>,
    /// Those of them whose setup the user chose not to run.
    pub(super) skipped_setups: BTreeSet<PathBuf>,
    /// The repository whose changes were picked, by the task folder workspace.
    pub(super) picked_members: std::collections::BTreeMap<PathBuf, PathBuf>,
    /// The original checkouts of a folder of repositories, while they are shown.
    pub(super) overview: Option<Overview>,
    /// A group is being made one project.
    pub(super) upgrading: Option<String>,
    /// What the last upgrade did.
    pub(super) upgrade_said: Option<String>,
    /// Where the list is scrolled to.
    pub(super) scroll: ScrollHandle,
    pub(super) jump: super::jump_to_top::JumpToTop,
    /// The workspace whose row the list was last scrolled to, so that it can be scrolled away from again.
    revealed: RefCell<Option<PathBuf>>,
}

impl Sidebar {
    /// What went wrong last, for the other places that show it.
    pub(super) fn problem_said(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    /// Say what went wrong.
    pub(super) fn report(&mut self, problem: String) {
        self.problem = Some(problem.into());
    }

    /// What went wrong with the hooks of agents, which can be tried again.
    pub(super) fn report_hooks(&mut self, problem: String) {
        self.report(problem);
        self.hooks_problem.clone_from(&self.problem);
    }

    /// Whether what is shown can be tried again.
    pub(super) fn retries_hooks(&self) -> bool {
        self.problem.is_some() && self.problem == self.hooks_problem
    }

    /// What went wrong last.
    #[cfg(test)]
    pub(super) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Bring the row of the workspace that is shown into view again.
    pub(super) fn reveal(&mut self) {
        *self.revealed.get_mut() = None;
    }

    /// Scroll to the row of `shown`, at `row` in the list, unless that was done or it is not listed.
    fn follow(&self, shown: Option<&PathBuf>, row: Option<usize>) {
        let mut revealed = self.revealed.borrow_mut();
        let Some(row) = row else {
            *revealed = None;
            return;
        };
        if revealed.as_ref() != shown {
            self.scroll.scroll_to_item(row);
            revealed.clone_from(&shown.cloned());
        }
    }

    /// The repository that holds a worktree.
    pub(super) fn repository_holding(&self, directory: &Path) -> Option<PathBuf> {
        self.projects
            .iter()
            .find(|p| p.worktrees.iter().any(|w| w.path == directory))
            .map(|p| p.repository.path.clone())
            // Another checkout of a task folder is of its own repository.
            .or_else(|| {
                let folders = self.projects.iter().flat_map(|p| p.task_folders.values());
                let mut members = folders.flat_map(|folder| &folder.members);
                let member = members.find(|member| member.checkout == directory)?;
                Some(member.source.clone())
            })
    }

    pub(super) fn worktree_paths(&self) -> Vec<PathBuf> {
        self.projects
            .iter()
            .flat_map(|project| project.worktrees.iter().map(|w| w.path.clone()))
            .collect()
    }

    /// The branch of the worktree at `path`.
    fn branch_of(&self, path: &Path) -> Option<String> {
        self.projects
            .iter()
            .flat_map(|p| &p.worktrees)
            .find(|w| w.path == path)
            .and_then(|w| w.branch.clone())
    }

    /// The git repository that a checkout belongs to.
    pub(super) fn repository_of(&self, path: Option<&PathBuf>) -> Option<PathBuf> {
        self.projects
            .iter()
            .filter(|project| !project.repository.folder)
            .find(|project| project.worktrees.iter().any(|w| Some(&w.path) == path))
            .map(|project| project.repository.path.clone())
    }

    /// How many repositories are listed.
    #[cfg(test)]
    pub(super) const fn listed(&self) -> usize {
        self.projects.len()
    }
}

impl Workbench {
    /// Read the repositories again.
    pub(super) fn refresh(&self, window: &Window, cx: &Context<Self>) {
        let repositories = self.backend.repositories();
        let listing = cx.background_spawn(async move {
            let projects = repositories.list();
            let setups = super::setup_prompt::inspect(&projects);
            (projects, setups)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (projects, setups) = listing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.found_setups(setups, window, cx);
                crate::github::accounts::bind(&projects);
                this.sidebar.projects = projects;
                this.hide_external_worktrees();
                this.read_new_clones(window, cx);
                this.sync_safe_forks(cx);
                this.check_preflight_of_new_projects(cx);
                this.read_bots();
                cx.notify();
            });
        })
        .detach();
    }

    /// Leave out the worktrees that were made outside orcxide, when they are not wanted. The primary checkout and
    /// a workspace with terminals or files stay.
    fn hide_external_worktrees(&mut self) {
        self.sidebar.outside.hidden.clear();
        self.sidebar.outside.listed.clear();
        let Some((hide, places)) = self.external_places() else {
            return;
        };
        let used: Vec<&PathBuf> = self
            .workspaces
            .iter()
            .filter(|w| !w.tabs.is_empty() || !w.asleep.is_empty())
            .filter_map(|w| w.path.as_ref())
            // A file in a tab may hold what was typed and not saved.
            .chain(self.files.iter().filter_map(|f| f.workspace.as_ref()))
            .collect();
        let (added, shown) = self.listed_places();
        let (added, shown) = (added.to_vec(), shown.to_vec());
        for project in &mut self.sidebar.projects {
            let repository = project.repository.path.clone();
            let own = project.repository.settings.location.clone();
            let made: Vec<PathBuf> = places
                .iter()
                .chain(&own)
                .map(|place| repository.join(place))
                .collect();
            // The workspaces of a folder are all of its own, wherever they were made.
            if project.repository.folder {
                continue;
            }
            let said = &project.repository.settings.outside;
            let show_others = said.show.unwrap_or(!hide);
            let checkouts: Vec<PathBuf> =
                project.worktrees.iter().map(|w| w.path.clone()).collect();
            let mut of_places = BTreeSet::new();
            let (listed, left_out) = std::mem::take(&mut project.worktrees)
                .into_iter()
                .partition(|w| {
                    w.path == repository
                        || used.contains(&&w.path)
                        || said.shown.contains(&w.path)
                        || {
                            let added = said.custom.iter().chain(&added);
                            if let Some((key, root)) = place_of(&w.path, &checkouts, added) {
                                // Where orcxide makes its own inside the place, they are still its own.
                                let own = made
                                    .iter()
                                    .any(|m| m.starts_with(&root) && w.path.starts_with(m));
                                let listed = own || is_place_shown(&key, said, &shown);
                                if !listed {
                                    of_places.insert(w.path.clone());
                                }
                                listed
                            } else {
                                show_others || made.iter().any(|made| w.path.starts_with(made))
                            }
                        }
                });
            self.sidebar.outside.listed.extend(of_places);
            project.worktrees = listed;
            self.sidebar.outside.hidden.insert(repository, left_out);
        }
    }

    /// Make a change to the repositories, and then do `then` with the directory it was about.
    pub(super) fn change(
        &mut self,
        change: Change,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<PathBuf, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let mut change = change;
        self.place(&mut change);
        // The branch that may outlive a removal, which is only known before it.
        let leaving = match &change {
            Change::Remove {
                repository,
                path,
                how,
            } if how.delete_branch => self
                .sidebar
                .branch_of(path)
                .map(|branch| (repository.clone(), branch)),
            _ => None,
        };
        // One with no branch may leave its commits on a new one, which is told apart from those already there.
        let detached = match &change {
            Change::Remove {
                repository, path, ..
            } if self.sidebar.branch_of(path).is_none() => Some((repository.clone(), path.clone())),
            _ => None,
        };
        // A task folder is known before what follows its creation: that starts things at its root.
        let of_several = match &change {
            Change::Create { repository, .. } => self
                .project_at(repository)
                .filter(|project| !project.repository.settings.members.is_empty())
                .map(|_| repository.clone()),
            _ => None,
        };
        let creating = matches!(change, Change::Create { .. });
        let pending = match &change {
            Change::Create { repository, wanted } => {
                let ticket = self.next_id();
                self.sidebar.pending.push(super::pending::Pending {
                    ticket,
                    repository: repository.clone(),
                    name: wanted.name.clone(),
                });
                Some(ticket)
            }
            _ => None,
        };
        let repositories = self.backend.repositories();
        self.sidebar.busy = true;
        self.sidebar.problem = None;
        self.sidebar.refused = None;
        cx.notify();
        let changing = cx.background_spawn(async move {
            let kept = |(repository, path): &(PathBuf, PathBuf)| {
                orcxide_core::saved_branches(&orcxide_core::Local, repository, path)
            };
            let before = detached.as_ref().map_or_default(kept);
            let head = detached
                .as_ref()
                .and_then(|(_, path)| orcxide_core::detached_head(&orcxide_core::Local, path));
            let (result, notice) = match repositories.change_noting(change) {
                Ok((path, notice)) => (Ok(path), notice),
                Err(why) => (Err(why), None),
            };
            let made = result.as_ref().ok().zip(of_several);
            let folder = made.and_then(|(path, repository)| {
                let listed = repositories.list().into_iter();
                let mut project = listed.filter(|p| p.repository.path == repository);
                let folder = project.next()?.task_folders.remove(path)?;
                Some((repository, path.clone(), folder))
            });
            // A daemon from before this removes without keeping them; where one did, this finds them held.
            if let (Ok(_), Some((repository, path)), Some(head)) = (&result, &detached, &head) {
                let local = &orcxide_core::Local;
                let _ = orcxide_core::keep_detached_head(local, repository, path, head);
            }
            let mut saved = detached.as_ref().map_or_default(kept);
            saved.retain(|branch| !before.contains(branch));
            (result, folder, notice, saved)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (result, folder, notice, saved) = changing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sidebar.busy = false;
                let cancelled = this.drop_pending(pending);
                if let Err(problem) = result.as_ref()
                    && !cancelled
                {
                    this.sidebar.problem = Some(problem.clone().into());
                }
                if let Some((repository, branch)) = leaving.filter(|_| result.is_ok()) {
                    this.say_kept_branch(repository, branch, window, cx);
                }
                this.sidebar.kept.saved.extend(saved);
                if let Some((repository, path, folder)) = folder {
                    this.learn_task_folder(&repository, path, folder);
                }
                if !cancelled {
                    this.say_of_new_base(result.as_ref().ok().cloned(), notice, creating, cx);
                    then(this, result, window, cx);
                }
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ask(
        &mut self,
        question: Question,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                // What went wrong was about what had been typed before.
                if let Some(field) = &mut this.sidebar.field {
                    field.error = None;
                    cx.notify();
                }
                this.complete_path(cx);
            }
            if matches!(event, InputEvent::PressEnter { .. }) {
                if let Some(chosen) = this.sidebar.field.as_ref().and_then(|field| field.chosen) {
                    this.take_completion(chosen, window, cx);
                } else if !this.take_chosen_name(window, cx)
                    && !this.take_emoji(input, None, window, cx)
                {
                    let answer = input.read(cx).value().trim().to_owned();
                    this.answered(&answer, window, cx);
                }
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.sidebar.hidden = false;
        self.sidebar.field = Some(Field {
            question,
            input,
            completions: Vec::new(),
            chosen: None,
            work: None,
            project: None,
            error: None,
            waiting: false,
            _events: events,
        });
        cx.notify();
    }

    /// Offer the directories that the path of a repository being typed can go on to.
    fn complete_path(&mut self, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        // A URL or a name is no path: its field has nothing to go on to.
        let by_name = field
            .project
            .as_ref()
            .is_some_and(|project| project.kind != Kind::Folder);
        if !matches!(field.question, Question::Repository) || by_name {
            return;
        }
        if let Some(input) = self.path_input() {
            self.complete_in(&input, cx);
        }
    }

    /// The field of the dialog that takes a path, or a branch.
    fn path_input(&self) -> Option<Entity<InputState>> {
        let field = self.sidebar.field.as_ref()?;
        if let Some(work) = &field.work {
            return Some(work.branch.clone());
        }
        match &field.project {
            Some(project) if project.kind != Kind::Folder => Some(project.parent.clone()),
            _ => Some(field.input.clone()),
        }
    }

    /// Offer the directories that what is typed in `input` can go on to.
    pub(super) fn complete_in(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        field.completions = completions(input.read(cx).value().as_ref(), home.as_deref());
        field.chosen = None;
        cx.notify();
    }

    /// Put an offered directory in the field, and offer what is in it.
    pub(super) fn take_completion(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = &self.sidebar.field else {
            return;
        };
        let Some(path) = field.completions.get(index).cloned() else {
            return;
        };
        let of_branch = field.work.is_some();
        let Some(input) = self.path_input() else {
            return;
        };
        input.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.focus(window, cx);
        });
        if of_branch {
            self.offer_branches(cx);
        } else {
            self.complete_in(&input, cx);
        }
    }

    /// Move the choice among the offered directories down or up, around the ends.
    pub(super) fn choose_completion(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let count = field.completions.len();
        if count == 0 {
            return;
        }
        field.chosen = Some(match (field.chosen, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        });
        cx.notify();
    }

    /// Ask the desktop for a folder, and add it.
    pub(super) fn browse_repository(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Add").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.folders_picked(paths, window, cx),
                // Closed without a choice: the field stays, to type into.
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    let problem = Some(error.to_string().into());
                    match &mut this.sidebar.field {
                        Some(field) if matches!(field.question, Question::Repository) => {
                            field.error = problem;
                        }
                        _ => this.sidebar.problem = problem,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Add a folder that was chosen apart from the field, which shows it in case it cannot be added.
    pub(super) fn add_repository(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(field) = &self.sidebar.field
            && matches!(field.question, Question::Repository)
        {
            if field.waiting {
                return;
            }
            let shown = path.to_string_lossy().into_owned();
            field
                .input
                .update(cx, |input, cx| input.set_value(shown, window, cx));
        }
        self.admit(path, window, cx);
    }

    /// Say what is known of a workspace that was just made: there is nothing else that was said about it.
    fn describe_new(
        &mut self,
        path: PathBuf,
        details: Details,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if details == Details::default() {
            return;
        }
        let change = Change::Details { path, details };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// Make what a dialog asks for. The dialog stays, with what was typed, until that is done.
    pub(super) fn submit(&mut self, change: Change, window: &Window, cx: &mut Context<Self>) {
        // Pressed again while the setups of its repositories are read or asked about.
        if self.sidebar.before.is_some() {
            return;
        }
        if let Some(change) = self.ask_setups_first(change, window, cx) {
            self.submit_asked(change, window, cx);
        }
    }

    /// [`Self::submit`], once nothing is left to ask before it.
    pub(super) fn submit_asked(&mut self, change: Change, window: &Window, cx: &mut Context<Self>) {
        // The dialog that asks for it, when that is still open.
        let asking = self.sidebar.field.as_mut().and_then(|field| {
            matches!(
                (&field.question, &change),
                (Question::Repository, Change::Add(_))
                    | (Question::Worktree(_), Change::Create { .. })
            )
            .then(|| {
                field.waiting = true;
                field.error = None;
                field.input.clone()
            })
        });
        let created = match &change {
            Change::Create { repository, .. } => Some(repository.clone()),
            _ => None,
        };
        let unnamed = asking.is_some() && self.asks_without_name(cx);
        // The name of the branch and of the directory keep no emoji, so what was typed is kept to show.
        let shown = asking
            .as_ref()
            .map(|input| wanted(input.read(cx).value().trim()).name)
            .filter(|name| has_emoji(name));
        // What was chosen in the dialog about the setup.
        let decision = asking.as_ref().and_then(|_| {
            let work = self.sidebar.field.as_ref()?.work.as_ref()?;
            work.setup.as_ref()?.run
        });
        let waiting = asking.as_ref().and_then(|_| {
            let work = self.sidebar.field.as_ref()?.work.as_ref()?;
            work.setup.as_ref()?.wait_changed()
        });
        let parent = asking.as_ref().and_then(|_| self.sidebar.child_of.clone());
        let link = asking.as_ref().and_then(|_| self.picked_link());
        let comment = asking.as_ref().and_then(|_| self.note(cx));
        let status = asking.as_ref().and(self.sidebar.status_for_new);
        // The dialog stays for another one.
        let more = asking.is_some()
            && (self.sidebar.field.as_ref())
                .and_then(|field| field.work.as_ref())
                .is_some_and(|work| work.more);
        let agent = self.sidebar.agent.clone();
        let mut launch =
            agent.and_then(|name| self.launches().into_iter().find(|l| l.name == name));
        if asking.is_some()
            && let Some(launch) = &mut launch
        {
            launch.prompt = self.first_prompt(cx);
            if let (Some(agent), Some(model)) = (launch.id, self.sidebar.model)
                && !names_a_model(agent, &launch.arguments)
            {
                launch.arguments.extend(model_arguments(agent, model));
            }
        }
        self.change(change, window, cx, move |this, result, window, cx| {
            // It may have been put away meanwhile, and another one opened.
            let asked = this
                .sidebar
                .field
                .as_mut()
                .filter(|field| Some(&field.input) == asking.as_ref());
            let path = match result {
                Ok(path) => path,
                Err(problem) => {
                    // Said where it can be put right, or else at the foot of the sidebar.
                    if let Some(field) = asked {
                        field.waiting = false;
                        field.error = Some(problem.into());
                        this.sidebar.problem = None;
                    }
                    return;
                }
            };
            // Taken before the dialog is closed, which forgets it.
            let returning = (asked.is_some() && created.is_none())
                .then(|| this.sidebar.returning.take())
                .flatten();
            if asked.is_some() && more {
                this.reset_for_next(window, cx);
            } else if asked.is_some() {
                this.sidebar.agent = None;
                this.sidebar.model = None;
                this.close_field(window, cx);
            }
            let details = Details {
                name: shown,
                naming: if unnamed {
                    Naming::FromFirstRequest
                } else {
                    Naming::Kept
                },
                parent,
                comment,
                links: link.clone().into_iter().collect(),
                status: status.unwrap_or_default(),
                ..Details::default()
            };
            this.note_issue(&path, link.as_ref());
            this.describe_new(path.clone(), details, window, cx);
            match created {
                Some(repository) => {
                    this.keep_wait(&repository, waiting, window, cx);
                    this.start_worktree(repository, path, launch, decision, window, cx);
                }
                None => this.show_added(path, returning, window, cx),
            }
        });
    }

    /// Show the project that was added, or go back to what it was added for.
    fn show_added(
        &mut self,
        path: PathBuf,
        returning: Option<Box<super::name_search::Returning>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_workspace(Some(path), window, cx);
        if let Some(returning) = returning {
            self.return_to_workspace(*returning, window, cx);
        }
    }

    pub(super) fn ask_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(
            Question::Repository,
            tr("Path of a repository or a folder"),
            window,
            cx,
        );
        self.ask_project(window, cx);
    }

    pub(super) fn ask_worktree(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            Question::Worktree(repository.clone()),
            tr("Name of the work, or empty (: directories)"),
            window,
            cx,
        );
        self.ask_work(repository, window, cx);
        self.sidebar.child_of = None;
        self.sidebar.status_for_new = None;
        self.sidebar.agent = self.default_agent_name();
    }

    pub(super) fn close_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.field = None;
        self.bots.offer_edit = None;
        self.sidebar.child_of = None;
        self.sidebar.status_for_new = None;
        self.sidebar.preset = None;
        self.sidebar.emoji = EmojiField::default();
        self.sidebar.returning = None;
        if !self.focus_templates(window, cx) {
            self.focus_active(window, cx);
        }
    }

    /// "Cancel" and Escape: an offer that was changed in the dialog is asked about first.
    pub(super) fn leave_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self
            .bots
            .offer_edit
            .as_ref()
            .is_some_and(|edit| edit.opened != self.offer_draft(cx));
        if !changed {
            // While the workspace is being made, leaving the dialog cancels it.
            let waiting = self.sidebar.field.as_ref().filter(|field| field.waiting);
            if let Some(Question::Worktree(repository)) = waiting.map(|field| &field.question) {
                let repository = repository.clone();
                self.cancel_asked(&repository, cx);
            }
            self.close_field(window, cx);
            return;
        }
        let lines = vec![Line::Text(
            tr("Leaving this form will discard your unsaved changes.").to_owned(),
        )];
        let discard = Choice::new("discard-offer", "Discard", true, |this, window, cx| {
            this.close_field(window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Discard unsaved changes?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![discard], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Answer what is asked with what is typed, as the return key does.
    pub(super) fn confirm_field(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(field) = &self.sidebar.field else {
            return;
        };
        let answer = field.input.read(cx).value().trim().to_owned();
        self.answered(&answer, window, cx);
    }

    fn answered(&mut self, answer: &str, window: &Window, cx: &mut Context<Self>) {
        let Some(field) = &self.sidebar.field else {
            return;
        };
        if field.waiting {
            return;
        }
        if matches!(
            field.question,
            Question::Bot
                | Question::ProjectGroup(_)
                | Question::RenameChat(_)
                | Question::Folder(_)
                | Question::Group(_)
                | Question::ThreadName(..)
                | Question::HandOver(_)
                | Question::SendToBot(_)
                | Question::Import
        ) {
            // After what the field still tells of the key: a change of its text would take the error away.
            let (name, question) = (answer.to_owned(), field.question.clone());
            cx.defer_in(window, move |this, window, cx| match question {
                Question::ProjectGroup(naming) => {
                    this.answer_group_name(&naming, &name, window, cx);
                }
                Question::RenameChat(id) => this.rename_chat(&id, &name, window, cx),
                Question::Folder(ask) => this.answer_folder(&ask, &name, window, cx),
                Question::Group(id) => this.answer_group(id, &name, window, cx),
                Question::ThreadName(id, thread) => {
                    this.answer_thread_name(id, thread, &name, window, cx);
                }
                Question::HandOver(path) => this.answer_hand_over(&path, &name, window, cx),
                Question::SendToBot(task) => this.answer_send_to_bot(&task, &name, window, cx),
                Question::Import => this.create_import(&name, window, cx),
                _ => this.create_bot(&name, window, cx),
            });
            return;
        }
        let change = match &field.question {
            Question::Bot
            | Question::ProjectGroup(_)
            | Question::RenameChat(_)
            | Question::Folder(_)
            | Question::Group(_)
            | Question::ThreadName(..)
            | Question::HandOver(_)
            | Question::SendToBot(_)
            | Question::Import => {
                return;
            }
            Question::Repository if answer.is_empty() => return,
            Question::Repository
                if field
                    .project
                    .as_ref()
                    .is_some_and(|project| project.kind != Kind::Folder) =>
            {
                self.make_project(answer.to_owned(), window, cx);
                return;
            }
            Question::Repository => {
                let path = expanded(answer);
                self.admit(path, window, cx);
                return;
            }
            Question::Worktree(repository) => {
                let repository = repository.clone();
                match self.wanted_workspace(answer, cx) {
                    Some(Ok(wanted)) => Change::Create { repository, wanted },
                    Some(Err(problem)) => {
                        if let Some(field) = &mut self.sidebar.field {
                            field.error = Some(problem.into());
                        }
                        cx.notify();
                        return;
                    }
                    None => return,
                }
            }
        };
        // A pull request is fetched first: the workspace starts from it.
        if let Change::Create { repository, wanted } = &change
            && self.fetch_picked(repository, wanted, window, cx)
        {
            return;
        }
        self.submit(change, window, cx);
    }

    #[cfg(test)]
    pub(super) fn create_worktree(
        &mut self,
        repository: PathBuf,
        name: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let change = Change::Create {
            repository: repository.clone(),
            wanted: NewWorktree {
                name,
                ..NewWorktree::default()
            },
        };
        self.change(change, window, cx, |this, result, window, cx| {
            if let Ok(path) = result {
                this.start_worktree(repository, path, None, None, window, cx);
            }
        });
    }

    /// Make the workspace that the start page asks for and start `agent` in it; it takes its name from what is
    /// asked of the agent first.
    pub(super) fn make_for_start(
        &mut self,
        repository: PathBuf,
        wanted: NewWorktree,
        agent: Launch,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let change = Change::Create {
            repository: repository.clone(),
            wanted,
        };
        self.change(change, window, cx, move |this, result, window, cx| {
            if let Ok(path) = result {
                let details = Details {
                    naming: Naming::FromFirstRequest,
                    ..Details::default()
                };
                this.describe_new(path.clone(), details, window, cx);
                this.start_worktree(repository, path, Some(agent), None, window, cx);
            }
        });
    }

    /// Read the commands for a worktree, and then do `then` with them.
    pub(super) fn with_hooks(
        &self,
        repository: PathBuf,
        path: PathBuf,
        window: &Window,
        cx: &Context<Self>,
        then: impl FnOnce(&mut Self, Result<Hooks, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let repositories = self.backend.repositories();
        let reading = cx.background_spawn(async move { repositories.hooks(repository, path) });
        cx.spawn_in(window, async move |this, cx| {
            let hooks = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                then(this, hooks, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Show a new worktree, and run what its repository asks for if the user accepted that.
    pub(super) fn start_worktree(
        &self,
        repository: PathBuf,
        path: PathBuf,
        agent: Option<Launch>,
        setup: Option<bool>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let made = path.clone();
        let companions = if setup == Some(false) {
            Vec::new()
        } else {
            self.companion_setups(&path)
        };
        // Without a choice the policy of the project decides, and one that asks has the question below.
        let setup = setup.or_else(|| usual(self.setup_policy(&repository)));
        let mut agent = agent;
        self.with_hooks(
            repository.clone(),
            path.clone(),
            window,
            cx,
            move |this, hooks, window, cx| {
                let issue = this.sidebar.issue.take_if(|issue| issue.is_at(&made));
                let commands = hooks.as_ref().ok().filter(|_| issue.is_some()).cloned();
                match hooks {
                    Ok(mut hooks) if setup == Some(false) => {
                        // Skipped: the default tabs without a command still open.
                        hooks.setup = None;
                        hooks.tabs.retain(|tab| tab.command.is_none());
                        this.run_hooks(&repository, path, &hooks, window, cx);
                    }
                    Ok(hooks) if hooks.trusted && setup == Some(true) => {
                        if agent.is_some() && hooks.agent_waits_for_setup && hooks.setup.is_some() {
                            this.sidebar.after_setup = this.setup_marker();
                        }
                        this.run_hooks(&repository, path, &hooks, window, cx);
                    }
                    Ok(hooks) => {
                        this.show_workspace(Some(path.clone()), window, cx);
                        if !hooks.commands().is_empty() {
                            let waits = hooks.agent_waits_for_setup && hooks.setup.is_some();
                            this.sidebar.prompt = Some(Prompt {
                                agent: agent.take_if(|_| waits).map(Box::new),
                                repository: repository.clone(),
                                path,
                                hooks,
                                purpose: Purpose::Start,
                                host: None,
                            });
                        }
                    }
                    Err(problem) => {
                        this.show_workspace(Some(path), window, cx);
                        this.sidebar.problem = Some(problem.into());
                    }
                }
                if let Some(agent) = agent {
                    this.start_agent(agent, window, cx);
                }
                this.sidebar.after_setup = None;
                if let (Some(issue), Some(hooks)) = (issue, commands) {
                    this.run_issue_command(&repository, issue, &hooks, window, cx);
                }
                // What could not be done when its task folder was made.
                if let Some(warning) = this.task_folder(&made).and_then(|f| f.warning.clone()) {
                    this.sidebar.problem = Some(warning.into());
                }
                this.sidebar.companions = companions;
                this.next_companion(window, cx);
            },
        );
    }

    /// A terminal that runs `script` of a repository in a worktree, and stays with a shell when it ends.
    pub(super) fn script_tab(
        &self,
        repository: &Path,
        path: &Path,
        flags: &str,
        script: &str,
    ) -> SpawnOptions {
        self.marked_script_tab(repository, path, flags, script, None)
    }

    /// [`Self::script_tab`], saying in `marker` how the script ended.
    fn marked_script_tab(
        &self,
        repository: &Path,
        path: &Path,
        flags: &str,
        script: &str,
        marker: Option<&Path>,
    ) -> SpawnOptions {
        let shell = self.shell.clone().unwrap_or_else(|| {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned());
            (shell, vec!["-l".to_owned()])
        });
        let wrapper = format!(
            "script=$1; marker=$2; shift 2; bash {flags} -c \"$script\"; status=$?; \
             [ -z \"$marker\" ] || {{ printf %s \"$status\" > \"$marker.tmp\" && mv \"$marker.tmp\" \"$marker\"; }}; \
             echo \"[exited with $status]\"; exec \"$@\""
        );
        let mut arguments: Vec<String> = environment(repository, path)
            .iter()
            .map(|(name, value)| format!("{name}={}", value.to_string_lossy()))
            .collect();
        arguments.extend(["bash".to_owned(), "-c".to_owned(), wrapper]);
        let marker = marker.map_or_default(|m| m.to_string_lossy().into_owned());
        arguments.extend(["orcxide".to_owned(), script.to_owned(), marker, shell.0]);
        arguments.extend(shell.1);
        SpawnOptions {
            environment: Vec::new(),
            command: Some(("env".to_owned(), arguments)),
            working_directory: Some(path.to_owned()),
        }
    }

    fn run_step(
        &mut self,
        repository: &Path,
        path: PathBuf,
        step: Step,
        hooks: &Hooks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(script) = hooks.script(step) else {
            return;
        };
        let options = self.script_tab(repository, &path, "-e", script);
        self.active = self.workspace_of(Some(path));
        self.open_tab(options, None, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(step_name(step).to_owned());
        }
        self.remember();
    }

    /// Suspend or resume the environment of a worktree, once the user accepted the script for it.
    pub(super) fn environment_step(
        &self,
        repository: PathBuf,
        path: PathBuf,
        step: Step,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.with_hooks(
            repository.clone(),
            path.clone(),
            window,
            cx,
            move |this, hooks, window, cx| match hooks {
                Ok(hooks) if hooks.trusted => {
                    this.run_step(&repository, path, step, &hooks, window, cx);
                }
                Ok(hooks) if hooks.script(step).is_some() => {
                    this.sidebar.prompt = Some(Prompt {
                        repository,
                        agent: None,
                        path,
                        hooks,
                        purpose: Purpose::Environment(step),
                        host: None,
                    });
                }
                Ok(_) => {}
                Err(problem) => this.sidebar.problem = Some(problem.into()),
            },
        );
    }

    /// A tab for the setup script and one for each default tab. Each stays open with a shell when its command ends.
    fn run_hooks(
        &mut self,
        repository: &Path,
        path: PathBuf,
        hooks: &Hooks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = self.workspace_of(Some(path.clone()));
        let run = |flags: &str, script: &str| self.script_tab(repository, &path, flags, script);
        let mut tabs = Vec::new();
        if let Some(setup) = &hooks.setup {
            let marker = self.sidebar.after_setup.as_deref();
            let options = self.marked_script_tab(repository, &path, "-e", setup, marker);
            tabs.push((Some(tr("Setup").to_owned()), options, None));
        }
        for tab in &hooks.tabs {
            let options = tab.command.as_ref().map_or_else(
                || SpawnOptions {
                    environment: Vec::new(),
                    working_directory: Some(path.clone()),
                    ..self.new_shell()
                },
                |command| run("", command),
            );
            tabs.push((tab.title.clone(), options, tab.color.clone()));
        }
        if tabs.is_empty() {
            self.show_workspace(Some(path), window, cx);
            return;
        }
        for (name, options, color) in tabs {
            self.open_tab(options, None, window, cx);
            if let Some(tab) = self.tab_mut() {
                tab.name = name;
                tab.color = color;
            }
        }
        self.remember();
    }

    /// The commands of a repository on a host that are asked about.
    #[cfg(test)]
    pub(super) fn host_commands_asked(&self) -> Option<String> {
        let prompt = self.sidebar.prompt.as_ref()?;
        prompt.host.as_ref()?;
        Some(prompt.hooks.commands())
    }

    /// Ask whether the commands of a repository on a host, kept under `key`, may run.
    pub(super) fn ask_host_commands(
        &mut self,
        key: PathBuf,
        path: PathBuf,
        hooks: Hooks,
        removal: Option<Removal>,
        host: HostAsked,
    ) {
        self.sidebar.prompt = Some(Prompt {
            agent: None,
            repository: key,
            path,
            hooks,
            purpose: removal.map_or(Purpose::Start, Purpose::Removal),
            host: Some(host),
        });
    }

    /// The user's answer to the prompt: run the commands, or go on without them.
    pub(super) fn answer_prompt(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.sidebar.prompt.take() else {
            return;
        };
        // Skipping the setup of a new workspace skips that of all of its checkouts.
        if !run && matches!(prompt.purpose, Purpose::Start) {
            self.sidebar.companions.clear();
        }
        self.focus_active(window, cx);
        cx.notify();
        if matches!(prompt.purpose, Purpose::Before) {
            self.answer_setup_before(prompt, run, window, cx);
            return;
        }
        let Prompt {
            repository,
            path,
            hooks,
            purpose,
            host,
            agent,
        } = prompt;
        if let Some(host) = host {
            self.answer_host_commands(host, path, hooks, run, window, cx);
            return;
        }
        if !run {
            // There is no setup to wait for.
            if let Some(agent) = agent {
                self.show_workspace(Some(path.clone()), window, cx);
                self.start_agent(*agent, window, cx);
            }
            if matches!(purpose, Purpose::Companion { .. }) {
                self.next_companion(window, cx);
            }
            if let Purpose::Removal(how) = purpose {
                let how = Removal {
                    skip_archive: true,
                    ..how
                };
                self.remove_now(repository, path, how, window, cx);
            }
            return;
        }
        let change = Change::Accept {
            repository: repository.clone(),
            commands: hooks.commands(),
        };
        self.change(change, window, cx, move |this, result, window, cx| {
            if result.is_err() {
                return;
            }
            match purpose {
                Purpose::Start => {
                    if agent.is_some() {
                        this.sidebar.after_setup = this.setup_marker();
                    }
                    this.run_hooks(&repository, path, &hooks, window, cx);
                    if let Some(agent) = agent {
                        this.start_agent(*agent, window, cx);
                        this.sidebar.after_setup = None;
                    }
                    this.next_companion(window, cx);
                }
                Purpose::Companion { workspace, setup } => {
                    this.run_companion_setup(&repository, &workspace, &path, &setup, window, cx);
                    this.next_companion(window, cx);
                }
                Purpose::Environment(step) => {
                    this.run_step(&repository, path, step, &hooks, window, cx);
                }
                Purpose::Removal(how) => {
                    this.remove_now(repository, path, how, window, cx);
                }
                // Answered above.
                Purpose::Before => {}
            }
        });
    }

    /// Close the terminals of a worktree and remove it, once the user agreed. Without `force` or `discard`, one with
    /// uncommitted changes stays.
    pub(super) fn remove_worktree(
        &self,
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.with_hooks(
            repository.clone(),
            path.clone(),
            window,
            cx,
            move |this, hooks, window, cx| match hooks {
                Ok(hooks) if hooks.archive.is_some() && !hooks.trusted => {
                    this.sidebar.prompt = Some(Prompt {
                        repository,
                        agent: None,
                        path,
                        hooks,
                        purpose: Purpose::Removal(how),
                        host: None,
                    });
                }
                // When they cannot be read, the removal says why.
                _ => this.remove_now(repository, path, how, window, cx),
            },
        );
    }

    fn remove_now(
        &mut self,
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // Text typed in another window since the question was asked.
        if self.refuses_unsaved(std::slice::from_ref(&path), cx) {
            return;
        }
        let how = Removal {
            delete_branch: true,
            ..how
        };
        let change = Change::Remove {
            repository: repository.clone(),
            path: path.clone(),
            how,
        };
        self.change(change, window, cx, move |this, result, window, cx| {
            if result.is_ok() {
                this.delete_doomed_chats(&path, cx);
                this.drop_workspace(&path, window, cx);
            } else if !how.force {
                this.sidebar.refused = Some((repository, path, how.skip_archive));
            }
        });
    }

    /// End the terminals of a workspace that is gone.
    pub(super) fn drop_workspace(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_elsewhere(path, cx);
        let Some(at) = self
            .workspaces
            .iter()
            .position(|w| w.path.as_deref() == Some(path))
        else {
            return;
        };
        let shown = self.active;
        // Elsewhere first, so that the window does not end with the last tab of the one that goes.
        if shown == at {
            let elsewhere = self
                .workspaces
                .iter()
                .enumerate()
                .position(|(i, w)| i != at && !w.tabs.is_empty());
            match elsewhere {
                Some(other) => self.active = other,
                // A window beside the main one goes with its last terminal instead: the first workspace, of no
                // repository, is always there.
                None if self.is_secondary() => self.active = 0,
                // Of that one the landing page is shown, when it has nothing open.
                None => self.enter_workspace(None),
            }
        }
        let panes: Vec<_> = self.workspaces[at]
            .tabs
            .iter()
            .flat_map(|tab| tab.layout.panes())
            .collect();
        self.end_sessions(self.sessions_in(&panes));
        for pane in panes {
            self.close_pane(pane, window, cx);
        }
        self.workspaces.remove(at);
        if self.active > at {
            self.active -= 1;
        }
        // Its notes went with it.
        self.forget_notes(&self.start_directory(path), cx);
        // The files of it that were open are gone with it. Another file that had its tab there moves here.
        self.drop_files(|file| file.path.starts_with(path), cx);
        let here = self.workspace().path.clone();
        for file in &mut self.files {
            if file.workspace.as_deref() == Some(path) {
                file.workspace.clone_from(&here);
            }
        }
        self.focus_active(window, cx);
        // What is beside the panes was of the one that went.
        if shown == at {
            self.refresh_side(window, cx);
            self.ready_views(window, cx);
        }
    }

    /// A row for each repository and each of its worktrees.
    /// Back and forward among the workspaces that were shown.
    fn history_row(&self, cx: &Context<Self>) -> Div {
        let arrow = |id: &'static str, icon, step| {
            small((id, 0_usize), icon)
                .when(!self.can_go(step), |arrow| arrow.opacity(0.3))
                .on_click(cx.listener(move |this, _, window, cx| this.go(step, window, cx)))
        };
        div()
            .flex()
            .flex_none()
            .justify_end()
            .px_2()
            .child(arrow("go-back", IconName::ArrowLeft, -1))
            .child(arrow("go-forward", IconName::ArrowRight, 1))
    }

    /// The rows of the list, and which of them is of the workspace that is shown.
    fn rows(&self, cx: &Context<Self>) -> (Vec<AnyElement>, Option<usize>) {
        // The landing page is of no workspace.
        let active = self.workspace().path.as_ref();
        let active = active.filter(|_| !self.nothing_here());
        let projects = &self.sidebar.projects;
        let folded = &self.kept.view.list.folded;
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut shown_at = None;
        // The group of projects whose heading was drawn last.
        let mut heading: Option<String> = None;
        let mut by_project = false;
        for mut group in self.groups(cx) {
            by_project |= matches!(group.head, Head::Project(_));
            // A window beside the main one lists what is in it.
            if self.is_secondary() {
                group.entries = pruned(&group.entries, |e| {
                    self.holds(Some(&projects[e.project].worktrees[e.place].path))
                });
                if group.entries.is_empty() {
                    continue;
                }
            }
            if let Head::Project(number) = group.head
                && let Some(of) = self.group_of_project(number)
            {
                let folded_away = folded.contains(&fold_key(&of.id));
                if heading.as_ref() != Some(&of.id) {
                    rows.push(self.project_group_row(of, folded_away, cx));
                    heading = Some(of.id.clone());
                }
                if folded_away {
                    continue;
                }
            }
            let key = group.head.key(projects);
            let closed = folded.contains(&key);
            match group.head {
                Head::Project(number) => rows.push(self.project_row(number, closed, cx)),
                Head::All => {}
                Head::Pinned | Head::Status(_) | Head::Pr(_) => {
                    rows.push(Self::group_row(
                        group.head,
                        key,
                        group.entries.len(),
                        closed,
                        &self.prefs.board,
                        cx,
                    ));
                }
            }
            if closed {
                continue;
            }
            if let Head::Project(number) = group.head {
                rows.extend(self.outside_notice(number, cx));
            }
            let nested_closed = |e: Entry| {
                let path = &projects[e.project].worktrees[e.place].path;
                e.children > 0 && folded.contains(&lineage_key(path))
            };
            for entry in unfolded(&group.entries, nested_closed) {
                let shown = active == Some(&projects[entry.project].worktrees[entry.place].path);
                shown_at = shown.then_some(rows.len()).or(shown_at);
                rows.push(self.workspace_row(entry, group.head, shown, cx));
            }
            if let Head::Project(number) = group.head {
                rows.extend(self.host_rows_of_project(number, cx));
                rows.extend(self.pending_rows(Some(&projects[number].repository.path), cx));
            }
        }
        // A list that is not grouped by project has them at its end.
        if !by_project {
            rows.extend(self.pending_rows(None, cx));
        }
        (rows, shown_at)
    }

    /// The heading of the pinned workspaces or of a status, which folds them away.
    fn group_row(
        head: Head,
        key: String,
        count: usize,
        closed: bool,
        board: &BoardConfig,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = match head {
            Head::Status(status) => board.name_of(status),
            Head::Pr(group) => tr(group.name()).to_owned(),
            _ => tr("Pinned").to_owned(),
        };
        let selector = key.clone();
        div()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || format!("group-{selector}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .cursor_pointer()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(fold_mark(closed))
            .child(label)
            .child(div().opacity(0.6).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(key.clone(), cx)))
            .into_any_element()
    }

    /// The button of a row that removes its workspace.
    pub(super) fn remove_button(
        id: usize,
        repository: PathBuf,
        path: PathBuf,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        small(("remove", id), IconName::X)
            .text_color(cx.theme().muted_foreground)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.ask_removal(
                    repository.clone(),
                    path.clone(),
                    Removal::default(),
                    window,
                    cx,
                );
            }))
    }

    /// What a right click on the row of a workspace offers.
    pub(super) fn row_menu(
        path: PathBuf,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let workbench = cx.weak_entity();
        move |menu, window, cx| {
            if Self::picked_with_workspace(&workbench, &path, cx) {
                Self::workspaces_menu(&workbench, menu, window, cx)
            } else {
                Self::workspace_menu(&workbench, &path, true, menu, window, cx)
            }
        }
    }

    pub(super) fn sidebar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.sidebar.hidden {
            return None;
        }
        let projects = self.sections().projects;
        let unified = self.unified();
        let (rows, shown_at) = if unified {
            (self.unified_rows(cx), None)
        } else if projects {
            self.rows(cx)
        } else {
            (Vec::new(), None)
        };
        self.sidebar
            .follow(self.workspace().path.as_ref(), shown_at);
        // Without the projects, the threads take what is left of the sidebar.
        let bots_open = self.sections().bots && !self.bots.folded;
        let threads_fill = !(projects || bots_open);
        Some(
            div()
                .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                    this.drop_folder(dropped.paths(), window, cx);
                }))
                .w(px(f32::from(self.kept.view.sidebar_width)))
                .relative()
                .when_some(self.prefs.tint, |sidebar, (tint, strength)| {
                    sidebar.bg(crate::look::tinted(tint, strength, cx))
                })
                // A press anywhere else lets go of the picked rows.
                .on_mouse_down_out(cx.listener(Self::pressed_outside_sidebar))
                .on_drag_move(cx.listener(Self::drag_sidebar_width))
                .on_drag_move(cx.listener(Self::drag_threads_height))
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .py_1p5()
                .text_sm()
                .overflow_hidden()
                .child(self.history_row(cx))
                .child(Self::search_box(cx))
                .children(self.dashboard_entry(cx))
                .children(self.checklist_entry(cx))
                .children(self.bots_section(cx))
                .children(unified.then(|| Self::unified_bar(cx)))
                .children(projects.then(|| self.projects_heading(cx)))
                // Only the list scrolls: what is above it and below it stays in place.
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .map(|frame| {
                            if threads_fill && self.sections().threads && !unified {
                                frame.flex_none()
                            } else {
                                frame.flex_1()
                            }
                        })
                        .on_scroll(cx.listener(|this, event, _, cx| this.list_wheeled(event, cx)))
                        .child(
                            self.worktree_list_keys(
                                div()
                                    .id("sidebar-list")
                                    .flex()
                                    .flex_col()
                                    .map(|list| {
                                        if threads_fill && self.sections().threads && !unified {
                                            list.flex_none()
                                        } else {
                                            list.flex_1()
                                        }
                                    })
                                    .min_h_0()
                                    .gap_1()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.sidebar.scroll)
                                    .children(rows)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_none()
                                            .gap_1()
                                            .children(self.host_rows(cx)),
                                    ),
                                cx,
                            ),
                        )
                        .children(self.jump_to_top_button(cx)),
                )
                .children(projects.then(|| self.hidden_notice(cx)).flatten())
                .children(projects.then(|| self.hidden_projects(cx)).flatten())
                .children(self.threads_section(threads_fill, cx).filter(|_| !unified))
                .children(self.setup_prompt_card(cx))
                // The landing page has it in the middle.
                .children(self.preflight_card(cx).filter(|_| !self.nothing_here()))
                .children(self.daemon_banners(cx))
                .children(self.sidebar_notes(cx).into_iter().flatten())
                .child(super::view::left_handle(cx)),
        )
    }

    /// What is under way, what went wrong, and what can be done about a removal that was refused.
    fn sidebar_notes(&self, cx: &Context<Self>) -> [Option<AnyElement>; 3] {
        // A workspace that is being made has a row of its own.
        let busy = (self.sidebar.busy && self.sidebar.pending.is_empty())
            .then(|| div().px_2().child(tr("Working…")).into_any_element());
        let problem = self.sidebar.problem.clone().map(|problem| {
            let again = self.sidebar.retries_hooks().then(|| {
                div()
                    .id("hooks-again")
                    .debug_selector(|| "hooks-again".to_owned())
                    .cursor_pointer()
                    .underline()
                    .child(tr("Try again"))
                    .on_click(cx.listener(|this, _, _, cx| this.retry_hooks(cx)))
            });
            div()
                .px_2()
                .child(problem)
                .children(again)
                .into_any_element()
        });
        let refused = self
            .sidebar
            .refused
            .clone()
            .map(|(repository, path, skip)| {
                div()
                    .id("force")
                    .px_2()
                    .child(tr("Remove anyway, losing what is not committed"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let how = Removal {
                            force: true,
                            skip_archive: skip,
                            ..Removal::default()
                        };
                        this.ask_removal(repository.clone(), path.clone(), how, window, cx);
                    }))
                    .into_any_element()
            });
        [busy, problem, refused]
    }

    /// A folder that is let go over the sidebar becomes a project, one at a time, as in Orca.
    pub(super) fn drop_folder(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match paths {
            [] => return,
            [folder] if folder.is_dir() => self.add_repository(folder.clone(), window, cx),
            [_] => self
                .sidebar
                .report(tr("Drop a folder to add it as a project.").to_owned()),
            _ => self
                .sidebar
                .report(tr("Drop one folder at a time.").to_owned()),
        }
        cx.notify();
    }

    /// Opens the list to jump with, which searches.
    fn search_box(cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("search")
            .debug_selector(|| "search".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h_8()
            .mx_2()
            .px_2()
            .rounded_lg()
            .bg(cx.theme().sidebar_accent)
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .child(Icon::new(IconName::Search).size_4())
            .child(tr("Search"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_palette(Kind_::Jump, window, cx);
            }))
    }

    fn projects_heading(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        // Shown while the pointer is on the heading. It keeps its place, so that nothing shifts then.
        let collapse = self.projects_collapsed(cx).map(|all| {
            let (icon, label) = if all {
                (IconName::ChevronsUpDown, "Expand all projects")
            } else {
                (IconName::ChevronsDownUp, "Collapse all projects")
            };
            div()
                .debug_selector(|| "collapse-all-projects".to_owned())
                .invisible()
                .group_hover("projects-heading", Styled::visible)
                .child(
                    Button::new("collapse-all-projects")
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .tooltip_with_action(tr(label), &CollapseProjects, Some(super::CONTEXT))
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_projects(cx))),
                )
        });
        // Over the list, right under the heading, without moving it.
        let panel = (self.project_filter_panel(cx))
            .map(|panel| deferred(anchored().snap_to_window().child(panel)).with_priority(1));
        let heading = div()
            .id("projects-heading")
            .group("projects-heading")
            .debug_selector(|| "projects-heading".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Projects")),
            )
            .children(collapse)
            .child(self.options_button(cx))
            .child(
                small("cleanup-worktrees", IconName::BrushCleaning)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_cleanup(window, cx))),
            )
            .child(
                small("add-repository", IconName::Plus)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_repository(window, cx))),
            )
            .context_menu(move |menu, window, cx| {
                Self::heading_menu(&workbench, Section::Projects, menu, window, cx)
            });
        div().flex_none().child(heading).children(panel)
    }

    pub(super) fn prompt(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let prompt = self.sidebar.prompt.as_ref()?;
        let (run, skip) = match prompt.purpose {
            Purpose::Start
            | Purpose::Companion { .. }
            | Purpose::Environment(_)
            | Purpose::Before => (tr("Run"), tr("Do not run")),
            Purpose::Removal(_) => (tr("Run and remove"), tr("Remove without running")),
        };
        Some(
            div()
                .id("prompt")
                .flex()
                .flex_col()
                .gap_3()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    // Put away, and nothing is run or removed.
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.sidebar.prompt = None;
                        this.focus_active(window, cx);
                        cx.notify();
                    }
                }))
                .child(tr("orca.yaml of this repository wants to run:"))
                .child(
                    div()
                        .id("commands")
                        .max_h_64()
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .children(
                            prompt
                                .hooks
                                .commands()
                                .lines()
                                .map(|line| div().child(line.to_owned())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("skip", skip, false, cx).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.answer_prompt(false, window, cx);
                            },
                        )))
                        .child(button("run", run, true, cx).on_click(
                            cx.listener(|this, _, window, cx| this.answer_prompt(true, window, cx)),
                        )),
                )
                .into_any_element(),
        )
    }

    pub(super) fn project_row(
        &self,
        number: usize,
        closed: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let project = &self.sidebar.projects[number];
        let key = Head::Project(number).key(&self.sidebar.projects);
        let repository = project.repository.path.clone();
        let forgotten = project.repository.path.clone();
        let new_worktree = Some({
            small(("new-worktree", number), IconName::Plus)
                .debug_selector(move || format!("new-worktree-{number}"))
                .relative()
                .children((number == 0).then(|| self.tour_anchor(TourTarget::NewWorktree)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Not also a click on the heading, which folds the project.
                    cx.stop_propagation();
                    this.start_workspace(repository.clone(), window, cx);
                }))
        });

        let forget = small(("forget", number), IconName::Minus).on_click(cx.listener(
            move |this, _, window, cx| {
                cx.stop_propagation();
                this.ask_to_remove_project(forgotten.clone(), window, cx);
            },
        ));
        let buttons = div()
            .flex()
            .gap_1()
            .text_color(cx.theme().muted_foreground)
            .children(new_worktree)
            .child(forget);
        let workbench = cx.weak_entity();
        let (path, folder) = (project.repository.path.clone(), project.repository.folder);
        let row = div()
            .id(("project", number))
            .debug_selector(move || format!("project-{number}"))
            .flex()
            .flex_col()
            .flex_none()
            .px_4()
            .pt_2()
            // Indented under the heading of its group.
            .when(self.group_of_project(number).is_some(), Styled::pl_6)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .id(("fold", number))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        // With Alt, every project is folded or opened, as in Orca.
                        if event.modifiers().alt {
                            this.collapse_projects(cx);
                        } else {
                            this.toggle_fold(key.clone(), cx);
                        }
                    }))
                    .when(closed, |heading| heading.child(fold_mark(true)))
                    .child(super::project_icon::project_badge(
                        number,
                        &project.repository,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(project.repository.name.clone()),
                    )
                    .child(buttons),
            )
            .children(project.problem.clone());
        self.draggable_project(row, &project.repository.path, cx)
            .context_menu(move |menu, window, cx| {
                Self::project_menu(&workbench, &path, folder, menu, window, cx)
            })
            .into_any_element()
    }
}

/// The mark of a group that is folded or open.
pub(super) fn fold_mark(closed: bool) -> Icon {
    let mark = if closed {
        IconName::ChevronRight
    } else {
        IconName::ChevronDown
    };
    Icon::new(mark).size_3()
}

/// How many directories are offered at most: the list is under the field, in a dialog.
const OFFERED: usize = 8;

/// The directories that `typed` can go on to, each written the way it was typed and ending in `/`. Hidden ones are
/// offered once their `.` is typed.
fn completions(typed: &str, home: Option<&Path>) -> Vec<String> {
    if typed == "~" {
        return vec!["~/".to_owned()];
    }
    let Some(slash) = typed.rfind('/') else {
        return Vec::new();
    };
    let (parent, start) = typed.split_at(slash + 1);
    let directory = match (parent.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(parent),
    };
    if !directory.is_absolute() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.starts_with(start) && (start.starts_with('.') || !name.starts_with('.'))
        })
        .collect();
    found.sort();
    found.truncate(OFFERED);
    found
        .into_iter()
        .map(|name| format!("{parent}{name}/"))
        .collect()
}

/// A button of the size of a line.
pub(super) fn small(id: impl Into<ElementId>, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size_5()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .cursor_pointer()
        .child(Icon::new(icon).size_3p5())
}

/// The first two letters of a repository or a bot on a color of its own.
pub(super) fn badge(name: &str) -> Div {
    let letters: String = name.chars().take(2).flat_map(char::to_uppercase).collect();
    badge_of(name, letters)
}

/// The badge with `letters` on the color that `name` gives.
pub(super) fn badge_of(name: &str, letters: String) -> Div {
    let hue = name
        .bytes()
        .fold(0_u8, |sum, byte| sum.wrapping_mul(31) ^ byte);
    let hue = f32::from(hue) / 256.;
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .bg(hsla(hue, 0.6, 0.88, 1.))
        .text_color(hsla(hue, 0.6, 0.28, 1.))
        .child(letters)
}

/// The picture of a bot, or else the badge of its name.
pub(super) fn avatar(bot: &orcxide_core::Bot) -> Div {
    avatar_of(bot, px(16.))
}

/// [`avatar`] as large as `size`.
pub(super) fn avatar_of(bot: &orcxide_core::Bot, size: Pixels) -> Div {
    let large = size > px(16.);
    let Some(picture) = bot.picture.clone() else {
        return badge(&bot.name)
            .size(size)
            .when(large, |badge| badge.text_sm().rounded_md());
    };
    div()
        .size(size)
        .flex_none()
        .rounded_sm()
        .when(large, Styled::rounded_md)
        .overflow_hidden()
        .child(img(picture).size_full().object_fit(ObjectFit::Cover))
}

/// `name`, or `name: directory directory` for a sparse checkout.
pub(super) fn wanted(answer: &str) -> NewWorktree {
    let (name, directories) = answer.split_once(':').unwrap_or((answer, ""));
    NewWorktree {
        name: name.trim().to_owned(),
        sparse: directories
            .split_whitespace()
            .map(|d| d.trim_end_matches('/').to_owned())
            .collect(),
        ..NewWorktree::default()
    }
}

/// `~` as the shell reads it.
pub fn expanded(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// The name of the tab that runs a step.
pub(super) fn step_name(step: Step) -> &'static str {
    match step {
        Step::Suspend => tr("Suspend environment"),
        Step::Resume => tr("Resume environment"),
    }
}

#[cfg(test)]
mod tests {
    use super::{completions, wanted};

    #[test]
    fn a_typed_path_is_completed_with_directories() {
        let home = std::env::temp_dir().join(format!("orcxide-complete-{}", std::process::id()));
        for name in ["work", "words", ".wide", "other"] {
            std::fs::create_dir_all(home.join(name)).expect("directory");
        }
        std::fs::write(home.join("wood"), "").expect("file");
        let offered = |typed: &str| completions(typed, Some(&home));
        assert_eq!(offered("~/wo"), ["~/words/", "~/work/"]);
        assert_eq!(offered("~/.w"), ["~/.wide/"]);
        assert_eq!(offered("~/"), ["~/other/", "~/words/", "~/work/"]);
        let typed = format!("{}/oth", home.display());
        assert_eq!(offered(&typed), [format!("{}/other/", home.display())]);
        assert_eq!(offered("~"), ["~/"]);
        assert_eq!(offered("wo"), Vec::<String>::new());
        assert_eq!(offered("relative/wo"), Vec::<String>::new());
        std::fs::remove_dir_all(home).expect("removed");
    }

    #[test]
    fn directories_after_a_colon_make_a_sparse_checkout() {
        assert_eq!(wanted("fix it").name, "fix it");
        assert_eq!(wanted("fix it").sparse.len(), 0);
        let sparse = wanted("fix: docs/ src/ui");
        assert_eq!(sparse.name, "fix");
        assert_eq!(sparse.sparse, ["docs", "src/ui"]);
    }
}
