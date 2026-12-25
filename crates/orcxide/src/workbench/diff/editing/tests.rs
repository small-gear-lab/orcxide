//! Editing the new side of a diff, and the conflicts of a file, in a window on a repository of the test.

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

use crate::workbench::Workbench;
use crate::workbench::diff::tests::{git, repository, scratch, window};
use gpui_kit::Entity;

fn press(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn text(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    cx.read(|cx| view.read(cx).file_text(cx))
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
fn conflicts_are_walked_through_and_resolved(cx: &mut TestAppContext) {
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
    press("next-conflict", cx);
    press("accept-incoming", cx);
    assert_eq!(text(&view, cx), format!("{one}middle\ntheirs\n"));
    press("previous-conflict", cx);
    press("accept-both", cx);
    assert_eq!(text(&view, cx), "mine\ntheirs\nmiddle\ntheirs\n");
    // The bar goes with the last conflict, and Undo brings it back.
    assert!(cx.debug_bounds("accept-current").is_none());
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    press("accept-current", cx);
    assert_eq!(text(&view, cx), "mine\nmiddle\ntheirs\n");
    let _ = std::fs::remove_dir_all(&root);
}
