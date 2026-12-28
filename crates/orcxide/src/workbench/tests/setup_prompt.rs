//! The card that offers a setup script.

use std::sync::Arc;

use gpui_kit::TestAppContext;
use orcxide_core::{NewWorktree, Places, Projects};
use orcxide_terminal::SpawnOptions;

use super::super::{SettingsFiles, Workbench, bind_keys};
use super::{git, press};
use crate::backend::Backend;
use crate::config::FontConfig;

#[gpui_kit::test]
fn a_script_is_offered_once_there_is_a_second_worktree_and_saved_only_when_asked(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-offer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("repo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(&repository, &["config", "user.name", "t"]);
    git(&repository, &["config", "user.email", "t@example.invalid"]);
    git(&repository, &["config", "commit.gpgsign", "false"]);
    std::fs::create_dir(repository.join(".cursor")).expect("directory");
    std::fs::write(
        repository.join(".cursor/environment.json"),
        r#"{"install":"make deps"}"#,
    )
    .expect("write");
    git(&repository, &["add", "-A"]);
    git(&repository, &["commit", "-q", "-m", "first", "--no-verify"]);
    let repository = repository.canonicalize().expect("canonical");
    let projects = Arc::new(
        Projects::open(Places {
            registry: root.join("registry.json"),
            worktrees: root.join("workspaces"),
        })
        .expect("projects"),
    );
    projects.add(&repository).expect("add");
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let backend = Backend::Local(Some(projects.clone()));
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut this = Workbench::new(options, backend, FontConfig::default(), window, cx);
        this.set_settings_files(Some(files));
        this
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1200.)));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.show_workspace(Some(repository.clone()), window, cx);
            this.refresh(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("setup-prompt").is_none());

    let wanted = NewWorktree {
        name: "second".to_owned(),
        ..NewWorktree::default()
    };
    projects.create(&repository, &wanted).expect("create");
    cx.update(|window, cx| view.update(cx, |this, cx| this.refresh(window, cx)));
    cx.run_until_parked();
    let kept = || projects.list().remove(0).repository.settings;
    press("setup-review", cx);
    press("setup-review-cancel", cx);
    assert_eq!(kept().setup, None);
    press("setup-review", cx);
    press("setup-review-save", cx);
    assert_eq!(kept().setup.as_deref(), Some("make deps"));
    assert!(cx.debug_bounds("setup-prompt").is_none());
    let _ = std::fs::remove_dir_all(&root);
}
