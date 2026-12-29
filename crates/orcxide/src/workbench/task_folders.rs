// Workspaces of projects with several repositories follow Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7468:
//   src/renderer/src/components/new-workspace/branch-selection/ComposerMemberBaseBranchesSection.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/delete-worktree-dialog-copy.ts
//   src/main/runtime/workspaces/spawn-cwd.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the window does for a task folder: it starts things at its root, offers its repositories when a workspace is
//! made, and asks before all of its checkouts are removed.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::*;
use orcxide_core::{
    Changes, ChatWithin, CommandSource, Loss, NewWorktree, Removal, Repository, TaskFolder,
    brought_setup, loss, member_losses,
};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::removal::{chat_lines, found_lines};
use super::sidebar::{Field, Prompt, Purpose};
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// A repository that a new workspace can have.
struct Row {
    path: PathBuf,
    name: String,
    /// Where its branch starts from; empty for what is set for it.
    base: Entity<InputState>,
    included: bool,
    /// The repository the workspace is made from, which cannot be left out.
    anchor: bool,
}

/// Another checkout of a task folder, for its setup script.
pub(super) struct Companion {
    workspace: PathBuf,
    name: String,
    source: PathBuf,
    checkout: PathBuf,
}

/// A workspace that waits to be made until the setups of its other repositories are answered for.
pub(super) struct Before {
    change: Change,
    /// Those that have still to be asked about.
    left: Vec<Prompt>,
}

/// The section of the dialog of a new workspace that names the repositories of the project.
#[derive(Default)]
pub(super) struct MemberChoice {
    rows: Vec<Row>,
    open: bool,
}

/// The repositories of `project`, the one it is first: path, name, what an empty base stands for.
fn repositories_of(project: &Repository) -> Vec<(PathBuf, String, String)> {
    let members = &project.settings.members;
    let others = members.iter().filter(|m| m.path != project.path).count();
    if others == 0 {
        return Vec::new();
    }
    let hint = |base: Option<&str>, remote: Option<&str>| match (base, remote) {
        (Some(base), Some(remote)) if !base.contains('/') => format!("{remote}/{base}"),
        (Some(base), _) => base.to_owned(),
        (None, Some(remote)) => format!("{remote}/HEAD"),
        (None, None) => tr("Default").to_owned(),
    };
    let mut found: Vec<(PathBuf, String, String)> = members
        .iter()
        .filter(|member| !member.folder)
        .map(|member| {
            let hint = hint(member.base.as_deref(), member.remote.as_deref());
            (member.path.clone(), member.name.clone(), hint)
        })
        .collect();
    if !project.folder {
        let at = found.iter().position(|(path, ..)| *path == project.path);
        let anchor = at.map_or_else(
            || {
                let hint = hint(project.settings.base.as_deref(), None);
                (project.path.clone(), project.name.clone(), hint)
            },
            |at| found.remove(at),
        );
        found.insert(0, anchor);
    }
    found
}

impl MemberChoice {
    pub(super) fn new(
        project: Option<&Repository>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let found = project.map_or_default(repositories_of);
        let anchor = project.filter(|p| !p.folder).map(|p| p.path.clone());
        let rows = found
            .into_iter()
            .map(|(path, name, hint)| Row {
                anchor: anchor.as_ref() == Some(&path),
                base: cx.new(|cx| InputState::new(window, cx).placeholder(hint)),
                path,
                name,
                included: true,
            })
            .collect();
        Self { rows, open: false }
    }

    /// Say in what is asked for which repositories were left out, and which bases were typed.
    pub(super) fn fill(&self, wanted: &mut NewWorktree, cx: &App) {
        if self.rows.iter().any(|row| !row.included) {
            let kept = self.rows.iter().filter(|row| row.included);
            wanted.members = Some(kept.map(|row| row.path.clone()).collect());
        }
        for row in self.rows.iter().filter(|row| row.included) {
            let base = row.base.read(cx).value().trim().to_owned();
            if !base.is_empty() {
                wanted.member_bases.insert(row.path.clone(), base);
            }
        }
    }
}

impl Workbench {
    /// The workspace whose task folder has `checkout` as another of its repositories.
    pub(super) fn task_folder_of_checkout(&self, checkout: &Path) -> Option<PathBuf> {
        let mut folders = self.sidebar.projects.iter().flat_map(|p| &p.task_folders);
        folders.find_map(|(workspace, folder)| {
            let other = workspace != checkout;
            let mut repositories = folder.repositories();
            (other && repositories.any(|m| m.checkout == checkout)).then(|| workspace.clone())
        })
    }

    /// The task folder that the workspace at `path` is.
    pub(super) fn task_folder(&self, path: &Path) -> Option<&TaskFolder> {
        let mut projects = self.sidebar.projects.iter();
        projects.find_map(|project| project.task_folders.get(path))
    }

