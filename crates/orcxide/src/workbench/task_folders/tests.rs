//! Task folders in the window, against real repositories made for each test.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use orcxide_core::{Places, ProjectMember, Projects, Removal, RepositorySettings};
use orcxide_terminal::SpawnOptions;

use super::super::tests::click_selector;
use super::super::{FontConfig, Workbench};
use crate::backend::Backend;

fn git(directory: &Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .expect("git");
    assert!(status.success(), "git {arguments:?}");
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A window on a project `web` with `api` as its second repository.
fn window<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, Scratch) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        super::super::bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("directory");
    let root = root.canonicalize().expect("canonical");
    for repository in ["web", "api"] {
        let directory = root.join(repository);
        fs::create_dir(&directory).expect("directory");
        git(&directory, &["init", "-q", "-b", "main"]);
        git(
            &directory,
            &["commit", "-q", "--allow-empty", "-m", "first"],
        );
    }
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&root.join("web")).expect("add");
    let settings = RepositorySettings {
        members: vec![ProjectMember {
            path: root.join("api"),
            ..ProjectMember::default()
        }],
        ..RepositorySettings::default()
    };
    projects
        .configure(&root.join("web"), "", settings)
        .expect("members");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    (view, cx, Scratch(root))
}

fn create(view: &Entity<Workbench>, cx: &mut VisualTestContext, repository: &Path) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_worktree(repository.to_path_buf(), "work".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn all_of_a_task_folder_is_looked_at_before_it_is_removed(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-removal", cx);
    let repository = scratch.0.join("web");
    create(&view, cx, &repository);
    let root = scratch.0.join("workspaces/web/work");
    let workspace = root.join("web");
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.start_directory(&workspace), root);
    });
    fs::write(root.join("api/draft"), "x").expect("write");
    // Even when the question of a workspace was turned off.
    view.update(cx, |workbench, _| {
        workbench.set_confirmations(crate::config::ConfirmationsConfig {
            workspaces: false,
            ..Default::default()
        });
    });
    let ask = |cx: &mut VisualTestContext, force: bool| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let how = Removal {
                    force,
                    ..Removal::default()
                };
                workbench.ask_removal(repository.clone(), workspace.clone(), how, window, cx);
            });
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.read_entity(&view, |workbench, _| workbench.asked())
            .expect("asked")
    };
    let said = ask(cx, false);
    assert!(said.contains("api\n") && said.contains("draft"), "{said}");
    assert!(
        said.contains("Commit or stash changes in each repository before deleting."),
        "{said}"
    );
    assert!(cx.debug_bounds("remove").is_none());
    cx.simulate_keystrokes("escape");
    assert!(root.join("api/draft").exists());
    // Forced after a refusal, what is lost is still named.
    assert!(ask(cx, true).contains("draft"));
    click_selector("remove", cx);
    cx.run_until_parked();
    assert!(!root.exists() && repository.exists());
}

#[gpui_kit::test]
fn the_question_about_several_workspaces_names_what_the_other_repositories_lose(
    cx: &mut TestAppContext,
) {
    let (view, cx, scratch) = window("task-removal-several", cx);
    let repository = scratch.0.join("web");
    create(&view, cx, &repository);
    let root = scratch.0.join("workspaces/web/work");
    fs::write(scratch.0.join("api/.git/info/exclude"), "secret.env\n").expect("exclude");
    fs::write(root.join("api/secret.env"), "x").expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_workspaces_removal(&[root.join("web")], window, cx);
        });
    });
    cx.run_until_parked();
    let said = cx
        .read_entity(&view, |workbench, _| workbench.asked())
        .expect("asked");
    assert!(said.contains("api/secret.env"), "{said}");
    assert!(root.join("api/secret.env").exists(), "only asked so far");
}

