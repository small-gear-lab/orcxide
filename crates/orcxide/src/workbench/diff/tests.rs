//! The source control view, on repositories made for the test.

use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use orcxide_core::Scope;
use orcxide_terminal::SpawnOptions;

use super::refresh::EVERY;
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

#[gpui_kit::test]
fn what_changes_outside_the_window_shows_up(cx: &mut TestAppContext) {
    let root = scratch("refresh");
    repository(&root);
    let (view, cx) = window(&root, cx);
    let files = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read(|cx| view.read(cx).diff.files.len())
    };
    cx.update(|window, _| window.activate_window());
    assert_eq!(files(cx), 0);
    std::fs::write(root.join("a"), "two\n").expect("write");
    assert_eq!(files(cx), 0);
    cx.executor().advance_clock(EVERY);
    assert_eq!(files(cx), 1);
    // Not while the view is put away.
    cx.simulate_keystrokes("ctrl-shift-g");
    std::fs::write(root.join("b"), "new\n").expect("write");
    cx.executor().advance_clock(EVERY * 3);
    assert_eq!(files(cx), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_commit_of_the_history_is_picked_and_left_when_it_is_gone(cx: &mut TestAppContext) {
    let root = scratch("picked");
    repository(&root);
    std::fs::write(root.join("b"), "new\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "two"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_history(window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let history = workbench.diff.log.read.clone().expect("read");
            let commit = history.expect("listed").commits[0].clone();
            assert_eq!(commit.subject, "two");
            let scope = Scope::Commit(commit.id);
            workbench.pick_scope(scope, Some(commit), window, cx);
        });
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let review = &view.read(cx).diff;
            let paths = review.files.iter().map(|f| f.path.clone());
            (review.scope, paths.collect::<Vec<_>>())
        })
    };
    assert_eq!(shown(cx).1, ["b"]);
    // Rewritten outside, the commit is no longer one of the branch.
    git(&root, &["reset", "-q", "--hard", "HEAD^"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.read_changes(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(shown(cx), (Scope::Uncommitted, Vec::new()));
    let _ = std::fs::remove_dir_all(&root);
}
