//! Tab groups side by side.

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::Places;
use orcxide_protocol::RuntimeDirectory;

use super::{asked, click_selector, workbench};
use crate::groups::{Item, Side};
use crate::workbench::Workbench;

/// The strip of each group, a terminal by its place among the tabs and a file by its name, with `*` on what the
/// group shows and `>` before the focused one.
fn strips(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| {
        let workspace = workbench.workspace();
        let groups = &workspace.groups;
        groups
            .iter()
            .map(|group| {
                let names = group.items.iter().map(|&item| {
                    let mut name = match item {
                        Item::Terminal(id) => {
                            let at = workspace.tabs.iter().position(|tab| tab.id == id);
                            at.expect("a tab").to_string()
                        }
                        Item::File(id) => {
                            let file = workbench.files.iter().find(|file| file.id == id);
                            let path = &file.expect("a file").path;
                            let name = path.file_name().expect("a name").to_string_lossy();
                            name.split('-').next_back().unwrap_or_default().to_owned()
                        }
                        Item::Diff => "diff".to_owned(),
                        Item::Browser => "web".to_owned(),
                    };
                    if group.shown == Some(item) {
                        name.push('*');
                    }
                    name
                });
                let mark = if groups.focused_id() == group.id {
                    ">"
                } else {
                    ""
                };
                format!("{mark}{}", names.collect::<Vec<_>>().join(" "))
            })
            .collect()
    })
}

/// Move the tab in front into a new group on this side of its own.
fn move_front(view: &Entity<Workbench>, side: Side, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let item = workbench.front_item().expect("in front");
            let group = workbench.workspace().groups.focused_id();
            workbench.move_to_split(item, group, side, window, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn tabs_stand_in_groups_side_by_side(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    assert_eq!(strips(&view, cx), [">0 1 2*"]);
    move_front(&view, Side::Right, cx);
    assert_eq!(strips(&view, cx), ["0 1*", ">2*"]);
    // A new tab goes to the focused group, and the keys go among its tabs only.
    cx.simulate_keystrokes("ctrl-t");
    assert_eq!(strips(&view, cx), ["0 1*", ">2 3*"]);
    cx.simulate_keystrokes("ctrl-shift-]");
    assert_eq!(strips(&view, cx), ["0 1*", ">2* 3"]);
    cx.simulate_keystrokes("alt-2");
    assert_eq!(strips(&view, cx), ["0 1*", ">2 3*"]);
    // Pressing in the other group gives it the focus.
    click_selector("tab-group-0", cx);
    assert_eq!(strips(&view, cx), [">0 1*", "2 3*"]);
    // A group goes with its last tab, and its neighbor has the focus.
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(strips(&view, cx), [">0*", "1 2*"]);
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(strips(&view, cx), [">0 1*"]);
}

#[gpui_kit::test]
fn closing_a_split_asks_about_unsaved_changes_and_keeps_them(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-groups-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("groups-note");
    std::fs::write(&file, "text").expect("written");
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    super::edit(&view, &file, cx);
    assert_eq!(strips(&view, cx), [">0 1 note*"]);
    move_front(&view, Side::Down, cx);
    assert_eq!(strips(&view, cx), ["0 1*", ">note*"]);
    // With the file in front of its group, the key for a split of the terminal does nothing to the other group.
    cx.simulate_keystrokes("ctrl-shift-d");
    assert_eq!(super::shape(&view, cx), (vec![1, 1], 1));

    let close = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let group = workbench.workspace().groups.focused_id();
                workbench.close_group(group, window, cx);
            });
        });
        cx.run_until_parked();
    };
    close(cx);
    assert!(asked(&view, cx).expect("asked").contains("unsaved changes"));
    cx.simulate_keystrokes("escape");
    assert_eq!(strips(&view, cx), ["0 1*", ">note*"]);
    close(cx);
    cx.simulate_keystrokes("tab enter");
    assert_eq!(strips(&view, cx), [">0 1*"]);
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "text");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_browser_and_the_diffs_are_tabs_of_a_group(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-shift-b");
    assert_eq!(strips(&view, cx), [">0 web*"]);
    move_front(&view, Side::Right, cx);
    assert_eq!(strips(&view, cx), ["0*", ">web*"]);
    // The key for a split of the terminal does nothing to the other group.
    cx.simulate_keystrokes("ctrl-shift-d");
    assert_eq!(super::shape(&view, cx), (vec![1], 0));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.go_to_item(Item::Diff, window, cx);
        });
    });
    assert_eq!(strips(&view, cx), ["0*", ">web diff*"]);
    // Pressing in the terminal leaves the other group as it is.
    click_selector("tab-group-0", cx);
    assert_eq!(strips(&view, cx), [">0*", "web diff*"]);
    // The key of the browser leads to its tab.
    cx.simulate_keystrokes("ctrl-shift-b");
    assert_eq!(strips(&view, cx), ["0*", ">web* diff"]);
    // Ctrl+W closes the tab in front, and no terminal.
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(strips(&view, cx), ["0*", ">diff*"]);
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(strips(&view, cx), [">0*"]);
    assert_eq!(super::shape(&view, cx), (vec![1], 0));
}

