use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{AppContext as _, Modifiers, TestAppContext};
use orcxide_core::{
    GithubAccount, JiraDefault, Link, LinkSource, NewWorktree, Places, Projects, RepositorySettings,
};
use orcxide_terminal::SpawnOptions;

use super::{Workbench, git, wait_for};
use crate::backend::Backend;
use crate::config::FontConfig;

#[gpui_kit::test]
fn a_workspace_of_an_issue_runs_the_issue_command_once_it_is_accepted(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        super::bind_keys(cx);
    });
    let (root, repository, path, projects) = project_with_a_command();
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
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let link = Link {
                source: LinkSource::Issue,
                key: "#12".to_owned(),
                url: "https://github.com/o/r/issues/12".to_owned(),
            };
            workbench.note_issue(&path, Some(&link));
            workbench.start_worktree(repository.clone(), path.clone(), None, None, window, cx);
        });
    });
    cx.run_until_parked();
    let title = cx.read_entity(&view, |workbench, _| {
        workbench.confirmation.as_ref().map(|c| c.title.clone())
    });
    assert_eq!(title.as_deref(), Some("Run issue command from repo?"));
    let run = cx.debug_bounds("run-issue-command").expect("asked");
    cx.simulate_click(run.center(), Modifiers::default());
    cx.run_until_parked();
    wait_for(&view, "issue-12-of https://github.com/o/r/issues/12", cx);

    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(4000.)));
    // Its rows in the settings, and what they say was kept is still kept after "Save".
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(crate::workbench::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.open_project_settings(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    for row in [
        "project-jira-section",
        "project-gh-section",
        "project-issue-command",
    ] {
        assert!(cx.debug_bounds(row).is_some(), "{row}");
    }
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.save_project(window, cx));
    });
    cx.run_until_parked();
    let kept = cx.read_entity(&view, |workbench, _| {
        workbench.sidebar.projects[0].repository.settings.clone()
    });
    assert_eq!(kept.jira_project.map(|p| p.key).as_deref(), Some("AB"));
    assert_eq!(
        kept.github_account.map(|a| a.user).as_deref(),
        Some("someone")
    );
    let named = crate::workbench::project_settings::set(&RepositorySettings {
        issue_command: Some("claude".to_owned()),
        ..RepositorySettings::default()
    });
    assert_eq!(named, ["Custom GitHub issue command: claude"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A project with an issue command in its `orca.yaml` and services of its own, and a worktree of it.
fn project_with_a_command() -> (PathBuf, PathBuf, PathBuf, Projects) {
    let root = std::env::temp_dir().join(format!("orcxide-services-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    std::fs::write(
        repository.join("orca.yaml"),
        "issueCommand: echo issue-{{issue}}-of {{artifact_url}}\n",
    )
    .expect("written");
    git(&repository, &["add", "orca.yaml"]);
    git(&repository, &["commit", "-q", "-m", "first"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let settings = RepositorySettings {
        jira_project: Some(JiraDefault {
            id: "1".to_owned(),
            key: "AB".to_owned(),
            name: "Alpha".to_owned(),
        }),
        github_account: Some(GithubAccount {
            host: "github.com".to_owned(),
            user: "someone".to_owned(),
        }),
        ..RepositorySettings::default()
    };
    projects
        .configure(&repository, "repo", settings)
        .expect("configure");
    let path = projects
        .create(
            &repository,
            &NewWorktree {
                name: "issue".to_owned(),
                ..NewWorktree::default()
            },
        )
        .expect("worktree")
        .path;
    (root, repository, path, projects)
}
