//! The menus of the sidebar, picking several of its rows and the projects that are hidden.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_core::{Places, ProjectIcon, Projects};

use super::super::Workbench;
use super::super::listing::Filter;
use super::super::settings::{Section, SettingsFiles};
use super::super::windows::{Destination, Moved};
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

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn projects(&self) -> &Projects {
        &self.projects
    }

    pub(super) fn repository(&self) -> &Path {
        &self.repository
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

fn pick(view: &Entity<Workbench>, path: &Path, held: Modifiers, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.click_workspace(path, held, window, cx));
    });
    cx.run_until_parked();
}

fn picked(view: &Entity<Workbench>, cx: &VisualTestContext) -> usize {
    cx.read_entity(view, |this, cx| this.picked_workspaces(cx).len())
}

#[gpui_kit::test]
fn several_workspaces_are_picked_and_removed_after_a_question_naming_what_is_lost(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("sidebar-batch", &["one", "two"]);
    let (one, two) = (scratch.worktree("one"), scratch.worktree("two"));
    std::fs::write(one.join("kept-nowhere.txt"), "work").expect("write");
    let (view, cx) = scratch.window(cx);
    show(&view, &two, cx);
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    pick(&view, &two, Modifiers::default(), cx);
    pick(&view, &one, secondary, cx);
    assert_eq!(picked(&view, cx), 2);
    pick(&view, &scratch.repository, Modifiers::shift(), cx);
    let range = cx.read_entity(&view, Workbench::picked_workspaces);
    assert!(range.contains(&scratch.repository) && range.contains(&one));
    let all = [scratch.repository.clone(), one.clone(), two.clone()];
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.ask_workspaces_removal(&all, window, cx));
        });
        cx.run_until_parked();
    };
    ask(cx);
    assert_says(&view, cx, "Delete 2 workspaces?");
    assert_says(&view, cx, "Workspaces that are not deleted: 1");
    assert_says(&view, cx, "kept-nowhere.txt");
    assert_says(&view, cx, "Terminals and agents that will be closed: 1");
    click_selector("cancel", cx);
    assert!(one.is_dir() && two.is_dir());

    ask(cx);
    click_selector("remove", cx);
    cx.run_until_parked();
    assert!(!one.exists() && !two.exists());
    assert!(scratch.repository.is_dir());
    assert_eq!(open_tabs(&view, &two, cx), 0);
    let branches = std::process::Command::new("git")
        .args(["branch", "--format=%(refname:short)"])
        .current_dir(&scratch.repository)
        .output()
        .expect("git");
    assert_eq!(String::from_utf8_lossy(&branches.stdout).trim(), "main");
}

#[gpui_kit::test]
fn the_status_of_several_workspaces_is_set_and_they_are_put_to_sleep(cx: &mut TestAppContext) {
    let scratch = Scratch::new("batch-status", &["one", "two"]);
    let both = vec![scratch.worktree("one"), scratch.worktree("two")];
    let (view, cx) = scratch.window(cx);
    for path in &both {
        show(&view, path, cx);
    }
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_statuses(both.clone(), orcxide_core::Status::IN_REVIEW, window, cx);
        });
    });
    cx.run_until_parked();
    let details = scratch.projects.list().remove(0).details;
    for path in &both {
        assert_eq!(details[path].status, orcxide_core::Status::IN_REVIEW);
    }
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.sleep_workspaces(both.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    for path in &both {
        assert_eq!(open_tabs(&view, path, cx), 0);
    }
}

#[gpui_kit::test]
fn popped_out_workspaces_are_hidden_and_the_shown_one_is_revealed(cx: &mut TestAppContext) {
    let scratch = Scratch::new("reveal", &["one", "two"]);
    let (one, two) = (scratch.worktree("one"), scratch.worktree("two"));
    let (view, cx) = scratch.window(cx);
    show(&view, &two, cx);
    show(&view, &one, cx);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let moved = Moved::Workspace(Some(two.clone()));
            this.move_to_window(moved, Destination::New, cx);
        });
    });
    cx.run_until_parked();
    let listed = |cx: &VisualTestContext| cx.read_entity(&view, Workbench::listed_workspaces);
    assert!(listed(cx).contains(&two));
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.arrange_window(|view| view.list.filters.toggle(Filter::HidePoppedOut), cx);
        });
    });
    assert!(!listed(cx).contains(&two) && listed(cx).contains(&one));

    // The one in front is left out by a filter and its group is folded: both are undone.
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let repository = format!("repo:{}", scratch.repository.display());
            this.arrange_window(
                |view| {
                    view.list.filters.projects = vec![PathBuf::from("/elsewhere")];
                    view.list.folded = vec![repository];
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(!listed(cx).contains(&one));
    // On the rail, not on the heading; a page in the place of the panes takes it away.
    let button = cx.debug_bounds("reveal-current").unwrap();
    assert!(button.right() <= cx.debug_bounds("projects-heading").unwrap().left());
    cx.dispatch_action(super::super::ShowSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("reveal-current").is_none());
    cx.dispatch_action(super::super::ShowSettings);
    cx.run_until_parked();
    // Asked first: "Keep filters" leaves them.
    click_selector("reveal-current", cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!listed(cx).contains(&one));
    click_selector("reveal-current", cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(listed(cx).contains(&one));
    // Only the filter that hid it is lifted: the popped-out one stays hidden.
    assert!(!listed(cx).contains(&two));
    assert!(
        cx.debug_bounds("workspace-0-1").is_some() || cx.debug_bounds("workspace-0-2").is_some()
    );
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.kept.view.list.folded, Vec::<String>::new());
    });
}

