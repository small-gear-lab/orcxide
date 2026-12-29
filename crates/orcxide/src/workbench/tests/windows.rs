//! Tabs and workspaces in several windows, with real shells.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_protocol::RuntimeDirectory;

use super::super::Workbench;
use super::super::confirm::Line;
use super::super::windows::{Destination, Moved};
use super::{connected, serve, stop, workbench};
use crate::groups::{Item, Side};

/// The workbench of the window beside the main one, which there is one of.
fn beside(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<Entity<Workbench>> {
    cx.executor().run_until_parked();
    cx.read_entity(view, |this, cx| {
        let others = this.other_windows(cx);
        assert!(others.len() < 2);
        others.into_iter().next().map(|other| other.workbench)
    })
}

fn move_to(view: &Entity<Workbench>, moved: Moved, to: Destination, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, |this, cx| this.move_to_window(moved, to, cx)));
    cx.run_until_parked();
}

fn tabs(view: &Entity<Workbench>, cx: &VisualTestContext) -> usize {
    cx.read_entity(view, |this, _| {
        this.workspaces.iter().map(|w| w.tabs.len()).sum()
    })
}

/// Type `line` into the shell that `view` shows, and wait for `expected` on its screen.
fn run(view: &Entity<Workbench>, line: &str, expected: &str, cx: &mut VisualTestContext) {
    let pane = cx.read_entity(view, |this, _| this.active_view().expect("a pane").clone());
    cx.update(|_, cx| pane.read(cx).paste(&format!("{line}\n")));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let shown = cx.read_entity(&pane, |pane, _| pane.screen_text());
        if shown.lines().any(|row| row.ends_with(expected)) {
            return;
        }
        assert!(Instant::now() < deadline, "no {expected:?} in {shown:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn second_tab(view: &Entity<Workbench>, cx: &mut VisualTestContext) -> super::super::Id {
    cx.update(|window, cx| view.update(cx, |this, cx| this.open_shell_tab(window, cx)));
    cx.run_until_parked();
    cx.read_entity(view, |this, _| this.tab().expect("a tab").id)
}

#[gpui_kit::test]
fn a_tab_goes_to_a_new_window_and_comes_back_with_its_program(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let tab = second_tab(&view, cx);
    run(&view, "kept=$((40+2))", "", cx);
    move_to(&view, Moved::Tab(tab), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 1));
    // Unread activity there is counted by the main window.
    let unread = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        cx.read(|cx| view.read(cx).unread_everywhere(cx))
    };
    assert_eq!(unread(&view, cx), 0);
    cx.update(|_, cx| other.update(cx, |this, _| this.workspaces[0].tabs[0].unread = true));
    assert_eq!(unread(&view, cx), 1);
    cx.update(|_, cx| other.update(cx, |this, _| this.workspaces[0].tabs[0].unread = false));
    // The same shell, heard in its new window.
    run(&other, "echo still$kept", "still42", cx);

    // Its size is kept with what is in it.
    let there = cx.read(|cx| view.read(cx).window_of(1, cx).map(|w| w.window));
    let beside_it = VisualTestContext::from_window(there.expect("its window"), cx);
    beside_it.simulate_resize(gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(700.)));
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let kept = cx.read_entity(&other, |this, _| this.kept_bounds());
    assert_eq!(
        kept.map(|[_, _, width, height]| (width, height)),
        Some((1000, 700))
    );

    // Closing that window gives the tab back.
    cx.update(|_, cx| other.update(cx, Workbench::give_back));
    assert!(beside(&view, cx).is_none());
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(tabs(&view, cx), 2);
    run(&view, "echo back$kept", "back42", cx);
}

