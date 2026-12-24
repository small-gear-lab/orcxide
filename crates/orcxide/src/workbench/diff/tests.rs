//! The source control view, on repositories made for the test.

use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use crate::backend::Backend;
use crate::config::FontConfig;
use crate::workbench::{Workbench, bind_keys};

/// `git` there, as someone who signs nothing and runs no hooks; what it printed.
pub(super) fn git(directory: &Path, arguments: &[&str]) -> String {
    let done = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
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
        .output()
        .expect("git");
    assert!(done.status.success(), "git {arguments:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// An empty directory of this test.
pub(super) fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    root.canonicalize().expect("canonical")
}

/// A repository on `main` with one commit, of the file `a`, and its own identity, for what the window commits.
pub(super) fn repository(root: &Path) {
    git(root, &["init", "-q", "-b", "main"]);
    for [name, value] in [
        ["user.name", "Test"],
        ["user.email", "test@example.invalid"],
        ["commit.gpgsign", "false"],
        ["core.hooksPath", "/dev/null"],
    ] {
        git(root, &["config", name, value]);
    }
    std::fs::write(root.join("a"), "one\n").expect("write");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "one"]);
}

/// A window on the repository, with the source control view open.
pub(super) fn window<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.to_owned()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    (view, cx)
}

#[gpui_kit::test]
fn a_message_of_several_lines_is_committed_with_ctrl_and_return(cx: &mut TestAppContext) {
    let root = scratch("message");
    repository(&root);
    std::fs::write(root.join("a"), "two\n").expect("write");
    git(&root, &["add", "-A"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.focus_message(window, cx));
    });
    cx.simulate_input("Subject");
    cx.simulate_keystrokes("enter enter");
    cx.simulate_input("# Body, not a comment");
    cx.run_until_parked();
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "1");
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert_eq!(
        git(&root, &["log", "-1", "--format=%B"]),
        "Subject\n\n# Body, not a comment"
    );
    assert_eq!(cx.read(|cx| view.read(cx).message(cx)), "");
    let _ = std::fs::remove_dir_all(&root);
}