#[gpui_kit::test]
fn the_setup_script_of_another_repository_runs_once_accepted(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-setup", cx);
    let api = scratch.0.join("api");
    fs::write(
        api.join("orca.yaml"),
        "scripts:\n  setup: |\n    touch made-by-setup\n",
    )
    .expect("write");
    git(&api, &["add", "orca.yaml"]);
    git(&api, &["commit", "-q", "-m", "setup"]);
    create(&view, cx, &scratch.0.join("web"));
    cx.refresh().expect("drawn");
    // What is opened in it starts at the root of the folder, not in the checkout of the first repository.
    let root = scratch.0.join("workspaces/web/work");
    cx.simulate_keystrokes("ctrl-t");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let started = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            workbench.active_view()?.read(cx).working_directory()
        })
    };
    while started(cx).as_ref() != Some(&root) {
        cx.run_until_parked();
        assert!(std::time::Instant::now() < deadline, "{:?}", started(cx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let done = scratch.0.join("workspaces/web/work/api/made-by-setup");
    assert!(!done.exists());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.answer_prompt(true, window, cx);
        });
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done.exists() {
        cx.run_until_parked();
        assert!(
            std::time::Instant::now() < deadline,
            "the script did not run"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn a_new_workspace_can_leave_repositories_out(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-dialog", cx);
    let repository = scratch.0.join("web");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let wanted = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            let wanted = workbench.wanted_workspace("work", cx);
            wanted.expect("a dialog").expect("asked for")
        })
    };
    assert_eq!(wanted(cx).members, None);
    click_selector("members", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let at = cx.debug_bounds("member-api").expect("shown");
    cx.simulate_click(
        point(at.origin.x + px(8.), at.center().y),
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert_eq!(wanted(cx).members, Some(vec![repository]));
}

#[gpui_kit::test]
fn a_folder_of_repositories_becomes_one_project_or_a_group(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-import", cx);
    for repository in ["shop/front", "shop/back", "tools/one", "tools/two"] {
        let directory = scratch.0.join(repository);
        fs::create_dir_all(&directory).expect("directory");
        git(&directory, &["init", "-q", "-b", "main"]);
        git(
            &directory,
            &["commit", "-q", "--allow-empty", "-m", "first"],
        );
    }
    let review = |cx: &mut VisualTestContext, folder: &str| {
        let folder = scratch.0.join(folder);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.drop_folder(&[folder], window, cx);
            });
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
    };
    let listed = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let projects = workbench.repositories().list().into_iter();
            projects.map(|p| p.repository).collect::<Vec<_>>()
        })
    };
    review(cx, "shop");
    click_selector("project-name", cx);
    cx.simulate_input("The shop");
    click_selector("create-multi-repo", cx);
    cx.run_until_parked();
    let repositories = listed(cx);
    let shop = repositories
        .iter()
        .find(|r| r.path == scratch.0.join("shop"))
        .expect("the folder");
    assert_eq!(shop.name, "The shop");
    let members: Vec<&str> = shop.settings.members.iter().map(|m| &*m.name).collect();
    assert_eq!(members, ["back", "front"]);
    // They are members, not projects of their own.
    assert!(!repositories.iter().any(|r| r.name == "back"));

    review(cx, "tools");
    click_selector("group-imported", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("import", cx);
    cx.run_until_parked();
    let groups: Vec<Option<String>> = listed(cx)
        .into_iter()
        .filter(|r| r.path.starts_with(scratch.0.join("tools")))
        .map(|r| r.settings.group.map(|g| g.name))
        .collect();
    assert_eq!(groups, [Some("tools".to_owned()), Some("tools".to_owned())]);
}

#[gpui_kit::test]
fn the_changes_of_a_task_folder_are_of_the_repository_that_is_picked(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-changes", cx);
    create(&view, cx, &scratch.0.join("web"));
    cx.refresh().expect("drawn");
    let root = scratch.0.join("workspaces/web/work");
    fs::write(root.join("web/here"), "x").expect("write");
    fs::write(root.join("api/there"), "x").expect("write");
    let shown = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let files = workbench.diff.files.iter().map(|f| f.path.clone());
            (workbench.diff.directory.clone(), files.collect::<Vec<_>>())
        })
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            assert!(workbench.open_changes(window, cx));
        });
    });
    // The repository that the workspace is named by comes first.
    assert_eq!(shown(cx), (root.join("web"), vec!["here".to_owned()]));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.pick_member(root.join("api"), window, cx);
        });
    });
    assert_eq!(shown(cx), (root.join("api"), vec!["there".to_owned()]));
}