#[gpui_kit::test]
fn a_workspace_that_is_elsewhere_is_shown_there_and_named_when_it_is_removed(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-windows-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = workbench(cx);
    let path: PathBuf = root.clone();
    let shown = path.clone();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.show_workspace(Some(shown), window, cx));
    });
    cx.run_until_parked();
    move_to(
        &view,
        Moved::Workspace(Some(path.clone())),
        Destination::New,
        cx,
    );
    let other = beside(&view, cx).expect("a second window");
    cx.read_entity(&view, |this, cx| {
        assert!(!this.holds(Some(&path)));
        assert!(this.elsewhere(&path, cx).is_some());
    });
    // Showing it here shows it there, without a second set of terminals.
    let shown = path.clone();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.show_workspace(Some(shown), window, cx));
    });
    cx.run_until_parked();
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 1));

    // Removing the workspace names what runs in the other window, and ends it there.
    cx.read_entity(&view, |this, cx| {
        let lines = this.going_with(&path, cx);
        assert!(
            lines
                .iter()
                .any(|line| matches!(line, Line::Warning(said) if said.contains('1'))),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| matches!(line, Line::Item(_))));
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.drop_workspace(&path, window, cx));
    });
    assert!(beside(&view, cx).is_none());
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(tabs(&view, cx), 1);
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn the_tab_of_a_file_goes_to_another_window_only_once_saved(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("orcxide-move-file-{}", std::process::id()));
    std::fs::write(&file, "text").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| view.update(cx, |this, cx| this.view_file(&file, window, cx)));
    cx.run_until_parked();
    let id = cx.read_entity(&view, |this, _| this.files[0].id);
    move_to(&view, Moved::File(id), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    let files = |of: &Entity<Workbench>, cx: &VisualTestContext| {
        cx.read_entity(of, |this, _| {
            this.files
                .iter()
                .map(|f| f.path.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(files(&view, cx), Vec::<PathBuf>::new());
    assert_eq!(files(&other, cx), std::slice::from_ref(&file));
    // No terminal was opened there for it.
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 0));

    // With changes that are not saved it stays, also on the way back to the main window.
    let handle = cx.read_entity(&view, |this, cx| this.other_windows(cx)[0].window);
    cx.cx
        .update_window(handle, |_, window, _| window.activate_window())
        .expect("the window");
    let mut there = VisualTestContext::from_window(handle, &cx.cx);
    there.simulate_input("new ");
    there.run_until_parked();
    let id = there.read_entity(&other, |this, _| this.files[0].id);
    move_to(&other, Moved::File(id), Destination::Window(0), &mut there);
    move_to(
        &other,
        Moved::Workspace(None),
        Destination::Window(0),
        &mut there,
    );
    assert_eq!(files(&other, &there), std::slice::from_ref(&file));
    assert_eq!(files(&view, &there), Vec::<PathBuf>::new());
    std::fs::remove_file(&file).expect("removed");
}

#[gpui_kit::test]
fn the_main_window_keeps_a_shell_when_its_last_tab_goes(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let tab = cx.read_entity(&view, |this, _| this.tab().expect("a tab").id);
    move_to(&view, Moved::Tab(tab), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 1));
}

#[gpui_kit::test]
fn the_windows_and_their_tabs_come_back(first: &mut TestAppContext, second: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-windows-again-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let directory = RuntimeDirectory::new(root.join("runtime"));
    let daemon = serve(&directory, &root);
    {
        let (view, cx) = connected(&directory, first);
        let tab = second_tab(&view, cx);
        move_to(&view, Moved::Tab(tab), Destination::New, cx);
        let other = beside(&view, cx).expect("a second window");
        run(&other, "echo apart$((1+1))", "apart2", cx);
        // What is in the other window is not left over.
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.read_terminals(window, cx));
        });
        std::thread::sleep(Duration::from_millis(200));
        cx.run_until_parked();
        cx.read_entity(&view, |this, _| {
            assert_eq!(this.usage.resources.orphans, []);
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }

    let (view, cx) = connected(&directory, second);
    let other = beside(&view, cx).expect("the second window again");
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 1));
    run(&other, "echo again$((2+2))", "again4", cx);
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn an_unsaved_file_keeps_its_workspace_and_counts_from_every_window(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-windows-file-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("note.txt");
    std::fs::write(&file, "one\n").expect("file");
    let (view, cx) = workbench(cx);
    let (shown, opened) = (root.clone(), file.clone());
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.show_workspace(Some(shown), window, cx);
            this.view_file(&opened, window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("typed ");
    cx.run_until_parked();
    let moved = Moved::Workspace(Some(root.clone()));
    move_to(&view, moved.clone(), Destination::New, cx);
    assert!(beside(&view, cx).is_none(), "moved with unsaved changes");
    cx.read_entity(&view, |this, cx| {
        assert_eq!(this.unsaved_files(cx), std::slice::from_ref(&file));
    });

    // Saved, it moves; typed into over there, removing it here still says so.
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    move_to(&view, moved, Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    let window = cx.read_entity(&view, |this, cx| this.other_windows(cx)[0].window);
    cx.update(|_, cx| {
        window
            .update(cx, |_, window, cx| {
                other.update(cx, |this, cx| {
                    this.view_file(&file, window, cx);
                });
            })
            .expect("the window");
    });
    {
        let mut there = VisualTestContext::from_window(window, cx);
        there.run_until_parked();
        there.simulate_input("more ");
        there.run_until_parked();
    }
    cx.read_entity(&view, |this, cx| {
        assert_eq!(this.unsaved_files(cx), [] as [PathBuf; 0]);
        assert_eq!(this.unsaved_anywhere(cx), std::slice::from_ref(&file));
        assert!(this.in_use(&root, cx));
        let lines = this.going_with(&root, cx);
        assert!(
            lines
                .iter()
                .any(|l| matches!(l, Line::Warning(said) if said.contains("note.txt"))),
            "{lines:?}"
        );
    });
    // And the main window does not close over it.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| assert!(!this.may_close_window(window, cx)));
    });
    cx.run_until_parked();
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn a_window_beside_the_main_one_lists_what_is_in_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let tab = second_tab(&view, cx);
    move_to(&view, Moved::Tab(tab), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    cx.read_entity(&other, |this, cx| {
        assert!(this.is_secondary());
        assert_eq!(this.other_windows(cx).len(), 1);
    });
    // There is one dashboard, of the main window.
    cx.update(|_, cx| {
        other.update(cx, |this, cx| {
            this.set_dashboard(
                crate::config::DashboardConfig {
                    enabled: true,
                    ..Default::default()
                },
                cx,
            );
            assert!(!this.dashboard.config.enabled);
        });
    });
}

#[gpui_kit::test]
fn what_open_new_window_names_gets_a_window_once(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-claimed-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = workbench(cx);
    let claim = |cx: &mut VisualTestContext| {
        let claim = crate::requests::Claim::Workspace(root.clone());
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_claimed(claim, window, cx)));
        cx.run_until_parked();
    };
    claim(cx);
    let other = beside(&view, cx).expect("a second window");
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 1));
    // Asked again, the window that holds it comes to the front; there is no third one.
    claim(cx);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 1));
}

