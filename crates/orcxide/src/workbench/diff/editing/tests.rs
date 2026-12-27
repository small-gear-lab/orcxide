//! Editing the new side of a diff, and the conflicts of a file, in a window on a repository of the test.

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

use crate::workbench::diff::tests::{git, repository, scratch, window};

fn press(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_new_side_of_a_diff_is_edited_and_saved(cx: &mut TestAppContext) {
    let root = scratch("edit-diff");
    repository(&root);
    std::fs::write(root.join("a"), "one\ntwo\n").expect("write");
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_file("a".into(), window, cx);
        });
    });
    cx.run_until_parked();
    press("edit-diff", cx);
    cx.simulate_input("new ");
    cx.run_until_parked();
    // Nothing is written before it is saved.
    let read = || std::fs::read_to_string(root.join("a")).expect("read");
    assert_eq!(read(), "one\ntwo\n");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(read(), "new one\ntwo\n");
    assert_eq!(git(&root, &["show", "HEAD:a"]), "one");
    // What another wrote meanwhile is not written over.
    cx.simulate_input("x");
    std::fs::write(root.join("a"), "theirs\n").expect("write");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(read(), "theirs\n");
    assert!(cx.debug_bounds("overwrite").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn conflicts_are_walked_through(cx: &mut TestAppContext) {
    let root = scratch("markers");
    repository(&root);
    let one = "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> other\n";
    std::fs::write(root.join("a"), format!("{one}middle\n{one}")).expect("write");
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.view_file(&root.join("a"), window, cx);
        });
    });
    cx.run_until_parked();
    let line =
        |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).cursor_in_file(cx).map(|at| at.1));
    press("next-conflict", cx);
    assert_eq!(line(cx), Some(7));
    press("previous-conflict", cx);
    assert_eq!(line(cx), Some(1));
    // As in Orca, the bar resolves nothing.
    assert!(cx.debug_bounds("accept-current").is_none());
    let _ = std::fs::remove_dir_all(&root);
}
