//! "Worktree shared paths" in the settings of a project.

use std::sync::Arc;

use gpui_kit::{TestAppContext, VisualTestContext};
use orcxide_core::{Places, Projects};
use orcxide_terminal::SpawnOptions;

use super::super::{SettingsFiles, Workbench, bind_keys};
use super::{git, press};
use crate::backend::Backend;
use crate::config::FontConfig;

#[gpui_kit::test]
fn a_path_is_added_and_removed_at_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-shared-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("repo");
    std::fs::create_dir_all(repository.join("node_modules")).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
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
    // The whole of the form of a project, with nothing scrolled out of reach.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    cx.run_until_parked();
    let kept = || projects.list().remove(0).repository.settings.shared_paths;
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.open_project_settings(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    let typed = |words: &str, cx: &mut VisualTestContext| {
        press("shared-add", cx);
        cx.simulate_input(words);
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    typed("/.env", cx);
    assert_eq!(kept(), [".env"]);
    // What is at the top of the checkout is offered.
    press("shared-add", cx);
    press("shared-entry-0", cx);
    assert_eq!(kept(), [".env", "node_modules"]);
    typed(".env", cx);
    assert_eq!(kept(), [".env", "node_modules"]);
    press("shared-remove-0", cx);
    assert_eq!(kept(), ["node_modules"]);
    let _ = std::fs::remove_dir_all(&root);
}