    /// Keep what a workspace that was just made is made of, until the list is read again.
    pub(super) fn learn_task_folder(
        &mut self,
        repository: &Path,
        path: PathBuf,
        folder: TaskFolder,
    ) {
        let mut projects = self.sidebar.projects.iter_mut();
        if let Some(project) = projects.find(|p| p.repository.path == repository) {
            project.task_folders.insert(path, folder);
        }
    }

    /// Where what runs in the workspace at `path` starts: the root of its task folder, else the workspace itself.
    pub(super) fn start_directory(&self, path: &Path) -> PathBuf {
        self.task_folder(path)
            .map_or_else(|| path.to_path_buf(), |folder| folder.root.clone())
    }

    /// The checkouts of the task folder at `path` besides the one it is named by.
    pub(super) fn companion_setups(&self, path: &Path) -> Vec<Companion> {
        let Some(folder) = self.task_folder(path) else {
            return Vec::new();
        };
        // As in Orca, a project that runs only its local scripts runs none of `orca.yaml`, of any repository.
        let anchor = self.sidebar.projects.iter();
        let anchor = anchor
            .into_iter()
            .find(|p| p.task_folders.contains_key(path));
        if anchor.is_some_and(|p| self.local_scripts_only(&p.repository.path)) {
            return Vec::new();
        }
        let others = folder
            .repositories()
            .filter(|m| m.checkout != path && !self.local_scripts_only(&m.source));
        others
            .map(|member| Companion {
                workspace: path.to_path_buf(),
                name: member.name.clone(),
                source: member.source.clone(),
                checkout: member.checkout.clone(),
            })
            .collect()
    }

    fn local_scripts_only(&self, repository: &Path) -> bool {
        let projects = self.sidebar.projects.iter();
        projects
            .into_iter()
            .find(|p| p.repository.path == repository)
            .is_some_and(|p| p.repository.settings.setup_source() == CommandSource::LocalOnly)
    }