#[gpui_kit::test]
fn the_folder_of_repositories_shows_how_each_stands(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-overview", cx);
    let shop = scratch.0.join("shop");
    let front = shop.join("front");
    fs::create_dir_all(&front).expect("directory");
    git(&front, &["init", "-q", "-b", "main"]);
    git(&front, &["commit", "-q", "--allow-empty", "-m", "first"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.drop_folder(std::slice::from_ref(&shop), window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("create-multi-repo", cx);
    cx.run_until_parked();
    fs::write(front.join("draft"), "x").expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(shop.clone()), window, cx);
            workbench.toggle_side(super::super::side::Side::Changes, window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("repository-state-0").is_some());
    click_selector("overview-create", cx);
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, cx| {
        assert!(workbench.wanted_workspace("work", cx).is_some());
    });
}

#[gpui_kit::test]
fn the_members_of_a_project_are_set_in_its_settings(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-members", cx);
    let web = scratch.0.join("web");
    let docs = scratch.0.join("docs");
    fs::create_dir_all(&docs).expect("directory");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_project_settings(web.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    let members = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let mut projects = workbench.sidebar.projects.iter();
            let project = projects.find(|p| p.repository.path == web).expect("listed");
            let members = project.repository.settings.members.iter();
            members
                .map(|m| (m.name.clone(), m.folder))
                .collect::<Vec<_>>()
        })
    };
    let before = members(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.add_member_from_disk(docs.clone(), window, cx);
        });
    });
    let added = members(cx);
    assert_eq!(added.len(), before.len() + 1, "{added:?}");
    assert_eq!(added.last(), Some(&("docs".to_owned(), true)));
    cx.refresh().expect("drawn");
    // The project itself stays; the others can go.
    let remove = |path: &std::path::Path, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.remove_member(path, window, cx);
            });
        });
    };
    remove(&web, cx);
    assert_eq!(members(cx), added);
    remove(&docs, cx);
    assert_eq!(members(cx), before);
}

#[gpui_kit::test]
fn a_group_of_a_folder_import_becomes_one_project(cx: &mut TestAppContext) {
    let (view, cx, scratch) = window("task-upgrade", cx);
    let shop = scratch.0.join("shop");
    for name in ["front", "back"] {
        let repository = shop.join(name);
        fs::create_dir_all(&repository).expect("directory");
        git(&repository, &["init", "-q", "-b", "main"]);
        git(
            &repository,
            &["commit", "-q", "--allow-empty", "-m", "first"],
        );
    }
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.drop_folder(std::slice::from_ref(&shop), window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("group-imported", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("import", cx);
    cx.run_until_parked();
    let groups = cx.read_entity(&view, |workbench, _| workbench.project_groups());
    let group = groups.first().expect("a group");
    assert_eq!(group.folder.as_deref(), Some(shop.as_path()));
    let id = group.id.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.upgrade_group(&id, window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.project_groups(), []);
        let mut projects = workbench.sidebar.projects.iter();
        let anchor = projects
            .find(|p| p.repository.path == shop)
            .expect("listed");
        assert!(anchor.repository.folder);
        assert_eq!(anchor.repository.name, "shop");
        let mut names: Vec<_> = anchor
            .repository
            .settings
            .members
            .iter()
            .map(|m| m.name.clone())
            .collect();
        names.sort();
        assert_eq!(names, ["back", "front"]);
        assert!(
            workbench
                .sidebar
                .projects
                .iter()
                .any(|p| p.repository.path == shop.join("front"))
        );
    });
}
