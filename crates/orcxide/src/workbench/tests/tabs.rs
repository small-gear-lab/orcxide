//! What is done to a tab with the mouse and from its menu.

use gpui_kit::{Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};

use super::*;

fn middle_click(at: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_middle_click_closes_a_tab_and_asks_when_something_runs(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    call_tabs(&view, &["a", "b", "c"], cx);
    middle_click(tab_middle(&view, 1, cx), cx);
    assert_eq!(titles(&view, cx), ["a", "c"]);
    // A pinned tab stays.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let id = workbench.workspace().tabs[0].id;
            workbench.toggle_tab_pin(id, window, cx);
        });
    });
    cx.run_until_parked();
    middle_click(tab_middle(&view, 0, cx), cx);
    assert_eq!(titles(&view, cx), ["a", "c"]);
    assert_eq!(asked(&view, cx), None);

    cx.simulate_input("sleep 30");
    cx.simulate_keystrokes("enter");
    wait_until_busy(&view, cx);
    middle_click(tab_middle(&view, 1, cx), cx);
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.starts_with("Stop the running command?") && said.ends_with("sleep"),
        "{said:?}"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(titles(&view, cx), ["a", "c"]);
}

#[gpui_kit::test]
fn a_middle_click_on_the_tab_of_a_file_keeps_what_is_not_saved_until_told(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("orcxide-middle-{}", std::process::id()));
    std::fs::write(&file, "text").expect("write");
    let (view, cx) = workbench(cx);
    edit(&view, &file, cx);
    middle_click(tab_middle(&view, 1, cx), cx);
    let said = asked(&view, cx).expect("asked");
    let name = file.file_name().expect("a name").to_string_lossy();
    assert!(
        said.starts_with("Unsaved Changes\n") && said.contains(&*name),
        "{said:?}"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(
        cx.read_entity(&view, |workbench, _| workbench.files.len()),
        1
    );
    std::fs::remove_file(&file).expect("removed");
}