#[gpui_kit::test]
fn the_browser_that_a_split_asks_for_stands_beside_the_terminal(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let workspace = this.workspace().path.clone();
            this.browser_asked(
                workspace,
                None,
                Some(crate::groups::Side::Right),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        let groups = &this.workspace().groups;
        assert!(groups.is_split());
        let browser = groups.of(crate::groups::Item::Browser).expect("a group");
        // The keys stay with the terminal.
        assert_ne!(groups.focused_id(), browser);
        assert_eq!(
            groups.get(browser).and_then(|group| group.shown),
            Some(crate::groups::Item::Browser)
        );
    });
}

#[gpui_kit::test]
fn the_activity_of_every_window_is_listed_and_acted_on(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let tab = second_tab(&view, cx);
    move_to(&view, Moved::Tab(tab), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    cx.update(|_, cx| {
        other.update(cx, |this, _| {
            let tab = &mut this.workspaces[0].tabs[0];
            tab.status = Some(crate::status::Status::Done);
            tab.unread = true;
        });
    });
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_activity(window, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("activity-row-0").is_some());
    cx.update(|_, cx| view.update(cx, Workbench::mark_all_read));
    cx.run_until_parked();
    let unread = cx.read_entity(&other, |this, _| this.workspaces[0].tabs[0].unread);
    assert!(!unread);
}

#[gpui_kit::test]
fn the_tab_of_the_diffs_goes_to_another_window(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let tab = second_tab(&view, cx);
    move_to(&view, Moved::Tab(tab), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.workspace_mut().groups.show(Item::Diff);
        });
    });
    let has = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        cx.read_entity(view, |this, _| {
            this.workspaces
                .iter()
                .any(|w| w.groups.of(Item::Diff).is_some())
        })
    };
    assert!(has(&view, cx));
    move_to(
        &view,
        Moved::View(None, Item::Diff),
        Destination::Window(1),
        cx,
    );
    assert!(!has(&view, cx));
    assert!(has(&other, cx));
}

