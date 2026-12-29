//! "Linked work" in "Edit Details…".

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};
use orcxide_core::{Places, Projects};
use orcxide_terminal::SpawnOptions;

use super::super::{Workbench, bind_keys};
use super::{git, press};
use crate::backend::Backend;
use crate::config::FontConfig;

#[gpui_kit::test]
fn links_are_added_unlinked_and_kept_only_when_saved(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-linked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("repo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["remote", "add", "origin", "git@github.com:a/b.git"],
    );
    let repository = repository.canonicalize().expect("canonical");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();

    let open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.edit_details(repository.clone(), window, cx);
                let input = this.form.as_ref().expect("form").linked.input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            });
        });
        cx.run_until_parked();
    };
    let links = |this: &Workbench| {
        let form = this.form.as_ref().expect("form");
        let keys = form.details.links.iter().map(|link| link.key.clone());
        keys.collect::<Vec<_>>()
    };
    let add = |address: &str, cx: &mut VisualTestContext| {
        cx.simulate_input(address);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    open(cx);
    add("https://github.com/a/b/pull/7", cx);
    add("https://github.com/a/b/issues/8", cx);
    assert_eq!(cx.read_entity(&view, |this, _| links(this)), ["#7", "#8"]);
    // One of another repository is not taken, and says why.
    add("https://github.com/c/d/pull/9", cx);
    assert!(cx.debug_bounds("reference-said").is_some());
    assert_eq!(cx.read_entity(&view, |this, _| links(this)), ["#7", "#8"]);
    press("save", cx);

    open(cx);
    assert_eq!(cx.read_entity(&view, |this, _| links(this)), ["#7", "#8"]);
    press("reference-unlink-0", cx);
    assert_eq!(cx.read_entity(&view, |this, _| links(this)), ["#8"]);
    // Left without saving, it stays.
    press("cancel-details", cx);
    open(cx);
    assert_eq!(cx.read_entity(&view, |this, _| links(this)), ["#7", "#8"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_pull_request_that_a_terminal_shows_is_linked_with_that_terminal(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-shown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("repo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let repository = repository.canonicalize().expect("canonical");
    // Answers as `gh` would for a pull request of the branch.
    let url = "https://github.com/a/b/pull/7";
    let script = root.join("gh");
    std::fs::write(
        &script,
        format!(
            "case \"$*\" in 'pr view {url}'*) echo '{{\"number\":7,\"url\":\"{url}\",\"headRefName\":\"main\"}}';; \
             'pr view --json number,url') echo '{{\"number\":7,\"url\":\"{url}\"}}';; *) exit 1;; esac\n"
        ),
    )
    .expect("script");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(repository.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.gh_program = vec!["sh".to_owned(), script.display().to_string()];
            this.show_workspace(Some(repository.clone()), window, cx);
            if this.tab().is_none() {
                this.open_shell_tab(window, cx);
            }
            let shell = this.active_view().expect("a terminal");
            shell
                .read(cx)
                .send_bytes(format!("echo 'Opened {url} now'\r").into_bytes());
        });
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let details = loop {
        cx.run_until_parked();
        let details = cx.read_entity(&view, |this, _| this.details_of(&repository));
        if !details.seen.is_empty() {
            break details;
        }
        assert!(Instant::now() < deadline, "never linked");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(details.links.len(), 1);
    assert_eq!(details.links[0].key, "#7");
    assert_eq!(details.seen[url].len(), 1);

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.edit_details(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("seen-0").is_none());
    press("reference-sessions-0", cx);
    // Its tab is there, so it can be gone to, which closes the form.
    press("seen-0", cx);
    cx.read_entity(&view, |this, _| assert!(this.form.is_none()));
    let _ = std::fs::remove_dir_all(&root);
}
