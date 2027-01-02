//! The Threads section, in a window with a stand-in for the agent.

use std::path::Path;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::super::Workbench;
use super::super::sections::Section;
use super::super::tests::{click_selector, menu_of, until, with_project, workbench};
use super::super::unified_sidebar::Under;

/// A stand-in for Claude Code that says it has finished its turn.
const AGENT: &str = "#!/bin/sh\nprintf c-1 > \"$ORCXIDE_STATUS.session\"\nprintf claude > \"$ORCXIDE_STATUS.agent\"\n\
     printf done > \"$ORCXIDE_STATUS\"\ncat\n:\n";

fn set_up<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    crate::stand_in::write(bin.join("claude"), AGENT);
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(bin.into_os_string());
            this.status_directory = Some(root.join("status"));
            this.set_view_file(root.join("view.json"), cx);
        });
    });
    cx.run_until_parked();
    (view, cx)
}

fn scratch(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    root
}

/// Read what the agents say until `done` is so.
fn heard(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&Workbench) -> bool,
) {
    until(cx, what, |cx| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.read_statuses(window, cx)));
        cx.read_entity(view, |this, _| done(this))
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
}

fn counts(this: &Workbench) -> (usize, usize) {
    (this.kept.threads.open.len(), this.kept.threads.done.len())
}

/// Start a thread in Home and wait until its agent has told of itself.
fn start(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    click_selector("new-thread", cx);
    heard(view, cx, "listed", |this| {
        this.kept
            .threads
            .open
            .iter()
            .any(|row| row.kept && row.pane.is_some())
    });
}

#[gpui_kit::test]
fn a_thread_is_started_moved_to_done_reopened_and_deleted(cx: &mut TestAppContext) {
    let root = scratch("threads");
    let (view, cx) = set_up(&root, cx);
    assert!(cx.debug_bounds("threads-heading").is_none(), "off at first");
    cx.update(|_, cx| {
        view.update(cx, |this, cx| this.show_section(Section::Threads, true, cx));
    });
    start(&view, cx);
    assert!(root.join("threads/home").is_dir());
    assert!(cx.debug_bounds("thread-0").is_some());

    menu_of("thread-0", "down enter", cx);
    heard(&view, cx, "done", |this| counts(this) == (0, 1));
    assert!(cx.debug_bounds("thread-done-row-0").is_none(), "folded");
    click_selector("threads-done", cx);
    cx.run_until_parked();
    menu_of("thread-done-row-0", "down enter", cx);
    heard(&view, cx, "reopened", |this| counts(this) == (1, 0));
    let kept = std::fs::read_to_string(root.join("threads.json")).expect("written");
    assert!(kept.contains("\"c-1\""), "{kept}");

    menu_of("thread-0", "down", cx);
    // Past "Snooze".
    cx.simulate_keystrokes("down down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let said = cx
        .read_entity(&view, |this, _| this.asked())
        .expect("asked");
    assert!(
        said.contains("This closes the pane, stops any running agent"),
        "{said}"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&view, |this, _| counts(this)), (1, 0));

    menu_of("thread-0", "down", cx);
    // Past "Snooze".
    cx.simulate_keystrokes("down down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("delete-thread", cx);
    heard(&view, cx, "deleted", |this| counts(this) == (0, 0));
    // The window stays without the last terminal.
    cx.read_entity(&view, |this, _| assert!(this.nothing_here()));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_thread_whose_terminal_is_closed_stays_until_it_is_deleted(cx: &mut TestAppContext) {
    let root = scratch("threads-closed");
    let (view, cx) = set_up(&root, cx);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| this.show_section(Section::Threads, true, cx));
    });
    start(&view, cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.open_shell_tab(window, cx);
            let pane = this.kept.threads.open[0].pane.expect("open");
            this.close_panes(&[pane], window, cx);
        });
    });
    heard(&view, cx, "closed", |this| {
        this.kept.threads.open.iter().any(|row| row.pane.is_none())
    });
    menu_of("thread-0", "down", cx);
    // Past "Snooze".
    cx.simulate_keystrokes("down down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let said = cx
        .read_entity(&view, |this, _| this.asked())
        .expect("asked");
    assert!(
        said.contains("This removes the thread from the sidebar."),
        "{said}"
    );
    cx.refresh().expect("drawn");
    click_selector("delete-thread", cx);
    heard(&view, cx, "deleted", |this| counts(this) == (0, 0));

    // Only once told not to ask is it deleted at once.
    start(&view, cx);
    view.update(cx, |this, _| this.stop_asking("confirmations.threads"));
    menu_of("thread-0", "down", cx);
    cx.simulate_keystrokes("down down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&view, |this, _| this.asked()), None);
    heard(&view, cx, "deleted unasked", |this| counts(this) == (0, 0));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_unified_sidebar_lists_the_threads_and_its_start_page_sends_a_first_message(
    cx: &mut TestAppContext,
) {
    let root = scratch("unified");
    let (view, cx) = set_up(&root, cx);
    let script = AGENT.replace(
        "cat\n",
        &format!("echo \"$@\" >> '{}'\ncat\n", root.join("asked").display()),
    );
    crate::stand_in::write(root.join("bin/claude"), &script);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.prefs.unified_sidebar = true;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("threads-heading").is_none(), "one list");
    click_selector("unified-new", cx);
    cx.run_until_parked();
    cx.simulate_input("tidy the notes");
    cx.simulate_keystrokes("enter");
    heard(&view, cx, "listed", |this| {
        this.kept.threads.open.iter().any(|row| row.pane.is_some())
    });
    let asked = || std::fs::read_to_string(root.join("asked")).unwrap_or_default();
    until(cx, "not asked", |_| asked().contains("tidy the notes"));
    assert!(cx.debug_bounds("thread-0").is_some());
    // The keys that go from one workspace to the next go through the threads of this list.
    let thread = cx.read_entity(&view, |this, _| this.kept.threads.open[0].pane);
    cx.update(|window, cx| view.update(cx, |this, cx| this.open_shell_tab(window, cx)));
    cx.run_until_parked();
    assert_ne!(cx.read_entity(&view, |this, _| this.active_pane()), thread);
    cx.update(|window, cx| view.update(cx, |this, cx| this.step_workspace(1, window, cx)));
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&view, |this, _| this.active_pane()), thread);
}

