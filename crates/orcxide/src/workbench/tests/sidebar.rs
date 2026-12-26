//! The menus of the sidebar, picking several of its rows and the projects that are hidden.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::{Places, ProjectIcon, Projects};

use super::super::Workbench;
use super::super::settings::SettingsFiles;
use super::{click_selector, git, workbench};
use crate::backend::Backend;

/// A repository with its primary checkout and the named worktrees, in a scratch directory of its own.
pub(super) struct Scratch {
    root: PathBuf,
    projects: Arc<Projects>,
    repository: PathBuf,
}

impl Scratch {
    pub(super) fn new(name: &str, worktrees: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repo")).expect("directory");
        let root = root.canonicalize().expect("canonical");
        let repository = root.join("repo");
        git(&repository, &["init", "-q", "-b", "main"]);
        git(
            &repository,
            &["commit", "-q", "--allow-empty", "-m", "first"],
        );
        for worktree in worktrees {
            let at = root.join("workspaces").join(worktree);
            let at = at.display().to_string();
            git(&repository, &["worktree", "add", "-q", "-b", worktree, &at]);
        }
        let projects = Projects::open(Places {
            registry: root.join("registry.json"),
            worktrees: root.join("workspaces"),
        })
        .expect("projects");
        projects.add(&repository).expect("add");
        Self {
            root,
            projects: Arc::new(projects),
            repository,
        }
    }

    pub(super) fn worktree(&self, name: &str) -> PathBuf {
        self.root.join("workspaces").join(name)
    }

    /// A window that lists the project.
    pub(super) fn window<'a>(
        &self,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Workbench>, &'a mut VisualTestContext) {
        let (view, cx) = workbench(cx);
        let backend = Backend::Local(Some(self.projects.clone()));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.backend = backend;
                this.refresh(window, cx);
            });
        });
        cx.run_until_parked();
        (view, cx)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Show the workspace, which starts a shell there.
pub(super) fn show(view: &Entity<Workbench>, path: &Path, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.show_workspace(Some(path.to_owned()), window, cx);
        });
    });
    cx.run_until_parked();
}

fn open_tabs(view: &Entity<Workbench>, path: &Path, cx: &VisualTestContext) -> usize {
    cx.read_entity(view, |this, _| {
        let of = this
            .workspaces
            .iter()
            .filter(|w| w.path.as_deref() == Some(path));
        of.map(|w| w.tabs.len()).sum()
    })
}

fn asked(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    cx.read_entity(view, |this, _| this.asked().expect("a question"))
}

fn assert_says(view: &Entity<Workbench>, cx: &VisualTestContext, wanted: &str) {
    let said = asked(view, cx);
    assert!(said.contains(wanted), "{said}");
}

#[gpui_kit::test]
fn removing_a_project_names_its_terminals_and_closes_them(cx: &mut TestAppContext) {
    let scratch = Scratch::new("remove-project", &["topic"]);
    let topic = scratch.worktree("topic");
    let (view, cx) = scratch.window(cx);
    show(&view, &topic, cx);
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.ask_to_remove_project(scratch.repository.clone(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    ask(cx);
    assert_says(&view, cx, "It is still on your disk.");
    assert_says(&view, cx, "Terminals and agents that will be closed: 1");
    click_selector("cancel", cx);
    assert_eq!(scratch.projects.list().len(), 1);
    assert_eq!(open_tabs(&view, &topic, cx), 1);

    // One that is opened after the question is named before anything is closed.
    ask(cx);
    cx.update(|window, cx| view.update(cx, |this, cx| this.open_shell_tab(window, cx)));
    cx.run_until_parked();
    click_selector("confirm-remove-project", cx);
    cx.run_until_parked();
    assert_eq!(scratch.projects.list().len(), 1);
    assert_eq!(open_tabs(&view, &topic, cx), 2);
    assert_says(&view, cx, "Terminals and agents that will be closed: 2");

    click_selector("confirm-remove-project", cx);
    cx.run_until_parked();
    assert_eq!(scratch.projects.list().len(), 0);
    assert_eq!(open_tabs(&view, &topic, cx), 0);
    assert!(topic.is_dir() && scratch.repository.is_dir());
}

#[gpui_kit::test]
fn a_hidden_project_leaves_the_sidebar_and_is_brought_back(cx: &mut TestAppContext) {
    let scratch = Scratch::new("hide-project", &[]);
    let (view, cx) = scratch.window(cx);
    let hide = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.set_project_hidden(&scratch.repository, true, window, cx);
            });
        });
        cx.run_until_parked();
    };
    let hidden = || scratch.projects.list().remove(0).repository.settings.hidden;
    hide(cx);
    assert!(hidden());
    click_selector("undo-hiding", cx);
    cx.run_until_parked();
    assert!(!hidden());

    hide(cx);
    click_selector("hidden-projects-fold", cx);
    cx.run_until_parked();
    click_selector("show-project-0", cx);
    cx.run_until_parked();
    assert!(!hidden());
    assert!(cx.debug_bounds("hidden-projects-fold").is_none());
    assert!(cx.debug_bounds("undo-hiding").is_none());
}

#[gpui_kit::test]
fn a_project_is_opened_in_a_window_of_its_own(cx: &mut TestAppContext) {
    let scratch = Scratch::new("project-window", &["topic"]);
    let topic = scratch.worktree("topic");
    let (view, cx) = scratch.window(cx);
    show(&view, &topic, cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.open_project_window(&scratch.repository, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(open_tabs(&view, &topic, cx), 0);
    cx.read_entity(&view, |this, cx| {
        let others = this.other_windows(cx);
        assert_eq!(others.len(), 1);
        assert!(others[0].workbench.read(cx).holds(Some(&topic)));
    });
}

#[gpui_kit::test]
fn the_icon_of_a_project_is_picked_in_its_settings(cx: &mut TestAppContext) {
    let scratch = Scratch::new("project-icon", &[]);
    let (view, cx) = scratch.window(cx);
    let files = SettingsFiles {
        user: scratch.root.join("config.toml"),
        managed: scratch.root.join("managed.toml"),
    };
    cx.update(|_, cx| view.update(cx, |this, _| this.set_settings_files(Some(files))));
    let edit = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.open_project_settings(scratch.repository.clone(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    let save = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.save_project(window, cx)));
        cx.run_until_parked();
    };
    let kept = || scratch.projects.list().remove(0).repository.settings.icon;
    edit(cx);
    click_selector("icon-tab-symbol", cx);
    cx.run_until_parked();
    click_selector("icon-symbol-Rocket", cx);
    cx.run_until_parked();
    save(cx);
    assert_eq!(kept(), Some(ProjectIcon::Symbol("Rocket".to_owned())));

    // A repository without a remote on GitHub has no avatar, and the icon stays.
    edit(cx);
    click_selector("icon-tab-avatar", cx);
    cx.run_until_parked();
    click_selector("icon-github", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("icon-problem").is_some());
    save(cx);
    assert_eq!(kept(), Some(ProjectIcon::Symbol("Rocket".to_owned())));

    edit(cx);
    click_selector("icon-reset", cx);
    cx.run_until_parked();
    save(cx);
    assert_eq!(kept(), None);
}