#[gpui_kit::test]
fn a_group_goes_to_another_window_as_a_group(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let first = cx.read_entity(&view, |this, _| this.tab().expect("a tab").id);
    let second = second_tab(&view, cx);
    let third = second_tab(&view, cx);
    let group = cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let beside = this.workspace().groups.focused_id();
            this.move_to_split(Item::Terminal(second), beside, Side::Right, window, cx);
            let own = this.workspace().groups.of(Item::Terminal(second));
            let own = own.expect("its group");
            this.move_item(Item::Terminal(third), own, 1, window, cx);
            own
        })
    });
    cx.run_until_parked();
    move_to(&view, Moved::Group(None, group), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    assert_eq!((tabs(&view, cx), tabs(&other, cx)), (1, 2));
    cx.read_entity(&view, |this, _| {
        assert!(!this.workspace().groups.is_split());
        assert_eq!(this.tab().map(|tab| tab.id), Some(first));
    });
    // The window has nothing but the group, which a new window would only take the place of.
    let there = cx.read_entity(&other, |this, _| this.workspace().groups.focused_id());
    cx.read_entity(&other, |this, _| {
        assert!(this.would_only_change_windows(&Moved::Group(None, there)));
    });

    // Back beside what stayed, in the order of its strip.
    let handle = cx.read_entity(&view, |this, cx| this.other_windows(cx)[0].window);
    let mut over = VisualTestContext::from_window(handle, &cx.cx);
    move_to(
        &other,
        Moved::Group(None, there),
        Destination::Window(0),
        &mut over,
    );
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    cx.read_entity(&view, |this, _| {
        let strips: Vec<usize> = this
            .workspace()
            .groups
            .iter()
            .map(|g| g.items.len())
            .collect();
        assert_eq!(strips, [1, 2]);
        let shown = this.workspace().groups.focused().and_then(|g| g.shown);
        assert_eq!(shown, this.tab().map(|tab| Item::Terminal(tab.id)));
    });
}

#[gpui_kit::test]
fn a_terminal_of_an_ssh_host_goes_to_another_window(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let tab = second_tab(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.tab_mut().expect("a tab").host = Some(crate::saved::OnHost {
                agent: None,
                host: "box".to_owned(),
                directory: None,
                session: None,
            });
        });
    });
    move_to(&view, Moved::Tab(tab), Destination::New, cx);
    let other = beside(&view, cx).expect("a second window");
    cx.read_entity(&other, |this, _| {
        let host = this.tab().and_then(|tab| tab.host.as_ref());
        assert_eq!(host.map(|on| on.host.as_str()), Some("box"));
    });
    // What goes with the host is named and closed wherever it is.
    cx.read_entity(&view, |this, cx| {
        assert_eq!(this.terminals_anywhere_on("box", None, cx).len(), 1);
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let going = this.going_on_host("box", None, cx);
            this.close_going(going, window, cx);
        });
    });
    assert!(beside(&view, cx).is_none());
    assert_eq!(tabs(&view, cx), 1);
}

#[gpui_kit::test]
fn the_browser_tab_goes_to_another_window_and_is_shown_there(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            assert!(this.browser_beside(window, cx));
        });
    });
    cx.run_until_parked();
    move_to(
        &view,
        Moved::View(None, Item::Browser),
        Destination::New,
        cx,
    );
    let other = beside(&view, cx).expect("a second window");
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.workspace().groups.of(Item::Browser), None);
    });
    cx.read_entity(&other, |this, _| assert!(this.view_shown(Item::Browser)));
    // Asked for here, it is shown where its tab is, without a second one.
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_browser(window, cx)));
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.workspace().groups.of(Item::Browser), None);
    });
    // Closing its tab there leaves that window with nothing.
    let handle = cx.read_entity(&view, |this, cx| this.other_windows(cx)[0].window);
    cx.update(|_, cx| {
        handle
            .update(cx, |_, window, cx| {
                other.update(cx, |this, cx| this.close_view(Item::Browser, window, cx));
            })
            .expect("the window");
    });
    assert!(beside(&view, cx).is_none());
}
