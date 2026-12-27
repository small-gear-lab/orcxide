//! What is done to a tab with the mouse and from its menu.

use gpui_kit::{Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, px};

use super::*;

fn middle_click(at: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_menu_of_a_terminal_tab_splits_it_and_copies_its_id(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    // The first tab is not the one in front: it comes there to be split.
    for (down, panes) in [(0, vec![2, 1]), (1, vec![3, 1])] {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.show_tab(1, window, cx));
        });
        cx.run_until_parked();
        // Split terminal is the first entry.
        open_tab_menu(&view, 0, cx);
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("right");
        for _ in 0..down {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(shape(&view, cx), (panes, 0));
    }
    // Split terminal, Pin Tab, Copy Tab ID.
    choose_of_tab(&view, 0, 3, cx);
    let id = cx.read_entity(&view, |workbench, _| workbench.workspace().tabs[0].id);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(format!("orcxideTabId: {id}\ntabKind: terminal"))
    );
}

fn open_tab_menu(view: &Entity<Workbench>, index: usize, cx: &mut VisualTestContext) {
    let at = tab_middle(view, index, cx);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_menu_of_a_file_tab_copies_its_path_and_renames_it_on_disk(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-file-tab-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let (old, taken) = (root.join("notes.md"), root.join("taken.md"));
    std::fs::write(&old, "text").expect("write");
    std::fs::write(&taken, "other").expect("write");
    let (view, cx) = workbench(cx);
    edit(&view, &old, cx);
    // A Markdown file opens as its preview: type into its source.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.show_source(window, cx));
    });
    cx.run_until_parked();
    cx.simulate_input("new ");
    let unsaved = cx.read_entity(&view, Workbench::unsaved_files);
    assert_eq!(unsaved, std::slice::from_ref(&old));
    let copied = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|c| c.text());
    let path = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        cx.read_entity(view, |workbench, _| workbench.files[0].path.clone())
    };
    // Move Tab to Split, Move to New Window, Rename, Pin Tab, Copy Tab ID, Close, Close All Editor Tabs, Open
    // Markdown Preview, Copy Path. Close Others is not to be had with one file.
    choose_of_tab(&view, 1, 9, cx);
    assert_eq!(copied(cx), Some(old.display().to_string()));
    choose_of_tab(&view, 1, 5, cx);
    let said = copied(cx).expect("copied");
    assert!(
        said.ends_with(&format!("\ntabKind: editor\nfilePath: {}", old.display())),
        "{said:?}"
    );

    // A name that is taken is refused, and neither file is touched.
    choose_of_tab(&view, 1, 3, cx);
    cx.simulate_input("taken");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(path(&view, cx), old);
    assert_eq!(std::fs::read_to_string(&taken).expect("read"), "other");
    assert_eq!(std::fs::read_to_string(&old).expect("read"), "text");

    // What is not saved goes with the file.
    choose_of_tab(&view, 1, 3, cx);
    cx.simulate_input("renamed");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let new = root.join("renamed.md");
    assert_eq!(path(&view, cx), new);
    assert!(!old.exists() && new.exists());
    let unsaved = cx.read_entity(&view, Workbench::unsaved_files);
    assert_eq!(unsaved, [new]);
    std::fs::remove_dir_all(root).expect("removed");
}

/// The middle of what is drawn under `name`.
fn middle_of(name: &'static str, cx: &mut VisualTestContext) -> gpui_kit::Point<Pixels> {
    cx.debug_bounds(name).expect(name).center()
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

/// The panes of each tab, in order.
fn panes(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<Vec<u64>> {
    cx.read_entity(view, |workbench, _| {
        let tabs = workbench.workspace().tabs.iter();
        tabs.map(|tab| tab.layout.panes()).collect()
    })
}

fn named(what: &str, pane: u64) -> &'static str {
    format!("{what}-{pane}").leak()
}

#[gpui_kit::test]
fn a_pane_is_moved_by_its_header_beside_another_and_to_a_tab(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-shift-d");
    cx.run_until_parked();
    let [first, second] = panes(&view, cx)[0][..] else {
        panic!("panes");
    };
    // To the left half of the first one.
    let from = middle_of(named("pane-header", second), cx);
    let over = cx.debug_bounds(named("pane", first)).expect("a pane");
    let left = gpui_kit::point(over.left() + px(10.), over.center().y);
    drag(from, left, cx);
    assert_eq!(panes(&view, cx), [vec![second, first]]);

    // Below the tabs: a tab of its own.
    let from = middle_of(named("pane-header", first), cx);
    let rest = cx.read_entity(&view, |workbench, _| {
        workbench.workspace().groups.focused_id()
    });
    let to = middle_of(named("tab-rest", rest), cx);
    drag(from, to, cx);
    assert_eq!(panes(&view, cx), [vec![second], vec![first]]);
    assert_eq!(shape(&view, cx).1, 1);

    // And into the other tab again, by the middle of that one.
    let from = middle_of(named("pane-header", first), cx);
    let to = tab_middle(&view, 0, cx);
    drag(from, to, cx);
    assert_eq!(panes(&view, cx), [vec![second, first]]);
    assert_eq!(asked(&view, cx), None);
}

#[gpui_kit::test]
fn the_menu_of_the_new_tab_button_searches_the_open_tabs(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    call_tabs(&view, &["alpha", "beta", "gamma"], cx);
    assert_eq!(shape(&view, cx).1, 2);
    press("new-tab", cx);
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("alpha");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(shape(&view, cx), (vec![1, 1, 1], 0));
    // The terminal follows the search.
    press("new-tab", cx);
    for key in ["down", "down", "enter"] {
        cx.simulate_keystrokes(key);
    }
    cx.run_until_parked();
    assert_eq!(shape(&view, cx), (vec![1, 1, 1, 1], 3));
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

#[gpui_kit::test]
fn a_browser_without_a_tab_comes_to_stand_beside_what_the_link_was_in(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let front = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        view.read_with(cx, |this, _| this.front_item())
    };
    let before = front(&view, cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            assert!(this.browser_beside(window, cx));
            // It has a group by now: nothing is moved.
            assert!(!this.browser_beside(window, cx));
        });
    });
    cx.run_until_parked();
    // What the link was in stays in front, and both are drawn.
    assert_eq!(front(&view, cx), before);
    view.read_with(cx, |this, _| {
        assert!(this.split_shown());
        assert!(this.view_shown(crate::groups::Item::Browser));
    });
}
