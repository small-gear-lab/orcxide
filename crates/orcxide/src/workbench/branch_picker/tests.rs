//! The picker of branches in Source Control, on a repository made for the test.

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

use crate::workbench::diff::tests::{git, repository, scratch, window};

fn click_on(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_branch_is_picked_from_source_control_and_one_is_made(cx: &mut TestAppContext) {
    let root = scratch("picker");
    repository(&root);
    git(&root, &["branch", "older"]);
    let (_view, cx) = window(&root, cx);
    click_on("source-branch", cx);
    assert!(cx.debug_bounds("branch-picker").is_some());
    click_on("branch-row-older", cx);
    assert_eq!(git(&root, &["branch", "--show-current"]), "older");
    assert!(cx.debug_bounds("branch-picker").is_none());
    assert!(cx.debug_bounds("switch-notice").is_none());

    click_on("source-branch", cx);
    cx.simulate_input("new one");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // No branch name holds a space: what is typed stands for the dashed name.
    assert_eq!(git(&root, &["branch", "--show-current"]), "new-one");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn changed_files_hold_a_switch_back(cx: &mut TestAppContext) {
    let root = scratch("picker-dirty");
    repository(&root);
    git(&root, &["branch", "older"]);
    std::fs::write(root.join("a"), "two\n").expect("write");
    let (_view, cx) = window(&root, cx);
    click_on("source-branch", cx);
    click_on("branch-row-older", cx);
    assert_eq!(git(&root, &["branch", "--show-current"]), "main");
    assert!(cx.debug_bounds("branch-picker").is_some());
    let _ = std::fs::remove_dir_all(&root);
}