    /// Ask about the setup scripts of the other repositories of the workspace that `change` makes, before it is
    /// made, as Orca does; gives the change back when there is nothing to ask.
    pub(super) fn ask_setups_first(
        &mut self,
        change: Change,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Change> {
        self.sidebar.skipped_setups.clear();
        let Change::Create { repository, wanted } = &change else {
            return Some(change);
        };
        // No setup is run at all.
        let skips = self
            .sidebar
            .field
            .as_ref()
            .and_then(|field| field.work.as_ref())
            .and_then(|work| work.setup.as_ref())
            .is_some_and(|setup| setup.run == Some(false));
        let project = self
            .sidebar
            .projects
            .iter()
            .map(|p| &p.repository)
            .find(|p| p.path == *repository);
        let members: Vec<PathBuf> = project.map_or_default(|project| {
            repositories_of(project)
                .into_iter()
                .map(|(path, ..)| path)
                .filter(|path| path != repository)
                .filter(|path| {
                    wanted
                        .members
                        .as_ref()
                        .is_none_or(|kept| kept.contains(path))
                })
                .filter(|path| brought_setup(path).is_some())
                .collect()
        });
        let members: Vec<PathBuf> = members
            .into_iter()
            .filter(|path| !self.local_scripts_only(path))
            .collect();
        if skips || self.local_scripts_only(repository) || members.is_empty() {
            return Some(change);
        }
        self.sidebar.before = Some(Before {
            change,
            left: Vec::new(),
        });
        let repositories = self.backend.repositories();
        let reading = cx.background_spawn(async move {
            members
                .into_iter()
                .map(|source| {
                    let hooks = repositories.hooks(source.clone(), source.clone());
                    (source, hooks)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(before) = &mut this.sidebar.before else {
                    return;
                };
                for (source, hooks) in read {
                    match hooks {
                        Ok(hooks) if !hooks.trusted => before.left.push(Prompt {
                            agent: None,
                            repository: source.clone(),
                            path: source,
                            hooks,
                            purpose: Purpose::Before,
                            host: None,
                        }),
                        // One that cannot be read is said when it is to run.
                        Ok(_) | Err(_) => {}
                    }
                }
                this.next_setup_before(window, cx);
            });
        })
        .detach();
        None
    }

    /// Ask the next of these questions, or make the workspace when none is left.
    fn next_setup_before(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(mut before) = self.sidebar.before.take() else {
            return;
        };
        if before.left.is_empty() {
            self.submit_asked(before.change, window, cx);
        } else {
            self.sidebar.prompt = Some(before.left.remove(0));
            self.sidebar.before = Some(before);
        }
        cx.notify();
    }

    pub(super) fn answer_setup_before(
        &mut self,
        prompt: Prompt,
        run: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !run {
            self.sidebar.skipped_setups.insert(prompt.repository);
            self.next_setup_before(window, cx);
            return;
        }
        let change = Change::Accept {
            repository: prompt.repository,
            commands: prompt.hooks.commands(),
        };
        self.change(change, window, cx, |this, result, window, cx| {
            if result.is_ok() {
                this.next_setup_before(window, cx);
            } else {
                // Said at the foot of the sidebar; nothing is made.
                this.sidebar.before = None;
            }
        });
    }

    /// Run the setup scripts that the other checkouts bring, one after another, asking where one is not accepted
    /// yet.
    pub(super) fn next_companion(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sidebar.prompt.is_some() || self.sidebar.companions.is_empty() {
            return;
        }
        let next = self.sidebar.companions.remove(0);
        if self.sidebar.skipped_setups.contains(&next.source) {
            self.next_companion(window, cx);
            return;
        }
        let Some(setup) = brought_setup(&next.checkout) else {
            self.next_companion(window, cx);
            return;
        };
        let (source, checkout) = (next.source.clone(), next.checkout.clone());
        self.with_hooks(
            source,
            checkout,
            window,
            cx,
            move |this, hooks, window, cx| {
                let Companion {
                    workspace,
                    name,
                    source,
                    checkout,
                } = next;
                match hooks {
                    Ok(hooks) if hooks.trusted => {
                        this.run_companion_setup(
                            &source, &workspace, &checkout, &setup, window, cx,
                        );
                        this.next_companion(window, cx);
                    }
                    // One question at a time; this one waits for the other.
                    Ok(_) if this.sidebar.prompt.is_some() => {
                        this.sidebar.companions.insert(
                            0,
                            Companion {
                                workspace,
                                name,
                                source,
                                checkout,
                            },
                        );
                    }
                    Ok(hooks) => {
                        this.sidebar.prompt = Some(Prompt {
                            agent: None,
                            repository: source,
                            path: checkout,
                            hooks,
                            purpose: Purpose::Companion { workspace, setup },
                            host: None,
                        });
                    }
                    Err(problem) => {
                        this.sidebar.problem = Some(format!("{name}: {problem}").into());
                        this.next_companion(window, cx);
                    }
                }
            },
        );
    }

    /// A tab of the workspace that runs `setup` in one of its other checkouts.
    pub(super) fn run_companion_setup(
        &mut self,
        source: &Path,
        workspace: &Path,
        checkout: &Path,
        setup: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = self.script_tab(source, checkout, "-e", setup);
        self.active = self.workspace_of(Some(workspace.to_path_buf()));
        self.open_tab(options, None, window, cx);
        let of = checkout.file_name().unwrap_or_default().to_string_lossy();
        let name = format!("{} · {of}", tr("Setup"));
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(name);
        }
        self.remember();
    }

    fn toggle_member(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let Some(work) = &mut field.work else {
            return;
        };
        let included = work.members.rows.iter().filter(|row| row.included).count();
        if let Some(row) = work.members.rows.get_mut(at)
            // The one the workspace is made from stays, and so does the last one.
            && !row.anchor
            && !(row.included && included == 1)
        {
            row.included = !row.included;
            field.error = None;
            cx.notify();
        }
    }

