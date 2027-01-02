//! Tab groups side by side.

use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::Places;
use orcxide_protocol::RuntimeDirectory;

use super::{asked, click_selector, wait_until_busy, workbench};
use crate::groups::{Item, Side};
use crate::saved::SavedBrowser;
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
                        Item::Graph => "graph".to_owned(),
                        Item::Browser => "web".to_owned(),
                        Item::Emulator => "emulator".to_owned(),
                    };
                    let pinned = match item {
                        Item::Terminal(id) => workspace.tabs.iter().any(|t| t.id == id && t.pinned),
                        Item::File(id) => workbench.files.iter().any(|f| f.id == id && f.pinned),
                        Item::Diff | Item::Graph | Item::Browser | Item::Emulator => false,
                    };
                    if pinned {
                        name.push('!');
                    }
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
fn closing_a_split_with_a_running_program_asks_first(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    move_front(&view, Side::Right, cx);
    cx.simulate_input("sleep 30");
    cx.simulate_keystrokes("enter");
    wait_until_busy(&view, cx);
    assert_eq!(strips(&view, cx), ["0*", ">1*"]);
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
    assert_eq!(
        asked(&view, cx).expect("asked"),
        "Stop the running command?\nRunning programs that will be stopped: 1\nsleep"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(strips(&view, cx), ["0*", ">1*"]);
    close(cx);
    cx.simulate_keystrokes("tab enter");
    assert_eq!(strips(&view, cx), [">0*"]);
}

/// A new directory for the files and drafts of a test.
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    root
}

/// What is typed into the file of the tab, whether it is unsaved, and what happened to it on disk.
fn typed(
    view: &Entity<Workbench>,
    file: &Path,
    cx: &mut VisualTestContext,
) -> (String, bool, String) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let id = workbench.files.iter().find(|open| open.path == file);
            let id = id.expect("a tab").id;
            workbench.show_file_tab(id, window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(view, |workbench, cx| {
        let (text, outside, _) = workbench.shown_text(cx);
        let unsaved = workbench.unsaved_files(cx).contains(&file.to_path_buf());
        (text, unsaved, format!("{outside:?}"))
    })
}

fn tick(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, Workbench::keep_for_restart));
}

fn drafts(directory: &Path) -> usize {
    std::fs::read_dir(directory).map_or(0, Iterator::count)
}

/// A window of its own, without a daemon and so without a layout, that keeps its drafts in `directory`.
fn with_drafts<'a>(
    directory: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        crate::workbench::bind_keys(cx);
    });
    let directory = directory.to_owned();
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::with(
            orcxide_terminal::SpawnOptions::default(),
            crate::backend::Backend::Local(None),
            crate::config::FontConfig::default(),
            window,
            cx,
            |workbench, _, _| workbench.set_drafts_directory(directory),
        )
    });
    cx.run_until_parked();
    (view, cx)
}