/// Drag the tab of the browser from where it is to a point of what a group shows, given as parts of its size.
fn drag_browser_to(body: &'static str, at: (f32, f32), cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let from = cx.debug_bounds("browser-tab").expect("the tab").center();
    let body = cx.debug_bounds(body).expect("the group");
    let to = gpui_kit::point(
        body.left() + body.size.width * at.0,
        body.top() + body.size.height * at.1,
    );
    let held = gpui_kit::Modifiers::default();
    cx.simulate_mouse_down(from, gpui_kit::MouseButton::Left, held);
    // A first move starts the drag.
    cx.simulate_mouse_move(to, gpui_kit::MouseButton::Left, held);
    cx.simulate_mouse_move(to, gpui_kit::MouseButton::Left, held);
    cx.run_until_parked();
    cx.simulate_mouse_up(to, gpui_kit::MouseButton::Left, held);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_tab_is_dragged_into_a_new_group_and_back(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-shift-b");
    assert_eq!(strips(&view, cx), [">0 web*"]);
    drag_browser_to("group-body-0", (0.9, 0.5), cx);
    assert_eq!(strips(&view, cx), ["0*", ">web*"]);
    drag_browser_to("group-body-0", (0.5, 0.9), cx);
    assert_eq!(strips(&view, cx), ["0*", ">web*"]);
    // The middle of a group takes the tab in, and the group it left is gone.
    drag_browser_to("group-body-0", (0.5, 0.5), cx);
    assert_eq!(strips(&view, cx), [">0 web*"]);
}

#[gpui_kit::test]
fn the_groups_come_back_with_a_new_window(first: &mut TestAppContext, second: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!("orcxide-groups-ui-{}", std::process::id()));
    let directory = RuntimeDirectory::new(path);
    let served = directory.clone();
    let places = Places {
        registry: directory.path().join("registry.json"),
        worktrees: directory.path().join("workspaces"),
    };
    let daemon = std::thread::spawn(move || orcxide_daemon::serve(&served, places));
    {
        let (view, cx) = super::connected(&directory, first);
        cx.simulate_keystrokes("ctrl-t ctrl-t");
        move_front(&view, Side::Down, cx);
        cx.simulate_keystrokes("ctrl-t");
        assert_eq!(strips(&view, cx), ["0 1*", ">2 3*"]);
        click_selector("tab-group-0", cx);
        assert_eq!(strips(&view, cx), [">0 1*", "2 3*"]);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    let (view, cx) = super::connected(&directory, second);
    assert_eq!(strips(&view, cx), [">0 1*", "2 3*"]);
    assert_eq!(super::shape(&view, cx), (vec![1, 1, 1, 1], 1));

    let mut stream = orcxide_protocol::connect(&directory).expect("connect");
    let stop = orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop);
    orcxide_protocol::write_frame(&mut stream, &stop).expect("stop");
    assert!(daemon.join().expect("join").expect("serve"));
    let _ = std::fs::remove_dir_all(directory.path());
}