    pub(super) fn member_section(field: &Field, cx: &Context<Self>) -> Option<Div> {
        let choice = &field.work.as_ref()?.members;
        if choice.rows.is_empty() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let total = choice.rows.len();
        let count = choice.rows.iter().filter(|row| row.included).count();
        let selectable = total > 1;
        let title = if selectable {
            tr("Repos").to_owned()
        } else {
            trf("Member base branches ({})", &[&count.to_string()])
        };
        let overridden = choice
            .rows
            .iter()
            .filter(|row| row.included && !row.base.read(cx).value().trim().is_empty())
            .count();
        let said = (overridden > 0)
            .then(|| trf("{} overridden", &[&overridden.to_string()]))
            .or_else(|| (!selectable).then(|| tr("Project defaults").to_owned()));
        let chosen = selectable.then(|| trf("{} of {}", &[&count.to_string(), &total.to_string()]));
        let arrow = if choice.open { "▾" } else { "▸" };
        let head = button("members", format!("{arrow} {title}"), false, cx)
            .debug_selector(|| "members".to_owned())
            .flex()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .text_color(muted)
                    .children(said)
                    .children(chosen),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(work) = this.sidebar.field.as_mut().and_then(|f| f.work.as_mut()) {
                    work.members.open = !work.members.open;
                    cx.notify();
                }
            }));
        let rows = choice.rows.iter().enumerate().map(|(at, row)| {
            let name = row.name.clone();
            let required = row.anchor || (row.included && count == 1);
            let label = div().flex_1().min_w_0().truncate();
            let label = if selectable {
                let id = name.clone();
                label.debug_selector(move || format!("member-{id}")).child(
                    Checkbox::new(("member", at))
                        .label(row.name.clone())
                        .checked(row.included)
                        .disabled(required)
                        .on_click(cx.listener(move |this, _: &bool, _, cx| {
                            this.toggle_member(at, cx);
                        })),
                )
            } else {
                label.child(row.name.clone())
            };
            div().flex().items_center().gap_2().child(label).child(
                div()
                    .w_48()
                    .debug_selector(move || format!("member-base-{name}"))
                    .child(Input::new(&row.base).disabled(!row.included)),
            )
        });
        let section = div().flex().flex_col().gap_1().child(head);
        Some(if choice.open {
            section.child(
                div()
                    .id("member-rows")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h_56()
                    .overflow_y_scroll()
                    .children(rows),
            )
        } else {
            section
        })
    }

    /// Ask before all that a task folder holds is removed. Without `how.force`, changes in any of its repositories
    /// stop it.
    pub(super) fn ask_task_removal(
        &mut self,
        repository: PathBuf,
        path: PathBuf,
        folder: TaskFolder,
        how: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ticket = self.next_id();
        let title = trf("Remove {}?", &[&self.workspace_name(&path)]);
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let mut confirmation = Confirmation::new(title, lines, Vec::new(), ticket, cx);
        confirmation.waiting = true;
        self.care.doomed.clear();
        self.discards = Changes::Keep;
        self.ask_confirmation(confirmation, window, cx);
        // Those that the question names, once it names them.
        let found: Rc<RefCell<Vec<ChatWithin>>> = Rc::default();
        let remove = Choice::new("remove", "Remove", true, {
            let (repository, path) = (repository, path.clone());
            let found = found.clone();
            move |this, window, cx| {
                this.care.doomed = vec![(path.clone(), found.borrow().clone())];
                this.remove_worktree(repository.clone(), path.clone(), how, window, cx);
            }
        });
        let looking = cx.background_spawn({
            let (folder, path) = (folder.clone(), path.clone());
            async move {
                // The one the workspace is named by, when it is a repository, is one of them.
                let own = folder.repositories().find(|m| m.checkout == path);
                let own = own.map(|m| (m.name.clone(), loss(&path).ok()));
                let others = member_losses(&folder, &path);
                own.into_iter().chain(others).collect::<Vec<_>>()
            }
        });
        let chats = self.chats_going_with(&path, cx);
        cx.spawn(async move |this, cx| {
            let losses = looking.await;
            let chats = chats.await;
            let _ = this.update(cx, |this, cx| {
                let dirty = |l: &Loss| !l.changed.is_empty() || !l.untracked.is_empty();
                let changed = losses.iter().any(|(_, l)| l.as_ref().is_some_and(dirty));
                let unknown = losses.iter().any(|(_, l)| l.is_none());
                let blocked = !how.force && (changed || unknown);
                let mut lines = vec![
                    Line::Text(folder.root.display().to_string()),
                    Line::Text(
                        tr("Deletes all worktrees in this workspace from disk, including ignored files. Original repositories and linked folders are kept.")
                            .to_owned(),
                    ),
                ];
                for (name, mut lost) in losses {
                    // Commits that are on no branch get one before the checkout goes.
                    if let Some(lost) = &mut lost {
                        lost.commits = 0;
                    }
                    lines.push(Line::Heading(name));
                    lines.extend(found_lines(lost.as_ref()));
                }
                lines.extend(this.going_with(&path, cx));
                lines.extend(chat_lines(&chats));
                if blocked {
                    let why = if changed {
                        tr("Commit or stash changes in each repository before deleting.")
                    } else {
                        tr("orcxide couldn’t check every repository. Restore missing checkouts to their original paths and try again.")
                    };
                    lines.push(Line::Warning(why.to_owned()));
                }
                found.replace(chats);
                let asked = this.confirmation.as_mut().filter(|c| c.ticket == ticket);
                if let Some(confirmation) = asked {
                    let choices = if blocked { Vec::new() } else { vec![remove] };
                    confirmation.answerable(lines, choices);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Workbench {
    /// Each workspace of `chosen` with the task folder it is, to be looked at away from the window.
    pub(super) fn with_task_folders<T>(
        &self,
        chosen: Vec<T>,
        path: impl Fn(&T) -> &Path,
    ) -> Vec<(T, Option<TaskFolder>)> {
        let folder = |one: &T| self.task_folder(path(one)).cloned();
        chosen
            .into_iter()
            .map(|one| {
                let folder = folder(&one);
                (one, folder)
            })
            .collect()
    }
}

pub(super) mod members;
pub(super) mod source;
#[cfg(test)]
mod tests;
pub(super) mod upgrade;