#[gpui_kit::test]
fn what_was_not_saved_comes_back_also_without_a_layout(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
    third: &mut TestAppContext,
) {
    let root = scratch("drafts");
    let kept = root.join("drafts");
    let (same, written, gone) = (
        root.join("a-same"),
        root.join("a-written"),
        root.join("a-gone"),
    );
    for file in [&same, &written, &gone] {
        std::fs::write(file, "text").expect("written");
    }
    {
        let (view, cx) = with_drafts(&kept, first);
        for file in [&same, &written, &gone] {
            super::edit(&view, file, cx);
        }
        tick(&view, cx);
        assert_eq!(drafts(&kept), 3);
        // Gone without being asked, as a window that is killed.
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    std::fs::write(&written, "by another").expect("written");
    std::fs::remove_file(&gone).expect("removed");
    {
        let (view, cx) = with_drafts(&kept, second);
        let back = |text: &str, outside: &str| (text.to_owned(), true, outside.to_owned());
        assert_eq!(typed(&view, &same, cx), back("new text", "Same"));
        assert_eq!(typed(&view, &written, cx), back("new text", "Changed"));
        assert_eq!(typed(&view, &gone, cx), back("new text", "Deleted"));
        // Saving does not write over what another wrote.
        typed(&view, &written, cx);
        cx.simulate_keystrokes("ctrl-s");
        assert_eq!(
            std::fs::read_to_string(&written).expect("read"),
            "by another"
        );
        // What is saved or given up has no draft any more.
        typed(&view, &same, cx);
        cx.simulate_keystrokes("ctrl-s");
        tick(&view, cx);
        assert_eq!(drafts(&kept), 2);
        cx.simulate_keystrokes("ctrl-w");
        typed(&view, &written, cx);
        cx.simulate_keystrokes("ctrl-w tab enter");
        cx.run_until_parked();
        assert_eq!(drafts(&kept), 1);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    let (view, cx) = with_drafts(&kept, third);
    let names = cx.read_entity(&view, |workbench, _| {
        let files = workbench.files.iter();
        files.map(|file| file.path.clone()).collect::<Vec<_>>()
    });
    assert_eq!(names, [gone]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Pin the second terminal and the file of the first group, and the file of the second.
fn pin(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let second = workbench.workspace().tabs[1].id;
            workbench.toggle_tab_pin(second, window, cx);
            for name in ["a-clean", "a-edited"] {
                let mut files = workbench.files.iter();
                let file = files.find(|file| file.path.ends_with(name)).expect("open");
                let id = file.id;
                workbench.toggle_file_pin(id, cx);
            }
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn closing_a_split_with_a_pinned_tab_asks_first(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    move_front(&view, Side::Right, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let id = workbench.tab().expect("tab").id;
            workbench.toggle_tab_pin(id, window, cx);
            let group = workbench.workspace().groups.focused_id();
            workbench.close_group(group, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(
        asked(&view, cx)
            .expect("asked")
            .starts_with("Close pinned tab?")
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(strips(&view, cx), ["0 1*", ">2!*"]);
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
    let root = scratch("reopened");
    let (clean, edited) = (root.join("a-clean"), root.join("a-edited"));
    for file in [&clean, &edited] {
        std::fs::write(file, "text").expect("written");
    }
    let kept = root.join("drafts");
    let pages = SavedBrowser {
        pages: vec!["https://example.com/".to_owned(), "about:blank".to_owned()],
        shown: 1,
        viewports: Vec::new(),
        workspaces: Vec::new(),
        fronts: Vec::new(),
        profiles: Vec::new(),
    };
    let strips_then = ["0! clean!* 1", ">edited!* 2 3 web diff"];
    {
        let drafts = kept.clone();
        let (view, cx) = super::connected_with(&directory, first, |workbench| {
            workbench.set_drafts_directory(drafts);
        });
        cx.simulate_keystrokes("ctrl-t ctrl-t");
        move_front(&view, Side::Down, cx);
        cx.simulate_keystrokes("ctrl-t");
        assert_eq!(strips(&view, cx), ["0 1*", ">2 3*"]);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                // The pages of the browser as they were before; the browser itself is not started by a test.
                workbench.toggle_browser(window, cx);
                workbench.browser.kept = Some(pages.clone());
                workbench.go_to_item(Item::Diff, window, cx);
            });
        });
        super::edit(&view, &edited, cx);
        click_selector("tab-group-0", cx);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.view_file(&clean, window, cx));
        });
        assert_eq!(strips(&view, cx), [">0 1 clean*", "2 3 web diff edited*"]);
        click_selector("tab-group-1", cx);
        assert_eq!(strips(&view, cx), ["0 1 clean*", ">2 3 web diff edited*"]);
        pin(&view, cx);
        assert_eq!(strips(&view, cx), strips_then);
        tick(&view, cx);
        // Saving gets no answer: an asked question on the same connection is answered after the layout is taken, so
        // that the next window cannot ask before it.
        cx.read_entity(&view, |workbench, _| {
            assert!(workbench.backend.load_layout().is_some());
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    let (view, cx) = super::connected_with(&directory, second, |workbench| {
        workbench.set_drafts_directory(kept);
    });
    assert_eq!(strips(&view, cx), strips_then);
    cx.read_entity(&view, |workbench, cx| {
        assert_eq!(workbench.unsaved_files(cx), std::slice::from_ref(&edited));
        assert_eq!(workbench.shown_text(cx).0, "new text");
        assert_eq!(workbench.browser.kept, Some(pages.clone()));
    });
    assert_eq!(std::fs::read_to_string(&edited).expect("read"), "text");

    let mut stream = orcxide_protocol::connect(&directory).expect("connect");
    let stop = orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop);
    orcxide_protocol::write_frame(&mut stream, &stop).expect("stop");
    assert!(daemon.join().expect("join").expect("serve"));
    let _ = std::fs::remove_dir_all(directory.path());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_draft_of_a_large_file_is_written_aside_and_never_comes_back_once_saved(
    cx: &mut TestAppContext,
) {
    let root = scratch("large-drafts");
    let kept = root.join("drafts");
    let large = root.join("large");
    let text = "line\n".repeat(600_000);
    std::fs::write(&large, &text).expect("written");
    let (view, cx) = with_drafts(&kept, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&large, window, cx));
    });
    cx.run_until_parked();
    cx.simulate_input("x");
    tick(&view, cx);
    cx.run_until_parked();
    let held = std::fs::read_dir(&kept)
        .expect("drafts")
        .map(|entry| entry.expect("entry").path())
        .collect::<Vec<_>>();
    assert_eq!(held.len(), 1);
    let draft = std::fs::read_to_string(&held[0]).expect("draft");
    assert!(draft.contains("xline"), "what was typed is kept");

    // Saved while the next draft is being written: that one is not put in place.
    cx.simulate_input("y");
    tick(&view, cx);
    cx.simulate_keystrokes("ctrl-s");
    tick(&view, cx);
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&large).expect("read"),
        format!("xy{text}")
    );
    let left = std::fs::read_dir(&kept).expect("drafts").filter(|entry| {
        let path = entry.as_ref().expect("entry").path();
        path.extension().is_some_and(|end| end == "json")
    });
    assert_eq!(left.count(), 0);
    let _ = std::fs::remove_dir_all(&root);
}