#[gpui_kit::test]
fn the_unified_list_has_the_workspaces_of_projects_and_starts_in_a_new_one(
    cx: &mut TestAppContext,
) {
    let (view, cx, root, repository) = with_project("unified-new", cx);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    let script = AGENT.replace(
        "cat\n",
        &format!("echo \"$@\" >> '{}'\ncat\n", root.join("asked").display()),
    );
    crate::stand_in::write(bin.join("claude"), &script);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(bin.into_os_string());
            this.status_directory = Some(root.join("status"));
            this.set_view_file(root.join("view.json"), cx);
            this.prefs.unified_sidebar = true;
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("unified-new").is_some());
    click_selector("unified-new", cx);
    cx.run_until_parked();
    // What the page offers goes with the message: the agent's model, a base branch and files.
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let page = this.sidebar.unified.start.as_mut().expect("page");
            assert!(page.new_workspace, "workspaces are listed");
            assert!(!page.branches.is_empty(), "branches are offered");
            page.start = page.branches.first().cloned();
            page.model = Some("opus");
            this.attach_to_start(vec![root.join("notes.txt")], cx);
        });
    });
    cx.simulate_input("tidy the notes");
    cx.simulate_keystrokes("enter");
    heard(&view, cx, "a thread in a workspace of its own", |this| {
        (this.kept.threads.open.iter())
            .any(|row| row.pane.is_some() && row.workspace() != repository)
    });
    assert!(cx.debug_bounds("thread-0").is_some());
    for under in [Under::AgentStatus, Under::None, Under::Project] {
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.arrange_window(|view| view.unified.under = under, cx);
            });
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        assert!(cx.debug_bounds("thread-0").is_some(), "{under:?}");
    }
    let asked = || std::fs::read_to_string(root.join("asked")).unwrap_or_default();
    until(cx, "not asked", |_| asked().contains("notes.txt"));
    assert!(asked().contains("--model opus"), "{}", asked());
    // Once "New chats start in" says so, the page opens on where you were.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.prefs.new_chats_start_in = "last".to_owned();
            this.open_start_page(window, cx);
            assert!(
                !this
                    .sidebar
                    .unified
                    .start
                    .as_ref()
                    .expect("page")
                    .new_workspace
            );
            this.sidebar.unified.start = None;
            this.overlay = None;
        });
    });
    the_list_also_holds_terminals_and_snoozed_threads(&view, cx);
}

fn the_list_also_holds_terminals_and_snoozed_threads(
    view: &gpui_kit::Entity<super::super::Workbench>,
    cx: &mut gpui_kit::VisualTestContext,
) {
    // A terminal with no agent is listed when asked for.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.open_shell_tab(window, cx));
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("unified-terminal").is_none());
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.arrange_window(
                |view| {
                    view.unified
                        .also
                        .insert(super::super::unified_sidebar::Also::PlainTerminals);
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("unified-terminal").is_some());
    // A snoozed thread waits under "Snoozed". What the agent has said is read first: a report that is
    // read later is a new turn, which ends the snooze.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.read_statuses(window, cx);
            let key = this.kept.threads.open[0].key.clone();
            this.snooze_thread(&key, Some(u64::MAX), cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("thread-0").is_none());
    click_selector("unified-snoozed", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("thread-0").is_some());
}

#[gpui_kit::test]
fn the_start_page_opens_a_terminal_or_a_new_file_without_an_agent(cx: &mut TestAppContext) {
    let root = scratch("quick-open");
    let (view, cx) = set_up(&root, cx);
    cx.run_until_parked();
    let open = |cx: &mut VisualTestContext, button: &'static str| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_start_page(window, cx)));
        cx.run_until_parked();
        click_selector(button, cx);
        cx.run_until_parked();
    };
    open(cx, "start-terminal");
    let home = cx.read_entity(&view, |this, _| this.kept.threads.home_folder());
    let tabs = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            assert!(this.sidebar.unified.start.is_none());
            assert_eq!(this.workspace().path, home);
            this.workspace().tabs.len()
        })
    };
    assert_eq!(tabs(cx), 1);
    // A folder that has a terminal gets one more.
    open(cx, "start-terminal");
    assert_eq!(tabs(cx), 2);
    open(cx, "start-file");
    let home = home.expect("home");
    assert!(home.join("untitled.md").is_file());
}
