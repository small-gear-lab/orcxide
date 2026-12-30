//! The bar that finds and replaces in a file, in a window on a directory of the test.

use std::fs;

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

use crate::workbench::diff::tests::{repository, scratch, window};

fn press(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn keys(typed: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(typed);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn an_expression_is_found_and_replaced_with_its_groups(cx: &mut TestAppContext) {
    let root = scratch("search-regex");
    repository(&root);
    fs::write(root.join("a.txt"), "x=1\ny=2\nz=3\n").expect("write");
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.view_file(&root.join("a.txt"), window, cx);
        });
    });
    cx.update(|_, cx| crate::workbench::bind_keys(cx));
    cx.run_until_parked();

    keys("ctrl-f", cx);
    cx.simulate_input(r"(\w)=(\d)");
    cx.run_until_parked();
    press("search-regex", cx);
    keys("enter", cx);
    let selected = |cx: &mut VisualTestContext| {
        cx.read(|cx| view.read(cx).selection_in_file(cx))
            .expect("selection")
    };
    // A toggle does not move the selection, so the first match is the next one.
    assert_eq!(selected(cx), "x=1");
    keys("enter", cx);
    assert_eq!(selected(cx), "y=2");
    keys("shift-enter", cx);
    assert_eq!(selected(cx), "x=1");

    keys("ctrl-h", cx);
    cx.simulate_input("$2:$1");
    cx.run_until_parked();
    keys("enter", cx);
    let text = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).file_text(cx));
    assert_eq!(text(cx), "1:x\ny=2\nz=3\n");
    keys("ctrl-alt-enter", cx);
    assert_eq!(text(cx), "1:x\n2:y\n3:z\n");

    // Escape closes the bar and leaves the keys to the editor, which undoes all of it at once.
    keys("escape", cx);
    assert!(cx.debug_bounds("search-close").is_none());
    keys("ctrl-z", cx);
    assert_eq!(text(cx), "1:x\ny=2\nz=3\n");
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn find_in_selection_stays_inside_what_was_selected(cx: &mut TestAppContext) {
    let root = scratch("search-selection");
    repository(&root);
    fs::write(root.join("a.txt"), "ab\nab\nab\n").expect("write");
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.view_file(&root.join("a.txt"), window, cx);
        });
    });
    cx.update(|_, cx| crate::workbench::bind_keys(cx));
    cx.run_until_parked();

    // The first two lines, then the bar.
    keys("shift-down shift-down", cx);
    keys("ctrl-f", cx);
    cx.simulate_input("ab");
    cx.run_until_parked();
    // Lines that are selected are not taken as what is sought, and the selection is kept until a match is taken.
    keys("escape", cx);
    keys("ctrl-home shift-down shift-down", cx);
    keys("ctrl-f", cx);
    keys("alt-l", cx);
    keys("ctrl-h", cx);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    press("search-replace-all", cx);
    let text = cx.read(|cx| view.read(cx).file_text(cx));
    assert_eq!(text, "\n\nab\n");
    let _ = fs::remove_dir_all(&root);
}