#[gpui_kit::test]
fn the_right_panel_follows_when_the_shown_workspace_goes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let scratch = Scratch::new("side-after-removal", &["one", "two"]);
    let (view, cx) = scratch.window(cx);
    let (one, two) = (scratch.worktree("one"), scratch.worktree("two"));
    show(&view, &two, cx);
    show(&view, &one, cx);
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    let of_panel =
        |cx: &VisualTestContext| cx.read_entity(&view, |this, _| this.diff.directory.clone());
    assert_eq!(of_panel(cx), one);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.drop_workspace(&one, window, cx));
    });
    cx.run_until_parked();
    // The panel is of what is shown now, which is the first workspace, of no repository.
    let shown = cx.read_entity(&view, |this, cx| {
        let view = this.active_view().expect("a terminal");
        view.read(cx).working_directory()
    });
    assert_eq!(Some(of_panel(cx)), shown);
    assert_ne!(of_panel(cx), one);
}

#[gpui_kit::test]
fn the_heading_and_alt_click_fold_every_project(cx: &mut TestAppContext) {
    let scratch = Scratch::new("collapse-all-projects", &["one"]);
    let (view, cx) = scratch.window(cx);
    let collapsed =
        |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).projects_collapsed(cx));
    assert_eq!(collapsed(cx), Some(false));
    cx.update(|_, cx| view.update(cx, Workbench::collapse_projects));
    cx.run_until_parked();
    assert_eq!(collapsed(cx), Some(true));
    // A project is opened again by a click with Alt, which opens all.
    let at = cx.debug_bounds("project-0").expect("the project");
    cx.simulate_click(at.center(), Modifiers::alt());
    cx.run_until_parked();
    assert_eq!(collapsed(cx), Some(false));
}

#[gpui_kit::test]
fn a_card_is_drawn_in_the_chosen_design(cx: &mut TestAppContext) {
    let scratch = Scratch::new("card-styles", &["topic"]);
    let topic = scratch.worktree("topic");
    let (view, cx) = scratch.window(cx);
    show(&view, &topic, cx);
    let files = SettingsFiles {
        user: scratch.root().join("config.toml"),
        managed: scratch.root().join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(files));
            for tab in this.workspaces.iter_mut().flat_map(|w| &mut w.tabs) {
                tab.status = Some(crate::status::Status::Working);
            }
            cx.notify();
        });
    });
    cx.run_until_parked();
    let found = |cx: &mut VisualTestContext, kind: &str| {
        let mut ids = (0..200).map(|id| &*format!("{kind}-{id}").leak());
        ids.find(|id| cx.debug_bounds(id).is_some())
    };
    // A "Minimal" card folds its agents into a mark, which a click unfolds.
    assert!(found(cx, "card-agent").is_none());
    let stack = found(cx, "agent-stack").expect("the mark of the agent");
    click_selector(stack, cx);
    cx.run_until_parked();
    assert!(found(cx, "card-agent").is_some());
    let choose = |cx: &mut VisualTestContext, style: &str| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.put_setting("appearance.card_style", Some(style.into()), window, cx);
            });
        });
        cx.run_until_parked();
    };
    choose(cx, "pr-focused");
    assert!(found(cx, "agent-stack").is_none());
    // Its status stands in a lane of its own, and a workspace without a terminal sleeps there.
    assert!(found(cx, "lane").is_some());
    assert!(found(cx, "card-agent").is_some());
    choose(cx, "classic");
    assert!(found(cx, "lane").is_none());
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("card_style = \"classic\""), "{written}");

    // The settings page shows a sample of the chosen design, and chooses another.
    // Tall enough for the row to be in view among the settings of the page.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(6000.)));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.open_settings_at(Section::Appearance, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("setting-appearance.card_style").is_some());
    assert!(cx.debug_bounds("card-style-preview").is_some());
    assert!(cx.debug_bounds("card-style-sample-classic").is_none());
    click_selector("card-style-preview", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-style-sample-classic").is_some());
    assert!(cx.debug_bounds("appearance.card_style-minimal").is_some());
    click_selector("appearance.card_style-minimal", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-style-sample-minimal").is_some());
}

#[gpui_kit::test]
fn the_options_of_the_list_open_with_their_first_entries_in_sight(cx: &mut TestAppContext) {
    let scratch = Scratch::new("options-top", &[]);
    // With a second project the menu has more entries than it takes without scrolling.
    let folder = scratch.root().join("notes");
    std::fs::create_dir_all(&folder).expect("directory");
    scratch.projects().add(&folder).expect("add");
    let (view, cx) = scratch.window(cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)));
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let button = cx.debug_bounds("workspace-options").expect("button");
    click_selector("workspace-options", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    // "None" of "Group by", the fourth row under the button.
    let at = gpui_kit::point(
        button.center().x + gpui_kit::px(35.),
        button.bottom() + gpui_kit::px(100.),
    );
    cx.simulate_click(at, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert_eq!(
            this.kept.view.list.group_by,
            super::super::listing::GroupBy::None
        );
    });
}
