//! Tabs and panes in a window without a display, with real shells behind them.

mod agent_settings;
mod agent_updates;
mod agy_accounts;
mod attached;
mod board;
mod bot_parity;
mod bot_runs;
mod bot_work;
mod browser_import;
mod chat_apps;
mod code;
mod codex_server;
mod command_line;
mod composio;
mod daemon_service;
mod dashboard;
mod diagrams;
mod editing;
mod feature_tour;
mod file_editor;
mod history;
mod launch_picker;
mod linked_work;
mod mcp;
mod media;
mod nesting;
mod passwords;
mod pdf_forms;
mod profiles;
mod project_services;
mod setup_prompt;
mod shared_paths;
mod sidebar;
mod source_ai;
mod tabs;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};
use orcxide_core::{Details, Naming, Places, Projects, Removal, RepositorySettings, SetupRun};
use orcxide_protocol::RuntimeDirectory;
use orcxide_terminal::{Running, SpawnOptions};

use super::bot_folders::FolderAsk;
use super::design::Grabbed;
use super::new_project::Kind;
use super::review;
use super::settings::{CleanupPolicy, Section, SettingsFiles};
use super::write::Field;
use super::{Workbench, bind_keys};
use crate::backend::{Backend, Client};
use crate::config::{FontConfig, ShortcutPriority};
use crate::github::item::Target;
use crate::github::query::{Filter, State};
use crate::github::trackers::Tracker;
use crate::groups::Item;
use crate::layout::Node;

pub(super) fn workbench(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    (view, cx)
}

/// The number of panes of each tab, and which tab is shown.
fn shape(view: &Entity<Workbench>, cx: &VisualTestContext) -> (Vec<usize>, usize) {
    cx.read_entity(view, |workbench, _| {
        let workspace = workbench.workspace();
        let panes = workspace.tabs.iter().map(|tab| tab.layout.panes().len());
        (panes.collect(), workspace.current)
    })
}

#[gpui_kit::test]
fn closing_the_tab_takes_all_its_panes_and_closing_a_pane_takes_one(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let panes = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .tab()
                .map_or(0, |tab| tab.layout.panes().len())
        })
    };
    cx.dispatch_action(super::SplitRight);
    cx.run_until_parked();
    assert_eq!(panes(cx), 2);
    cx.dispatch_action(super::ClosePane);
    cx.run_until_parked();
    assert_eq!(panes(cx), 1);
    cx.dispatch_action(super::SplitRight);
    cx.run_until_parked();
    cx.dispatch_action(super::CloseTab);
    cx.run_until_parked();
    // A shell that is busy is asked about first; these are idle.
    assert_eq!(panes(cx), 0);
}

#[gpui_kit::test]
fn keys_open_split_switch_and_close(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    assert_eq!(shape(&view, cx), (vec![1], 0));
    cx.simulate_keystrokes("ctrl-shift-d");
    cx.simulate_keystrokes("alt-shift-d");
    assert_eq!(shape(&view, cx), (vec![3], 0));
    cx.simulate_keystrokes("ctrl-t");
    assert_eq!(shape(&view, cx), (vec![3, 1], 1));
    cx.simulate_keystrokes("ctrl-pageup");
    assert_eq!(shape(&view, cx), (vec![3, 1], 0));
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(shape(&view, cx), (vec![2, 1], 0));
    cx.simulate_keystrokes("ctrl-pagedown ctrl-w");
    assert_eq!(shape(&view, cx), (vec![2], 0));
}

#[gpui_kit::test]
fn a_new_pane_has_the_focus_and_closes_when_its_program_ends(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-shift-d");
    cx.run_until_parked();
    // Typed into the new shell, which then ends.
    cx.simulate_input("exit");
    cx.simulate_keystrokes("enter");
    let deadline = Instant::now() + Duration::from_secs(10);
    while shape(&view, cx) != (vec![1], 0) {
        assert!(Instant::now() < deadline, "the pane stayed");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

/// A daemon in this process, and a window connected to it.
fn connected<'a>(
    directory: &RuntimeDirectory,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    connected_with(directory, cx, |_| {})
}

/// The same, with `set_up` done before anything is brought back.
fn connected_with<'a>(
    directory: &RuntimeDirectory,
    cx: &'a mut TestAppContext,
    set_up: impl FnOnce(&mut Workbench),
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let client = loop {
        match Client::connect(directory) {
            Ok(client) => break client,
            Err(error) => assert!(Instant::now() < deadline, "no daemon: {error}"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::with(
            SpawnOptions::default(),
            Backend::Daemon(Arc::new(client)),
            FontConfig::default(),
            window,
            cx,
            |workbench, _, _| set_up(workbench),
        )
    });
    cx.run_until_parked();
    (view, cx)
}

/// Wait until the active pane shows a row that ends in `expected`.
fn wait_for(view: &Entity<Workbench>, expected: &str, cx: &VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().run_until_parked();
        let shown = cx.read_entity(view, |workbench, cx| {
            let pane = workbench.active_view().expect("a pane");
            pane.read(cx).screen_text()
        });
        if shown.lines().any(|row| row.ends_with(expected)) {
            return;
        }
        assert!(Instant::now() < deadline, "no {expected:?} in {shown:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn a_new_window_brings_back_the_tabs_panes_and_screens(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let path = std::env::temp_dir().join(format!("orcxide-ui-{}", std::process::id()));
    let directory = RuntimeDirectory::new(path);
    let served = directory.clone();
    let places = Places {
        registry: directory.path().join("registry.json"),
        worktrees: directory.path().join("workspaces"),
    };
    let daemon = std::thread::spawn(move || orcxide_daemon::serve(&served, places));

    {
        let (view, cx) = connected(&directory, first);
        cx.simulate_keystrokes("ctrl-shift-d");
        cx.simulate_keystrokes("ctrl-t");
        cx.simulate_input("echo kept$((1+1))");
        cx.simulate_keystrokes("enter");
        wait_for(&view, "kept2", cx);
        assert_eq!(shape(&view, cx), (vec![2, 1], 1));
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }

    let (view, cx) = connected(&directory, second);
    assert_eq!(shape(&view, cx), (vec![2, 1], 1));
    wait_for(&view, "kept2", cx);
    // The same shell goes on.
    cx.simulate_input("echo again$((2+2))");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "again4", cx);
    // It is known what runs in a terminal of the daemon, also in one that was attached to.
    cx.simulate_input("sleep 30");
    cx.simulate_keystrokes("enter");
    wait_until_busy(&view, cx);
    cx.simulate_keystrokes("ctrl-w");
    let said = asked(&view, cx).expect("asked");
    assert!(said.ends_with("sleep"), "{said:?}");
    cx.simulate_keystrokes("escape");
    // As `terminal switch` and `terminal rename` ask of the window.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let pane = workbench.workspace().tabs[0].active;
            let session = workbench.panes[&pane].session.expect("of the daemon");
            workbench.show_session(session, window, cx);
            assert_eq!(workbench.workspace().current, 0);
            workbench.name_session(session, "RUNNER");
            let title = workbench.workspace().tabs[0].custom_title.clone();
            assert_eq!(title.as_deref(), Some("RUNNER"));
            workbench.name_session(session, "");
            assert_eq!(workbench.workspace().tabs[0].custom_title, None);
        });
    });

    let mut stream = orcxide_protocol::connect(&directory).expect("connect");
    orcxide_protocol::write_frame(
        &mut stream,
        &orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop),
    )
    .expect("stop");
    assert!(daemon.join().expect("join").expect("serve"));
    let _ = std::fs::remove_dir_all(directory.path());
}

fn stop(directory: &RuntimeDirectory, daemon: std::thread::JoinHandle<std::io::Result<bool>>) {
    let mut stream = orcxide_protocol::connect(directory).expect("connect");
    orcxide_protocol::write_frame(
        &mut stream,
        &orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop),
    )
    .expect("stop");
    assert!(daemon.join().expect("join").expect("serve"));
}

fn serve(
    directory: &RuntimeDirectory,
    root: &Path,
) -> std::thread::JoinHandle<std::io::Result<bool>> {
    let served = directory.clone();
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    };
    std::thread::spawn(move || {
        let ended = orcxide_daemon::serve(&served, places);
        // Shown when the test fails: it says why a window found no daemon.
        eprintln!("the daemon of the test ended: {ended:?}");
        ended
    })
}

fn wait_for_the_first_tab_to_be_saved(directory: &RuntimeDirectory) {
    let client = Client::connect(directory).expect("connect");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let layout = client.layout().expect("layout").unwrap_or_default();
        let saved: Option<crate::saved::Saved> = serde_json::from_str(&layout).ok();
        // The first tab was the shown one before there was a second, too.
        if saved.is_some_and(|saved| {
            saved.workspaces[0].tabs.len() == 2 && saved.workspaces[0].current == 0
        }) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "not saved: {layout}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn a_restarted_daemon_brings_back_the_tabs_in_their_directories(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-again-{}", std::process::id()));
    let inside = root.join("inside");
    std::fs::create_dir_all(&inside).expect("directory");
    let directory = RuntimeDirectory::new(root.join("runtime"));
    let daemon = serve(&directory, &root);
    {
        let (view, cx) = connected(&directory, first);
        cx.simulate_input(&format!("cd {}; echo moved$((1+1))", inside.display()));
        cx.simulate_keystrokes("enter");
        wait_for(&view, "moved2", cx);
        cx.simulate_keystrokes("ctrl-shift-d");
        cx.simulate_keystrokes("ctrl-t");
        assert_eq!(shape(&view, cx), (vec![2, 1], 1));
        cx.simulate_keystrokes("ctrl-pageup");
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        // The daemon hears the window on a connection of its own: stop it only when it has the last layout.
        wait_for_the_first_tab_to_be_saved(&directory);
    }
    stop(&directory, daemon);

    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, second);
    assert_eq!(shape(&view, cx), (vec![2, 1], 0));
    // What was on the screen is there again, above the new shell.
    cx.simulate_keystrokes("ctrl-[");
    wait_for(&view, "moved2", cx);
    cx.simulate_input("pwd");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "/inside", cx);
    // A new program runs in each, and the numbers of the lost ones are not used again.
    let client = Client::connect(&directory).expect("connect");
    let sessions = client.sessions().expect("sessions");
    assert!(
        sessions.len() == 3 && sessions.iter().all(|&s| s > 3),
        "{sessions:?}"
    );
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_agent_that_was_working_is_asked_to_carry_on(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-carry-on-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    // Says it works, and tells whether it was asked to carry on.
    let script = "#!/bin/sh\nprintf c-1 > \"$ORCXIDE_STATUS.session\"\nprintf claude > \"$ORCXIDE_STATUS.agent\"\n\
        printf working > \"$ORCXIDE_STATUS\"\n\
        case \" $* \" in *\"cut off partway\"*) echo carried-on;; *\" --resume c-1 \"*) echo went-on;; *) echo started;; esac\ncat\n:\n";
    crate::stand_in::write(bin.join("claude"), script);
    let directory = RuntimeDirectory::new(root.join("runtime"));
    let set_up = |workbench: &mut Workbench| {
        workbench.agent_path = Some(bin.clone().into_os_string());
        workbench.status_directory = Some(root.join("status"));
        workbench.prefs.chat.resume_interrupted = true;
    };
    let daemon = serve(&directory, &root);
    {
        let (view, cx) = connected_with(&directory, first, set_up);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let launch = workbench.launches().remove(0);
                workbench.start_agent(launch, window, cx);
            });
        });
        wait_for(&view, "started", cx);
        until(cx, "heard", |cx| {
            cx.update(|window, cx| view.update(cx, |this, cx| this.read_statuses(window, cx)));
            cx.read_entity(&view, |this, _| {
                this.tab().is_some_and(|tab| tab.status.is_some())
            })
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    stop(&directory, daemon);

    let daemon = serve(&directory, &root);
    let (view, cx) = connected_with(&directory, second, set_up);
    wait_for(&view, "carried-on", cx);
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn with_the_setting_off_the_status_bar_offers_to_resume_what_was_cut_off(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-offer-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    // Says it works, and tells whether it was asked to carry on.
    let script = "#!/bin/sh\nprintf c-1 > \"$ORCXIDE_STATUS.session\"\nprintf claude > \"$ORCXIDE_STATUS.agent\"\n\
        printf working > \"$ORCXIDE_STATUS\"\nprintf '\\033[?2004h'\n\
        case \" $* \" in *\"cut off partway\"*) echo carried-on;; *\" --resume c-1 \"*) echo went-on;; *) echo started;; esac\ncat\n:\n";
    crate::stand_in::write(bin.join("claude"), script);
    let directory = RuntimeDirectory::new(root.join("runtime"));
    let set_up = |workbench: &mut Workbench| {
        workbench.agent_path = Some(bin.clone().into_os_string());
        workbench.status_directory = Some(root.join("status"));
        workbench.prefs.chat.resume_interrupted = false;
    };
    let daemon = serve(&directory, &root);
    {
        let (view, cx) = connected_with(&directory, first, set_up);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let launch = workbench.launches().remove(0);
                workbench.start_agent(launch, window, cx);
            });
        });
        wait_for(&view, "started", cx);
        until(cx, "heard", |cx| {
            cx.update(|window, cx| view.update(cx, |this, cx| this.read_statuses(window, cx)));
            cx.read_entity(&view, |this, _| {
                this.tab().is_some_and(|tab| tab.status.is_some())
            })
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    stop(&directory, daemon);

    let daemon = serve(&directory, &root);
    let (view, cx) = connected_with(&directory, second, set_up);
    wait_for(&view, "went-on", cx);
    assert!(!cx.read_entity(&view, screen).contains("cut off partway"));
    // It is listed, then comes Resume.
    assert!(cx.debug_bounds("status-resume").is_some(), "offered");
    menu_item("status-resume", "down down enter", cx);
    wait_for(&view, "Then carry on.", cx);
    assert!(cx.debug_bounds("status-resume").is_none());
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_restarted_daemon_resumes_the_conversations_of_agents(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-resume-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    // Tells its conversation as the hooks of Claude Code do, with a transcript that is gone when `gone` is there.
    let script = format!(
        "#!/bin/sh\nprintf c-1 > \"$ORCXIDE_STATUS.session\"\nprintf claude > \"$ORCXIDE_STATUS.agent\"\n\
         [ -e {gone} ] && printf {gone}.jsonl > \"$ORCXIDE_STATUS.transcript\"\n\
         case \" $* \" in *\" --resume c-1 \"*) echo went-on;; *) echo started-fresh;; esac\ncat\n:\n",
        gone = root.join("gone").display()
    );
    crate::stand_in::write(bin.join("claude"), &script);
    let directory = RuntimeDirectory::new(root.join("runtime"));
    let set_up = |workbench: &mut Workbench| {
        workbench.agent_path = Some(bin.clone().into_os_string());
        workbench.status_directory = Some(root.join("status"));
    };
    let daemon = serve(&directory, &root);
    {
        let (view, cx) = connected_with(&directory, first, set_up);
        for gone in [false, true] {
            if gone {
                std::fs::write(root.join("gone"), "").expect("marker");
            }
            cx.update(|window, cx| {
                view.update(cx, |workbench, cx| {
                    let launch = workbench.launches().remove(0);
                    workbench.start_agent(launch, window, cx);
                });
            });
            wait_for(&view, "started-fresh", cx);
        }
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    stop(&directory, daemon);

    let daemon = serve(&directory, &root);
    let (view, cx) = connected_with(&directory, second, set_up);
    assert_eq!(shape(&view, cx), (vec![1, 1, 1], 2));
    // The last one had no transcript any more: it starts anew, and says so.
    assert!(cx.debug_bounds("banner-Unavailable").is_some());
    cx.simulate_keystrokes("ctrl-pageup");
    wait_for(&view, "went-on", cx);
    assert!(cx.debug_bounds("banner-Restored").is_some());
    cx.simulate_input("a");
    cx.run_until_parked();
    assert!(cx.debug_bounds("banner-Restored").is_none());
    let agents = cx.read_entity(&view, |workbench, _| {
        let tabs = workbench.workspace().tabs.iter();
        tabs.map(|tab| tab.agent.clone()).collect::<Vec<_>>()
    });
    let claude = Some("claude".to_owned());
    assert_eq!(agents, [None, claude.clone(), claude]);
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_restored_tab_has_its_agent_only_while_the_terminal_of_the_agent_runs(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-kept-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    // Says which process its terminal is of, and stays.
    let script = "#!/bin/sh\necho $PPID > \"$ORCXIDE_STATUS.terminal\"\necho started\nexec cat\n";
    crate::stand_in::write(bin.join("claude"), script);
    let directory = RuntimeDirectory::new(root.join("runtime"));
    let served = directory.clone();
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    };
    let daemon = std::thread::spawn(move || orcxide_daemon::serve(&served, places));

    let terminal = {
        let (view, cx) = connected(&directory, first);
        let start = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |workbench, cx| {
                    workbench.agent_path = Some(bin.clone().into_os_string());
                    workbench.status_directory = Some(root.join("status"));
                    let launch = workbench.launches().remove(0);
                    workbench.start_agent(launch, window, cx);
                });
            });
            wait_for(&view, "started", cx);
        };
        start(cx);
        // A shell beside the first agent: the tab is left when the terminal of the agent goes.
        let said = cx.read_entity(&view, |workbench, _| {
            let file = workbench.workspace().tabs[1].status_file.clone();
            let mut file = file.expect("a status file").into_os_string();
            file.push(".terminal");
            PathBuf::from(file)
        });
        cx.simulate_keystrokes("ctrl-shift-d");
        start(cx);
        assert_eq!(shape(&view, cx), (vec![1, 2, 1], 2));
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        std::fs::read_to_string(said).expect("the terminal of the agent")
    };
    // While no window is open.
    let killed = std::process::Command::new("kill")
        .args(["-KILL", terminal.trim()])
        .status()
        .expect("kill");
    assert!(killed.success());
    let client = Client::connect(&directory).expect("connect");
    let deadline = Instant::now() + Duration::from_secs(10);
    while client.sessions().expect("sessions").len() != 3 {
        assert!(Instant::now() < deadline, "the terminal stayed");
        std::thread::sleep(Duration::from_millis(10));
    }

    let (view, cx) = connected(&directory, second);
    assert_eq!(shape(&view, cx), (vec![1, 1, 1], 2));
    let agents = cx.read_entity(&view, |workbench, _| {
        let tabs = workbench.workspace().tabs.iter();
        tabs.map(|tab| (tab.agent.clone(), Workbench::can_chat(tab)))
            .collect::<Vec<_>>()
    });
    let kept = (Some("claude".to_owned()), true);
    assert_eq!(agents, [(None, false), (None, false), kept]);

    let mut stream = orcxide_protocol::connect(&directory).expect("connect");
    orcxide_protocol::write_frame(
        &mut stream,
        &orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop),
    )
    .expect("stop");
    assert!(daemon.join().expect("join").expect("serve"));
    let _ = std::fs::remove_dir_all(&root);
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .expect("git");
    assert!(status.success(), "git {arguments:?}");
}

/// The dialog that edits a workspace is left with escape.
fn escape_leaves_the_edit_dialog(
    view: &Entity<Workbench>,
    workspace: std::path::PathBuf,
    cx: &mut VisualTestContext,
) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.edit_details(workspace, window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.read_entity(view, |workbench, _| workbench.form.is_none()));
}

#[gpui_kit::test]
fn a_repository_is_added_and_worktrees_are_made_and_removed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-side-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );

    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();

    // The path is typed into the field of the sidebar, and completed with the tab key.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.ask_repository(window, cx));
    });
    cx.simulate_input(&format!("{}/re", root.display()));
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // Its primary checkout is shown, with a shell there.
    assert_eq!(active_path(&view, cx), Some(repository.clone()));

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.simulate_input("new work");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let made = root.join("workspaces/repo/new-work");
    assert_eq!(active_path(&view, cx), Some(made.clone()));
    assert!(made.exists());
    cx.simulate_input("pwd; echo end");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "end", cx);
    wait_for(&view, "new-work", cx);

    escape_leaves_the_edit_dialog(&view, made.clone(), cx);

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.remove_worktree(
                repository.clone(),
                made.clone(),
                Removal::default(),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(!made.exists());
    assert_ne!(active_path(&view, cx), Some(made));

    // The primary checkout has a terminal: the question names it, and agreeing closes it with the project.
    let listed = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        cx.read_entity(view, |workbench, _| workbench.sidebar.listed())
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_to_remove_project(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(listed(&view, cx), 1);
    click_selector("confirm-remove-project", cx);
    cx.run_until_parked();
    assert!(repository.is_dir());
    assert_eq!(listed(&view, cx), 0);
    let _ = std::fs::remove_dir_all(&root);
}

fn active_path(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<PathBuf> {
    cx.read_entity(view, |workbench, _| workbench.workspace().path.clone())
}

#[gpui_kit::test]
fn the_list_of_workspaces_scrolls_to_the_one_that_is_shown(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let folders: Vec<PathBuf> = (10..30).map(|n| root.join(format!("folder{n}"))).collect();
    for folder in &folders {
        std::fs::create_dir_all(folder).expect("directory");
    }
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    for folder in &folders {
        projects.add(folder).expect("add");
    }
    let listed: Vec<PathBuf> = projects
        .list()
        .iter()
        .map(|project| project.repository.path.clone())
        .collect();
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.simulate_resize(size(px(800.), px(400.)));
    cx.run_until_parked();

    // Each folder is a row for itself and one for its workspace.
    let in_view = |row: usize, cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let list = workbench.sidebar.scroll.bounds();
            let offset = workbench.sidebar.scroll.offset().y;
            let item = workbench.sidebar.scroll.bounds_for_item(row).expect("row");
            item.top() + offset >= list.top() && item.bottom() + offset <= list.bottom()
        })
    };
    let show = |at: usize, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.show_workspace(Some(listed[at].clone()), window, cx);
            });
        });
        cx.run_until_parked();
    };
    let last = listed.len() * 2 - 1;
    assert!(!in_view(last, cx));
    show(listed.len() - 1, cx);
    assert!(in_view(last, cx));
    assert!(!in_view(1, cx));
    show(0, cx);
    assert!(in_view(1, cx));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_dialog_keeps_what_was_typed_when_adding_fails(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    std::fs::create_dir_all(root.join("workspaces/repo/taken")).expect("directory");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();

    // What the dialog has in its field, and what it says went wrong.
    let dialog = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            workbench.sidebar.field.as_ref().map(|field| {
                assert!(!field.waiting);
                let typed = field.input.read(cx).value().to_string();
                (typed, field.error.as_ref().map(ToString::to_string))
            })
        })
    };

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.ask_repository(window, cx));
    });
    let wrong = format!("{}/rep", root.display());
    cx.simulate_input(&wrong);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (typed, error) = dialog(cx).expect("still open");
    assert_eq!(typed, wrong);
    assert!(error.is_some());
    // Put right where it is: the error goes, and the project is added.
    cx.simulate_input("o");
    assert_eq!(dialog(cx), Some((format!("{wrong}o"), None)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dialog(cx), None);
    assert_eq!(active_path(&view, cx), Some(repository.clone()));

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.simulate_input("taken");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // As in Orca, the dialog is gone by then: the row of the workspace says what went wrong.
    assert_eq!(dialog(cx), None);
    cx.read_entity(&view, |workbench, _| {
        let pending = &workbench.sidebar.pending;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].wanted.name, "taken");
        let error = pending[0].error.as_ref().expect("an error");
        assert!(error.ends_with("exists already"), "{error}");
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let ticket = workbench.sidebar.pending[0].ticket;
            workbench.cancel_pending(ticket, window, cx);
            assert!(workbench.sidebar.pending.is_empty());
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.simulate_input("taken 2");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dialog(cx), None);
    let made = root.join("workspaces/repo/taken-2");
    assert_eq!(active_path(&view, cx), Some(made));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_is_made_of_an_existing_branch_with_a_first_prompt(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-existing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    git(&repository, &["branch", "feature/login"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("added");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.choose_branch_kind(true, window, cx);
        });
    });
    // Only what no worktree holds is offered; the arrow and return take it, and return again creates.
    let offered = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            workbench
                .sidebar
                .field
                .as_ref()
                .map(|field| field.completions.clone())
        })
    };
    assert_eq!(offered(cx), Some(vec!["feature/login".to_owned()]));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(offered(cx), Some(Vec::new()));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(offered(cx), None);
    let made = root.join("workspaces/repo/feature-login");
    assert_eq!(active_path(&view, cx), Some(made));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_agent_of_a_new_workspace_starts_with_the_chosen_model(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let told = root.join("arguments");
    let script = format!("#!/bin/sh\necho \"$*\" > {}\n", told.display());
    crate::stand_in::write(root.join("claude"), &script);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("added");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        environment: Vec::new(),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.ask_worktree(repository.clone(), window, cx);
            workbench.sidebar.agent = Some("Claude".to_owned());
        });
    });
    cx.simulate_input("modelled");
    cx.run_until_parked();
    // The agent's own choice is first, then Fable and Opus.
    click_selector("model-2", cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    for _ in 0..500 {
        if told.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    std::thread::sleep(Duration::from_millis(100));
    let arguments = std::fs::read_to_string(&told).expect("started");
    assert!(arguments.contains("--model opus"), "{arguments}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_project_is_cloned_from_the_dialog_which_keeps_a_bad_url(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-cloned-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("source")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let source = root.join("source");
    git(&source, &["init", "-q", "-b", "main"]);
    git(&source, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();

    let parent = root.join("projects").display().to_string();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_repository(window, cx);
            workbench.choose_project_kind(Kind::Clone, window, cx);
            let field = workbench.sidebar.field.as_ref().expect("asked");
            let place = field.project.as_ref().expect("a project").parent.clone();
            place.update(cx, |input, cx| input.set_value(parent, window, cx));
        });
    });
    let shown = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            workbench.sidebar.field.as_ref().map(|field| {
                assert!(!field.waiting);
                let typed = field.input.read(cx).value().to_string();
                (typed, field.error.as_ref().map(ToString::to_string))
            })
        })
    };
    let wrong = format!("{}-missing", source.display());
    cx.simulate_input(&wrong);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (typed, error) = shown(cx).expect("still open");
    assert_eq!(typed, wrong);
    // What git says, in whatever language it speaks, names what it could not find.
    assert!(error.expect("an error").contains(&wrong));

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let field = workbench.sidebar.field.as_ref().expect("asked");
            let url = source.display().to_string();
            field
                .input
                .update(cx, |input, cx| input.set_value(url, window, cx));
        });
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(shown(cx), None);
    assert_eq!(active_path(&view, cx), Some(root.join("projects/source")));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_commands_of_a_repository_run_only_once_accepted(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-hooks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    std::fs::write(
        repository.join("orca.yaml"),
        "scripts:\n  setup: echo made-$ORCA_WORKSPACE_NAME\n  archive: touch \"$ORCA_ROOT_PATH/archived\"\ndefaultTabs:\n  - title: Server\n    command: echo serving\n",
    )
    .expect("write");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(&repository, &["add", "orca.yaml"]);
    git(&repository, &["commit", "-q", "-m", "first"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    let create = |name: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.ask_worktree(repository.clone(), window, cx);
            });
        });
        cx.simulate_input(name);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    let names = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let tabs = workbench.workspace().tabs.iter();
            tabs.map(|tab| tab.name.clone()).collect::<Vec<_>>()
        })
    };

    // Asked first: only a shell until then.
    create("one", cx);
    assert_eq!(names(cx), [None]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.answer_prompt(true, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        names(cx),
        [None, Some("Setup".to_owned()), Some("Server".to_owned())]
    );
    wait_for(&view, "serving", cx);

    // Accepted commands run at once.
    create("two", cx);
    assert_eq!(
        names(cx),
        [Some("Setup".to_owned()), Some("Server".to_owned())]
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_tab(0, window, cx);
        });
    });
    wait_for(&view, "made-two", cx);

    let two = root.join("workspaces/repo/two");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.remove_worktree(
                repository.clone(),
                two.clone(),
                Removal::default(),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(!two.exists());
    assert!(repository.join("archived").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_branch_that_outlives_its_worktree_is_said_and_can_be_deleted(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-kept-branch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let work = root.join("workspaces/repo/work");
    git(
        &repository,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "work",
            "../workspaces/repo/work",
        ],
    );
    git(&work, &["commit", "-q", "--allow-empty", "-m", "only here"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            backend,
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.refresh(window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.remove_worktree(
                repository.clone(),
                work.clone(),
                Removal::default(),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(!work.exists());

    click_selector("kept-force-delete", cx);
    cx.run_until_parked();
    // What goes is named first, and nothing has gone yet.
    let asked = cx
        .read_entity(&view, |workbench, _| workbench.asked())
        .expect("asked");
    assert!(asked.contains("only here"), "{asked}");
    let kept = || orcxide_core::kept_branch(&repository, "work").is_some();
    assert!(kept());
    click_selector("force-delete", cx);
    cx.run_until_parked();
    assert!(!kept());
    assert!(cx.debug_bounds("kept-branch").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_dialog_that_creates_more_stays_and_keeps_the_note(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-more-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            backend,
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.refresh(window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
            workbench.sidebar.agent = None;
        });
    });
    cx.run_until_parked();
    click_selector("create-more", cx);
    click_selector("workspace-note", cx);
    cx.simulate_input("for later");
    for name in ["one", "two"] {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let field = workbench.sidebar.field.as_ref().expect("open");
                field
                    .input
                    .clone()
                    .update(cx, |input, cx| input.focus(window, cx));
            });
        });
        cx.simulate_input(name);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let made = root.join("workspaces/repo").join(name);
        assert!(made.exists(), "{name}");
        // The dialog is there again, empty.
        cx.read_entity(&view, |workbench, cx| {
            let field = workbench.sidebar.field.as_ref().expect("open");
            assert_eq!(field.input.read(cx).value(), "");
            assert_eq!(workbench.note(cx), None);
        });
    }
    let listed = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects")
    .list();
    let comments: Vec<_> = listed[0]
        .details
        .values()
        .filter_map(|d| d.comment.clone())
        .collect();
    // The note goes with the workspace it was written for.
    assert_eq!(comments, ["for later"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
// One story, told in order.
#[expect(clippy::too_many_lines)]
fn worktrees_made_outside_are_spoken_of_and_shown_on_demand(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let add = |name: &str| {
        let path = root.join("elsewhere").join(name);
        let path = path.to_str().expect("path");
        git(&repository, &["worktree", "add", "-q", "-b", name, path]);
        root.join("elsewhere").join(name)
    };
    let first = add("first");
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    };
    let projects = Projects::open(places.clone()).expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            backend,
            FontConfig::default(),
            window,
            cx,
        )
    });
    let refresh = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.refresh(window, cx));
        });
        cx.run_until_parked();
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.set_worktrees_root(places.worktrees.clone());
            workbench.set_workspaces(crate::config::WorkspacesConfig::default());
        });
    });
    refresh(cx);
    let listed = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let worktrees = &workbench.sidebar.projects[0].worktrees;
            worktrees.iter().map(|w| w.path.clone()).collect::<Vec<_>>()
        })
    };
    assert_eq!(listed(cx), std::slice::from_ref(&repository));
    // The first time it is a notice of all of them, which is kept hidden.
    click_selector("outside-open-0", cx);
    click_selector("outside-show-0", cx);
    cx.run_until_parked();
    assert_eq!(listed(cx), [repository.clone(), first.clone()]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_outside_list(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    click_selector("outside-others", cx);
    cx.run_until_parked();
    assert_eq!(listed(cx), std::slice::from_ref(&repository));
    // One of them alone.
    click_selector("outside-import-0", cx);
    cx.run_until_parked();
    assert_eq!(listed(cx), [repository.clone(), first]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    // What is made after the answer has its own line, which can be turned off.
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            let outside = &mut workbench.sidebar.projects[0].repository.settings.outside;
            assert_eq!(outside.show, Some(false));
        });
    });
    add("second");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let settings = &mut workbench.sidebar.projects[0].repository.settings;
            let mut settings = settings.clone();
            settings.outside.dismissed = true;
            let change = crate::backend::Change::Configure {
                repository: repository.clone(),
                name: "repo".to_owned(),
                settings: Box::new(settings),
            };
            workbench.change(change, window, cx, |_, _, _, _| {});
        });
    });
    cx.run_until_parked();
    click_selector("outside-suppress-0", cx);
    click_selector("outside-suppress-yes", cx);
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert!(
            workbench.sidebar.projects[0]
                .repository
                .settings
                .outside
                .suppressed
        );
    });
    assert!(cx.debug_bounds("outside-new-0").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_folder_project_has_more_workspaces_of_the_same_files(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-folder-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("notes")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let folder = root.join("notes");
    std::fs::write(folder.join("kept"), "words").expect("file");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&folder).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            backend,
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.refresh(window, cx));
    });
    cx.run_until_parked();
    click_selector("new-worktree-0", cx);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.sidebar.agent = None);
    });
    cx.simulate_input("draft");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let made = root.join("workspaces/notes/draft");
    assert_eq!(
        std::fs::read_to_string(made.join("kept")).expect("read"),
        "words"
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            assert_eq!(workbench.workspace().path.as_ref(), Some(&made));
            workbench.set_confirmations(crate::config::ConfirmationsConfig::default());
            workbench.ask_removal(
                folder.clone(),
                made.clone(),
                orcxide_core::Removal::default(),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    // Nothing of git is looked at, and it says that the folder stays.
    click_selector("remove", cx);
    cx.run_until_parked();
    assert!(std::fs::symlink_metadata(&made).is_err());
    assert!(folder.join("kept").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_name_of_a_new_workspace_finds_a_pull_request(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    let there = root.join("there.git");
    let at = there.to_str().expect("path");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    git(&repository, &["init", "-q", "--bare", at]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "proposed"],
    );
    git(&repository, &["push", "-q", at, "HEAD:refs/pull/7/head"]);
    git(&repository, &["reset", "-q", "--hard", "HEAD~1"]);
    let origin = "https://github.com/acme/web";
    git(&repository, &["remote", "add", "origin", origin]);
    // Stands in for `gh`: one pull request, and no issue.
    let script = root.join("gh.sh");
    std::fs::write(
        &script,
        "case \"$1\" in pr) echo '[{\"number\":7,\"title\":\"Fix it\",\"url\":\"https://github.com/acme/web/pull/7\"}]';; *) echo '[]';; esac\n",
    )
    .expect("script");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            backend,
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script.display().to_string()];
            workbench.refresh(window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
            workbench.sidebar.agent = None;
        });
    });
    cx.run_until_parked();
    click_selector("name-mode-GitHub", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, cx| {
        let field = workbench.sidebar.field.as_ref().expect("open");
        assert_eq!(field.input.read(cx).value(), "pr 7 Fix it");
    });
    // Fetched from a directory that stands in for the forge.
    let from = format!("url.{at}.insteadOf");
    git(&repository, &["config", &from, origin]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let made = root.join("workspaces/repo/pr-7-Fix-it");
    assert!(made.exists());
    let log = std::process::Command::new("git")
        .args(["log", "-1", "--format=%s"])
        .current_dir(&made)
        .output()
        .expect("git");
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "proposed");
    let listed = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects")
    .list();
    let links: Vec<_> = listed[0]
        .details
        .values()
        .flat_map(|details| details.links.iter().map(|link| link.key.clone()))
        .collect();
    assert_eq!(links, ["#7"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_project_asks_before_its_setup_and_gives_its_variables(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-setup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let settings = RepositorySettings {
        setup: Some("echo setting-up".to_owned()),
        setup_run: SetupRun::Ask,
        env: [("GREETING".to_owned(), "hello-env".to_owned())].into(),
        ..RepositorySettings::default()
    };
    projects
        .configure(&repository, "repo", settings)
        .expect("configure");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("one");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let one = root.join("workspaces/repo/one");
    assert!(!one.exists(), "made without a choice about the setup");
    let later = cx.debug_bounds("setup-later").expect("choice");
    cx.simulate_click(later.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(one.exists());
    let names = cx.read_entity(&view, |workbench, _| {
        let tabs = workbench.workspace().tabs.iter();
        tabs.map(|tab| tab.name.clone()).collect::<Vec<_>>()
    });
    assert_eq!(names, [None]);
    // A new shell of the workspace has the variable.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let shell = SpawnOptions {
                environment: Vec::new(),
                command: Some((
                    "sh".to_owned(),
                    vec!["-c".to_owned(), "echo $GREETING; cat".to_owned()],
                )),
                working_directory: None,
            };
            workbench.open_tab(shell, None, window, cx);
        });
    });
    wait_for(&view, "hello-env", cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_sparse_preset_is_saved_and_checks_out_its_directories(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-sparse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for directory in ["repo/web", "repo/server"] {
        std::fs::create_dir_all(root.join(directory)).expect("directory");
    }
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    std::fs::write(repository.join("web/a"), "a").expect("write");
    std::fs::write(repository.join("server/b"), "b").expect("write");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(&repository, &["add", "."]);
    git(&repository, &["commit", "-q", "-m", "first"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let projects = Arc::new(projects);
    let backend = Backend::Local(Some(projects.clone()));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.ask_worktree(repository.clone(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    let click = |name: &'static str, cx: &mut VisualTestContext| {
        let found = cx.debug_bounds(name).expect(name);
        cx.simulate_click(found.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
    };
    ask(cx);
    click("preset-new", cx);
    // A folder can be chosen from those of the repository, in place of typing it.
    click("preset-browse", cx);
    cx.run_until_parked();
    click("preset-folder-0", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("preset-folder-0").is_none());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.fill_preset("Web", "web", window, cx);
        });
    });
    click("preset-save", cx);
    let saved = projects.list()[0]
        .repository
        .settings
        .sparse_presets
        .clone();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].directories, ["web"]);
    // It is chosen once saved.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_workspace_name("part", window, cx);
            workbench.confirm_field(window, cx);
        });
    });
    cx.run_until_parked();
    let part = root.join("workspaces/repo/part");
    assert!(part.join("web/a").exists());
    assert!(!part.join("server").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_is_shown_with_the_emoji_that_were_typed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-emoji-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let projects = Arc::new(projects);
    let backend = Backend::Local(Some(projects.clone()));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input(":rocket: login");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let made = root.join("workspaces/repo/login");
    assert!(made.exists(), "the directory keeps no emoji");
    let listed = projects.list();
    let details = &listed[0].details[&made];
    assert_eq!(details.name.as_deref(), Some("🚀 login"));
    let _ = std::fs::remove_dir_all(&root);
}

/// The second card of the board is dragged to another column, and onto the target that pins it.
fn check_a_dragged_card(view: &Entity<Workbench>, path: &PathBuf, cx: &mut VisualTestContext) {
    let drag = |to: &'static str, cx: &mut VisualTestContext| {
        let from = cx
            .debug_bounds("board-card-1-0")
            .expect("the card")
            .center();
        let to = cx.debug_bounds(to).expect("the target").center();
        let left = gpui_kit::MouseButton::Left;
        cx.simulate_mouse_down(from, left, gpui_kit::Modifiers::default());
        cx.simulate_mouse_move(to, left, gpui_kit::Modifiers::default());
        cx.simulate_mouse_up(to, left, gpui_kit::Modifiers::default());
        cx.run_until_parked();
    };
    let details = |cx: &mut VisualTestContext| cx.read_entity(view, |w, _| w.details_of(path));
    drag("column-completed", cx);
    assert_eq!(details(cx).status, orcxide_core::Status::DONE);
    drag("board-pin", cx);
    let pinned = details(cx);
    assert!(pinned.pinned);
    assert_eq!(pinned.status, orcxide_core::Status::DONE);
}

#[gpui_kit::test]
fn the_palette_jumps_to_workspaces_and_tabs_and_opens_files(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-jump-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for folder in ["alpha", "beta"] {
        std::fs::create_dir_all(root.join(folder)).expect("directory");
    }
    let root = root.canonicalize().expect("canonical");
    std::fs::write(root.join("beta/needle.txt"), "found-it\n").expect("write");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    for folder in ["alpha", "beta"] {
        projects.add(&root.join(folder)).expect("add");
    }
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();

    // The shell of the folder that was added last runs nowhere listed; sizes are read once the list is there.
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    let line = cx.read_entity(&view, |workbench, _| {
        workbench.usage_line(&root.join("beta"))
    });
    assert!(line.is_some_and(|line| line.ends_with("kB")));

    // What the user says about a workspace is kept, and the jump list uses the name.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.edit_details(root.join("beta"), window, cx);
        });
    });
    cx.simulate_input("gamma");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    cx.dispatch_action(super::ToggleBoard);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let status = orcxide_core::Status::IN_REVIEW;
            workbench.set_statuses(vec![root.join("beta")], status, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&view, |workbench, _| workbench
            .status_of(&root.join("beta"))),
        Some(orcxide_core::Status::IN_REVIEW)
    );
    check_a_dragged_card(&view, &root.join("beta"), cx);
    cx.dispatch_action(super::ToggleBoard);

    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input("gamma");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(active_path(&view, cx), Some(root.join("beta")));

    cx.simulate_keystrokes("ctrl-p");
    cx.run_until_parked();
    cx.simulate_input("ndl");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let opened = cx.read_entity(&view, Workbench::cursor_in_file);
    assert_eq!(opened, Some((root.join("beta/needle.txt"), 1, 1)));

    // Down once from the first tab listed is the second; escape leaves everything as it is.
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_keystrokes("down");
    let selected = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.palette_selection())
    };
    assert_eq!(selected(cx), Some(1));
    cx.simulate_keystrokes("escape");
    assert_eq!(selected(cx), None);
    assert_eq!(active_path(&view, cx), Some(root.join("beta")));
    let _ = std::fs::remove_dir_all(&root);
}

/// The rules remove nothing while they are off, and then only what loses nothing and is not pinned.
/// Keep a note on the workspace at `path`.
fn note_on(notes: &orcxide_core::ReviewNotes, path: &Path) {
    let note = orcxide_core::ReviewNote {
        id: 1,
        path: "a".to_owned(),
        start_line: None,
        line: 1,
        removed: false,
        body: "keep me".to_owned(),
        markdown: None,
    };
    notes
        .change(|notes| {
            notes.insert(path.to_owned(), vec![note]);
        })
        .expect("kept");
}

/// Give the window a file of review notes with one on `path`.
fn with_a_note(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    root: &Path,
    path: &Path,
) -> orcxide_core::ReviewNotes {
    let notes = orcxide_core::ReviewNotes::beside(&root.join("registry.json"));
    note_on(&notes, path);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_review_notes(Some(notes.clone()), cx);
        });
    });
    notes
}

fn the_rules_remove_only_what_loses_nothing(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    root: &Path,
    dirty: &Path,
) {
    let repository = root.join("repo");
    let projects = cx.read_entity(view, |workbench, _| workbench.repositories());
    let add = |name: &str| {
        projects
            .change(crate::backend::Change::Create {
                repository: repository.clone(),
                wanted: orcxide_core::NewWorktree {
                    name: name.to_owned(),
                    ..orcxide_core::NewWorktree::default()
                },
            })
            .expect("create")
    };
    let (old, ahead, pinned) = (add("old"), add("ahead"), add("pinned"));
    let (ignoring, hidden) = (add("ignoring"), add("hidden"));
    std::fs::write(repository.join(".git/info/exclude"), "*.log\n").expect("write");
    std::fs::write(ignoring.join("run.log"), "log").expect("write");
    // Untracked files are lost also when the settings of git hide them.
    git(&repository, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(hidden.join("notes"), "notes").expect("write");
    git(&ahead, &["commit", "-q", "--allow-empty", "-m", "more"]);
    projects
        .change(crate::backend::Change::Details {
            path: pinned.clone(),
            details: orcxide_core::Details {
                pinned: true,
                ..orcxide_core::Details::default()
            },
        })
        .expect("pin");
    // One with a review note that was not sent stays.
    let remarked = add("remarked");
    with_a_note(view, cx, root, &remarked);
    let log = root.join("cleanup.log");
    let rules = |enabled, delete_ignored| crate::config::CleanupConfig {
        enabled,
        idle_days: 0,
        delete_ignored,
        ..crate::config::CleanupConfig::default()
    };
    // Off, on, and on with ignored files allowed to go.
    for (enabled, delete_ignored) in [(false, false), (true, false), (true, true)] {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let rules = rules(enabled, delete_ignored);
                workbench.set_cleanup(rules, Some(log.clone()), window, cx);
                workbench.refresh(window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.run_rules(window, cx));
        });
        cx.run_until_parked();
        assert_eq!(old.exists(), !enabled);
        assert_eq!(ignoring.join("run.log").exists(), !delete_ignored);
    }
    assert!(ahead.exists() && pinned.exists() && dirty.exists());
    assert!(hidden.join("notes").exists());
    assert!(remarked.exists());
    let written = std::fs::read_to_string(&log).expect("log");
    assert_eq!(written.lines().count(), 2, "{written}");
}

#[gpui_kit::test]
fn clean_worktrees_can_be_removed_together_and_others_cannot_be_chosen(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-clean-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let made = |name: &str| {
        let wanted = orcxide_core::NewWorktree {
            name: name.to_owned(),
            ..orcxide_core::NewWorktree::default()
        };
        projects.create(&repository, &wanted).expect("create").path
    };
    let (clean, other, dirty) = (made("clean"), made("other"), made("dirty"));
    std::fs::write(dirty.join("draft"), "x").expect("write");

    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_cleanup(window, cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            for path in [&clean, &other, &dirty] {
                workbench.choose_candidate(path, cx);
            }
        });
    });
    // Made after the list was read, so it is what the question finds that counts.
    std::fs::write(repository.join(".git/info/exclude"), "*.log\n").expect("write");
    std::fs::write(clean.join("run.log"), "log").expect("write");
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |workbench, cx| workbench.ask_chosen(window, cx)));
        cx.run_until_parked();
        asked(&view, cx).expect("asked")
    };

    // A note on one that is removed is named by the question and goes with it.
    let notes = with_a_note(&view, cx, &root, &clean);
    let said = ask(cx);
    assert!(
        said.contains("Review notes that will be deleted: 1"),
        "{said}"
    );
    for wanted in [
        "Remove 2 workspaces?\n".to_owned(),
        format!(
            "clean — repo\n{}\nIgnored files that will be deleted: 1\nrun.log",
            clean.display()
        ),
        format!(
            "other — repo\n{}\nNo uncommitted, untracked or ignored files",
            other.display()
        ),
    ] {
        assert!(said.contains(&wanted), "no {wanted:?} in {said:?}");
    }
    assert!(!said.contains("dirty"), "{said}");
    // Cancel is what Return presses, and it keeps everything, also what was chosen.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(asked(&view, cx), None);
    assert!(clean.exists() && other.exists());

    // What got changes since the list was read is kept, and said to be.
    std::fs::write(other.join("late"), "late").expect("write");
    let said = ask(cx);
    let kept = format!(
        "{}\nKept: it has uncommitted or untracked changes now",
        other.display()
    );
    assert!(said.contains(&kept), "no {kept:?} in {said:?}");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(!clean.exists());
    assert!(notes.read().expect("read").is_empty());
    assert!(other.join("late").exists());
    assert!(dirty.join("draft").exists());

    the_rules_remove_only_what_loses_nothing(&view, cx, &root, &dirty);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn every_failure_of_a_batch_removal_is_still_said_at_its_end(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-batch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let made = |name: &str| {
        let wanted = orcxide_core::NewWorktree {
            name: name.to_owned(),
            ..orcxide_core::NewWorktree::default()
        };
        projects.create(&repository, &wanted).expect("create").path
    };
    let (first, between, last) = (made("first"), made("between"), made("last"));
    // git refuses to remove a locked worktree.
    for locked in [&first, &last] {
        let locked = locked.to_str().expect("path");
        git(&repository, &["worktree", "lock", locked]);
    }

    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_cleanup(window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            for path in [&first, &between, &last] {
                workbench.choose_candidate(path, cx);
            }
            workbench.ask_chosen(window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();

    assert!(first.exists() && !between.exists() && last.exists());
    let said = cx.read_entity(&view, |workbench, _| {
        workbench.sidebar.problem().map(str::to_owned)
    });
    let said = said.expect("said");
    for failed in [&first, &last] {
        let wanted = format!("{}: ", failed.display());
        assert!(said.contains(&wanted), "no {wanted:?} in {said:?}");
    }
    assert!(!said.contains(&between.display().to_string()), "{said}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_agent_that_is_typed_into_a_shell_is_recognised(cx: &mut TestAppContext) {
    use crate::status::Status;

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-typed-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    // Stands in for Gemini CLI, which says that it works through its hook.
    std::fs::write(
        root.join("gemini"),
        "#!/bin/sh\nread a\necho working > \"$ORCXIDE_STATUS\"\nread b\n",
    )
    .expect("write");
    let options = shell_in_the_root();
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.status_directory = Some(root.join("status"));
        });
    });
    cx.simulate_keystrokes("ctrl-t");
    cx.simulate_input(&format!("sh {}", root.join("gemini").display()));
    cx.simulate_keystrokes("enter");
    let wait = |status: Option<Status>, title: bool, cx: &mut VisualTestContext| {
        let started = Instant::now();
        loop {
            cx.executor().advance_clock(Duration::from_secs(2));
            cx.run_until_parked();
            let found = cx.read_entity(&view, |workbench, cx| {
                let tab = &workbench.workspace().tabs[1];
                (tab.status, workbench.tab_title(tab, 1, cx) == "Gemini")
            });
            if found == (status, title) {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "{found:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(Some(Status::Running), true, cx);
    cx.simulate_keystrokes("enter");
    wait(Some(Status::Working), true, cx);
    // It leaves, and the pane is a shell again.
    cx.simulate_keystrokes("enter");
    wait(None, false, cx);
    let _ = std::fs::remove_dir_all(&root);
}

fn shell_in_the_root() -> SpawnOptions {
    SpawnOptions {
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        ..SpawnOptions::default()
    }
}

#[gpui_kit::test]
fn a_bell_nobody_looks_at_is_told_when_wanted(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-bell-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    // Stands in for `notify-send`.
    let notify = root.join("notify");
    let said = root.join("said");
    let script = format!("#!/bin/sh\necho \"$5|$6\" >> '{}'\n", said.display());
    crate::stand_in::write(&notify, &script);
    let options = shell_in_the_root();
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            let mut wanted = crate::config::NotificationsConfig::default();
            wanted.kinds.terminal_bell = true;
            // As when the window is looked at while the bell rings.
            wanted.suppress_when_focused = false;
            workbench.set_notifications(wanted);
            workbench.programs.notify = notify.clone();
        });
    });
    cx.simulate_input("printf '\\a'; echo rang");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "rang", cx);
    let started = Instant::now();
    let told = loop {
        // A bell waits for the turn that may have ended with it.
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        let told = std::fs::read_to_string(&said).unwrap_or_default();
        if !told.is_empty() {
            break told;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no bell");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(told.starts_with("Bell in "), "{told}");
    assert_eq!(told.lines().count(), 1, "{told}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_installed_agent_is_started_from_the_list(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-installed-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let program = root.join("claude");
    crate::stand_in::write(
        &program,
        "#!/bin/sh\necho \"agent got: $1 $EXTRA\"\nread answer\nexit 3\n",
    );
    // Stands in for `orcxide hook`.
    let hook = root.join("hook");
    crate::stand_in::write(&hook, "#!/bin/sh\necho \"$2 $3\" > \"$ORCXIDE_STATUS\"\n");

    // Stands in for `notify-send`.
    let notify = root.join("notify");
    let said = root.join("said");
    let script = format!(
        "#!/bin/sh
echo \"$5|$6\" >> '{}'
",
        said.display()
    );
    crate::stand_in::write(&notify, &script);
    let options = shell_in_the_root();
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            let mut config = crate::config::AgentsConfig {
                permissions: orcxide_core::Permissions::FullAccess,
                ..crate::config::AgentsConfig::default()
            };
            let own = crate::config::AgentSettings {
                env: [("EXTRA".to_owned(), "more".to_owned())].into(),
                ..crate::config::AgentSettings::default()
            };
            config.settings.insert("claude".to_owned(), own);
            workbench.set_agents(config);
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.hook_program = hook.to_string_lossy().into_owned();
            workbench.programs.notify = notify.clone();
        });
    });
    cx.dispatch_action(super::StartAgent);
    cx.simulate_input("claude");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "agent got: --dangerously-skip-permissions more", cx);
    // Closing its terminal asks, and names the agent.
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(asked(&view, cx).as_deref(), Some("Stop Claude?"));
    cx.simulate_keystrokes("escape enter");
    wait_for(&view, "[exited with 3]", cx);
    // The user has moved on to another tab.
    cx.simulate_keystrokes("ctrl-t");
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let agent = cx.read_entity(&view, |workbench, _| {
        let tab = &workbench.workspace().tabs[1];
        (tab.status, tab.unread)
    });
    assert_eq!(agent, (Some(crate::status::Status::Failed), true));
    let started = Instant::now();
    while std::fs::read_to_string(&said).unwrap_or_default()
        != "workspace - Claude failed|Claude failed.\n"
    {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no notification"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // The list of all agents leads back to it.
    cx.dispatch_action(super::ShowActivity);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.open_activity(0, window, cx));
    });
    assert!(cx.read_entity(&view, |workbench, _| {
        workbench.overlay.is_none()
            && workbench.workspace().current == 1
            && !workbench.workspace().tabs[1].unread
    }));

    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_past_session_is_found_by_what_was_said_and_resumed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-found-{}", std::process::id()));
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    let lines = format!(
        "{{\"type\":\"user\",\"cwd\":{0},\"message\":{{\"content\":\"first words\"}}}}\n{{\"type\":\"assistant\",\"message\":{{\"content\":\"about Zebras\"}}}}\n",
        serde_json::to_string(&root).expect("path")
    );
    std::fs::write(project.join("abc-1.jsonl"), lines).expect("write");
    let program = root.join("claude-bin");
    std::fs::create_dir_all(&program).expect("directory");
    crate::stand_in::write(
        program.join("claude"),
        "#!/bin/sh\necho \"resumed $1 $2 $3 in $(pwd)\"\n",
    );

    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.agent_path = Some(program.clone().into_os_string());
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
        });
    });
    cx.dispatch_action(super::ResumeSession);
    cx.run_until_parked();
    cx.simulate_input("zebras");
    cx.simulate_keystrokes("enter");
    let expected = format!(
        "resumed --dangerously-skip-permissions --resume abc-1 in {}",
        root.display()
    );
    wait_for(&view, &expected, cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_session_of_opencode_2_is_resumed_by_the_program_named_opencode(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-oc2-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let program = root.join("opencode");
    crate::stand_in::write(
        &program,
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 2.6.7 && exit\necho \"resumed $*\"\n",
    );
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.clone().into_os_string());
            assert!(workbench.resume("opencode2", "ses_1", None, window, cx));
        });
    });
    wait_for(&view, "resumed --session ses_1 --standalone", cx);
    let _ = std::fs::remove_dir_all(&root);
}

/// What the stopped program last showed stays over what says that it was stopped.
fn the_stopped_screen_stays(view: &Entity<Workbench>, cx: &VisualTestContext) {
    let kept = |cx: &VisualTestContext| {
        cx.read_entity(view, |workbench, cx| {
            let pane = workbench.workspace().tabs[1].layout.panes()[0];
            workbench.panes[&pane].view.read(cx).screen_text()
        })
    };
    let started = Instant::now();
    loop {
        let screen = kept(cx);
        let at = screen.find("started").zip(screen.find("stopped to free"));
        if at.is_some_and(|(before, after)| before < after) {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{screen}");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
fn a_done_agent_left_alone_is_stopped_in_its_pane_and_goes_on_when_shown(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-sleep-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let program = root.join("claude");
    // Says that it is done, as its hook would, and stays.
    crate::stand_in::write(
        &program,
        "#!/bin/sh\nif [ \"$1 $2\" = \"--dangerously-skip-permissions --resume\" ]; then echo \"resumed $3\"; else echo started; fi\nprintf s-1 > \"${ORCXIDE_STATUS}.session\"\necho done > \"$ORCXIDE_STATUS\"\nexec cat\n",
    );
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.hibernation.after = Some(Duration::ZERO);
            workbench.hibernation.confirm = Duration::ZERO;
            workbench.agents.accounts = vec![crate::config::Account {
                agent: "claude".to_owned(),
                name: "work".to_owned(),
                directory: root.join("work"),
            }];
            // The account is offered after the usual one, and keeps to it when continued.
            let launch = workbench.launches().remove(1);
            workbench.start_agent(launch, window, cx);
        });
    });
    let read = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    };
    wait_for(&view, "started", cx);
    // Beside the agent is a shell: the tab is split.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.split(crate::layout::Direction::Right, window, cx);
        });
    });
    let stopped = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let tab = &workbench.workspace().tabs[1];
            let panes = tab.layout.panes();
            let asleep = panes.iter().map(|pane| {
                let pane = &workbench.panes[pane];
                pane.hibernated
                    .as_ref()
                    .map(|asleep| asleep.session.clone())
            });
            asleep.collect::<Vec<_>>()
        })
    };
    // Looked at: it stays.
    read(cx);
    assert_eq!(stopped(cx), [None, None]);
    cx.simulate_keystrokes("ctrl-shift-[");
    read(cx);
    read(cx);
    // Only the pane of the agent is stopped, and it stays where it was.
    assert_eq!(stopped(cx), [Some("s-1".to_owned()), None]);
    the_stopped_screen_stays(&view, cx);
    // A tab that is shown again starts its agent by itself.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.hibernation.after = None;
            workbench.show_tab(1, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(stopped(cx), [None, None]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let pane = workbench.workspace().tabs[1].layout.panes()[0];
            let view = workbench.panes[&pane].view.clone();
            view.update(cx, |view, cx| view.focus(window, cx));
            workbench.tab_mut().expect("a tab").active = pane;
        });
    });
    wait_for(&view, "resumed s-1", cx);
    assert_eq!(
        cx.read_entity(&view, |workbench, _| workbench.workspace().tabs[1]
            .agent
            .clone()),
        Some("claude:work".to_owned())
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_agent_with_something_typed_is_not_put_to_sleep(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-awake-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let program = root.join("claude");
    // Says that it is done, as its hook would, and stays.
    crate::stand_in::write(
        &program,
        "#!/bin/sh\nif [ \"$1 $2\" = \"--dangerously-skip-permissions --resume\" ]; then echo \"resumed $3\"; else echo started; fi\nprintf s-1 > \"${ORCXIDE_STATUS}.session\"\necho done > \"$ORCXIDE_STATUS\"\nexec cat\n",
    );
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.hibernation.after = Some(Duration::ZERO);
            workbench.hibernation.confirm = Duration::ZERO;
            workbench.agents.accounts = vec![crate::config::Account {
                agent: "claude".to_owned(),
                name: "work".to_owned(),
                directory: root.join("work"),
            }];
            // The account is offered after the usual one, and keeps to it when continued.
            let launch = workbench.launches().remove(1);
            workbench.start_agent(launch, window, cx);
        });
    });
    let read = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    };
    wait_for(&view, "started", cx);
    cx.run_until_parked();
    // Typed and not sent: stopping it would lose it.
    cx.update(|_, cx| {
        let workbench = view.read(cx);
        let pane = workbench.active_view().expect("a pane");
        pane.read(cx).send_bytes(b"half a prompt".to_vec());
    });
    cx.simulate_keystrokes("ctrl-shift-[");
    read(cx);
    read(cx);
    assert!(cx.read_entity(&view, |workbench, _| {
        workbench
            .panes
            .values()
            .all(|pane| pane.hibernated.is_none())
    }));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_work_of_agents_is_counted(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let root = std::env::temp_dir().join(format!("orcxide-tally-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    crate::stand_in::write(root.join("claude"), "#!/bin/sh\necho started\nexec cat\n");
    let counts = root.join("stats.json");
    cx.update(|cx| cx.set_global(super::StatsFile(counts.clone())));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    let file = cx.read_entity(&view, |workbench, _| {
        workbench.tab().and_then(|tab| tab.status_file.clone())
    });
    let file = file.expect("status file");
    let mut told = |status: &str| {
        std::fs::write(&file, status).expect("status");
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.read_statuses(window, cx));
        });
        orcxide_core::agent_stats::Totals::read(&counts)
    };
    assert_eq!(told("working").total_agents_spawned, 1);
    std::thread::sleep(Duration::from_millis(20));
    let rested = told("done");
    assert!(rested.total_agent_time_ms >= 20, "{rested:?}");
    // Each turn counts, as each start of work does in Orca.
    assert_eq!(told("working").total_agents_spawned, 2);
    let waiting = told("waiting");
    assert_eq!(waiting.total_agents_spawned, 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_is_not_installed_is_offered_to_be_installed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let names: Vec<String> = cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.agent_path = Some("/nonexistent".into());
            workbench.chores().into_iter().map(|c| c.name).collect()
        })
    });
    assert!(
        names
            .contains(&"Install Claude: curl -fsSL https://claude.ai/install.sh | bash".to_owned())
    );
    assert!(!names.iter().any(|name| name.starts_with("Update")));
}

#[gpui_kit::test]
fn the_conversation_of_an_agent_is_followed_and_answered_as_a_chat(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-chat-{}", std::process::id()));
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(
        project.join("s-9.jsonl"),
        "{\"type\":\"user\",\"message\":{\"content\":\"the question\"}}\n",
    )
    .expect("write");
    let script = "#!/bin/sh\nprintf s-9 > \"${ORCXIDE_STATUS%.*}.session\"\nprintf '\\033[?2004h'\necho started\nread line\necho \"heard $line\"\ncat\n";
    // `claude` is the directory of its sessions here, so the program has a directory of its own.
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    crate::stand_in::write(bin.join("claude"), script);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(bin.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    let said = cx.read_entity(&view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.messages
            .iter()
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(said, ["the question"]);
    cx.simulate_input("an answer");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.simulate_keystrokes("ctrl-shift-j");
    wait_for(&view, "heard an answer", cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_permission_prompt_is_answered_from_the_chat(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-permission-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    // Says what it asks for and that it waits, then reads one key.
    let script = "#!/bin/sh\nprintf '%s' '{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"ls\"},\"permission_suggestions\":[{\"destination\":\"session\"}]}' > \"$ORCXIDE_STATUS.permission\"\necho waiting > \"$ORCXIDE_STATUS\"\nstty -icanon -echo\nprintf '\\033[?2004h'\necho started\nkey=$(dd bs=1 count=1 2>/dev/null)\necho \"pressed $key\"\ncat\n";
    crate::stand_in::write(bin.join("claude"), script);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(bin.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    assert!(cx.debug_bounds("always").is_none());
    press("allow", cx);
    // What was answered here is not asked again.
    assert!(cx.debug_bounds("permission").is_none());
    cx.simulate_keystrokes("ctrl-shift-j");
    wait_for(&view, "pressed 1", cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_of_a_project_is_trusted_before_claude_starts_there(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-trusted-{}", std::process::id()));
    let (bin, home, work) = (root.join("bin"), root.join("home"), root.join("work"));
    for directory in [&bin, &home, &work] {
        std::fs::create_dir_all(directory).expect("directory");
    }
    // Has the answer already when it starts.
    let script = "#!/bin/sh\ngrep -q hasTrustDialogAccepted ../home/.claude.json && echo trusted\nexec cat\n";
    crate::stand_in::write(bin.join("claude"), script);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(bin.clone().into_os_string());
            workbench.claude_home = Some(crate::folder_trust::ClaudeHome {
                home: home.clone(),
                config_directory: None,
                custom_oauth: false,
            });
            workbench.sidebar.projects = vec![orcxide_core::Project {
                repository: orcxide_core::Repository {
                    path: work.clone(),
                    name: "work".to_owned(),
                    folder: true,
                    settings: orcxide_core::RepositorySettings::default(),
                },
                worktrees: Vec::new(),
                details: std::collections::BTreeMap::new(),
                problem: None,
                task_folders: std::collections::BTreeMap::default(),
            }];
            let mut launch = workbench.launches().remove(0);
            launch.directory = Some(work.clone());
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "trusted", cx);
    let _ = std::fs::remove_dir_all(&root);
}

/// With something staged, a draft of its commit message can be had.
fn check_a_draft(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    // A stand-in writes the draft from what it is handed.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let script = "grep -c added >/dev/null && echo 'Add b'";
            workbench.set_drafts(crate::config::DraftsConfig {
                command: ["sh", "-c", script].map(str::to_owned).into(),
                attribution: "Drafted by an agent".to_owned(),
                ..crate::config::DraftsConfig::default()
            });
            workbench.draft(super::draft::Draft::Commit, window, cx);
        });
    });
    cx.run_until_parked();
    let message = cx.update(|_, cx| view.read(cx).message(cx));
    assert!(
        message.starts_with("Add b") && message.ends_with("Drafted by an agent"),
        "{message:?}"
    );
}

/// What has no lines, and names that git quotes, are read with the others.
fn check_files_without_lines(view: &Entity<Workbench>, root: &Path, cx: &mut VisualTestContext) {
    let added = [
        ("c \"bin\"", &b"\0\x01"[..]),
        ("d empty", b""),
        ("e é", b"x\r\n"),
    ];
    let mut read = || {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.read_changes(window, cx));
        });
        cx.run_until_parked();
        cx.read_entity(view, |workbench, _| {
            assert_eq!(workbench.diff.problem, None);
            workbench.diff.shown.len()
        })
    };
    for (name, content) in added {
        std::fs::write(root.join(name), content).expect("write");
    }
    assert_eq!(read(), 5);
    for (name, _) in added {
        std::fs::remove_file(root.join(name)).expect("remove");
    }
    assert_eq!(read(), 2);
}

/// All files at once, side by side.
fn check_all_files(view: &Entity<Workbench>, root: &Path, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_all(window, cx);
            workbench.set_side_by_side(true, cx);
        });
    });
    cx.run_until_parked();
    let all = cx.read_entity(view, |workbench, _| {
        let lines = workbench.diff.shown.iter().flat_map(|s| &s.lines);
        lines.map(|l| l.text.clone()).collect::<Vec<_>>()
    });
    assert_eq!(all.len(), 5, "{all:?}");
    assert_eq!(all[1..3], ["old", "new"]);
    assert_eq!(all[4], "added");
    check_files_without_lines(view, root, cx);
}

#[gpui_kit::test]
fn the_diff_has_buttons_to_its_changes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-change-buttons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a"), "old\n").expect("write");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "a"]);
    std::fs::write(root.join("a"), "new\n").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.open_changes(window, cx);
            workbench.show_all(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("previous-change").is_some());
    click_selector("next-change", cx);
    // A file that was only made executable is said to have been.
    std::fs::write(root.join("a"), "old\n").expect("write");
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(root.join("a"), executable).expect("permissions");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.choose_file("a".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("executable-bit").is_some());
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn the_changes_of_a_workspace_are_read_in_the_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-changes-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let git = |arguments: &[&str]| {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(arguments)
            .current_dir(&root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status();
        assert!(done.is_ok_and(|status| status.success()), "{arguments:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("a"), "old\n").expect("write");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "one"]);
    std::fs::write(root.join("a"), "new\n").expect("write");
    std::fs::write(root.join("b"), "added\n").expect("write");

    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let shown = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let lines = workbench.diff.shown.iter().flat_map(|s| &s.lines);
            let lines = lines.map(|l| l.text.clone());
            (workbench.diff.files.len(), lines.collect::<Vec<_>>())
        })
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.toggle_side(super::side::Side::Changes, window, cx);
        });
    });
    let (files, lines) = shown(cx);
    assert_eq!(files, 2);
    assert_eq!(lines[1..], ["old", "new"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_file("b".to_owned(), window, cx);
        });
    });
    assert_eq!(shown(cx).1[1..], ["added"]);

    check_all_files(&view, &root, cx);

    // A note on a line goes to the agent of the workspace, and the terminal comes back.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let line = DiffLinePosition::new("b", DiffSide::Modified, 1);
            workbench.write_note(&line, false, window, cx);
        });
    });
    cx.simulate_input("use a constant");
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.send_notes(window, cx);
            assert!(workbench.diff.problem.is_some(), "there is no agent yet");
            workbench.workspace_mut().tabs[0].agent = Some("claude".to_owned());
        });
    });
    send_the_notes(&view, cx);
    // Staged here, a file is told to git.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.act(super::diff::Act::Stage("b".to_owned()), window, cx);
        });
    });
    cx.run_until_parked();
    let staged = cx.read_entity(&view, |workbench, _| workbench.diff.source.staged.clone());
    assert_eq!(staged, ["b"]);
    check_a_draft(&view, cx);
    cx.simulate_keystrokes("ctrl-shift-g");
    assert!(cx.read_entity(&view, |workbench, _| workbench.side.is_none()));
    let _ = std::fs::remove_dir_all(&root);
}

/// The notes of the diff stay until the agent of the first tab takes them.
fn send_the_notes(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    let send = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.send_notes(window, cx);
                let kept = !workbench.notes.is_empty();
                (kept, workbench.diff.problem.clone())
            })
        })
    };
    // A shell is all that runs, as when the agent ended.
    let (kept, problem) = send(cx);
    assert!(kept, "the notes are gone");
    assert_eq!(
        problem.expect("why").as_ref(),
        "The agent takes no input now: the notes are kept"
    );
    // A program of the name of an agent, which takes pasted text, stands in for it.
    let beside = std::env::temp_dir().join(format!("orcxide-notes-agent-{}", std::process::id()));
    std::fs::create_dir_all(&beside).expect("directory");
    crate::stand_in::write(beside.join("claude"), "printf '\\033[?2004h'\ncat\n");
    let started = format!("exec sh {}\r", beside.join("claude").display());
    let pane = cx.read_entity(view, |workbench, _| {
        workbench.active_view().expect("a pane").clone()
    });
    cx.update(|_, cx| pane.read(cx).send_bytes(started.into_bytes()));
    let reader = cx.read_entity(view, |workbench, _| workbench.reader(None));
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read_entity(&pane, |pane, _| pane.prompting(&reader).is_none()) {
        assert!(Instant::now() < deadline, "it takes no input");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    let status = |status, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |workbench, _| {
                for pane in workbench.panes.values_mut() {
                    pane.status = status;
                }
            });
        });
    };
    status(Some(crate::status::Status::Waiting), cx);
    let (kept, problem) = send(cx);
    assert!(kept, "a question was answered with the notes");
    assert_eq!(
        problem.expect("why").as_ref(),
        "The agent asks something: the notes are kept"
    );
    status(None, cx);
    assert_eq!(send(cx), (false, None));
    assert!(cx.read_entity(view, |workbench, _| workbench.overlay.is_none()));
    wait_for(view, "User comment: \"use a constant\"", cx);
    std::fs::remove_dir_all(beside).expect("removed");
}

#[gpui_kit::test]
fn text_of_a_workspace_is_searched_and_a_match_opened_at_its_line(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-find-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    std::fs::write(root.join("a"), "first\nthe needle\n").expect("write");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-f");
    cx.run_until_parked();
    cx.simulate_input("NEEDLE");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let lines = cx.read_entity(&view, |workbench, _| {
        let hits = &workbench.search.as_ref().expect("search").hits;
        hits.iter().map(|h| h.line).collect::<Vec<_>>()
    });
    assert_eq!(lines, [2]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.open_hit(0, window, cx));
    });
    cx.run_until_parked();
    let at = cx.read_entity(&view, Workbench::cursor_in_file);
    // The cursor is where the match starts.
    assert_eq!(at, Some((root.join("a"), 2, 5)));
    // The same file is found in the tree and opened from there.
    cx.simulate_keystrokes("ctrl-shift-e");
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.choose_row(0, window, cx));
    });
    cx.run_until_parked();
    let file = root.join("a");
    let open = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let open = workbench.file().expect("a file");
            (open.path.clone(), open.said.clone())
        })
    };
    assert_eq!(open(cx).0, file);
    // The file has its tab, with the cursor where the match put it; what is typed there is saved with its key, and
    // the formatter then has its say.
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            let format = ["sh", "-c", "echo formatted >> \"$1\"", "format"];
            workbench.editing.config.format_on_save = true;
            workbench.set_formatters([(String::new(), format.map(str::to_owned).into())].into());
        });
    });
    cx.simulate_input("new ");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let written = std::fs::read_to_string(&file).expect("read");
    assert_eq!(written, "first\nthe new needle\nformatted\n");
    // What someone else wrote in the meantime is not overwritten.
    std::fs::write(&file, "theirs\n").expect("write");
    cx.simulate_input("mine ");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "theirs\n");
    assert!(open(cx).1.expect("said").starts_with("Changed on disk"));
    // With autosave, the text is written once it has stayed the same for a moment.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let shown = workbench.file().expect("a file").id;
            workbench.reload_file(shown, window, cx);
            workbench.set_autosave(true);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("own ");
    let quiet = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.save_when_quiet(window, cx));
        });
    };
    quiet(cx);
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "theirs\n");
    // The delay of the settings, a second unless told otherwise.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    quiet(cx);
    let written = std::fs::read_to_string(&file).expect("read");
    assert!(written.contains("own "), "{written:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_file_is_saved_in_the_encoding_it_was_read_in(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-encoding-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("japanese.txt");
    // "これは日本語の文章です。" in Shift_JIS, with the line ends of Windows.
    let line: &[u8] = b"\x82\xb1\x82\xea\x82\xcd\x93\xfa\x96\x7b\x8c\xea\x82\xcc\x95\xb6\x8f\xcd\x82\xc5\x82\xb7\x81B\r\n";
    let held = line.repeat(3);
    std::fs::write(&file, &held).expect("write");
    let (view, cx) = workbench(cx);
    let typed = |text: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let (id, editor) = workbench.open_behind(&file, window, cx).expect("an editor");
                editor.update(cx, |editor, cx| {
                    editor.replace_all(text.to_owned(), window, cx);
                });
                let written = workbench.write_file(id, window, cx);
                let shown = editor.read(cx).value().to_string();
                let said = workbench.file().and_then(|file| file.said.clone());
                (written, shown, said)
            })
        })
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    let shown = cx.read_entity(&view, |workbench, cx| {
        workbench.file().and_then(|file| file.source(cx))
    });
    let shown = shown.expect("a text");
    assert_eq!(shown, "これは日本語の文章です。\n".repeat(3));
    // Saved as it is, not a byte changes.
    assert!(typed(&shown, cx).0);
    assert_eq!(std::fs::read(&file).expect("read"), held);
    // What the encoding cannot hold stops the save, and says why.
    let (written, _, said) = typed(&format!("{shown}😀\n"), cx);
    assert!(!written);
    assert!(said.expect("said").contains("Shift JIS"));
    assert_eq!(std::fs::read(&file).expect("read"), held);
    // A new line takes the encoding and the line end of the file.
    assert!(typed(&format!("{shown}日本\n"), cx).0);
    let wanted = [held.as_slice(), b"\x93\xfa\x96\x7b\r\n"].concat();
    assert_eq!(std::fs::read(&file).expect("read"), wanted);
    // The end of the last line is added only when that is asked for.
    assert!(typed(&format!("{shown}日本"), cx).0);
    assert_eq!(
        std::fs::read(&file).expect("read"),
        wanted[..wanted.len() - 2]
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let config = crate::config::EditorConfig {
                insert_final_newline: true,
                ..crate::config::EditorConfig::default()
            };
            workbench.set_editing(config, window, cx);
        });
    });
    let (written, shown_after, _) = typed(&format!("{shown}日本"), cx);
    assert!(written);
    assert_eq!(shown_after, format!("{shown}日本\n"));
    assert_eq!(std::fs::read(&file).expect("read"), wanted);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_is_opened_in_the_chosen_editor(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let root =
        std::env::temp_dir().join(format!("orcxide-outside-worktrees-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let opened = root.join("opened");
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            let script = format!("printf %s \"$1\" > '{}'", opened.display());
            workbench
                .set_external_editor(["sh", "-c", &script, "editor"].map(str::to_owned).into());
        });
    });
    cx.dispatch_action(super::OpenExternally);
    let written = || std::fs::read_to_string(&opened).unwrap_or_default();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while written().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        std::path::Path::new(&written())
            .canonicalize()
            .expect("path"),
        root.canonicalize().expect("root")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_skill_is_listed_and_deleted_once_the_question_is_answered(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-ui-skills-{}", std::process::id()));
    let skill = root.join("claude/review");
    std::fs::create_dir_all(&skill).expect("directories");
    std::fs::write(skill.join("SKILL.md"), "---\nname: review\n---\n").expect("write");
    let (view, cx) = workbench(cx);
    view.update(cx, |this, _| {
        this.skill_roots = Some(orcxide_core::SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        });
    });
    cx.dispatch_action(super::ShowSkills);
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |this, _| this.skills.found.len()), 1);

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_to_delete_skill(&skill, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(skill.is_dir());
    click_selector("confirm-delete-skill", cx);
    cx.run_until_parked();
    assert!(!skill.exists());
    assert_eq!(view.read_with(cx, |this, _| this.skills.found.len()), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn picked_skills_are_deleted_together_after_one_question(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-picked-skills-{}", std::process::id()));
    let skills = ["a", "b", "c"].map(|name| root.join("claude").join(name));
    for skill in &skills {
        std::fs::create_dir_all(skill).expect("directory");
        std::fs::write(skill.join("SKILL.md"), "# skill\n").expect("write");
    }
    let (view, cx) = workbench(cx);
    view.update(cx, |this, _| {
        this.skill_roots = Some(orcxide_core::SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        });
    });
    cx.dispatch_action(super::ShowSkills);
    cx.run_until_parked();
    assert!(cx.debug_bounds("skills-delete-picked").is_none());
    click_selector("skill-pick-0", cx);
    cx.run_until_parked();
    click_selector("skill-pick-2", cx);
    cx.run_until_parked();
    click_selector("skills-delete-picked", cx);
    cx.run_until_parked();
    assert!(skills.iter().all(|skill| skill.is_dir()));
    click_selector("confirm-delete-skills", cx);
    cx.run_until_parked();
    assert_eq!(skills.map(|skill| skill.exists()), [false, true, false]);
    assert_eq!(view.read_with(cx, |this, _| this.skills.found.len()), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_skills_of_orcxide_are_installed_and_a_changed_one_is_asked_about(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-ui-bundled-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let changed = root.join("claude/jira-tickets/SKILL.md");
    std::fs::create_dir_all(changed.parent().expect("parent")).expect("directories");
    std::fs::write(&changed, "mine").expect("write");
    let (view, cx) = workbench(cx);
    view.update(cx, |this, _| {
        this.skill_roots = Some(orcxide_core::SkillRoots {
            claude: root.join("claude"),
            codex: root.join("codex"),
            shared: root.join("shared"),
            others: Vec::new(),
        });
    });
    cx.dispatch_action(super::ShowSkills);
    cx.run_until_parked();
    click_selector("skills-bundled-0", cx);
    cx.run_until_parked();
    assert!(root.join("shared/orchestration/SKILL.md").is_file());
    assert_eq!(std::fs::read_to_string(&changed).expect("read"), "mine");
    click_selector("confirm-replace-skills", cx);
    cx.run_until_parked();
    assert_ne!(std::fs::read_to_string(&changed).expect("read"), "mine");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_stands_against_a_pull_request_is_handed_only_to_an_agent(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.hand_over(7, "report", window, cx);
    });
    // The tab runs a shell, not an agent.
    assert!(view.read_with(cx, |this, _| {
        this.tasks
            .said
            .as_ref()
            .is_some_and(|s| s.contains("agent"))
    }));
}

#[gpui_kit::test]
fn a_pull_request_is_merged_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "merge", MERGE_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/pull/3").expect("a pull request");
    let ask = |cx: &mut VisualTestContext| {
        view.update_in(cx, |this, window, cx| {
            let merge = crate::github::items::Act::Merge(None);
            this.act_on_pull(&target, merge, root.clone(), window, cx);
        });
        cx.run_until_parked();
    };
    ask(cx);
    let said = asked(&view, cx).expect("a question");
    assert!(said.contains("github.com/o/n #3"), "{said}");
    let command = "gh pr merge 3 --repo github.com/o/n --squash --match-head-commit=abc123";
    assert!(said.contains(command), "{said}");
    // Cancel is chosen at the start, and escape cancels.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    ask(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(asked(&view, cx), None);
    assert!(!calls(&root).contains("pr merge"), "{}", calls(&root));
    ask(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let calls = calls(&root);
    assert_eq!(calls.matches("pr merge").count(), 1, "{calls}");
    assert!(calls.contains(&command[3..]), "{calls}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_hosts_of_the_ssh_configuration_are_offered(cx: &mut TestAppContext) {
    let home = std::env::temp_dir().join(format!("orcxide-ui-ssh-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).expect("directories");
    std::fs::write(home.join(".ssh/config"), "Host build\n").expect("write");
    let (view, cx) = workbench(cx);
    let offered = view.update(cx, |this, _| {
        this.ssh_home = Some(home.clone());
        this.agent_path = Some("/usr/bin".into());
        this.chores()
            .into_iter()
            .filter(|launch| launch.name.starts_with("SSH: "))
            // What `ssh` gets comes after the loop that runs it again.
            .map(|launch| (launch.name, launch.arguments.last().cloned()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        offered,
        [("SSH: build".to_owned(), Some("build".to_owned()))]
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[gpui_kit::test]
fn a_setting_is_changed_in_the_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-settings-view-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });
    cx.dispatch_action(super::ShowSettings);
    // Tall enough for the row to be in view among the general settings.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    cx.run_until_parked();
    let row = cx.debug_bounds("setting-autosave").expect("the row");
    cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    let written = std::fs::read_to_string(&user).expect("written");
    assert_eq!(written, "autosave = true\n");
    cx.read_entity(&view, |workbench, _| assert!(workbench.autosave));
    // Typing leaves the settings that hold the text.
    cx.simulate_input("awake");
    cx.run_until_parked();
    assert!(cx.debug_bounds("setting-autosave").is_none());
    assert!(
        cx.debug_bounds("setting-notifications.keep_awake")
            .is_some()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_newer_version_is_said_once_and_on_request(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-closed-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (view, cx) = workbench(cx);
    let body = r#"{"tag_name":"v99.0.0","html_url":"https://example.invalid/99"}"#;
    let files = crate::workbench::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.set_update_file(root.join("closed-update"));
            workbench.ask_releases_of(crate::updates::serve("200 OK", body));
            workbench.toggle_settings(window, cx);
        });
    });
    // Tall enough for the check at the end of the general settings.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3400.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("update-status").is_none());
    click_selector("check-for-updates", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("update-status").is_some());
    click_selector("update-card-close", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("update-card-close").is_none());
    let closed = std::fs::read_to_string(root.join("closed-update")).expect("kept");
    assert_eq!(closed, "99.0.0");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_crash_is_asked_about_once_and_kept(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-crash-dialog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = root.join("crash-report.json");
    let crash = crate::crash_report::Crash {
        version: "0.1.0".to_owned(),
        at: 5,
        message: "boom".to_owned(),
        place: "a.rs:1".to_owned(),
        seen: false,
    };
    crash.write(&file).expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_crash_file(file.clone(), window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1000.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("crash-details").is_some());
    click_selector("crash-close", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("crash-details").is_none());
    let kept = crate::crash_report::Crash::read(&file).expect("kept");
    assert!(kept.seen);
    assert_eq!(kept.message, "boom");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_star_is_given_through_gh(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-star-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    // Not starred until it is asked to give one.
    let script = root.join("gh");
    std::fs::write(
        &script,
        "#!/bin/sh\ncase \"$*\" in\n*PUT*) printf '%s' \"$*\" > \"$0.given\" ;;\n*) echo 'gh: HTTP 404' >&2; exit 1 ;;\nesac\n",
    )
    .expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(crate::workbench::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.updates.star.with = Some(vec!["sh".to_owned(), script.display().to_string()]);
            workbench.toggle_settings(window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3400.)));
    cx.run_until_parked();
    assert!(!root.join("gh.given").exists());
    click_selector("star", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("starred").is_some());
    let given = std::fs::read_to_string(root.join("gh.given")).expect("asked");
    assert_eq!(
        given,
        "api -X PUT --hostname github.com user/starred/small-gear-lab/orcxide"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Stands in for `gh`: answers each question about projects, and keeps the changes that are asked for.
const GH: &str = r#"#!/bin/sh
body=$(cat)
case $body in
*viewer*) echo '{"data":{"viewer":{"login":"me","projectsV2":{"nodes":[{"number":1,"title":"Road"}]},"organizations":{"nodes":[]}}}}' ;;
*updateProjectV2ItemFieldValue*) printf '%s' "$body" > "$0.changed"; echo '{"data":{}}' ;;
*"items(first"*) echo '{"data":{"node":{"items":{"totalCount":1,"pageInfo":{"hasNextPage":false},"nodes":[{"id":"I1","type":"ISSUE","content":{"title":"Fix it","number":4,"url":"https://github.com/me/x/issues/4"},"fieldValues":{"nodes":[{"optionId":"a","name":"Todo","field":{"id":"S"}}]}}]}}}}' ;;
*) echo '{"data":{"user":{"projectV2":{"id":"P","title":"Road","url":"https://github.com/users/me/projects/1","views":{"nodes":[{"number":1,"name":"Table","layout":"TABLE_LAYOUT","filter":"","fields":{"nodes":[{"id":"T","name":"Title","dataType":"TITLE"},{"id":"S","name":"Status","dataType":"SINGLE_SELECT","options":[{"id":"a","name":"Todo"},{"id":"b","name":"Done"}]}]},"groupByFields":{"nodes":[]},"sortByFields":{"nodes":[]}}]}}}}}' ;;
esac
"#;

#[gpui_kit::test]
fn a_project_is_chosen_and_a_field_of_it_changed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-projects-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let script = root.join("gh");
    std::fs::write(&script, GH).expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script.display().to_string()];
            workbench.set_project_file(root.join("github-project"));
            workbench.toggle_tasks(window, cx);
        });
    });
    cx.run_until_parked();
    click_selector("mode-projects", cx);
    cx.run_until_parked();
    click_selector("project-0", cx);
    cx.run_until_parked();
    let kept = std::fs::read_to_string(root.join("github-project")).expect("kept");
    assert_eq!(kept, "https://github.com/users/me/projects/1/views/1");
    // Title, type and status.
    click_selector("cell-1-2", cx);
    cx.run_until_parked();
    click_selector("project-choice-1", cx);
    cx.run_until_parked();
    let changed = std::fs::read_to_string(root.join("gh.changed")).expect("changed");
    assert!(changed.contains(r#""value":"b""#), "{changed}");
    assert!(changed.contains(r#""item":"I1""#), "{changed}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Stands in for `gh`: a project with a board view and a roadmap view.
const BOARD_GH: &str = r#"#!/bin/sh
body=$(cat)
case $body in
*viewer*) echo '{"data":{"viewer":{"login":"me","projectsV2":{"nodes":[{"number":1,"title":"Road"}]},"organizations":{"nodes":[]}}}}' ;;
*updateProjectV2ItemFieldValue*) printf '%s' "$body" > "$0.changed"; echo '{"data":{}}' ;;
*"items(first"*) echo '{"data":{"node":{"items":{"totalCount":1,"pageInfo":{"hasNextPage":false},"nodes":[{"id":"I1","type":"ISSUE","content":{"title":"Fix it","number":4,"url":"https://github.com/me/x/issues/4"},"fieldValues":{"nodes":[{"optionId":"a","name":"Todo","field":{"id":"S"}},{"date":"2026-01-05","field":{"id":"B"}},{"date":"2026-02-20","field":{"id":"E"}}]}}]}}}}' ;;
*) echo '{"data":{"user":{"projectV2":{"id":"P","title":"Road","url":"https://github.com/users/me/projects/1","views":{"nodes":[{"number":1,"name":"Board","layout":"BOARD_LAYOUT","filter":"","fields":{"nodes":[{"id":"T","name":"Title","dataType":"TITLE"},{"id":"S","name":"Status","dataType":"SINGLE_SELECT","options":[{"id":"a","name":"Todo","color":"GREEN"},{"id":"b","name":"Done","color":"RED"}]}]},"groupByFields":{"nodes":[]},"sortByFields":{"nodes":[]}},{"number":2,"name":"Plan","layout":"ROADMAP_LAYOUT","filter":"","fields":{"nodes":[{"id":"T","name":"Title","dataType":"TITLE"},{"id":"B","name":"Start date","dataType":"DATE"},{"id":"E","name":"Target date","dataType":"DATE"}]},"groupByFields":{"nodes":[]},"sortByFields":{"nodes":[]}}]}}}}}' ;;
esac
"#;

#[gpui_kit::test]
fn a_card_of_a_board_is_dragged_to_another_column_and_a_roadmap_is_drawn(cx: &mut TestAppContext) {
    let root =
        std::env::temp_dir().join(format!("orcxide-views-of-a-project-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let script = root.join("gh");
    std::fs::write(&script, BOARD_GH).expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script.display().to_string()];
            workbench.set_project_file(root.join("github-project"));
            workbench.toggle_tasks(window, cx);
        });
    });
    cx.run_until_parked();
    press("mode-projects", cx);
    press("project-0", cx);
    let drag = |cx: &mut VisualTestContext| {
        let card = cx.debug_bounds("board-card-0-0").expect("a card").center();
        let column = cx
            .debug_bounds("board-column-1")
            .expect("a column")
            .center();
        cx.simulate_mouse_down(
            card,
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
        for at in [
            card + gpui_kit::point(gpui_kit::px(8.), gpui_kit::px(8.)),
            column,
        ] {
            cx.simulate_mouse_move(
                at,
                gpui_kit::MouseButton::Left,
                gpui_kit::Modifiers::default(),
            );
        }
        cx.simulate_mouse_up(
            column,
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
        cx.run_until_parked();
    };
    // The status that the card has is named, and nothing is sent until that is agreed to.
    drag(cx);
    let said = asked(&view, cx).expect("a question");
    assert!(said.contains("Status: Todo is replaced."), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!root.join("gh.changed").exists());
    drag(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let changed = std::fs::read_to_string(root.join("gh.changed")).expect("changed");
    assert!(changed.contains(r#""value":"b""#), "{changed}");
    press("project-view-1", cx);
    assert!(cx.debug_bounds("roadmap-bar-1").is_some());
    press("roadmap-zoom-Year", cx);
    let kept = std::fs::read_to_string(root.join("github-project.json")).expect("kept");
    assert!(kept.contains(r#""zoom":"Year""#), "{kept}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_first_start_has_a_guide_once(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-guide-{}", std::process::id()));
    let (view, cx) = workbench(cx);
    let seen = root.join("state/welcomed");
    let welcome = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.welcome(seen.clone(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    // Set up later closes it for good.
    welcome(cx);
    let later = cx.debug_bounds("guide-later").expect("the guide");
    cx.simulate_click(later.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    welcome(cx);
    assert!(cx.debug_bounds("guide").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_steps_of_the_first_start_are_written_to_the_settings(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-steps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let programs = root.join("bin");
    std::fs::create_dir_all(&programs).expect("bin");
    // An agent, and no `gh`, so that the step of GitHub is there.
    crate::stand_in::write(programs.join("codex"), "#!/bin/sh\n");
    let user = root.join("config.toml");
    let (view, cx) = workbench(cx);
    let kept = root.join("state/welcomed");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(programs.clone().into_os_string());
            workbench.set_settings_files(Some(SettingsFiles {
                user: user.clone(),
                managed: root.join("managed.toml"),
            }));
            workbench.welcome(kept.clone(), window, cx);
        });
    });
    let click = |cx: &mut VisualTestContext, what: &'static str| {
        cx.run_until_parked();
        let found = cx.debug_bounds(what).expect(what);
        cx.simulate_click(found.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
    };
    // The chat is recommended, and kept when the step is left.
    click(cx, "guide-next");
    click(cx, "guide-yolo");
    click(cx, "guide-next");
    assert_eq!(std::fs::read_to_string(&kept).expect("kept"), "step:2");
    click(cx, "guide-theme-Light");
    click(cx, "guide-next");
    assert!(cx.debug_bounds("guide-install-gh").is_some());
    click(cx, "guide-next");
    assert!(cx.debug_bounds("guide-test").is_some());
    cx.simulate_keystrokes("escape");
    click(cx, "guide-keep-going");
    let written = std::fs::read_to_string(&user).expect("settings");
    for line in [
        r#"default_surface = "chat""#,
        r#"default = "codex""#,
        r#"permissions = "own""#,
        r#"theme = "light""#,
    ] {
        assert!(written.contains(line), "{line}: {written}");
    }
    // It goes on where it was left, and Ctrl+Enter continues.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.welcome(kept.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("guide-test").is_some());
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("guide").is_none());
    assert_eq!(std::fs::read_to_string(&kept).expect("kept"), "");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_editor_takes_the_keys_of_vim(cx: &mut TestAppContext) {
    let directory = std::env::temp_dir().join(format!("orcxide-vim-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("directory");
    let file = directory.join("a.txt");
    std::fs::write(&file, "one two\nthree\n").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_vim(true, window, cx);
            workbench.view_file(&file, window, cx);
        });
    });
    cx.run_until_parked();
    // Delete a line, write before what is left, and save.
    cx.simulate_keystrokes("j d d k w i n o space escape : w enter");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        "one no two\n"
    );
    std::fs::remove_dir_all(&directory).expect("remove");
}

#[gpui_kit::test]
fn the_shortcuts_work_over_the_browser_view(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    // Closing the palette gives the focus back to the view under it, not to one of its fields.
    cx.simulate_keystrokes("ctrl-shift-b ctrl-k");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    assert!(view.read_with(cx, |w, _| w.palette_selection().is_some()));
}

#[gpui_kit::test]
fn the_shortcuts_work_over_a_panel(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let action = crate::plugins::Action {
                title: "t".to_owned(),
                run: "true".to_owned(),
            };
            workbench.open_panel(action, window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    assert!(view.read_with(cx, |w, _| w.palette_selection().is_some()));
}

/// Text that is only in an editor refused the removal of `work`, as in Orca; close it.
fn close_what_refused(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    view.update_in(cx, |workbench, window, cx| {
        let said = workbench.sidebar.problem().map(str::to_owned);
        assert_eq!(
            said.as_deref(),
            Some("Save or close 1 unsaved file in work first")
        );
        let open: Vec<_> = workbench.files.iter().map(|file| file.id).collect();
        workbench.close_tabs_of(&open, window, cx);
    });
}

#[gpui_kit::test]
fn a_workspace_is_removed_only_after_its_loss_is_said_and_agreed_to(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-removal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    std::fs::write(repository.join(".gitignore"), "*.log\n").expect("write");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(&repository, &["add", ".gitignore"]);
    git(&repository, &["commit", "-q", "-m", "first"]);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_worktree(repository.clone(), "work".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let made = root.join("workspaces/repo/work");
    std::fs::write(made.join(".gitignore"), "*.log\n*.tmp\n").expect("write");
    std::fs::write(made.join("draft"), "draft").expect("write");
    std::fs::write(made.join("run.log"), "log").expect("write");

    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let how = Removal::default();
                workbench.ask_removal(repository.clone(), made.clone(), how, window, cx);
            });
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.asked())
    };
    let kept = |cx: &VisualTestContext| {
        assert!(made.join("draft").exists() && made.join("run.log").exists());
        assert_eq!(shape(&view, cx), (vec![1], 0));
        assert_eq!(active_path(&view, cx), Some(made.clone()));
        assert_eq!(
            cx.read_entity(&view, |workbench, _| workbench.asked()),
            None
        );
    };

    let said = ask(cx).expect("asked");
    for wanted in [
        "Remove work?",
        "Uncommitted changes that will be lost: 1\n.gitignore",
        "Untracked files that will be lost: 1\ndraft",
        "Ignored files that will be deleted: 1\nrun.log",
        "Terminals and agents that will be closed: 1\n",
    ] {
        assert!(said.contains(wanted), "no {wanted:?} in {said:?}");
    }
    // The shortcuts of the window wait.
    cx.simulate_keystrokes("ctrl-w ctrl-t");
    assert_eq!(shape(&view, cx), (vec![1], 0));
    cx.simulate_keystrokes("escape");
    kept(cx);
    // Cancel is what Return presses, unless another button was chosen.
    ask(cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    kept(cx);

    // Told not to ask, work that is not committed is still asked about.
    view.update(cx, |workbench, _| {
        workbench.set_confirmations(crate::config::ConfirmationsConfig {
            workspaces: false,
            ..Default::default()
        });
    });
    assert!(ask(cx).is_some_and(|said| said.contains("draft")));
    cx.simulate_keystrokes("escape");
    kept(cx);
    // With only what git leaves out, it goes at once.
    std::fs::remove_file(made.join("draft")).expect("remove");
    git(&made, &["checkout", "-q", ".gitignore"]);
    std::fs::remove_file(made.join("run.log")).expect("remove");
    edit(&view, &made.join(".gitignore"), cx);
    assert_eq!(ask(cx), None);
    assert!(made.exists());
    close_what_refused(&view, cx);
    assert_eq!(ask(cx), None);
    cx.run_until_parked();
    assert!(!made.exists());
    assert_ne!(active_path(&view, cx), Some(made.clone()));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_chats_of_a_workspace_go_with_it_only_when_wanted_and_agreed_to(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-chats-gone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.create_worktree(repository.clone(), "work".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let made = root.join("workspaces/repo/work");
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    let chat = |name: &str, place: &std::path::Path, said: &str| {
        let line = serde_json::json!({"type": "user", "cwd": place, "message": {"content": said}});
        let file = project.join(name);
        std::fs::write(&file, format!("{line}\n")).expect("write");
        file
    };
    let gone = chat("a.jsonl", &made, "mend the roof");
    let kept = chat("b.jsonl", &repository, "keep me");
    view.update(cx, |workbench, _| {
        workbench.prefs.chat.delete_with_workspace = true;
        // Told not to ask, chats that go are still named first.
        workbench.set_confirmations(crate::config::ConfirmationsConfig {
            workspaces: false,
            ..Default::default()
        });
    });
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let how = Removal::default();
                workbench.ask_removal(repository.clone(), made.clone(), how, window, cx);
            });
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.asked())
    };
    let said = ask(cx).expect("asked");
    assert!(
        said.contains("Chats that will be deleted and can’t be recovered: 1\nmend the roof"),
        "{said}"
    );
    assert!(!said.contains("keep me"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(made.exists() && gone.exists());
    ask(cx);
    cx.refresh().expect("drawn");
    click_selector("remove", cx);
    cx.run_until_parked();
    assert!(!made.exists() && !gone.exists() && kept.exists());
    cleaned_up_chats_go_too(&view, cx, (&repository, &root), &chat);
    assert!(kept.exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// Removed from the list of the cleanup, the chats of a workspace are named and go as well.
fn cleaned_up_chats_go_too(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    (repository, root): (&std::path::Path, &std::path::Path),
    chat: &dyn Fn(&str, &std::path::Path, &str) -> PathBuf,
) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_worktree(repository.to_path_buf(), "more".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let more = root.join("workspaces/repo/more");
    let listed = chat("c.jsonl", &more, "paint it");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_cleanup(window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let cleanup = workbench.cleanup.as_mut().expect("cleanup");
            cleanup.chosen.insert(more.clone());
            workbench.ask_chosen(window, cx);
        });
    });
    cx.run_until_parked();
    let said = cx.read_entity(view, |workbench, _| workbench.asked());
    assert!(said.is_some_and(|said| said.contains("paint it")));
    cx.refresh().expect("drawn");
    click_selector("remove", cx);
    cx.run_until_parked();
    assert!(!more.exists() && !listed.exists());
}

/// Wait until the terminal of the active pane has something running in front.
fn wait_until_busy(view: &Entity<Workbench>, cx: &VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().run_until_parked();
        let running = cx.read_entity(view, |workbench, cx| {
            workbench.active_view().expect("a pane").read(cx).running()
        });
        if running != Running::Nothing {
            return;
        }
        assert!(Instant::now() < deadline, "nothing runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn asked(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.read_entity(view, |workbench, _| workbench.asked())
}

#[gpui_kit::test]
fn a_terminal_with_a_running_program_is_closed_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    // An idle shell goes at once, also a shell started in it.
    cx.simulate_keystrokes("ctrl-shift-d ctrl-w");
    assert_eq!(shape(&view, cx), (vec![1], 0));
    assert_eq!(asked(&view, cx), None);

    cx.simulate_keystrokes("ctrl-shift-d");
    cx.simulate_input("sleep 30");
    cx.simulate_keystrokes("enter");
    wait_until_busy(&view, cx);
    cx.simulate_keystrokes("ctrl-w");
    let said = asked(&view, cx).expect("asked");
    assert_eq!(
        said,
        "Stop the running command?\nRunning programs that will be stopped: 1\nsleep"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(asked(&view, cx), None);
    assert_eq!(shape(&view, cx), (vec![2], 0));
    // Return keeps it too.
    cx.simulate_keystrokes("ctrl-w enter");
    assert_eq!(shape(&view, cx), (vec![2], 0));
    cx.simulate_keystrokes("ctrl-w tab enter");
    assert_eq!(shape(&view, cx), (vec![1], 0));
}

/// Open `file` in the window and type into it, so that it is not saved.
fn edit(view: &Entity<Workbench>, file: &Path, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(file, window, cx));
    });
    cx.run_until_parked();
    cx.simulate_input("new ");
}

#[gpui_kit::test]
fn the_window_stays_over_unsaved_changes_until_told_what_to_do(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let file = std::env::temp_dir().join(format!("orcxide-unsaved-{}", std::process::id()));
    std::fs::write(&file, "text").expect("write");
    let read = || std::fs::read_to_string(&file).expect("read");
    let question = "Unsaved Changes\n";

    let (view, cx) = workbench(first);
    edit(&view, &file, cx);
    assert!(!cx.simulate_close());
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with(question), "{said:?}");
    cx.simulate_keystrokes("escape");
    assert_eq!(asked(&view, cx), None);
    // Return stays too.
    assert!(!cx.simulate_close());
    cx.simulate_keystrokes("enter");
    assert_eq!(read(), "text");

    // So does closing the last terminal.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.show_tab(0, window, cx));
    });
    cx.simulate_keystrokes("ctrl-w");
    assert!(asked(&view, cx).expect("asked").starts_with(question));
    cx.simulate_keystrokes("escape");
    assert_eq!(shape(&view, cx), (vec![1], 0));

    // A terminal whose program ends is gone, but the window stays for the file.
    cx.simulate_input("exit");
    cx.simulate_keystrokes("enter");
    let deadline = Instant::now() + Duration::from_secs(10);
    while asked(&view, cx).is_none() {
        assert!(Instant::now() < deadline, "not asked");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("escape");
    assert_eq!(shape(&view, cx), (vec![], 0));

    // Save: the file is written, and the window goes.
    assert!(!cx.simulate_close());
    cx.simulate_keystrokes("tab tab enter");
    cx.run_until_parked();
    assert_eq!(read(), "new text");
    assert_eq!(cx.cx.windows().len(), 0);

    // Do not save: the window goes, and the file stays as it was.
    let (view, cx) = workbench(second);
    edit(&view, &file, cx);
    let written = read();
    assert!(!cx.simulate_close());
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(read(), written);
    assert_eq!(cx.cx.windows().len(), 0);
    let _ = std::fs::remove_file(&file);
}

#[gpui_kit::test]
fn ctrl_q_quits_after_the_same_question_even_where_closing_hides(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("orcxide-quit-{}", std::process::id()));
    std::fs::write(&file, "text").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |this, _| this.set_minimize_to_tray(true));
    });
    let left = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            this.tray.leaving == super::tray_icon::Leaving::Gone { stop: false }
        })
    };
    edit(&view, &file, cx);
    cx.simulate_keystrokes("ctrl-q");
    assert!(
        asked(&view, cx)
            .expect("asked")
            .starts_with("Unsaved Changes\n")
    );
    assert!(!left(cx));
    // To stay is also not to quit later.
    cx.simulate_keystrokes("escape");
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.tray.leaving, super::tray_icon::Leaving::No);
    });
    cx.simulate_keystrokes("ctrl-q");
    cx.run_until_parked();
    assert!(asked(&view, cx).is_some());
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(left(cx));
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "text");
    let _ = std::fs::remove_file(&file);
}

#[gpui_kit::test]
fn the_application_menu_opens_and_quit_completely_names_what_it_stops(cx: &mut TestAppContext) {
    use super::tray_icon::Leaving;
    let (view, cx) = workbench(cx);
    let button = cx.debug_bounds("app-menu").expect("the button");
    cx.simulate_click(button.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.dispatch_action(super::quit::QuitCompletely);
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.starts_with("Quit Completely\nStop all terminal sessions"),
        "{said:?}"
    );
    cx.simulate_keystrokes("escape");
    cx.read_entity(&view, |this, _| assert_eq!(this.tray.leaving, Leaving::No));
    cx.dispatch_action(super::quit::QuitCompletely);
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.tray.leaving, Leaving::Gone { stop: true });
    });
}

/// The names of the tabs of files, with `*` on the one that is shown, `?` on a preview and `+` on unsaved ones.
fn file_tabs(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<String> {
    cx.read_entity(view, |workbench, cx| {
        let over = workbench.overlay == Some(super::Overlay::File);
        let shown = workbench.file().filter(|_| over).map(|file| file.id);
        workbench
            .files_here()
            .map(|file| {
                let name = file.path.file_name().expect("a name").to_string_lossy();
                let mut tab = name.into_owned();
                for (mark, there) in [
                    ('*', Some(file.id) == shown),
                    ('?', file.preview),
                    ('+', file.unsaved(cx)),
                ] {
                    if there {
                        tab.push(mark);
                    }
                }
                tab
            })
            .collect()
    })
}

#[gpui_kit::test]
fn files_are_open_in_tabs_and_closing_one_asks_about_its_changes(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-file-tabs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let [a, b, c] = ["a", "b", "c"].map(|name| {
        let file = root.join(name);
        std::fs::write(&file, "one\ntwo\n").expect("written");
        file
    });
    let read = |file: &Path| std::fs::read_to_string(file).expect("read");
    let (view, cx) = workbench(cx);
    let open = |file: &Path, preview: bool, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                if preview {
                    workbench.preview_file(file, window, cx);
                } else {
                    workbench.view_file(file, window, cx);
                }
            });
        });
        cx.run_until_parked();
    };

    // A preview gives its tab to the next, unless something was typed there.
    open(&a, true, cx);
    open(&b, true, cx);
    assert_eq!(file_tabs(&view, cx), ["b*?"]);
    cx.simulate_input("new ");
    open(&c, true, cx);
    assert_eq!(file_tabs(&view, cx), ["b?+", "c*?"]);
    // What is opened to stay keeps the preview, and its own tab.
    open(&c, false, cx);
    open(&a, false, cx);
    assert_eq!(file_tabs(&view, cx), ["b?+", "c", "a*"]);
    // A file that has a tab is shown with what was typed there.
    open(&b, false, cx);
    assert_eq!(file_tabs(&view, cx), ["b*+", "c", "a"]);
    assert_eq!(read(&b), "one\ntwo\n");
    // The keys of the tabs go over the terminals and the files.
    cx.simulate_keystrokes("ctrl-shift-]");
    assert_eq!(file_tabs(&view, cx), ["b+", "c*", "a"]);
    cx.simulate_keystrokes("ctrl-shift-] ctrl-shift-]");
    assert_eq!(file_tabs(&view, cx), ["b+", "c", "a"]);
    cx.simulate_keystrokes("ctrl-shift-[ ctrl-shift-[ ctrl-shift-[");
    assert_eq!(file_tabs(&view, cx), ["b*+", "c", "a"]);

    // What changed on disk is read when the tab is shown again.
    std::fs::write(&c, "theirs\n").expect("written");
    open(&c, false, cx);
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(read(&c), "theirs\n");

    // Without changes a tab goes at once, and its neighbor is shown.
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(asked(&view, cx), None);
    assert_eq!(file_tabs(&view, cx), ["b+", "a*"]);
    assert_eq!(shape(&view, cx), (vec![1], 0));

    // With changes it asks, and Cancel keeps it.
    open(&b, false, cx);
    cx.simulate_keystrokes("ctrl-w");
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.contains("\u{201c}b\u{201d} has unsaved changes"),
        "{said:?}"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(file_tabs(&view, cx), ["b*+", "a"]);
    cx.simulate_keystrokes("ctrl-w tab enter");
    cx.run_until_parked();
    assert_eq!(file_tabs(&view, cx), ["a*"]);
    assert_eq!(read(&b), "one\ntwo\n");

    // Closing several asks about each file with changes in turn.
    cx.simulate_input("new ");
    open(&b, false, cx);
    cx.simulate_input("new ");
    open(&c, false, cx);
    let all = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let ids = workbench.files_here().map(|file| file.id).collect();
                workbench.close_files(ids, window, cx);
            });
        });
        cx.run_until_parked();
    };
    all(cx);
    // The one without changes went, and the first of the others is asked about.
    assert_eq!(file_tabs(&view, cx), ["a*+", "b+"]);
    cx.simulate_keystrokes("tab tab enter");
    cx.run_until_parked();
    assert_eq!(read(&a), "new one\ntwo\n");
    assert_eq!(file_tabs(&view, cx), ["b*+"]);
    cx.simulate_keystrokes("escape");
    assert_eq!(file_tabs(&view, cx), ["b*+"]);

    // The last terminal goes and the window stays with the files.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.show_tab(0, window, cx));
    });
    cx.simulate_keystrokes("ctrl-w");
    assert!(asked(&view, cx).expect("asked").contains("unsaved changes"));
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(cx.cx.windows().len(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn quick_open_opens_a_file_in_the_editor_at_the_line_asked_for(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-quick-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    std::fs::write(root.join("notes"), "one\ntwo\nthree\n").expect("written");
    let (view, cx) = workbench(cx);
    cx.simulate_input(&format!("cd {} && echo there", root.display()));
    cx.simulate_keystrokes("enter");
    wait_for(&view, "there", cx);
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.workspaces[0].path = None));
    cx.simulate_keystrokes("ctrl-p");
    cx.run_until_parked();
    cx.simulate_input("notes:3:2");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let at = cx.read_entity(&view, Workbench::cursor_in_file);
    assert_eq!(at, Some((root.join("notes"), 3, 2)));
    assert_eq!(shape(&view, cx), (vec![1], 0));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn quick_open_lists_the_files_that_were_shown_first(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-recents-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    for name in ["alpha", "beta", "gamma"] {
        std::fs::write(root.join(name), name).expect("written");
    }
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[0].path = Some(root.clone());
            workbench.view_file(&root.join("gamma"), window, cx);
            workbench.view_file(&root.join("beta"), window, cx);
        });
    });
    cx.run_until_parked();
    let listed = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.palette_titles())
    };
    cx.simulate_keystrokes("ctrl-p");
    assert_eq!(listed(cx), ["beta", "gamma", "alpha"]);
    // Of what fits, the last shown leads however it ranks.
    cx.simulate_input("a");
    assert_eq!(listed(cx), ["beta", "gamma", "alpha"]);
    cx.simulate_input("l");
    assert_eq!(listed(cx), ["alpha"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn one_folder_dropped_on_the_sidebar_becomes_a_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-dropped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("folder")).expect("directory");
    std::fs::write(root.join("file"), "x").expect("written");
    let root = root.canonicalize().expect("canonical");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let listed = |cx: &mut VisualTestContext, paths: &[PathBuf]| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.drop_folder(paths, window, cx));
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.repositories().list().len())
    };
    assert_eq!(listed(cx, &[root.join("file")]), 0);
    assert_eq!(listed(cx, &[root.join("folder"), root.join("file")]), 0);
    // A folder without git is asked about first, and cancelling adds nothing.
    assert_eq!(listed(cx, &[root.join("folder")]), 0);
    assert!(asked(&view, cx).is_some_and(|said| said.starts_with("Open as Folder")));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(asked(&view, cx), None);
    assert_eq!(listed(cx, &[root.join("folder")]), 0);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(listed(cx, &[]), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_repositories_under_a_folder_are_added_at_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-many-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("many")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    for name in ["one", "three", "two"] {
        let made = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .arg(root.join("many").join(name))
            .status()
            .expect("git");
        assert!(made.success());
    }
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        environment: Vec::new(),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.drop_folder(&[root.join("many")], window, cx);
        });
    });
    cx.run_until_parked();
    // The second of them is left out.
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.choose_reviewed(Some(1), false, cx);
        });
    });
    click_selector("import", cx);
    cx.run_until_parked();
    let listed = cx.read_entity(&view, |workbench, _| {
        let repositories = workbench.repositories().list();
        repositories
            .into_iter()
            .map(|r| r.repository.path)
            .collect::<Vec<_>>()
    });
    assert_eq!(listed, [root.join("many/one"), root.join("many/two")]);
    assert_eq!(active_path(&view, cx), Some(root.join("many/one")));
    let _ = std::fs::remove_dir_all(&root);
}

pub(super) fn click_selector(selector: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(selector).expect("shown").center();
    cx.simulate_click(at, gpui_kit::Modifiers::default());
}

/// Wait for what a key asked of the file system, which is done aside.
fn explorer(view: &Entity<Workbench>, cx: &VisualTestContext) -> (Option<String>, Option<String>) {
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| workbench.explorer_state())
}

fn show_explorer(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.focus_explorer(window, cx));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn files_are_made_renamed_copied_and_deleted_with_the_keys_of_the_explorer(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-explorer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("directory");
    std::fs::write(root.join("src/a.rs"), "a").expect("write");
    std::fs::write(root.join("z"), "z").expect("write");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-e");
    let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();
    cx.run_until_parked();
    cx.simulate_keystrokes("down right down");
    assert_eq!(explorer(&view, cx).0.as_deref(), Some("src/a.rs"));
    cx.simulate_keystrokes("alt-shift-c");
    let copied = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(
        copied(cx),
        Some(root.join("src/a.rs").display().to_string())
    );
    cx.simulate_keystrokes("ctrl-alt-shift-c");
    assert_eq!(copied(cx).as_deref(), Some("src/a.rs"));

    // Duplicate, from the menu: the sixth of a file.
    cx.simulate_keystrokes("shift-f10 down down down down down enter");
    assert_eq!(explorer(&view, cx).0.as_deref(), Some("src/a copy.rs"));
    assert_eq!(read("src/a copy.rs").as_deref(), Some("a"));

    // A new file is made beside the chosen one and opened.
    cx.simulate_keystrokes("shift-f10 enter");
    cx.run_until_parked();
    cx.simulate_input("b.rs");
    cx.simulate_keystrokes("enter");
    assert_eq!(explorer(&view, cx).0.as_deref(), Some("src/b.rs"));
    assert_eq!(read("src/b.rs").as_deref(), Some(""));

    // Rename: the stem is chosen, and typing replaces it. A taken name is refused.
    show_explorer(&view, cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("a");
    cx.simulate_keystrokes("enter");
    let problem = explorer(&view, cx).1.expect("refused");
    assert!(problem.contains("already exists"), "{problem}");
    assert_eq!(read("src/a.rs").as_deref(), Some("a"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("c");
    cx.simulate_keystrokes("enter");
    assert_eq!(explorer(&view, cx), (Some("src/c.rs".to_owned()), None));
    assert_eq!(
        (read("src/b.rs"), read("src/c.rs")),
        (None, Some(String::new()))
    );
    // Escape leaves the name as it was.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("d");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(read("src/c.rs").is_some() && read("src/d.rs").is_none());

    // A new folder is listed although there is nothing in it.
    cx.simulate_keystrokes("shift-f10 down enter");
    cx.run_until_parked();
    cx.simulate_input("empty");
    cx.simulate_keystrokes("enter");
    assert_eq!(explorer(&view, cx).0.as_deref(), Some("src/empty"));
    assert!(root.join("src/empty").is_dir());

    // Deleting a folder names what goes with it, and Cancel is chosen.
    cx.simulate_keystrokes("left");
    assert_eq!(explorer(&view, cx).0.as_deref(), Some("src"));
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked");
    for wanted in ["Delete “src”?", "a.rs", "a copy.rs", "c.rs"] {
        assert!(said.contains(wanted), "{wanted:?} not in {said:?}");
    }
    cx.simulate_keystrokes("enter");
    assert_eq!(asked(&view, cx), None);
    assert!(root.join("src/a.rs").exists());
    // There is no trash in a test: asked again before it is removed for good.
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked again");
    assert!(said.contains("could not be moved to the trash"), "{said:?}");
    assert!(root.join("src/a.rs").exists());
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(!root.join("src").exists());
    assert_eq!(read("z").as_deref(), Some("z"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn changes_are_discarded_only_after_they_were_named(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-throw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let root = root.canonicalize().expect("canonical");
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a"), "old\n").expect("write");
    std::fs::write(root.join("b"), "old\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "one"]);
    std::fs::write(root.join("a"), "new\n").expect("write");
    std::fs::write(root.join("b"), "new\n").expect("write");
    std::fs::write(root.join("untracked"), "new\n").expect("write");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();
    let ask = |only: Option<&str>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.ask_discard(only.map(|only| vec![only.to_owned()]), window, cx);
            });
        });
        cx.run_until_parked();
        asked(&view, cx).expect("asked")
    };
    let said = ask(Some("a"), cx);
    assert!(said.starts_with("Discard changes to “a”?"), "{said:?}");
    assert!(!said.contains("untracked"), "{said:?}");
    // Escape keeps the changes.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(read("a").as_deref(), Some("new\n"));
    // As in Orca, the button that discards has the focus, so that Return presses it.
    ask(Some("a"), cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        (read("a").as_deref(), read("b").as_deref()),
        (Some("old\n"), Some("new\n"))
    );

    // The open file with unsaved changes is named, and follows what is thrown away.
    edit(&view, &root.join("untracked"), cx);
    let said = ask(None, cx);
    for wanted in [
        "Discard all changes?",
        "Uncommitted changes that will be lost: 1\nb",
        "Files that will be deleted: 1\nuntracked",
        "Unsaved changes of untracked will be lost",
    ] {
        assert!(said.contains(wanted), "{wanted:?} not in {said:?}");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        (read("b").as_deref(), read("untracked")),
        (Some("old\n"), None)
    );
    cx.read_entity(&view, |workbench, _| {
        assert!(workbench.files.is_empty() && workbench.diff.files.is_empty());
    });
    let _ = std::fs::remove_dir_all(&root);
}

/// The middle of a cell of the active pane, as a point of the window.
fn cell_of(
    view: &Entity<Workbench>,
    row: u16,
    column: u16,
    cx: &VisualTestContext,
) -> gpui_kit::Point<gpui_kit::Pixels> {
    let pane = cx.read_entity(view, |workbench, _| {
        workbench.active_view().expect("a pane").clone()
    });
    cx.read_entity(&pane, |pane, _| pane.cell_middle(row, column))
        .expect("the pane was drawn")
}

#[gpui_kit::test]
fn a_path_of_the_output_opens_in_the_editor_at_its_line(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-link-ui-{}", std::process::id()));
    std::fs::create_dir_all(root.join("src")).expect("created");
    std::fs::write(root.join("src/a.rs"), "one\ntwo\nthree\nfour\n").expect("written");
    let (view, cx) = workbench(cx);
    cx.simulate_input(&format!(
        "cd {} && clear && echo src/a.rs:3:2",
        root.display()
    ));
    cx.simulate_keystrokes("enter");
    wait_for(&view, "src/a.rs:3:2", cx);
    let at = cell_of(&view, 0, 2, cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    let opened = loop {
        cx.simulate_click(at, gpui_kit::Modifiers::control());
        cx.run_until_parked();
        let opened = cx.read_entity(&view, Workbench::cursor_in_file);
        if opened.is_some() || Instant::now() > deadline {
            break opened;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(opened, Some((root.join("src/a.rs"), 3, 2)));
    std::fs::remove_dir_all(root).expect("removed");
}

#[gpui_kit::test]
fn the_menu_of_a_pane_splits_and_closes_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let choose = |entry: usize, cx: &mut VisualTestContext| {
        let at = cell_of(&view, 2, 2, cx);
        cx.simulate_mouse_down(
            at,
            gpui_kit::MouseButton::Right,
            gpui_kit::Modifiers::default(),
        );
        cx.simulate_mouse_up(
            at,
            gpui_kit::MouseButton::Right,
            gpui_kit::Modifiers::default(),
        );
        cx.run_until_parked();
        // Copy is not to be had without a selection, so the first is Select All.
        for _ in 0..entry {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    // Split Terminal Right comes after Select All, Paste and the quick commands.
    choose(4, cx);
    assert_eq!(shape(&view, cx), (vec![2], 0));
    choose(5, cx);
    assert_eq!(shape(&view, cx), (vec![3], 0));
    // With panes beside it, Equalize Pane Sizes, Expand Pane, Set Title, Fork Agent, Copy Context and the two IDs
    // come before Close Pane.
    choose(13, cx);
    assert_eq!(shape(&view, cx), (vec![2], 0));
}

/// The titles of the tabs that are shown.
fn titles(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<String> {
    cx.read_entity(view, |workbench, cx| {
        let tabs = workbench.workspace().tabs.iter().enumerate();
        tabs.map(|(index, tab)| workbench.tab_title(tab, index, cx))
            .collect()
    })
}

/// Give the tabs of the workspace these titles.
fn call_tabs(view: &Entity<Workbench>, names: &[&str], cx: &mut VisualTestContext) {
    view.update(cx, |workbench, cx| {
        for (tab, name) in workbench.workspace_mut().tabs.iter_mut().zip(names) {
            tab.custom_title = Some((*name).to_owned());
        }
        cx.notify();
    });
    cx.run_until_parked();
}

/// The middle of the tab at `index`.
fn tab_middle(
    view: &Entity<Workbench>,
    index: usize,
    cx: &VisualTestContext,
) -> gpui_kit::Point<gpui_kit::Pixels> {
    cx.read_entity(view, |workbench, _| {
        strip_scroll(workbench).bounds_for_item(index)
    })
    .expect("the tab was drawn")
    .center()
}

/// How far the strip of the focused group is scrolled.
fn strip_scroll(workbench: &Workbench) -> gpui_kit::ScrollHandle {
    let group = workbench.workspace().groups.focused();
    group.expect("a group").scroll.clone()
}

/// Right-click a tab and choose the entry `entry` of its menu, counted from 1.
fn choose_of_tab(view: &Entity<Workbench>, index: usize, entry: usize, cx: &mut VisualTestContext) {
    let at = tab_middle(view, index, cx);
    cx.simulate_mouse_down(
        at,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.simulate_mouse_up(
        at,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.run_until_parked();
    for _ in 0..entry {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_tab_is_moved_by_dragging_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    call_tabs(&view, &["a", "b", "c"], cx);
    let (first, last) = (tab_middle(&view, 0, cx), tab_middle(&view, 2, cx));
    let held = gpui_kit::MouseButton::Left;
    cx.simulate_mouse_down(first, held, gpui_kit::Modifiers::default());
    cx.simulate_mouse_move(last, held, gpui_kit::Modifiers::default());
    cx.simulate_mouse_up(last, held, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(titles(&view, cx), ["b", "c", "a"]);
    // The one that was shown still is.
    assert_eq!(shape(&view, cx).1, 1);
}

#[gpui_kit::test]
fn a_tab_is_renamed_and_an_empty_name_gives_the_title_back(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let before = titles(&view, cx);
    let rename = |typed: &str, end: &str, cx: &mut VisualTestContext| {
        choose_of_tab(&view, 0, 5, cx);
        cx.simulate_input(typed);
        cx.simulate_keystrokes(end);
        cx.run_until_parked();
    };
    // Close Others is not to be had with one tab, so the fifth entry is Change Title.
    rename("build", "enter", cx);
    assert_eq!(titles(&view, cx), ["build"]);
    rename("other", "escape", cx);
    assert_eq!(titles(&view, cx), ["build"]);
    rename("", "backspace enter", cx);
    assert_eq!(titles(&view, cx), before);
    // The terminal has the keys again.
    cx.simulate_input("echo back");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "back", cx);
}

#[gpui_kit::test]
fn the_other_tabs_are_closed_and_brought_back_where_they_were(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t ctrl-t");
    call_tabs(&view, &["a", "b", "c", "d"], cx);
    // Split terminal, Pin Tab, Copy Tab ID, Close, Close Others.
    choose_of_tab(&view, 3, 5, cx);
    assert_eq!(titles(&view, cx), ["d"]);
    cx.simulate_keystrokes("ctrl-shift-t ctrl-shift-t ctrl-shift-t ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(titles(&view, cx), ["a", "b", "c", "d"]);
}

#[gpui_kit::test]
fn the_color_of_a_tab_comes_back_with_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    view.update(cx, |this, cx| {
        let id = this.workspace().tabs[this.workspace().current].id;
        this.color_tab(id, Some("#ef4444"), cx);
    });
    let colored = [None, Some("#ef4444".to_owned())];
    assert_eq!(view.read_with(cx, |this, _| this.tab_colors()), colored);
    cx.simulate_keystrokes("ctrl-w ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |this, _| this.tab_colors()), colored);
}

#[gpui_kit::test]
fn a_tab_is_reopened_where_its_shell_was(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    cx.simulate_input("cd /tmp && echo moved");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "moved", cx);
    cx.simulate_keystrokes("ctrl-w");
    assert_eq!(shape(&view, cx), (vec![1], 0));
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    cx.simulate_input("pwd");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "/tmp", cx);
}

#[gpui_kit::test]
fn the_row_of_tabs_scrolls_to_the_one_that_is_shown(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(800.), px(600.)));
    for _ in 0..15 {
        cx.simulate_keystrokes("ctrl-t");
    }
    cx.run_until_parked();
    let seen = |index: usize, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let scroll = &strip_scroll(workbench);
            let tab = scroll.bounds_for_item(index).expect("drawn");
            let left = tab.left() + scroll.offset().x;
            let right = tab.right() + scroll.offset().x;
            left >= scroll.bounds().left() && right <= scroll.bounds().right()
        })
    };
    assert!(seen(15, cx));
    assert!(!seen(0, cx));
    cx.simulate_keystrokes("ctrl-pagedown");
    cx.run_until_parked();
    assert!(seen(0, cx));
}

/// Put a script in place of `gh`, which notes what it is asked in `calls` and what it is given in `given`. Nothing
/// of GitHub is reached. `answers` are the cases of a shell, over the arguments.
fn stand_in(
    view: &Entity<Workbench>,
    name: &str,
    answers: &str,
    cx: &mut VisualTestContext,
) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let script = root.join("gh");
    std::fs::write(
        &script,
        format!(
            "cd '{}'\nprintf '%s\\n' \"$*\" >> calls\ncase \"$*\" in\n{answers}\n*) echo \"unexpected: $*\" >&2; exit 1;;\nesac\n",
            root.display()
        ),
    )
    .expect("script");
    let script = script.to_str().expect("path").to_owned();
    let program = vec!["sh".to_owned(), script];
    view.update(cx, |this, _| this.gh_program.clone_from(&program));
    root
}

fn calls(root: &Path) -> String {
    std::fs::read_to_string(root.join("calls")).unwrap_or_default()
}

const PULL_ANSWERS: &str = r#"
"pr view 7 "*) printf '%s' '{"title":"Fix it","body":"![x](https://pictures.invalid/p.png) <b>why</b>","state":"OPEN","url":"https://github.com/o/n/pull/7","headRefOid":"abc","comments":[{"author":{"login":"c"},"createdAt":"2026-01-02T00:00:00Z","body":"see [this](file:///etc/passwd)"}],"statusCheckRollup":[{"name":"test","conclusion":"SUCCESS"}]}';;
"api --hostname github.com repos/o/n/pulls/7/comments?per_page=100") printf '%s' '[{"id":1,"user":{"login":"l"},"path":"a","line":1,"body":"here","created_at":"2026-01-03T00:00:00Z"}]';;
"pr diff 7 --repo github.com/o/n") printf 'diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-one\n+two\n';;
"#;

#[gpui_kit::test]
fn a_pull_request_is_read_in_the_window(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "read-pull", PULL_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();
    let read = view.read_with(cx, |this, _| {
        let open = this.review.open.as_ref().expect("shown");
        assert_eq!(open.problem, None);
        open.detail.clone().expect("read")
    });
    assert_eq!(read.title, "Fix it");
    assert_eq!(read.entries.len(), 2);
    assert_eq!(read.files[0].0, "a");
    // Every tab is drawn.
    for tab in [
        review::Tab::Checks,
        review::Tab::Files,
        review::Tab::Conversation,
    ] {
        view.update(cx, |this, cx| {
            this.review.open.as_mut().expect("shown").tab = tab;
            cx.notify();
        });
        cx.run_until_parked();
    }
    assert!(!calls(&root).contains("passwd"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_item_that_cannot_be_read_says_why(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "read-nothing", "", cx);
    let target = Target::of("https://github.com/o/n/issues/1").expect("an issue");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        let open = this.review.open.as_ref().expect("shown");
        assert!(open.detail.is_none());
        assert!(
            open.problem
                .as_ref()
                .is_some_and(|said| said.contains("unexpected"))
        );
    });
    assert_eq!(
        calls(&root),
        "issue view 1 --repo github.com/o/n --json id,number,title,body,state,author,labels,assignees,url,comments\n"
    );
    let _ = std::fs::remove_dir_all(&root);
}

const MERGE_ANSWERS: &str = r#"
"repo view github.com/o/n --json viewerDefaultMergeMethod") printf '%s' '{"viewerDefaultMergeMethod":"SQUASH"}';;
"pr view 3 "*) printf '%s' '{"headRefOid":"abc123"}';;
"pr merge 3 "*) ;;
"#;

/// Type `text` into the field for `key`.
fn type_into(view: &Entity<Workbench>, key: Field, text: &str, cx: &mut VisualTestContext) {
    let text = text.to_owned();
    cx.update(|window, cx| {
        let field = view.update(cx, |this, cx| this.text_field(key, window, cx));
        field.update(cx, |input, cx| input.set_value(text, window, cx));
    });
}

fn typed(view: &Entity<Workbench>, key: &Field, cx: &VisualTestContext) -> String {
    cx.read_entity(view, |this, cx| {
        this.review.texts[key].read(cx).value().to_string()
    })
}

fn said(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    cx.read_entity(view, |this, _| {
        this.review
            .said
            .as_ref()
            .map_or_default(ToString::to_string)
    })
}

#[gpui_kit::test]
fn a_comment_is_sent_at_once_and_kept_when_it_is_refused(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let answers = format!(
        "{PULL_ANSWERS}\n\"pr comment 7 \"*) cat >> given; test -e allow || {{ echo refused >&2; exit 1; }};;"
    );
    let root = stand_in(&view, "comment", &answers, cx);
    let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target.clone(), root.clone(), window, cx);
    });
    cx.run_until_parked();
    let key = Field::Comment(target.clone());
    // An empty comment is not sent.
    view.update_in(cx, Workbench::ask_comment);
    cx.run_until_parked();
    assert!(!calls(&root).contains("pr comment"));
    type_into(&view, key.clone(), "--first\nsecond", cx);
    // As in Orca, nothing is asked.
    let send = |cx: &mut VisualTestContext| {
        view.update_in(cx, Workbench::ask_comment);
        assert_eq!(asked(&view, cx), None);
        cx.run_until_parked();
        assert!(calls(&root).contains("pr comment 7 --repo github.com/o/n --body-file -"));
    };
    send(cx);
    assert!(said(&view, cx).contains("refused"), "{}", said(&view, cx));
    assert_eq!(typed(&view, &key, cx), "--first\nsecond");
    std::fs::write(root.join("allow"), "").expect("write");
    send(cx);
    assert_eq!(typed(&view, &key, cx), "");
    let given = std::fs::read_to_string(root.join("given")).expect("given");
    assert_eq!(given, "--first\nsecond--first\nsecond");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_issue_is_created_from_the_form_at_once(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let answers = r#"
"repo view --json url,defaultBranchRef") printf '%s' '{"url":"https://github.com/o/n","defaultBranchRef":{"name":"main"}}';;
"issue create "*) cat > given; echo https://github.com/o/n/issues/8;;
"issue view 8 "*) printf '%s' '{"title":"New","state":"OPEN","url":"https://github.com/o/n/issues/8"}';;
"#;
    let root = stand_in(&view, "create", answers, cx);
    view.update_in(cx, |this, window, cx| {
        this.tasks.repository = Some(root.clone());
        this.new_item(false, window, cx);
    });
    cx.run_until_parked();
    let form = view.read_with(cx, |this, _| this.review.form.clone().expect("a form"));
    assert_eq!(form.repository, "github.com/o/n");
    // Without a title nothing is made.
    view.update_in(cx, Workbench::ask_create);
    cx.run_until_parked();
    assert!(!calls(&root).contains("issue create"));
    cx.update(|window, cx| {
        let title = view.update(cx, |this, cx| {
            this.line_field(form.title_field(), window, cx)
        });
        title.update(cx, |input, cx| input.set_value("A title", window, cx));
    });
    type_into(&view, form.body_field(), "Words", cx);
    view.update_in(cx, Workbench::ask_create);
    assert_eq!(asked(&view, cx), None);
    cx.run_until_parked();
    assert!(
        calls(&root).contains("issue create --repo=github.com/o/n --title=A title --body-file -")
    );
    view.read_with(cx, |this, _| {
        assert!(this.review.form.is_none());
        assert_eq!(this.review.open.as_ref().expect("shown").target.number, 8);
    });
    assert_eq!(typed(&view, &form.body_field(), cx), "");
    let given = std::fs::read_to_string(root.join("given")).expect("given");
    assert_eq!(given, "Words");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_list_is_filtered_and_paged(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    // 40 pull requests, one more than a page asks for on the second one.
    let pulls: Vec<String> = (1..=40)
        .map(|n| format!(r#"{{"number":{n},"title":"t","url":"https://github.com/o/n/pull/{n}"}}"#))
        .collect();
    let answers = format!(
        "\"pr list --limit 37 \"*|\"pr list --limit 73 \"*) printf '%s' '[{}]';;\n\
         \"issue list \"*|\"run list \"*) printf '[]';;",
        pulls.join(",")
    );
    let root = stand_in(&view, "filter", &answers, cx);
    view.update_in(cx, |this, window, cx| {
        this.tasks.repository = Some(root.clone());
        this.list_tasks(window, cx);
    });
    cx.run_until_parked();
    let listed = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let first = this.tasks.items.first().map(|item| item.number);
            (this.tasks.items.len(), first, this.tasks.more)
        })
    };
    assert_eq!(listed(cx), (36, Some(1), true));
    view.update_in(cx, |this, window, cx| {
        this.review.filter.page = 1;
        this.ask_page(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(listed(cx), (4, Some(37), false));
    view.update_in(cx, |this, window, cx| {
        let merged = |f: &mut Filter| f.state = State::Merged;
        this.filter_tasks(merged, window, cx);
    });
    cx.run_until_parked();
    // The first page again, and issues are never merged.
    assert_eq!(listed(cx), (36, Some(1), true));
    let calls = calls(&root);
    let last = calls
        .lines()
        .rfind(|line| line.starts_with("pr list"))
        .unwrap_or_default();
    assert_eq!(
        last,
        "pr list --limit 37 --json number,title,url,state,author,statusCheckRollup,labels,assignees,updatedAt,isDraft,reviewRequests,latestReviews,mergeable,mergeStateStatus,reviewDecision,autoMergeRequest --state all --search=is:merged sort:created-desc"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Press the middle of the element that is marked `selector`.
pub(super) fn hover(selector: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let at = cx.debug_bounds(selector);
    let at = at.unwrap_or_else(|| panic!("{selector} is not shown"));
    cx.simulate_mouse_move(at.center(), None, gpui_kit::Modifiers::default());
    cx.run_until_parked();
}

pub(super) fn press(selector: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let at = cx.debug_bounds(selector);
    let at = at.unwrap_or_else(|| panic!("{selector} is not shown"));
    cx.simulate_click(at.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn an_agent_is_started_shown_and_resumed_with_buttons_and_a_notification_leads_to_it(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-buttons-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    let executable = |name: &str, script: &str| {
        let file = bin.join(name);
        crate::stand_in::write(&file, script);
        file
    };
    executable("claude", "#!/bin/sh\necho started\nexec cat\n");
    // Stands in for a notification that is clicked.
    let clicked = executable("notify", "#!/bin/sh\necho default\n");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(bin.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.programs.notify.clone_from(&clicked);
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    let shown = |cx: &VisualTestContext| {
        view.read_with(cx, |workbench, _| {
            (workbench.workspace().current, workbench.overlay)
        })
    };

    press("chat-pane", cx);
    assert_eq!(shown(cx), (1, Some(super::Overlay::Chat)));
    press("show-terminal", cx);
    assert_eq!(shown(cx), (1, None));

    cx.simulate_keystrokes("ctrl-t");
    assert_eq!(shape(&view, cx).1, 2);
    // A shell has no conversation to show.
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("chat-pane"), None);

    // The agent is done while another tab is looked at.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let file = workbench.workspace().tabs[1].status_file.clone();
            std::fs::write(file.expect("a status file"), "done").expect("write");
            workbench.read_statuses(window, cx);
        });
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while shown(cx).0 != 1 {
        assert!(
            Instant::now() < deadline,
            "the tab of the agent is not shown"
        );
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }

    // The sidebar at the right leads to the past sessions.
    cx.simulate_keystrokes("ctrl-shift-e");
    press("side-sessions", cx);
    assert!(view.read_with(cx, |workbench, _| {
        workbench.side == Some(super::side::Side::Sessions)
    }));

    // The menu of the button for a new tab has the search, the kinds of tabs, then the agents.
    press("new-tab", cx);
    cx.simulate_keystrokes("down down down down down down down enter");
    cx.run_until_parked();
    assert_eq!(shape(&view, cx).0.len(), 4);
    assert!(view.read_with(cx, |workbench, _| {
        workbench.tab().is_some_and(|tab| tab.agent.is_some())
    }));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_working_agent_is_stopped_from_its_chat(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-chat-stop-{}", std::process::id()));
    // Shows the byte of the one key it reads.
    let script =
        "#!/bin/bash\necho started\nread -rsn1 key\nprintf 'got %q\\n' \"$key\"\nread -r\n";
    let (view, cx) = chatting(&root, script, cx);
    wait_for(&view, "started", cx);
    assert_eq!(cx.debug_bounds("stop-agent"), None);
    let told = |status: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let chat = workbench.chat.as_ref().expect("chat");
                std::fs::write(&chat.status_file, status).expect("write");
                workbench.read_statuses(window, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
    };
    told("working", cx);
    press("stop-agent", cx);
    wait_for(&view, "got $'\\E'", cx);
    told("done", cx);
    assert_eq!(cx.debug_bounds("stop-agent"), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_selection_is_quoted_into_the_field_of_the_chat_and_not_sent(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-add-chat-{}", std::process::id()));
    let script = "#!/bin/bash\necho started\nread -r line\necho sent\nread -r\n";
    let (view, cx) = chatting(&root, script, cx);
    wait_for(&view, "started", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            // From the terminal, which shows the chat again with what was quoted.
            workbench.toggle_chat(window, cx);
            workbench.add_to_chat("one", window, cx);
            // What waits in the field is still there after the terminal was looked at.
            workbench.toggle_chat(window, cx);
            workbench.add_to_chat("two\nthree", window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, cx| {
        let chat = workbench.chat.as_ref().expect("chat");
        let draft = chat.composer.input.read(cx).value();
        assert_eq!(draft.as_ref(), "> one\n\n> two\n> three\n\n");
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_without_a_name_is_named_after_its_first_request(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("demo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let worktree = root.join("Nautilus");
    let path = worktree.to_str().expect("a path");
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "Nautilus", path],
    );
    let file = root.join("agent.status");
    std::fs::write(file.with_extension("prompt"), "Fix the login").expect("write");
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("registry"));
    projects.add(&repository).expect("added");
    let details = Details {
        naming: Naming::FromFirstRequest,
        ..Details::default()
    };
    projects.set_details(&worktree, details).expect("noted");
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            Backend::Local(Some(Arc::clone(&projects))),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let named = |cx: &mut VisualTestContext| {
        view.read_with(cx, |workbench, _| {
            let projects = &workbench.sidebar.projects;
            projects
                .iter()
                .find_map(|p| p.details.get(&worktree))
                .cloned()
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while named(cx).is_none() {
        assert!(Instant::now() < deadline, "the workspace is not listed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            // Stands in for the agent that is asked for a name.
            workbench.set_drafts(crate::config::DraftsConfig {
                command: ["sh", "-c", "cat >/dev/null; echo fix-the-login"]
                    .map(str::to_owned)
                    .into(),
                ..crate::config::DraftsConfig::default()
            });
            workbench.name_after_first_request(worktree.clone(), &file, window, cx);
        });
    });
    while named(cx).is_none_or(|details| details.naming == Naming::FromFirstRequest) {
        assert!(Instant::now() < deadline, "not named");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let details = named(cx).expect("details");
    assert_eq!(details.name.as_deref(), Some("Fix the login"));
    let branch = orcxide_core::renameable_branch(&worktree).expect("git");
    assert_eq!(branch, None);
    let head = std::process::Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&worktree)
        .output()
        .expect("git");
    assert_eq!(
        String::from_utf8_lossy(&head.stdout).trim(),
        "fix-the-login"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_keys_of_workspaces_and_sidebars_ask_before_anything_is_lost(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-commands-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("demo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let worktree = root.join("second");
    let path = worktree.to_str().expect("a path");
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "second", path],
    );
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("registry"));
    projects.add(&repository).expect("added");
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            Backend::Local(Some(Arc::clone(&projects))),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while view.read_with(cx, |workbench, _| workbench.sidebar.projects.is_empty()) {
        assert!(Instant::now() < deadline, "the project is not listed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("ctrl-n");
    view.update(cx, |workbench, _| {
        assert!(workbench.sidebar.field.take().is_some(), "not asked for");
    });
    // The checkout of the project itself is not one to delete.
    view.update_in(cx, |workbench, window, cx| {
        workbench.show_workspace(Some(repository.clone()), window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-backspace");
    view.read_with(cx, |workbench, _| assert!(workbench.confirmation.is_none()));
    view.update_in(cx, |workbench, window, cx| {
        workbench.show_workspace(Some(worktree.clone()), window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-backspace");
    cx.run_until_parked();
    view.read_with(cx, |workbench, _| assert!(workbench.confirmation.is_some()));
    assert!(worktree.exists(), "asked first");
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("ctrl-l");
    view.read_with(cx, |workbench, _| assert!(workbench.side.is_some()));
    cx.simulate_keystrokes("ctrl-l");
    view.read_with(cx, |workbench, _| assert!(workbench.side.is_none()));
    cx.simulate_keystrokes("ctrl-shift-h");
    view.read_with(cx, |workbench, _| {
        assert_eq!(workbench.kept.view.list.folded.len(), 1);
    });
    cx.simulate_keystrokes("ctrl-shift-h");
    view.read_with(cx, |workbench, _| {
        assert_eq!(workbench.kept.view.list.folded, Vec::<String>::new());
    });
    let _ = std::fs::remove_dir_all(&root);
}

/// A window whose agent is the script `script`, which runs in `root/work` and is shown as a chat.
fn chatting<'a>(
    root: &Path,
    script: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let (bin, work) = (root.join("bin"), root.join("work"));
    std::fs::create_dir_all(&bin).expect("directory");
    std::fs::create_dir_all(&work).expect("directory");
    // As an agent does once its prompt is up, it asks for pastes to be marked.
    let script = script.replacen('\n', "\nprintf '\\033[?2004h'\n", 1);
    crate::stand_in::write(bin.join("claude"), &script);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(bin.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            let mut launch = workbench.launches().remove(0);
            launch.directory = Some(work);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    (view, cx)
}

/// Let what is written after a wait be written, and wait until `ready`.
fn after_waits(
    view: &Entity<Workbench>,
    cx: &VisualTestContext,
    ready: impl Fn(&Workbench, &gpui_kit::App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        if cx.read_entity(view, |workbench, cx| ready(workbench, cx)) {
            return;
        }
        assert!(Instant::now() < deadline, "it did not come");
        cx.executor().advance_clock(Duration::from_millis(200));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The screen of the pane of the agent, whether or not the chat hides it.
fn screen(workbench: &Workbench, cx: &gpui_kit::App) -> String {
    let pane = workbench.active_view().expect("a pane");
    pane.read(cx).screen_text()
}

fn chat_typed(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |workbench, cx| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.composer.input.read(cx).value().to_string()
    })
}

#[gpui_kit::test]
fn a_file_of_the_explorer_dropped_on_the_chat_is_attached(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-drop-chat-{}", std::process::id()));
    std::fs::create_dir_all(root.join("work")).expect("directory");
    std::fs::write(root.join("work/notes.txt"), "x").expect("write");
    let (view, cx) = chatting(&root, SHOWS_KEYS, cx);
    // The files are shown beside the chat.
    cx.simulate_keystrokes("ctrl-shift-e");
    cx.run_until_parked();
    let from = cx.debug_bounds("entry-0").expect("the file").center();
    let to = cx.debug_bounds("chat").expect("the chat").center();
    let (button, modifiers) = (gpui_kit::MouseButton::Left, gpui_kit::Modifiers::default());
    cx.simulate_mouse_down(from, button, modifiers);
    cx.simulate_mouse_move(to, button, modifiers);
    cx.run_until_parked();
    cx.simulate_mouse_up(to, button, modifiers);
    cx.run_until_parked();
    let attached = view.read_with(cx, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.composer.attached.clone()
    });
    assert_eq!(attached, [root.join("work/notes.txt")]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_long_paste_into_a_structured_chat_is_attached_as_pasted_text(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-long-paste-{}", std::process::id()));
    std::fs::create_dir_all(root.join("work")).expect("directory");
    let (view, cx) = chatting(&root, SHOWS_KEYS, cx);
    let long = "line of a log\n".repeat(3000);
    let item = gpui_kit::ClipboardItem::new_string(long.clone());
    // A terminal chat takes it as words.
    view.update(cx, |workbench, cx| {
        assert!(!workbench.paste_attachments(&item, cx));
        let status = &workbench.chat.as_ref().expect("chat").status_file;
        std::fs::write(crate::structured::marker(status), "").expect("marker");
        assert!(workbench.paste_attachments(&item, cx));
        let short = gpui_kit::ClipboardItem::new_string("words".to_owned());
        assert!(!workbench.paste_attachments(&short, cx));
    });
    let attached = view.read_with(cx, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.composer.attached.clone()
    });
    assert_eq!(attached.len(), 1);
    assert_eq!(std::fs::read_to_string(&attached[0]).expect("read"), long);
    cx.run_until_parked();
    let chip = cx.debug_bounds("attached-text-0").expect("the chip");
    cx.simulate_click(chip.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("pasted-preview").is_some());
    let close = cx.debug_bounds("close-pasted").expect("close");
    cx.simulate_click(close.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("pasted-preview").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// A stand-in that takes pastes as such and shows every byte it is given.
const SHOWS_KEYS: &str =
    "#!/bin/sh\nstty -icanon -echo -icrnl\nprintf '\\033[?2004h'\necho started\ncat -v\n";

#[gpui_kit::test]
fn a_message_has_several_lines_completed_names_and_attachments(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-composer-{}", std::process::id()));
    let (view, cx) = chatting(&root, SHOWS_KEYS, cx);
    let work = root.join("work");
    std::fs::write(work.join("notes.txt"), "x").expect("write");

    cx.simulate_input("/rev");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(chat_typed(&view, cx), "/review ");

    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("see @note");
    after_waits(&view, cx, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        !chat.composer.offered.is_empty()
    });
    cx.simulate_keystrokes("tab");
    assert_eq!(chat_typed(&view, cx), "/review \nsee @notes.txt ");

    // A pasted picture is kept in a file and attached; a file is named in the message.
    let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"png".to_vec());
    // With a place for the data of the user, chat pictures stay there over restarts, as those of Orca.
    cx.update(|_, cx| {
        crate::pictures::keep_chat_pictures_beside(&root.join("data/projects.json"), cx);
    });
    let kept = view.update(cx, |workbench, cx| {
        let item = gpui_kit::ClipboardItem::new_image(&picture);
        assert!(workbench.paste_attachments(&item, cx));
        let text = gpui_kit::ClipboardItem::new_string("words".to_owned());
        assert!(!workbench.paste_attachments(&text, cx));
        workbench.attach(&[work.join("notes.txt")], cx);
        workbench
            .chat
            .as_ref()
            .expect("chat")
            .composer
            .attached
            .clone()
    });
    assert_eq!(std::fs::read(&kept[0]).expect("read"), b"png");
    assert_eq!(
        kept[0].parent(),
        Some(root.join("data/native-chat-pastes").as_path())
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(chat_typed(&view, cx), "");
    after_waits(&view, cx, |workbench, cx| {
        screen(workbench, cx).contains("^[[201~^M")
    });
    let shown = view.read_with(cx, screen);
    // The message keeps its lines: the second one starts a row of its own.
    assert!(
        shown.lines().any(|row| row.starts_with("see @notes.txt")),
        "{shown}"
    );
    // The lines of the screen are as wide as it is, so they are put together again.
    let shown: String = shown.lines().map(str::trim_end).collect();
    assert!(
        shown.contains(".png^[[201~^[[200~/reviewsee @notes.txt@"),
        "{shown}"
    );
    assert!(shown.ends_with("notes.txt^[[201~^M"), "{shown}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_question_of_the_agent_is_answered_in_the_chat(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-question-{}", std::process::id()));
    let asks = r#"{"questions":[{"question":"Which?","header":"Color","multiSelect":true,"options":[{"label":"Red"},{"label":"Blue"}]}]}"#;
    // What the hook before `AskUserQuestion` leaves behind.
    let script = SHOWS_KEYS.replace(
        "echo started\n",
        &format!("printf '%s' '{asks}' > \"${{ORCXIDE_STATUS%.*}}.ask\"\necho waiting > \"$ORCXIDE_STATUS\"\necho started\n"),
    );
    let (view, cx) = chatting(&root, &script, cx);
    let asked = view.read_with(cx, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.asked.as_ref().map(|a| a.questions[0].text.clone())
    });
    assert_eq!(asked.as_deref(), Some("Which?"));
    // Words that are sent meanwhile wait, also for an agent that asks without a permission prompt, as Codex does.
    view.update(cx, |workbench, cx| {
        let chat = workbench.chat.as_mut().expect("chat");
        let (pane, claude) = (
            chat.pane,
            std::mem::replace(&mut chat.agent, "codex".to_owned()),
        );
        assert!(workbench.queue_message("later", false, cx));
        let queue = workbench.sidebar.queued.remove(&pane);
        assert_eq!(queue.expect("queued").messages, ["later"]);
        workbench.chat.as_mut().expect("chat").agent = claude;
    });
    press("answer-0-1", cx);
    press("answer-0-0", cx);
    press("submit-answer", cx);
    // The rows 1 and 2, on to the tab that submits, and there Enter.
    after_waits(&view, cx, |workbench, cx| {
        screen(workbench, cx).contains("12^[[C^M")
    });
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("submit-answer"), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// Walk to "Delete", which is last in the menu of a session.
const DELETE: &str = "up enter";

#[gpui_kit::test]
fn past_sessions_are_listed_with_a_preview_filtered_and_resumed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-past-{}", std::process::id()));
    let project = root.join("claude/projects/p");
    let program = root.join("bin");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::create_dir_all(&program).expect("directory");
    let session = |id: &str, directory: &Path, first: &str, last: &str| {
        let lines = format!(
            "{{\"type\":\"user\",\"cwd\":{},\"message\":{{\"content\":\"{first}\"}}}}\n{{\"type\":\"assistant\",\"message\":{{\"content\":\"{last}\"}}}}\n",
            serde_json::to_string(directory).expect("path")
        );
        std::fs::write(project.join(format!("{id}.jsonl")), lines).expect("write");
    };
    session("here-1", &root, "first words", "about Zebras");
    session(
        "there-1",
        Path::new("/elsewhere"),
        "other words",
        "about Yaks",
    );
    crate::stand_in::write(
        program.join("claude"),
        "#!/bin/sh\necho \"resumed $1 $3\"\n",
    );

    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(program.clone().into_os_string());
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.toggle_side(super::side::Side::Sessions, window, cx);
        });
    });
    // The workspace is where the shell is, so the other directory is left out until all are asked for.
    wait_for_rows(&view, cx, 1);
    press("scope-all", cx);
    wait_for_rows(&view, cx, 2);
    let filter = |words: &'static str, cx: &mut VisualTestContext| {
        view.update_in(cx, |workbench, window, cx| {
            let past = workbench.past.as_ref().expect("panel");
            past.filter
                .clone()
                .update(cx, |filter, cx| filter.set_value(words, window, cx));
            cx.notify();
        });
    };
    // One is read and deleted, which is asked first.
    filter("yaks path:elsewhere", cx);
    wait_for_rows(&view, cx, 1);
    press("past-turns-0", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("past-latest").is_some());
    let deleted = project.join("there-1.jsonl");
    menu_of("past-0", DELETE, cx);
    press("cancel", cx);
    assert!(deleted.exists());
    menu_of("past-0", DELETE, cx);
    press("delete-session", cx);
    wait_for_rows(&view, cx, 0);
    assert!(!deleted.exists() && project.join("here-1.jsonl").exists());
    filter("zebras", cx);
    wait_for_rows(&view, cx, 1);
    press("past-0", cx);
    wait_for(&view, "resumed --dangerously-skip-permissions here-1", cx);
    // One that is open in a tab is deleted too, and its tab is closed.
    let terminals = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, _| {
            let tabs = this.workspaces.iter().flat_map(|w| &w.tabs);
            tabs.flat_map(|tab| tab.layout.panes()).collect::<Vec<_>>()
        })
    };
    let told = root.join("told");
    std::fs::write(crate::status::session_file(&told), "here-1").expect("write");
    view.update(cx, |this, _| {
        let tab = this.workspaces[this.active].tabs.last_mut().expect("tab");
        tab.status_file = Some(told.clone());
    });
    let resumed = *terminals(cx).last().expect("pane");
    menu_of("past-0", DELETE, cx);
    press("delete-session", cx);
    wait_for_rows(&view, cx, 0);
    assert!(!project.join("here-1.jsonl").exists());
    assert!(!terminals(cx).contains(&resumed));
    let _ = std::fs::remove_dir_all(&root);
}

/// Wait until the panel of past sessions has `rows` rows.
fn wait_for_rows(view: &Entity<Workbench>, cx: &mut VisualTestContext, rows: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let names = ["past-0", "past-1"];
    loop {
        cx.run_until_parked();
        let listed = names
            .iter()
            .filter(|&&name| cx.debug_bounds(name).is_some())
            .count();
        if listed == rows {
            return;
        }
        assert!(Instant::now() < deadline, "{listed} rows instead of {rows}");
        view.update(cx, |_, cx| cx.notify());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Right-click the element marked `selector`, and press `keys` in its menu.
pub(super) fn menu_of(selector: &'static str, keys: &str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let at = cx.debug_bounds(selector);
    let at = at
        .unwrap_or_else(|| panic!("{selector} is not shown"))
        .center();
    let held = gpui_kit::MouseButton::Right;
    cx.simulate_mouse_down(at, held, gpui_kit::Modifiers::default());
    cx.simulate_mouse_up(at, held, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_right_click_on_a_row_offers_its_actions(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-row-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let made = root.join("made");
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "made", "../made"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("added");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        environment: Vec::new(),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let details = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let projects = workbench.repositories().list();
            projects[0].details.get(&made).cloned().unwrap_or_default()
        })
    };
    let copied = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|item| item.text());
    // Without a terminal: Mute, Delete, Edit Details, Pin, Move to Status, Open in, Copy.
    menu_of("workspace-0-1", "down down down down enter", cx);
    assert!(details(cx).pinned);
    menu_of("workspace-0-1", "down enter", cx);
    assert!(details(cx).muted);
    menu_of(
        "workspace-0-1",
        "down down down down down right down down enter",
        cx,
    );
    assert_eq!(details(cx).status, orcxide_core::Status::IN_REVIEW);
    // "Parent & Children" and "Project Group" come after Copy.
    menu_of("workspace-0-1", "up up up right enter", cx);
    assert_eq!(copied(cx), Some(made.display().to_string()));
    menu_of("workspace-0-1", "down down enter", cx);
    assert!(asked(&view, cx).is_some_and(|said| said.starts_with("Remove made?")));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(made.exists());

    // Forgetting the project is asked about, and only then done. New Workspace, Project Settings, Icon, Hidden worktrees,
    // File Manager, Copy Path, New Window, Hide, Remove.
    menu_of("project-0", "down down down down down down enter", cx);
    assert_eq!(copied(cx), Some(repository.display().to_string()));
    menu_of("project-0", "up enter", cx);
    assert!(asked(&view, cx).is_some_and(|said| said.starts_with("Remove repo?")));
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&view, |workbench, _| workbench.sidebar.listed()),
        0
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_is_put_to_sleep_and_keeps_its_conversation(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-row-sleep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("folder")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let folder = root.join("folder");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&folder).expect("added");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        environment: Vec::new(),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(folder.clone()), window, cx);
        });
    });
    let status = root.join("status");
    std::fs::write(crate::status::session_file(&status), "s-1").expect("written");
    view.update(cx, |workbench, _| {
        let tab = &mut workbench.workspace_mut().tabs[0];
        tab.agent = Some("claude".to_owned());
        tab.status_file = Some(status.clone());
    });
    // Sleep is the first entry.
    menu_of("workspace-0-0", "down enter", cx);
    if asked(&view, cx).is_some() {
        cx.simulate_keystrokes("tab enter");
        cx.run_until_parked();
    }
    let kept = cx.read_entity(&view, |workbench, _| {
        let workspace = workbench
            .workspaces
            .iter()
            .find(|w| w.path.as_ref() == Some(&folder))
            .expect("kept");
        let sessions = workspace.asleep.iter().map(|a| a.session.clone());
        (workspace.tabs.len(), sessions.collect::<Vec<_>>())
    });
    assert_eq!(kept, (0, vec!["s-1".to_owned()]));
    assert_eq!(active_path(&view, cx), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// A window whose bots are under a directory of the test, with stand-ins for the agents that write down their
/// arguments and stay.
pub(super) fn with_bots<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    for agent in ["claude", "codex"] {
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$*\" >> {}\nprintf '\\033[?2004h'\ntee -a {}\n",
            root.join("told").display(),
            // What is typed to them.
            root.join("typed").display()
        );
        let file = root.join("bin").join(agent);
        crate::stand_in::write(&file, &script);
    }
    // The client of a structured chat, which only starts the agent with the first message as its last word.
    let client = root.join("client");
    crate::stand_in::write(
        &client,
        "#!/bin/sh\np=\nwhile [ \"$1\" != --run ]; do [ \"$1\" = --prompt ] && p=$2; \
         [ \"$1\" = --turn ] && printf 'turn %s\\n' \"$2\" >> \"$(dirname \"$0\")/told\"; shift; done\nshift\n\
         exec \"$@\" ${p:+\"$p\"}\n",
    );
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.hook_program = client.to_string_lossy().into_owned();
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.bots.store = Some(orcxide_core::Bots::new(root.join("bots")));
            workbench.read_bots();
            workbench.focus_active(window, cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
    (view, cx, root)
}

/// What the stand-in agents were started with, once it has `expected`.
fn told(root: &Path, expected: &str, cx: &VisualTestContext) -> String {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let told = std::fs::read_to_string(root.join("told")).unwrap_or_default();
        if told.contains(expected) {
            return told;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no {expected:?} in {told:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn bot_names(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<String> {
    cx.read_entity(view, |workbench, _| {
        workbench.bots.list.iter().map(|b| b.name.clone()).collect()
    })
}

#[gpui_kit::test]
fn the_first_bot_is_made_from_the_card_and_greets_in_its_home(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("first-bot", cx);
    press("first-bot", cx);
    cx.simulate_input("Scout");
    cx.simulate_keystrokes("enter");
    let home = root.join("bots/scout");
    let said = told(&root, "you were just created", cx);
    assert!(said.starts_with(&format!("{}\n", home.display())), "{said}");
    let preamble = home.join(".preamble.md");
    assert!(
        said.contains(&format!(
            "--append-system-prompt-file {}",
            preamble.display()
        )),
        "{said}"
    );
    assert!(
        std::fs::read_to_string(preamble)
            .expect("written")
            .starts_with("You are Scout,")
    );
    assert_eq!(bot_names(&view, cx), ["Scout"]);
    assert_eq!(active_path(&view, cx), Some(home));
    assert_eq!(shape(&view, cx), (vec![1], 0));
    // Its chat is a structured one, though new agents open in terminals here.
    let status = cx.read_entity(&view, |workbench, _| {
        workbench.tab().and_then(|tab| tab.status_file.clone())
    });
    assert!(crate::structured::marker(&status.expect("a file")).exists());

    // A name that another bot has is refused, and nothing is made.
    menu_item("new-bot", "down enter", cx);
    cx.simulate_input("scout");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(bot_names(&view, cx), ["Scout"]);
    let error = cx.read_entity(&view, |workbench, _| {
        workbench
            .sidebar
            .field
            .as_ref()
            .and_then(|f| f.error.clone())
    });
    assert_eq!(error.as_deref(), Some("Another bot already has that name."));
    cx.simulate_keystrokes("escape");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_row_opens_the_home_of_its_bot_with_one_chat(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-row", cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            let store = workbench.bots.store.clone().expect("store");
            let settings = orcxide_core::BotSettings {
                agent: "codex".to_owned(),
                model: Some("gpt-5.5".to_owned()),
                effort: None,
                work: orcxide_core::OwnWork::default(),
                directory: None,
                permissions: None,
                project: None,
                paused: false,
                muted: false,
                notifications: orcxide_core::BotNotifications::default(),
                secret_grants: Vec::new(),
                items_stale: None,
            };
            store.create("Rex", settings).expect("made");
            workbench.read_bots();
            cx.notify();
        });
    });
    press("bot-0", cx);
    let said = told(&root, "developer_instructions=", cx);
    assert!(said.contains("-m gpt-5.5"), "{said}");
    assert!(!said.contains("just created"), "{said}");
    assert_eq!(active_path(&view, cx), Some(root.join("bots/rex")));
    // Its chat is there already.
    press("bot-0", cx);
    assert_eq!(shape(&view, cx), (vec![1], 0));
    // An agent that is started by hand in the home is the bot too.
    std::fs::write(root.join("told"), "").expect("emptied");
    cx.dispatch_action(super::StartAgent);
    cx.simulate_input("claude");
    cx.simulate_keystrokes("enter");
    told(&root, "--append-system-prompt-file", cx);
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn skipping_the_card_turns_bots_off_and_folding_hides_them(cx: &mut TestAppContext) {
    let (_view, cx, root) = with_bots("skip-bots", cx);
    click_selector("bots-fold", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("first-bot").is_none());
    click_selector("bots-fold", cx);
    cx.run_until_parked();
    press("skip-bots", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("bots-fold").is_none());
    assert!(!root.join("bots").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_bot_is_renamed_and_set_to_another_agent_from_its_menu(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-change", cx);
    // The settings of a bot are long: a tall window has the switches that are pressed.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    press("first-bot", cx);
    cx.simulate_input("Scout");
    cx.simulate_keystrokes("enter");
    told(&root, "you were just created", cx);
    // Open in New Window, Rename, Pin, Move to folder, Bot settings, Pause, Copy Path, Mark Unread, Mute,
    // Delete bot.
    menu_of("bot-0", "down down down enter", cx);
    let pins = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.bots.layout.pins.clone())
    };
    assert_eq!(pins(cx), ["scout"]);
    assert!(cx.debug_bounds("bot-pins").is_some());
    menu_of("bot-0", "down down down enter", cx);
    assert_eq!(pins(cx), [] as [String; 0]);
    assert!(cx.debug_bounds("bot-pins").is_none());
    menu_of("bot-0", "down down enter", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Ranger");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(bot_names(&view, cx), ["Ranger"]);
    let bot = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.bots.list[0].clone())
    };
    assert_eq!(bot(cx).folder, "scout");

    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            let store = workbench.bots.store.clone().expect("store");
            let mut settings = store.get("scout").expect("bot").settings;
            settings.model = Some("a-model-of-its-own".to_owned());
            store.change("scout", "", settings).expect("changed");
        });
    });
    // Its settings are a view beside its terminals; a switch there leaves the rest as it was.
    menu_of("bot-0", "down down down down down enter", cx);
    press("bot-active", cx);
    assert!(bot(cx).settings.paused);
    assert_eq!(
        bot(cx).settings.model.as_deref(),
        Some("a-model-of-its-own")
    );
    press("bot-mute", cx);
    press("bot-task-complete", cx);
    let said = bot(cx).settings;
    assert!(said.muted && !said.notifications.task_complete && said.notifications.needs_permission);
    press("bot-permissions", cx);
    press("bot-permission-1", cx);
    assert_eq!(
        bot(cx).settings.permissions,
        Some(orcxide_core::Permissions::Own)
    );
    press("bot-back", cx);

    // Another agent is asked about first.
    press("bot-agent", cx);
    press("bot-agent-choice-1", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(bot(cx).settings.agent, "claude");
    press("bot-agent-choice-1", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let settings = bot(cx).settings;
    assert_eq!((settings.agent.as_str(), settings.model), ("codex", None));

    // Once told not to ask again, the agent is changed at once.
    press("bot-agent-choice-0", cx);
    press("confirmation-skip", cx);
    press("switch-agent", cx);
    assert_eq!(bot(cx).settings.agent, "claude");
    press("bot-agent-choice-1", cx);
    assert_eq!(bot(cx).settings.agent, "codex");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_bot_is_named_and_pictured_in_its_settings_and_replacing_asks(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-picture", cx);
    press("first-bot", cx);
    cx.simulate_input("Scout");
    cx.simulate_keystrokes("enter");
    told(&root, "you were just created", cx);
    menu_of("bot-0", "down down down down down enter", cx);
    press("bot-name", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Ranger");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(bot_names(&view, cx), ["Ranger"]);

    let source = root.join("face.png");
    std::fs::write(&source, square_png()).expect("written");
    let pick = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.picture_picked(source.clone(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    let picture = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.bots.list[0].picture.clone())
    };
    pick(cx);
    let first = picture(cx).expect("a picture");
    pick(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(picture(cx), Some(first.clone()));
    pick(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(picture(cx) != Some(first.clone()) && !first.exists());
    press("bot-delete", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(bot_names(&view, cx), ["Ranger"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A picture that can be brought for a bot.
fn square_png() -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(200, 200)
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("encoded");
    png.into_inner()
}

#[gpui_kit::test]
fn a_picture_is_generated_and_taken_or_thrown_away_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-generate", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    let codex = crate::avatar_generation::tests::codex(&root);
    std::fs::write(codex.home.join("made.png"), square_png()).expect("written");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.bots.generation.codex = codex;
            workbench.open_bot_settings("scout", window, cx);
            workbench.toggle_mascots(cx);
        });
    });
    cx.executor().allow_parking();
    let wait = |cx: &mut VisualTestContext, selector: &'static str| {
        for _ in 0..200 {
            cx.run_until_parked();
            if cx.debug_bounds(selector).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{selector} was never shown");
    };
    wait(cx, "generate");
    let generate = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |workbench, cx| {
                workbench.generate_picture("scout".to_owned(), "an owl".to_owned(), cx);
            });
        });
        wait(cx, "generate-use");
    };
    let picture = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.bots.list[0].picture.clone())
    };
    generate(cx);
    press("generate-discard", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("generate-use").is_some());
    press("generate-discard", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("generate-use").is_none());
    assert_eq!(picture(cx), None);
    generate(cx);
    press("generate-use", cx);
    let taken = picture(cx).expect("a picture");
    assert!(cx.debug_bounds("generate-use").is_none());
    // Over a picture that was brought, the generated one stays until the replacing is agreed to.
    generate(cx);
    press("generate-use", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(picture(cx).as_ref(), Some(&taken));
    press("generate-use", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_ne!(picture(cx).as_ref(), Some(&taken));
    assert!(cx.debug_bounds("generate-use").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_mascot_is_picked_and_colored_and_a_brought_picture_replaced_only_once_agreed(
    cx: &mut TestAppContext,
) {
    let (view, cx, root) = in_the_home_of_scout("bot-mascot", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
            workbench.toggle_mascots(cx);
        });
    });
    cx.run_until_parked();
    let picture = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.bots.list[0].picture.clone())
    };
    let mascot = |cx: &VisualTestContext| {
        let picture = picture(cx)?;
        let worn = orcxide_core::mascot_of(&picture)?;
        let outfit = worn.outfit.map_or_default(|outfit| format!(" {outfit}"));
        Some(format!("{} {}{outfit}", worn.id, worn.color))
    };
    press("mascot-B1", cx);
    assert_eq!(mascot(cx).as_deref(), Some("B1 #b3dbf4"));
    press("mascot-color-1", cx);
    assert_eq!(mascot(cx).as_deref(), Some("B1 #ffffff"));
    // What it wears stays with another color, and comes off again.
    press("mascot-outfit-tie", cx);
    press("mascot-color-0", cx);
    assert_eq!(mascot(cx).as_deref(), Some("B1 #b3dbf4 tie"));
    press("mascot-outfit-none", cx);
    assert_eq!(mascot(cx).as_deref(), Some("B1 #b3dbf4"));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.color_mascot(gpui_kit::rgb(0x12_34_56).into(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(mascot(cx).as_deref(), Some("B1 #123456"));
    press("mascot-color-0", cx);

    // What the clipboard holds is taken over a mascot without a question.
    let bytes = square_png();
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image));
    let paste = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.paste_picture(window, cx));
        });
        cx.run_until_parked();
    };
    paste(cx);
    let brought = picture(cx).expect("a picture");
    assert_eq!(mascot(cx), None);

    // A mascot over it deletes the copy: asked first.
    press("mascot-A1", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(picture(cx).as_ref(), Some(&brought));
    press("mascot-A1", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(mascot(cx).as_deref(), Some("A1 #b3dbf4"));
    assert!(!brought.exists());

    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("words".to_owned()));
    paste(cx);
    assert_eq!(mascot(cx).as_deref(), Some("A1 #b3dbf4"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_bot_is_deleted_only_once_agreed_and_its_folder_stays(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-delete", cx);
    press("first-bot", cx);
    cx.simulate_input("Scout");
    cx.simulate_keystrokes("enter");
    told(&root, "you were just created", cx);
    let home = root.join("bots/scout");
    std::fs::write(home.join("MEMORY.md"), "- kept").expect("memory");
    let automations = crate::automations::Store::new(root.join("state"));
    automations
        .change(|all| {
            for (name, directory) in [("nightly-of-scout", &home), ("of-another", &root)] {
                let made = serde_json::from_value(serde_json::json!({
                    "name": name, "schedule": "0 3 * * *", "agent": "claude", "directory": directory,
                    "prompt": "tidy up", "since": 0, "grace_minutes": 60, "reuse": false,
                }));
                all.push(made.expect("an automation"));
            }
            Ok(())
        })
        .expect("automations");
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.bots.automations = Some(automations);
        });
    });
    menu_of("bot-0", "up enter", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Delete Scout?"), "{said}");
    assert!(
        said.contains(&format!("Its folder stays at {}", home.display())),
        "{said}"
    );
    // What runs in its chat is named.
    assert!(said.contains("Claude"), "{said}");
    assert!(said.contains("nightly-of-scout"), "{said}");
    assert!(!said.contains("of-another"), "{said}");
    // The key that is chosen at the start cancels.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(bot_names(&view, cx), ["Scout"]);
    menu_of("bot-0", "up enter", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(bot_names(&view, cx), Vec::<String>::new());
    assert_eq!(
        std::fs::read_to_string(home.join("MEMORY.md")).expect("kept"),
        "- kept"
    );
    assert_ne!(active_path(&view, cx), Some(home));
    assert!(cx.debug_bounds("first-bot").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_settings_of_the_terminal_are_written_and_given_to_the_panes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-terminal-view-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });
    cx.dispatch_action(super::ShowSettings);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.put_setting("font.size", Some(18_i64.into()), window, cx);
            // The window of a test is light, so that slot is shown first.
            workbench.show_slot(orcxide_terminal::Scheme::Dark, window, cx);
            workbench.choose_theme("Dracula", window, cx);
            workbench.change_color("red", "#010203", window, cx);
        });
    });
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("theme_dark = \"Dracula\""), "{written}");
    assert!(
        written.contains("[terminal.colors]\nred = \"#010203\""),
        "{written}"
    );
    cx.read_entity(&view, |workbench, _| {
        assert!((workbench.font.size - 18.0).abs() < f32::EPSILON);
        let palette = workbench.terminal.palette(orcxide_terminal::Scheme::Dark);
        assert_eq!(palette.get("red"), orcxide_terminal::Rgb::parse("#010203"));
    });
    // Another theme takes the place of the changed colors, which would hide it.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.choose_theme("Nord", window, cx);
        });
    });
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(!written.contains("#010203"), "{written}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The place of the tab that is shown.
fn current_tab(view: &Entity<Workbench>, cx: &VisualTestContext) -> usize {
    shape(view, cx).1
}

#[gpui_kit::test]
fn keys_go_to_a_tab_by_its_number_and_back_to_the_one_before(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    assert_eq!(current_tab(&view, cx), 2);
    cx.simulate_keystrokes("alt-1");
    assert_eq!(current_tab(&view, cx), 0);
    cx.simulate_keystrokes("alt-2");
    assert_eq!(current_tab(&view, cx), 1);
    // There is no ninth.
    cx.simulate_keystrokes("alt-9");
    assert_eq!(current_tab(&view, cx), 1);
    cx.simulate_keystrokes("ctrl-alt-]");
    assert_eq!(current_tab(&view, cx), 2);
    cx.simulate_keystrokes("ctrl-alt-[ ctrl-pageup");
    assert_eq!(current_tab(&view, cx), 0);

    // While Ctrl is held the recent tabs are listed: the one before first, and further with each Tab.
    let control = gpui_kit::Modifiers {
        control: true,
        ..Default::default()
    };
    cx.simulate_modifiers_change(control);
    cx.simulate_keystrokes("ctrl-tab");
    assert!(cx.debug_bounds("recent-tabs").is_some());
    assert_eq!(current_tab(&view, cx), 0);
    cx.simulate_modifiers_change(gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("recent-tabs").is_none());
    assert_eq!(current_tab(&view, cx), 1);

    // The order was 2 (now), 1, 3: two presses reach the third.
    cx.simulate_modifiers_change(control);
    cx.simulate_keystrokes("ctrl-tab ctrl-tab");
    cx.simulate_modifiers_change(gpui_kit::Modifiers::default());
    assert_eq!(current_tab(&view, cx), 2);
    // Shift goes the other way, and Escape leaves it as it was.
    cx.simulate_modifiers_change(control);
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.simulate_keystrokes("escape");
    cx.simulate_modifiers_change(gpui_kit::Modifiers::default());
    assert_eq!(current_tab(&view, cx), 2);
}

#[gpui_kit::test]
fn keys_go_through_the_workspaces_of_the_sidebar(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-step-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    for name in ["one", "two", "three"] {
        std::fs::create_dir_all(root.join(name)).expect("directory");
        projects.add(&root.join(name)).expect("add");
    }
    let listed: Vec<PathBuf> = projects
        .list()
        .iter()
        .map(|project| project.repository.path.clone())
        .collect();
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let shown = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().path.clone())
    };

    cx.simulate_keystrokes("ctrl-2");
    assert_eq!(shown(cx).as_ref(), Some(&listed[1]));
    cx.simulate_keystrokes("ctrl-shift-down");
    assert_eq!(shown(cx).as_ref(), Some(&listed[2]));
    // Past the last it goes on with the first.
    cx.simulate_keystrokes("ctrl-shift-down");
    assert_eq!(shown(cx).as_ref(), Some(&listed[0]));
    cx.simulate_keystrokes("ctrl-shift-up");
    assert_eq!(shown(cx).as_ref(), Some(&listed[2]));
    cx.simulate_keystrokes("ctrl-alt-left");
    assert_eq!(shown(cx).as_ref(), Some(&listed[0]));
    cx.simulate_keystrokes("ctrl-alt-=");
    assert_eq!(shown(cx).as_ref(), Some(&listed[2]));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_modifier_pressed_twice_is_recorded_and_does_its_action(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-taps-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    std::fs::write(&user, "").expect("settings");
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });
    let twice = |cx: &mut VisualTestContext| {
        for _ in 0..2 {
            cx.simulate_modifiers_change(gpui_kit::Modifiers::shift());
            cx.simulate_modifiers_change(gpui_kit::Modifiers::default());
        }
        cx.run_until_parked();
    };
    cx.dispatch_action(super::ShowSettings);
    cx.run_until_parked();
    let found = cx.debug_bounds("section-Shortcuts").expect("section");
    cx.simulate_click(found.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    let found = cx.debug_bounds("add-ShowSettings").expect("add");
    cx.simulate_click(found.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    twice(cx);
    let written = std::fs::read_to_string(&user).expect("read");
    assert!(written.contains("\"doubletap-shift\""), "{written}");

    // It closes the settings and opens them again, as their key does.
    cx.dispatch_action(super::ShowSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("section-Shortcuts").is_none());
    twice(cx);
    assert!(cx.debug_bounds("section-Shortcuts").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_shortcut_is_recorded_refused_disabled_and_reset_in_the_window(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-keys-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    std::fs::write(&user, "# Mine.\nautosave = true\n").expect("settings");
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });
    let click = |cx: &mut VisualTestContext, selector: &'static str| {
        let found = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(found.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
    };
    let read = |user: &std::path::Path| std::fs::read_to_string(user).expect("read");
    cx.dispatch_action(super::ShowSettings);
    cx.run_until_parked();
    click(cx, "section-Shortcuts");

    // A key of another action is refused, and it goes on listening.
    click(cx, "add-ShowSettings");
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        let error = workbench.shortcut_error().expect("an error");
        assert!(error.contains("New terminal tab"), "{error}");
        assert!(workbench.is_recording());
    });
    assert_eq!(shape(&view, cx), (vec![1], 0), "the key did nothing else");

    // The key that is pressed is written, the comments stay, and it works at once.
    cx.simulate_keystrokes("ctrl-alt-s");
    cx.run_until_parked();
    let written = read(&user);
    assert!(
        written.starts_with("# Mine.\nautosave = true\n"),
        "{written}"
    );
    assert!(
        written.contains("ShowSettings = \"ctrl-alt-s\""),
        "{written}"
    );
    cx.simulate_keystrokes("ctrl-alt-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-ShowSettings").is_none());
    cx.simulate_keystrokes("ctrl-alt-s");
    cx.run_until_parked();

    click(cx, "disable-ShowSettings");
    assert!(read(&user).contains("ShowSettings = \"\""));
    cx.simulate_keystrokes("ctrl-alt-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-ShowSettings").is_some());
    click(cx, "reset-ShowSettings");
    assert!(!read(&user).contains("ShowSettings"));

    // Escape leaves it as it was.
    click(cx, "add-ShowSettings");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| assert!(!workbench.is_recording()));
    assert!(!read(&user).contains("ShowSettings"));
    cx.dispatch_action(super::ShowSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-ShowSettings").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_terminal_that_comes_first_gets_the_keys_of_the_window(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let chosen = std::collections::BTreeMap::new();
    // What the components silence stays silenced, however often the shortcuts are bound.
    let silenced = |cx: &gpui_kit::App| {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap
            .bindings()
            .filter(|binding| binding.action().as_any().is::<gpui_kit::NoAction>())
            .count()
    };
    let others = cx.update(|_, cx| silenced(cx));
    assert!(others > 0);
    cx.update(|_, cx| {
        super::bind_keys_with(cx, &chosen, ShortcutPriority::TerminalFirst);
    });
    cx.simulate_keystrokes("ctrl-t ctrl-w");
    cx.run_until_parked();
    assert_eq!(shape(&view, cx), (vec![1], 0), "they are the program's");
    cx.update(|_, cx| {
        super::bind_keys_with(cx, &chosen, ShortcutPriority::OrcxideFirst);
    });
    assert_eq!(cx.update(|_, cx| silenced(cx)), others);
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
}

/// A bot "Scout" on Claude Code with a model of its own, whose home is shown.
fn in_the_home_of_scout<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf) {
    let (view, cx, root) = with_bots(name, cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root.join("sessions")));
            let store = workbench.bots.store.clone().expect("store");
            let settings = orcxide_core::BotSettings {
                agent: "claude".to_owned(),
                model: Some("opus".to_owned()),
                effort: None,
                work: orcxide_core::OwnWork::default(),
                directory: None,
                permissions: None,
                project: None,
                paused: false,
                muted: false,
                notifications: orcxide_core::BotNotifications::default(),
                secret_grants: Vec::new(),
                items_stale: None,
            };
            store.create("Scout", settings).expect("made");
            workbench.read_bots();
            cx.notify();
        });
    });
    press("bot-0", cx);
    told(&root, "--append-system-prompt-file", cx);
    (view, cx, root)
}

#[gpui_kit::test]
fn the_home_of_a_bot_says_who_it_is_and_opens_its_soul(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-page", cx);
    let soul = root.join("bots/scout/SOUL.md");
    std::fs::write(&soul, "# Scout\n\nWatches the build.\n").expect("soul");
    press("bot-banner", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-gear").is_some());
    cx.read_entity(&view, |workbench, cx| {
        assert_eq!(
            workbench.bot_page_says(cx),
            ("Watches the build.", "Claude · Opus")
        );
    });
    press("bot-soul", cx);
    cx.run_until_parked();
    let open = cx.read_entity(&view, |workbench, _| {
        workbench
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(open, [soul]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_past_chat_of_a_bot_goes_on_as_that_bot(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-chats", cx);
    let project = root.join("sessions/claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    let record = |id: &str, directory: &Path, said: &str| {
        let line = serde_json::json!({
            "type": "user", "cwd": directory, "message": {"role": "user", "content": said},
        });
        std::fs::write(project.join(format!("{id}.jsonl")), format!("{line}\n")).expect("record");
    };
    record("of-scout", &root.join("bots/scout"), "look at the build");
    record("elsewhere", &root, "something else");
    press("bot-banner", cx);
    press("side-chats", cx);
    cx.run_until_parked();
    // The open chat has no record yet; the one of another directory is not the bot's.
    assert!(cx.debug_bounds("bot-chat-1").is_some());
    assert!(cx.debug_bounds("bot-chat-2").is_none());
    std::fs::write(root.join("told"), "").expect("emptied");
    press("bot-chat-1", cx);
    let said = told(&root, "--resume of-scout", cx);
    assert!(said.contains("--append-system-prompt-file"), "{said}");
    assert!(!said.contains("--model"), "{said}");
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    // It is one row from then on, and a click on an open chat only shows it.
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-chat-2").is_none());
    press("bot-chat-1", cx);
    cx.run_until_parked();
    assert_eq!(shape(&view, cx).0, [1, 1]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_side_chat_with_another_agent_is_the_bot_with_that_agents_model(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-side", cx);
    std::fs::write(root.join("told"), "").expect("emptied");
    press("new-tab", cx);
    // Under the search and the kinds of tabs, the name of the side chats, then Claude and Codex.
    cx.simulate_keystrokes("down down down down down down down down enter");
    let said = told(&root, "developer_instructions=", cx);
    assert!(!said.contains("opus"), "{said}");
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_fact_of_a_bot_is_added_changed_and_forgotten_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-memory", cx);
    let file = root.join("bots/scout/MEMORY.md");
    let start = "# Memory\n\n| a table stays |\n```\ncode\n```\n";
    std::fs::write(&file, start).expect("written");
    let read = || std::fs::read_to_string(&file).expect("read");
    press("bot-banner", cx);
    press("bot-memory", cx);
    cx.run_until_parked();
    cx.run_until_parked();
    cx.update(|window, cx| {
        let add = view.read(cx).page_here().expect("page").1.add.clone();
        add.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.simulate_input("The build takes ten minutes");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let added = read();
    assert!(added.ends_with(" The build takes ten minutes\n"), "{added}");
    // With no list yet it goes at the end, after a blank line.
    assert!(added.starts_with(&format!("{start}\n- 2")), "{added}");

    press("edit-fact-0", cx);
    // The bot writes above the fact meanwhile: the field stays with its line.
    let above = added.replace("\n- 2", "\n- new from the bot\n- 2");
    std::fs::write(&file, &above).expect("written");
    cx.update(|_, cx| view.update(cx, Workbench::read_bot_page));
    cx.run_until_parked();
    assert!(cx.debug_bounds("save-fact").is_some(), "the field is gone");
    std::fs::write(&file, &added).expect("written");
    cx.update(|_, cx| view.update(cx, Workbench::read_bot_page));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("The build takes an hour");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(read(), added.replace("ten minutes", "an hour"));

    press("forget-fact-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Forget this fact?"), "{said}");
    assert!(said.contains("The build takes an hour"), "{said}");
    // The key that is chosen at the start cancels.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(read(), added.replace("ten minutes", "an hour"));
    press("forget-fact-0", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(!read().contains("an hour"));
    assert_eq!(read(), format!("{start}\n"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_automation_is_made_on_the_page_of_a_bot_and_goes_with_the_bot(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-automations", cx);
    let store = || crate::automations::Store::new(root.join("automations"));
    let home = root.join("bots/scout");
    let other = |all: &mut Vec<crate::automations::Automation>| {
        let mut automation = all[0].clone();
        automation.name = "elsewhere".to_owned();
        automation.directory = root.clone();
        all.push(automation);
        Ok(())
    };
    view.update(cx, |workbench, _| workbench.set_automations(store()));
    press("bot-banner", cx);
    press("new-automation", cx);
    // The name has the keys.
    cx.simulate_input("morning");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store().automations().expect("read"), []);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_automation_prompt("look at the build", window, cx);
        });
    });
    press("create-automation", cx);
    let made = store().automations().expect("read");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].name, "morning");
    assert_eq!(made[0].schedule, "0 9 * * 1-5");
    assert_eq!(made[0].directory, home);
    assert_eq!(made[0].prompt, "look at the build");
    assert!(cx.debug_bounds("delete-automation-0").is_some());

    press("delete-automation-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Delete morning?"), "{said}");
    assert!(said.contains("look at the build"), "{said}");
    // The key that is chosen at the start cancels.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store().automations().expect("read").len(), 1);

    store().change(other).expect("written");
    menu_of("bot-0", "up enter", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("which are removed: 1\nmorning"), "{said}");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let left = store().automations().expect("read");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "elsewhere");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_new_bot_has_the_identity_and_permissions_of_the_dialog(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-identity", cx);
    let bots = root.join("bots");
    press("first-bot", cx);
    cx.simulate_input("Scout");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_identity("Watches the build.", window, cx);
        });
    });
    press("permissions-3", cx);
    cx.simulate_keystrokes("enter");
    let said = told(&root, "you were just created", cx);
    assert!(said.contains("--permission-mode acceptEdits"), "{said}");
    assert!(!said.contains("--dangerously-skip-permissions"), "{said}");
    let read = |file: &str| std::fs::read_to_string(bots.join("scout").join(file)).expect(file);
    let soul = read("SOUL.md");
    assert!(soul.starts_with("# Scout\n\nWatches the build."), "{soul}");
    let record = read("bot.toml");
    assert!(
        record.contains("permissions = \"accept-edits\""),
        "{record}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_file_with_another_view_opens_in_it_and_stays_where_it_was_put(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-views-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let write = |name: &str, text: &str| {
        let file = root.join(name);
        std::fs::write(&file, text).expect("written");
        file
    };
    let markdown = write("a.md", "# One\n\nwords\n");
    let svg = write(
        "b.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#,
    );
    let table = write("c.csv", "a,b\n1,2\n");
    let code = write("d.rs", "fn main() {}\n");
    let (view, cx) = workbench(cx);
    let mut source = |file: &Path, line: Option<u32>| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.view_file_at(file, line, None, window, cx);
            });
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.shows_source())
    };

    assert!(!source(&markdown, None));
    assert!(!source(&svg, None));
    assert!(!source(&table, None));
    assert!(source(&code, None));
    // A line of it is in the source.
    assert!(source(&markdown, Some(3)));
    // It is not turned back when the file is read again.
    std::fs::write(&markdown, "# Two\n").expect("written");
    assert!(source(&markdown, None));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_is_searched_in_a_file_is_replaced_and_not_over_what_changed_on_disk(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::input::ReplaceAll;

    let root = std::env::temp_dir().join(format!("orcxide-replace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("a.md");
    std::fs::write(&file, "one two one\r\n").expect("written");
    let read = || std::fs::read_to_string(&file).expect("read");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    // It opens in its preview; the search is in its source.
    assert!(!cx.read_entity(&view, |workbench, _| workbench.shows_source()));
    // With the search field focused: what is looked for, Tab, what replaces it, all of them, and save.
    let replace_all = |what: &str, with: &str, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("ctrl-h");
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(what);
        cx.simulate_keystrokes("tab ctrl-a");
        cx.simulate_input(with);
        cx.dispatch_action(ReplaceAll);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape ctrl-s");
        cx.run_until_parked();
    };
    replace_all("one", "six", cx);
    assert!(cx.read_entity(&view, |workbench, _| workbench.shows_source()));
    assert_eq!(read(), "six two six\r\n");

    // Another one wrote it in the meantime: theirs stays, and what was replaced stays in the tab.
    std::fs::write(&file, "one more\r\n").expect("written");
    replace_all("two", "ten", cx);
    assert_eq!(read(), "one more\r\n");
    assert_eq!(file_tabs(&view, cx), ["a.md*+"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_chat_of_a_bot_is_named_and_deleted_for_good_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-chat-names", cx);
    let project = root.join("sessions/claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    let line = serde_json::json!({
        "type": "user", "cwd": root.join("bots/scout"),
        "message": {"role": "user", "content": "look at the build"},
    });
    let record = project.join("of-scout.jsonl");
    std::fs::write(&record, format!("{line}\n")).expect("record");
    press("bot-banner", cx);
    press("side-chats", cx);
    cx.run_until_parked();
    // Open, Rename, Delete chat.
    menu_of("bot-chat-1", "down down enter", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Triage");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let home = root.join("bots/scout");
    let notes = || orcxide_core::ChatNotes::read(&home).expect("notes");
    assert_eq!(notes().name("of-scout"), Some("Triage"));

    // The Home Chat in use is not offered for deletion: the menu ends with Rename.
    let kept = orcxide_core::HomeChat {
        agent: "claude".into(),
        tab: None,
        session: Some("of-scout".into()),
    };
    let before = orcxide_core::HomeChat::read(&home);
    kept.write(&home).expect("written");
    cx.update(|window, _| window.refresh());
    menu_of("bot-chat-1", "down down down enter", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(asked(&view, cx), None);
    match before {
        Some(before) => before.write(&home).expect("written"),
        None => std::fs::remove_file(home.join(".home-chat.toml")).unwrap_or_default(),
    }
    cx.update(|window, _| window.refresh());

    menu_of("bot-chat-1", "down down down enter", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!notes().removed("of-scout"));
    assert!(cx.debug_bounds("bot-chat-1").is_some());
    menu_of("bot-chat-1", "down down down enter", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(notes().removed("of-scout"));
    assert!(cx.debug_bounds("bot-chat-1").is_none());
    // The record of the agent stays.
    assert!(record.is_file());
    assert_eq!(shape(&view, cx).0, [1]);
    // It is gone for good: the history does not list it, and asking for it again continues nothing.
    let roots = orcxide_core::Roots::under(&root.join("sessions"));
    assert_eq!(orcxide_core::sessions(&roots, 10, None), []);
    view.update_in(cx, |this, window, cx| {
        this.show_bot_chat(home.clone(), "of-scout", window, cx);
    });
    cx.run_until_parked();
    assert_eq!(shape(&view, cx).0, [1]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_bots_are_searched_and_their_section_is_dragged_taller(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-search", cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            let store = workbench.bots.store.clone().expect("store");
            let settings = store.create("Rex", claude_bot()).expect("made");
            store.create("Scout", claude_bot()).expect("made");
            std::fs::write(
                settings.home.join("SOUL.md"),
                "# Rex\n\nWatches releases.\n",
            )
            .expect("soul");
            workbench.read_bots();
            cx.notify();
        });
    });
    press("search-bots", cx);
    cx.simulate_input("releas");
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-0").is_some() && cx.debug_bounds("bot-1").is_none());
    cx.simulate_input("zz");
    cx.run_until_parked();
    assert!(cx.debug_bounds("bots-no-match").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-1").is_some());

    let seam = cx.debug_bounds("bots-resize").expect("shown").center();
    let held = gpui_kit::MouseButton::Left;
    let to = seam + gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(60.));
    cx.simulate_mouse_down(seam, held, gpui_kit::Modifiers::default());
    cx.simulate_mouse_move(to, held, gpui_kit::Modifiers::default());
    cx.simulate_mouse_move(to, held, gpui_kit::Modifiers::default());
    cx.simulate_mouse_up(to, held, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    let store = cx.read_entity(&view, |workbench, _| workbench.bots.store.clone());
    let height = store.expect("store").section_height();
    assert!(height.is_some_and(|height| height >= 88), "{height:?}");
    let _ = std::fs::remove_dir_all(&root);
}

pub(super) fn claude_bot() -> orcxide_core::BotSettings {
    orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    }
}

#[gpui_kit::test]
fn an_automation_is_paused_changed_and_started_by_an_event(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-events", cx);
    let automations = crate::automations::Store::new(root.join("config"));
    view.update(cx, |workbench, _| {
        workbench.set_automations(crate::automations::Store::new(root.join("config")));
    });
    press("bot-banner", cx);
    press("new-automation", cx);
    cx.simulate_input("hook");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_automation_prompt("Look", window, cx);
        });
    });
    // Events of GitHub need the project of the bot.
    press("start-1", cx);
    press("create-automation", cx);
    assert_eq!(automations.automations().expect("read"), []);
    press("start-4", cx);
    press("create-automation", cx);
    let made = automations.automations().expect("read");
    assert_eq!(made[0].on, Some(crate::github::Trigger::Webhook));
    assert!(cx.debug_bounds("webhook-command").is_some());

    press("pause-automation-0", cx);
    assert!(automations.automations().expect("read")[0].paused);
    press("pause-automation-0", cx);
    assert!(!automations.automations().expect("read")[0].paused);

    // Changed into a scheduled one with the same name.
    press("automation-0", cx);
    press("start-0", cx);
    press("cadence-1", cx);
    press("create-automation", cx);
    let changed = automations.automations().expect("read");
    assert_eq!(changed.len(), 1);
    assert_eq!((changed[0].on, changed[0].token.as_ref()), (None, None));
    assert_eq!(changed[0].schedule, "0 9 * * *");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_linear_automation_that_runs_once_is_made_from_the_form(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-once", cx);
    let automations = crate::automations::Store::new(root.join("config"));
    view.update(cx, |workbench, _| {
        workbench.set_automations(crate::automations::Store::new(root.join("config")));
    });
    press("bot-banner", cx);
    press("new-automation", cx);
    cx.simulate_input("triage");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_automation_prompt("Look", window, cx);
        });
    });
    assert!(cx.debug_bounds("start-16").is_none());
    press("start-more", cx);
    // Linear needs no project of the bot.
    press("start-16", cx);
    // With every event offered the switch is below the window as it opens.
    cx.simulate_resize(size(px(1200.), px(2000.)));
    press("run-once", cx);
    // The form is longer than the window: the key makes it, from the field of the name.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let made = automations.automations().expect("read");
    assert_eq!(made[0].on, Some(crate::github::Trigger::LinearCreated));
    assert!(made[0].once.is_some());
    assert_eq!(made[0].runs_in, crate::automations::RunsIn::Chat);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_change_of_the_memory_is_listed_and_undone_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-history", cx);
    let home = root.join("bots/scout");
    let memory = home.join("MEMORY.md");
    std::fs::create_dir_all(home.join("memory")).expect("directory");
    std::fs::write(home.join("memory/deploys.md"), "one\n\ntwo\n").expect("written");
    press("bot-banner", cx);
    press("bot-memory", cx);
    assert!(cx.debug_bounds("topic-0").is_some());
    assert!(cx.debug_bounds("change-0").is_none());
    // The bot writes its memory itself.
    let was = std::fs::read_to_string(&memory).expect("read");
    std::fs::write(&memory, format!("{was}- Ships on Fridays\n")).expect("written");
    cx.update(|_, cx| {
        view.update(cx, Workbench::read_bot_page);
    });
    cx.run_until_parked();
    press("change-0", cx);
    press("undo-change", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Ships on Fridays"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        std::fs::read_to_string(&memory)
            .expect("read")
            .contains("Fridays")
    );
    press("undo-change", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&memory).expect("read"), was);
    // The undo is a change of its own.
    assert!(cx.debug_bounds("change-1").is_some());

    menu_of("bot-0", "up enter", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("history of the changes"), "{said}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A text of the user stands for the built-in one of the status bar, and an empty one brings that back.
fn the_text_of_the_usage_can_be_written(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    let say = |template: &str, cx: &mut VisualTestContext| {
        view.update(cx, |workbench, cx| {
            template.clone_into(&mut workbench.prefs.usage_format.0);
            cx.notify();
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.run_until_parked();
        cx.debug_bounds("usage-text-claude-Claude | 5h: 42%")
            .is_some()
    };
    assert!(say("{provider}[ | 5h: {5h}][ | Fable: {fable}]", cx));
    assert!(!say("", cx));
}

/// The login and the answers are invented, and `curl` is a script that gives them.
#[gpui_kit::test]
fn the_limits_are_in_the_status_bar_and_open_a_card(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-rates-{}", std::process::id()));
    std::fs::create_dir_all(root.join("claude")).expect("directory");
    std::fs::write(
        root.join("claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"stand-in"}}"#,
    )
    .expect("write");
    let script = root.join("curl.sh");
    std::fs::write(
        &script,
        "cat >/dev/null\nprintf '%s\\n200 ' '{\"five_hour\":{\"utilization\":42},\"seven_day\":{\"utilization\":7}}'\n",
    )
    .expect("write");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.set_usage_source(super::UsageSource {
                curl: vec!["sh".to_owned(), script.display().to_string()],
                codex: Vec::new(),
                claude_installed: true,
                codex_installed: false,
                kimi: Some(root.join("kimi")),
                grok: None,
                others: super::rates::Others::default(),
            });
            workbench.poll_usage_limits(window, cx);
        });
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if cx.read_entity(&view, |workbench, _| workbench.used_of_claude()) == [42, 7] {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no answer: {:?}",
            cx.read_entity(&view, |workbench, _| workbench.claude_reading())
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-codex").is_none());
    // Kimi is installed, but nobody signed in to it.
    assert!(cx.debug_bounds("usage-kimi").is_none());
    the_text_of_the_usage_can_be_written(&view, cx);
    click_selector("usage-claude", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-roster").is_some());
    click_selector("usage-row-claude", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-card").is_some());
    click_selector("usage-display", cx);
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.percentage(), crate::config::Percentage::Remaining);
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-card").is_none());
    // The menu of the status bar takes a provider out of it.
    let config = root.join("config.toml");
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.set_settings_files(Some(super::SettingsFiles {
                user: config.clone(),
                managed: root.join("managed.toml"),
            }));
        });
    });
    let bar = cx.debug_bounds("status-bar").expect("status bar");
    let at = bar.center();
    cx.simulate_mouse_down(
        at,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.simulate_mouse_up(
        at,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let written = std::fs::read_to_string(&config).expect("config");
    assert!(written.contains("claude = false"), "{written}");
    assert!(cx.debug_bounds("usage-claude").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// The key and the answer are invented, `curl` is a script that gives them, and the keyring is a stand-in.
#[gpui_kit::test]
fn a_provider_with_a_key_of_the_settings_is_asked_and_shown(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-balance-{}", std::process::id()));
    std::fs::create_dir_all(root.join("home")).expect("directory");
    let (config, named) = (root.join("config.toml"), root.join("usage-keys.json"));
    let script = root.join("curl.sh");
    std::fs::write(
        &script,
        "cat >/dev/null\nprintf '%s\\n200 ' '{\"is_available\":true,\"balance_infos\":[{\"currency\":\"USD\",\"total_balance\":\"2.50\",\"granted_balance\":\"0\",\"topped_up_balance\":\"2.50\"}]}'\n",
    )
    .expect("write");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.set_usage_source(super::UsageSource {
                curl: vec!["sh".to_owned(), script.display().to_string()],
                codex: Vec::new(),
                claude_installed: false,
                codex_installed: false,
                kimi: None,
                grok: None,
                others: super::rates::Others {
                    home: Some(root.join("home")),
                    ..super::rates::Others::default()
                },
            });
            workbench.set_settings_files(Some(super::SettingsFiles {
                user: config.clone(),
                managed: root.join("managed.toml"),
            }));
            workbench.set_usage_keys_file(Some(named.clone()), window, cx);
        });
    });
    let save = |key: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.enter_setting("usage_accounts.deepseek_api_key", key, window, cx);
            });
        });
        cx.run_until_parked();
    };
    // Without a keyring nothing is kept anywhere.
    save("stand-in-key", cx);
    assert!(!named.exists() && !config.exists());
    assert!(cx.debug_bounds("usage-deepseek").is_none());
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.prefs.keyring.0 = keyring_in(&root);
        });
    });
    save("stand-in-key", cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("usage-deepseek").is_none() {
        assert!(Instant::now() < deadline, "no chip");
        std::thread::sleep(Duration::from_millis(10));
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
    }
    click_selector("usage-deepseek", cx);
    cx.run_until_parked();
    click_selector("usage-row-deepseek", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-card").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    // The key is in the keyring and in no file of orcxide.
    let written = std::fs::read_to_string(&named).expect("names");
    assert_eq!(written, r#"["deepseek-api-key"]"#);
    assert!(!config.exists());
    // The rows of the accounts are all drawn.
    cx.simulate_resize(size(px(1200.), px(2400.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_settings(window, cx));
    });
    cx.run_until_parked();
    click_selector("section-Accounts", cx);
    cx.run_until_parked();
    click_selector("forget-usage_accounts.deepseek_api_key", cx);
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked first");
    assert!(said.contains("DeepSeek API"), "{said}");
    assert_eq!(std::fs::read_to_string(&named).expect("names"), written);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn escape_empties_the_search_of_the_settings_and_leaves_them(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let open = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            workbench.overlay == Some(super::Overlay::Settings)
        })
    };
    let show = |section, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let files = super::SettingsFiles {
                    user: "/nonexistent/config.toml".into(),
                    managed: "/nonexistent/managed.toml".into(),
                };
                workbench.set_settings_files(Some(files));
                workbench.open_settings_at(section, window, cx);
            });
        });
        cx.run_until_parked();
    };
    show(super::settings::Section::General, cx);
    cx.simulate_input("font");
    cx.simulate_keystrokes("escape");
    assert!(open(cx), "the first empties the search");
    cx.simulate_keystrokes("escape");
    assert!(!open(cx));
    show(super::settings::Section::Shortcuts, cx);
    cx.simulate_keystrokes("escape");
    assert!(open(cx), "asked first");
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    assert!(open(cx), "asked again after a while");
    cx.simulate_keystrokes("escape");
    assert!(!open(cx));
}

/// The transcript is made up here.
#[gpui_kit::test]
fn stats_and_usage_reads_transcripts_once_it_is_turned_on(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-stats-{}", std::process::id()));
    std::fs::create_dir_all(root.join("claude/projects/p")).expect("directory");
    let transcript = format!(
        r#"{{"type":"assistant","sessionId":"s","timestamp":"{}","message":{{"id":"m","model":"claude-sonnet-4-6","usage":{{"input_tokens":5,"output_tokens":7}}}}}}"#,
        jiff::Timestamp::now()
    );
    std::fs::write(root.join("claude/projects/p/s.jsonl"), transcript).expect("write");
    let config = root.join("config.toml");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1200.), px(1600.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let files = super::SettingsFiles {
                user: config.clone(),
                managed: root.join("managed.toml"),
            };
            workbench.set_settings_files(Some(files));
            workbench.toggle_settings(window, cx);
        });
    });
    cx.run_until_parked();
    click_selector("section-Stats & Usage", cx);
    cx.run_until_parked();
    click_selector("overview-claude", cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    let turns = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            workbench.counted_turns(orcxide_core::usage_history::Source::Claude)
        })
    };
    // The scope is at first that of the worktrees, of which there are none here.
    while turns(cx).is_none() {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "not read");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(turns(cx), Some(0));
    // All that is on this computer, not only of the worktrees.
    click_selector("section-Stats & Usage", cx);
    cx.run_until_parked();
    let tabs = cx.debug_bounds("stats-tabs").expect("tabs");
    // The second of the six.
    let claude = gpui_kit::point(tabs.left() + tabs.size.width * (1.5 / 6.), tabs.center().y);
    cx.simulate_click(claude, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    let scope = cx.debug_bounds("stats-scope").expect("scope");
    let all = gpui_kit::point(scope.right() - px(20.), scope.center().y);
    cx.simulate_click(all, gpui_kit::Modifiers::none());
    while turns(cx) != Some(1) {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "not read again");
        std::thread::sleep(Duration::from_millis(10));
    }
    let written = std::fs::read_to_string(&config).expect("config");
    assert!(written.contains("[usage_history]"), "{written}");
    // The choice is kept for the next time.
    assert!(written.contains("scope = \"all\""), "{written}");
    // A press on a kind of tokens leaves it out of the chart.
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-series-0").is_some(), "no legend");
    // The Overview has the mix of the tokens and a row for each provider.
    let overview = gpui_kit::point(tabs.left() + tabs.size.width * (0.5 / 6.), tabs.center().y);
    cx.simulate_resize(size(px(1200.), px(2000.)));
    cx.run_until_parked();
    cx.simulate_click(overview, gpui_kit::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-token-mix").is_some(), "no mix");
    assert!(cx.debug_bounds("provider-claude").is_some(), "no row");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_needs_the_owner_shows_on_the_bot_and_the_answer_reaches_it(cx: &mut TestAppContext) {
    use orcxide_core::{ItemChange, ItemQuestion, ItemReply, ItemStatus};
    let (view, cx, root) = in_the_home_of_scout("bot-items", cx);
    let store = orcxide_core::Bots::new(root.join("bots")).items();
    let reply = |label: &str| ItemReply {
        label: label.to_owned(),
        detail: None,
    };
    let ask = |title: &str, chat| {
        let change = ItemChange {
            title: Some(title.to_owned()),
            status: Some(ItemStatus::NeedsYou),
            questions: vec![ItemQuestion {
                prompt: "Merge?".to_owned(),
                options: vec![reply("Merge now"), reply("Wait")],
                ..ItemQuestion::default()
            }],
            ..ItemChange::default()
        };
        store.add("scout", change, chat, 1).expect("added")
    };
    // Asked by the chat that is open.
    let chat = cx.read_entity(&view, |workbench, _| {
        let mut files = workbench
            .panes
            .values()
            .filter_map(|p| p.status_file.clone());
        files.next().expect("a chat")
    });
    ask("Ship it", Some(chat));
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("needing-scout-1").is_some(), "the row");
    press("bot-banner", cx);
    press("item-1", cx);
    press("option-0-0", cx);
    let items = store.list().expect("read");
    assert_eq!(items[0].status, ItemStatus::InProgress);
    assert_eq!(items[0].questions, []);
    // Given to that chat: no other one is started.
    assert_eq!(items[0].owed, Vec::<String>::new());
    assert_eq!(shape(&view, cx), (vec![1], 0));
    assert!(cx.debug_bounds("needing-scout-1").is_none());

    // The chat that asked is gone: the Home Chat is told, which is the open one.
    ask("Tag it", Some(root.join("status/gone")));
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    press("item-2", cx);
    press("option-0-1", cx);
    wait_for(
        &view,
        "Item #2 \"Tag it\": Merge? → Wait [orcxide: Your owner answered your question, and the item is In \
         progress again: carry on with that answer.]",
        cx,
    );
    assert_eq!(shape(&view, cx), (vec![1], 0));

    // Canceling asks first and names the item.
    press("item-1", cx);
    press("item-cancel", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Ship it"), "{said}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(store.list().expect("read").iter().all(|i| i.status.open()));
    press("item-cancel", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let items = store.list().expect("read");
    let first = items.iter().find(|i| i.number == 1).expect("kept");
    assert_eq!(first.status, ItemStatus::Canceled);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_tool_and_a_skill_are_given_to_one_bot_and_removing_them_asks(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-extras", cx);
    let home = root.join("bots/scout");
    let skill = home.join("skills/triage");
    std::fs::create_dir_all(&skill).expect("directory");
    let text = "---\nname: triage\ndescription: Sorts issues.\n---\n";
    std::fs::write(skill.join("SKILL.md"), text).expect("skill");
    press("bot-banner", cx);
    press("bot-gear", cx);
    cx.update(|window, cx| {
        let input = view
            .read(cx)
            .page_here()
            .expect("page")
            .1
            .tool_input
            .clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.simulate_input("uvx mcp-server-fetch");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        crate::bot_tools::read(&home).expect("tools")[0].name,
        "fetch"
    );

    // The next chat of the bot gets both.
    std::fs::write(root.join("told"), "").expect("emptied");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let bot = workbench.bot_here().expect("bot").clone();
            workbench.start_bot_chat(&bot, None, window, cx);
        });
    });
    let said = told(&root, "--mcp-config", cx);
    assert!(said.contains("mcp-server-fetch"), "{said}");
    assert!(home.join(".claude/skills/triage/SKILL.md").is_file());

    press("remove-tool-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Remove the tool fetch?"), "{said}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(crate::bot_tools::read(&home).expect("kept").len(), 1);
    press("remove-tool-0", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(crate::bot_tools::read(&home).expect("removed"), []);

    press("remove-skill-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("skills/triage"), "{said}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(skill.is_dir());
    press("remove-skill-0", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(!skill.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_bot_is_made_from_a_template_in_the_dialog(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-template", cx);
    std::fs::create_dir_all(root.join("automations")).expect("directory");
    let store = crate::automations::Store::new(root.join("automations"));
    view.update(cx, |workbench, _| workbench.set_automations(store));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_new_bot(window, cx);
            let template = orcxide_core::Template::with_id("dependency-updates");
            workbench.choose_template(template, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-template").is_some());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_bot("Dependency updates", window, cx);
        });
    });
    let said = told(&root, "shared-setup.json", cx);
    assert!(said.contains("Dependency updates template"), "{said}");
    let home = root.join("bots/dependency-updates");
    assert!(home.join("skills/dependency-upgrade/SKILL.md").is_file());
    let soul = std::fs::read_to_string(home.join("SOUL.md")).expect("soul");
    assert!(soul.contains("Checks for outdated"), "{soul}");
    let store = crate::automations::Store::new(root.join("automations"));
    assert!(store.automations().expect("read")[0].paused);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_templates_are_searched_and_one_makes_a_bot_without_the_skill_left_out(
    cx: &mut TestAppContext,
) {
    let (view, cx, root) = with_bots("bot-templates", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.browse_templates(window, cx));
    });
    cx.run_until_parked();
    // The first of the first kind is shown.
    assert!(cx.debug_bounds("page-pr-review").is_some());
    cx.simulate_input("zzzz");
    cx.run_until_parked();
    assert!(cx.debug_bounds("templates-none").is_some());
    // Escape empties the search, and only then closes the list.
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("templates-none").is_none());
    cx.simulate_input("outdated");
    cx.run_until_parked();
    assert!(cx.debug_bounds("page-dependency-updates").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("parts-skills").is_some());
    assert!(cx.debug_bounds("parts-schedules").is_some());
    // The dialog of the new bot goes back to the list.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("parts-skills").is_none());
    assert!(cx.debug_bounds("page-dependency-updates").is_some());
    std::fs::create_dir_all(root.join("automations")).expect("directory");
    let store = crate::automations::Store::new(root.join("automations"));
    view.update(cx, |workbench, _| workbench.set_automations(store));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.keep_skill("dependency-upgrade", cx);
            workbench.create_bot("Deps", window, cx);
        });
    });
    cx.run_until_parked();
    let home = root.join("bots/deps");
    assert!(home.join("SOUL.md").is_file());
    assert!(!home.join("skills/dependency-upgrade").exists());
    assert!(cx.debug_bounds("close-templates").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_first_bot_is_offered_the_bots_of_another_app_until_that_is_put_away(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("first-nudge", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(2000.)));
    let old = root.join("apps/.openclaw/workspace");
    std::fs::create_dir_all(&old).expect("directory");
    std::fs::write(old.join("IDENTITY.md"), "- **Name:** Molty\n").expect("written");
    let apps = root.join("apps");
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.close_field(window, cx);
                workbench.ask_new_bot(window, cx);
            });
        });
        cx.run_until_parked();
    };
    view.update(cx, |workbench, _| workbench.bots.apps_home = Some(apps));
    ask(cx);
    assert!(cx.debug_bounds("bot-nudge-import").is_some());
    press("bot-nudge-dismiss", cx);
    assert!(cx.debug_bounds("bot-nudge-import").is_none());
    ask(cx);
    assert!(cx.debug_bounds("bot-nudge-import").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn a_name_that_a_bot_holds_is_offered_with_a_number(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("first-name", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(2000.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let store = workbench.bots.store.clone().expect("store");
            let settings = orcxide_core::BotSettings {
                agent: "claude".to_owned(),
                model: None,
                effort: None,
                work: orcxide_core::OwnWork::default(),
                directory: None,
                permissions: None,
                project: None,
                paused: false,
                muted: false,
                notifications: orcxide_core::BotNotifications::default(),
                secret_grants: Vec::new(),
                items_stale: None,
            };
            store.create("Scout", settings).expect("made");
            workbench.read_bots();
            // The way to the templates that the search offers opens the dialog with their list.
            workbench.jump_action(super::palette::Target::Templates, window, cx);
            assert!(workbench.bots.browser.is_some());
            workbench.ask_new_bot(window, cx);
            let field = workbench.sidebar.field.as_ref().expect("asked");
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value("scout", window, cx));
            cx.notify();
        });
    });
    cx.run_until_parked();
    press("bot-free-name", cx);
    view.update(cx, |workbench, cx| {
        let field = workbench.sidebar.field.as_ref().expect("asked");
        assert_eq!(field.input.read(cx).value().as_ref(), "scout 2");
    });
    assert!(cx.debug_bounds("bot-free-name").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn a_new_bot_is_linked_to_the_project_that_its_dialog_chose(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("new-bot-project", cx);
    let repository = orcxide_core::Repository {
        path: root.join("work"),
        name: "work".to_owned(),
        folder: true,
        settings: orcxide_core::RepositorySettings::default(),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_new_bot(window, cx);
            assert_eq!(workbench.bots.new_project, None);
            workbench.sidebar.projects.push(orcxide_core::Project {
                repository: repository.clone(),
                worktrees: Vec::new(),
                details: std::collections::BTreeMap::new(),
                problem: None,
                task_folders: std::collections::BTreeMap::default(),
            });
            let field = workbench.sidebar.field.as_ref().expect("asked");
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value("scout", window, cx));
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("new-bot-project").is_some());
    view.update(cx, |workbench, _| {
        workbench.bots.new_project = Some(repository.path.clone());
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let store = orcxide_core::Bots::new(root.join("bots"));
    let made = store.get("scout").expect("made").settings;
    assert_eq!(made.project, Some(repository.path.clone()));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_bot_is_taken_over_from_another_app_without_changing_its_folder(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-import", cx);
    let old = root.join("apps/.openclaw/workspace");
    std::fs::create_dir_all(&old).expect("directory");
    let identity = "- **Name:** Molty\n";
    std::fs::write(old.join("IDENTITY.md"), identity).expect("written");
    let apps = root.join("apps");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.bots.apps_home = Some(apps);
            workbench.ask_import(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("import-from-export").is_some());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.confirm_field(window, cx));
    });
    let said = told(&root, "take over", cx);
    assert!(said.contains("take over \"Molty\" from OpenClaw"), "{said}");
    let home = root.join("bots/molty");
    let guide = std::fs::read_to_string(home.join("import/bot-import.md")).expect("guide");
    assert!(guide.contains("Read only."));
    assert_eq!(std::fs::read_dir(&old).expect("there").count(), 1);
    let kept = std::fs::read_to_string(old.join("IDENTITY.md")).expect("kept");
    assert_eq!(kept, identity);
    // A second time it offers to update the bot that came from it.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.ask_import(window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("import-update").is_some());
    // An export is brought over under the name of the folder that the old bot made.
    cx.update(|window, cx| {
        view.update(cx, |workbench, _| workbench.bots.apps_home = None);
        view.update(cx, |workbench, cx| workbench.ask_import(window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("export-steps").is_some());
    let export = root.join("sage-export");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.take_export_folder(export, window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.confirm_field(window, cx));
    });
    let said = told(&root, "from another app", cx);
    assert!(said.contains("take over \"Sage\""), "{said}");
    assert!(root.join("bots/sage/import/from.json").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_tool_is_changed_and_losing_a_kept_value_asks_first(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("tool-edit", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_new_bot(window, cx);
            workbench.create_bot("scout", window, cx);
        });
    });
    cx.run_until_parked();
    let home = root.join("bots/scout");
    crate::bot_tool_paste::add(&home, "TOKEN=hunter2 db-server", Some("db"), &[], true)
        .expect("added");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
            workbench.edit_tool("db", window, cx);
            workbench.type_tool(Some("db-server --port 1"), None, window, cx);
            workbench.save_tool(window, cx);
        });
    });
    cx.run_until_parked();
    // Nothing is lost, so nothing is asked, and the value stays.
    let tools = crate::bot_tools::read(&home).expect("read");
    assert_eq!(tools[0].args, ["--port", "1"]);
    assert_eq!(
        crate::bot_tools::values(&home, "db").expect("kept")["TOKEN"],
        "hunter2"
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.edit_tool("db", window, cx);
            workbench.type_tool(None, Some((0, "other")), window, cx);
            workbench.save_tool(window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        crate::bot_tools::values(&home, "db").expect("kept")["TOKEN"],
        "hunter2"
    );
    press("replace-values", cx);
    assert_eq!(
        crate::bot_tools::values(&home, "db").expect("kept")["TOKEN"],
        "other"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Drag from the middle of the element of `selector` by `across` pixels.
fn drag_across(selector: &'static str, across: f32, cx: &mut VisualTestContext) {
    let from = cx.debug_bounds(selector).expect("shown").center();
    let to = gpui_kit::point(from.x + px(across), from.y);
    let none = gpui_kit::Modifiers::default();
    cx.simulate_mouse_down(from, gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_move(to, gpui_kit::MouseButton::Left, none);
    // The first move starts the drag; the one after it is heard by the sidebar.
    cx.simulate_mouse_move(to, gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_up(to, gpui_kit::MouseButton::Left, none);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_right_sidebar_is_open_at_first_and_stays_as_it_was_left(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-side-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = root.join("view.json");
    let (view, cx) = workbench(cx);
    let started = |cx: &mut VisualTestContext| {
        view.update_in(cx, |this, window, cx| {
            this.side = None;
            this.set_view_file(file.clone(), cx);
            this.open_side_as_kept(window, cx);
        });
        cx.run_until_parked();
        cx.read_entity(&view, |this, _| this.side)
    };
    assert_eq!(started(cx), Some(super::side::Side::Files));
    view.update_in(cx, |this, window, cx| {
        this.toggle_side(super::side::Side::Files, window, cx);
    });
    assert_eq!(started(cx), None);
    view.update_in(cx, |this, window, cx| {
        this.toggle_side(super::side::Side::Changes, window, cx);
    });
    let written = std::fs::read_to_string(&file).expect("kept");
    assert!(written.contains("\"side_closed\": false"), "{written}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_sidebars_are_dragged_to_a_width_that_is_kept(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = root.join("view.json");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    view.update(cx, |this, cx| this.set_view_file(file.clone(), cx));
    cx.run_until_parked();
    let widths = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            (this.kept.view.sidebar_width, this.kept.view.side_width)
        })
    };
    assert_eq!(widths(cx), (280, 350));
    drag_across("sidebar-resize", 60., cx);
    assert_eq!(widths(cx).0, 340);
    drag_across("sidebar-resize", 600., cx);
    assert_eq!(widths(cx).0, 500);
    drag_across("sidebar-resize", -600., cx);
    assert_eq!(widths(cx).0, 220);
    view.update_in(cx, |this, window, cx| {
        this.toggle_side(super::side::Side::Files, window, cx);
    });
    cx.run_until_parked();
    drag_across("side-resize", -50., cx);
    assert_eq!(widths(cx).1, 400);
    // What is left of the window is kept for what is between the sidebars.
    drag_across("side-resize", -900., cx);
    assert_eq!(widths(cx).1, 1280 - 220 - 320);
    let written = std::fs::read_to_string(&file).expect("kept");
    assert!(written.contains("\"sidebar_width\": 220"), "{written}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_list_is_folded_grouped_and_dragged_into_an_order(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("demo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let second = root.join("second");
    let second = second.to_str().expect("a path");
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "second", second],
    );
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("registry"));
    projects.add(&repository).expect("added");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    view.update_in(cx, |this, window, cx| {
        this.backend = Backend::Local(Some(projects));
        this.refresh(window, cx);
    });
    cx.run_until_parked();
    let listed = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, cx| {
            let names = this.listed_workspaces(cx).into_iter().map(|path| {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                name.unwrap_or_default()
            });
            names.collect::<Vec<_>>()
        })
    };
    assert_eq!(listed(cx), ["demo", "second"]);
    // A click on the heading of the repository folds it, and one more opens it.
    let heading = cx.debug_bounds("project-0").expect("the heading").center();
    let heading = gpui_kit::point(px(70.), heading.y);
    cx.simulate_click(heading, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("workspace-0-1").is_none());
    cx.simulate_click(heading, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    // Sorted by hand, one row is dragged onto another.
    view.update(cx, |this, cx| {
        this.sort_by(super::listing::SortBy::Manual, cx);
    });
    cx.run_until_parked();
    let row = |name, cx: &mut VisualTestContext| cx.debug_bounds(name).expect("a row").center();
    // At its edge: a drop onto the middle of a row nests under it.
    let top = cx.debug_bounds("workspace-0-0").expect("a row");
    let first = gpui_kit::point(top.center().x, top.top() + px(3.));
    let other = row("workspace-0-1", cx);
    let none = gpui_kit::Modifiers::default();
    cx.simulate_mouse_down(other, gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_move(first, gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_move(first, gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_up(first, gpui_kit::MouseButton::Left, none);
    cx.run_until_parked();
    assert_eq!(listed(cx), ["second", "demo"]);
    // Under no heading, the rows stay and the headings go.
    view.update(cx, |this, cx| {
        let group_by = super::listing::GroupBy::None;
        this.arrange_window(|arranged| arranged.list.group_by = group_by, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-0").is_none());
    assert!(cx.debug_bounds("workspace-0-1").is_some());
    // Search opens the list to jump with.
    let search = cx.debug_bounds("search").expect("the field").center();
    cx.simulate_click(search, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&view, |this, _| this.palette_selection()),
        Some(0)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_card_says_the_pull_request_of_its_branch_and_lanes_follow_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    let answers = r#""pr list "*) printf '%s' '[{"number":12,"state":"OPEN","isDraft":false,"headRefName":"second","url":"https://github.com/o/n/pull/12","isCrossRepository":false}]';;"#;
    let root = stand_in(&view, "cards", answers, cx);
    let repository = root.join("demo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    git(
        &repository,
        &["remote", "add", "origin", "https://github.com/o/n"],
    );
    let second = root.join("second");
    let second = second.to_str().expect("a path");
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "second", second],
    );
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("registry"));
    projects.add(&repository).expect("added");
    view.update_in(cx, |this, window, cx| {
        this.backend = Backend::Local(Some(projects));
        this.refresh(window, cx);
    });
    cx.run_until_parked();
    view.update(cx, |this, cx| this.look_up_pulls(cx));
    cx.run_until_parked();
    assert!(calls(&root).contains("pr list --state all"));
    assert!(cx.debug_bounds("pull-1").is_some());
    // Every reference of the workspace is on its card; the pull request that GitHub tells of only once.
    let links = [
        "https://github.com/o/n/pull/12",
        "https://github.com/o/n/issues/3",
        "https://linear.app/acme/issue/STA-1",
    ];
    let details = orcxide_core::Details {
        links: links
            .map(|url| orcxide_core::parse_reference(url).expect("a reference"))
            .to_vec(),
        ..orcxide_core::Details::default()
    };
    let path = PathBuf::from(second);
    view.update_in(cx, |this, window, cx| {
        let change = crate::backend::Change::Details { path, details };
        this.change(change, window, cx, |_, _, _, _| {});
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("link-1-0").is_some());
    assert!(cx.debug_bounds("link-1-1").is_some());
    assert!(cx.debug_bounds("link-1-2").is_none());
    // By pull request, the workspaces go to the lanes of theirs.
    view.update(cx, |this, cx| {
        let group_by = super::listing::GroupBy::Pr;
        this.arrange_window(|view| view.list.group_by = group_by, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("group-pr:In review").is_some());
    assert!(cx.debug_bounds("group-pr:In progress").is_some());
    // The compact layout shows no more than the name until properties are asked for.
    view.update(cx, |this, cx| {
        let layout = super::card::Layout::Compact;
        this.arrange_window(|view| view.cards.set_layout(layout), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pull-1").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_list_to_jump_with_finds_by_notes_and_does_what_is_named(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-jumpto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("demo");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let second = root.join("second");
    let shown = second.to_str().expect("a path").to_owned();
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "second", &shown],
    );
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("registry"));
    projects.add(&repository).expect("added");
    let second = second.canonicalize().expect("canonical");
    let details = orcxide_core::Details {
        comment: Some("the login form".to_owned()),
        ..orcxide_core::Details::default()
    };
    projects.set_details(&second, details).expect("noted");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    view.update_in(cx, |this, window, cx| {
        this.backend = Backend::Local(Some(projects));
        this.refresh(window, cx);
    });
    cx.run_until_parked();
    let jump = |query: &str, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("ctrl-k");
        cx.simulate_input(query);
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    jump("login", cx);
    assert_eq!(active_path(&view, cx), Some(second));
    let tabs =
        |cx: &VisualTestContext| cx.read_entity(&view, |this, _| this.workspace().tabs.len());
    let before = tabs(cx);
    jump("new terminal", cx);
    assert_eq!(tabs(cx), before + 1);
    jump("notifications", cx);
    assert!(cx.read_entity(&view, |this, _| this.overlay
        == Some(super::Overlay::Settings)));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_quick_command_is_saved_run_in_a_tab_and_deleted(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-quickui-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.open_quick_form(None, window, cx);
            let form = workbench.quick.form.as_ref().expect("the dialog");
            let (label, text) = (form.label.clone(), form.text.clone());
            // Without a command it is not saved.
            label.update(cx, |input, cx| input.set_value("Greet", window, cx));
            workbench.save_quick_form(window, cx);
            assert!(workbench.quick.form.is_some());
            text.update(cx, |input, cx| {
                input.set_value("echo quick-$((40 + 2))", window, cx);
            });
            workbench.save_quick_form(window, cx);
            assert!(workbench.quick.form.is_none());
        });
    });
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(
        written.contains("[[quick_commands]]\nlabel = \"Greet\""),
        "{written}"
    );

    let command = cx.read_entity(&view, |workbench, _| workbench.quick.commands[0].clone());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.run_quick_command(&command, window, cx);
        });
    });
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    // The line is entered once the new shell takes it, which is looked at on a timer.
    for _ in 0..100 {
        cx.executor().advance_clock(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    wait_for(&view, "quick-42", cx);

    // Deleting asks first, and names the command.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_to_delete_quick(command.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&user).expect("kept"), written);
    click_selector("confirm-delete-quick", cx);
    cx.run_until_parked();
    let left = std::fs::read_to_string(&user).expect("written");
    assert!(!left.contains("Greet"), "{left}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_settings_of_a_project_are_saved_and_its_removal_names_them(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-projectui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let folder = root.join("notes");
    std::fs::create_dir_all(&folder).expect("directory");
    let projects = Arc::new(
        Projects::open(Places {
            registry: root.join("registry.json"),
            worktrees: root.join("workspaces"),
        })
        .expect("projects"),
    );
    let listed = projects.add(&folder).expect("add");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.backend = Backend::Local(Some(projects.clone()));
            workbench.refresh(window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.edit_project(listed.path.clone(), window, cx);
            let form = workbench.project_form.as_ref().expect("the fields");
            let (name, base) = (form.name.clone(), form.base.clone());
            name.update(cx, |input, cx| input.set_value("Ideas", window, cx));
            base.update(cx, |input, cx| input.set_value("origin/dev", window, cx));
            workbench.save_project(window, cx);
        });
    });
    cx.run_until_parked();
    let kept = projects.list().remove(0).repository;
    assert_eq!(kept.name, "Ideas");
    assert_eq!(kept.settings.base.as_deref(), Some("origin/dev"));

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            // A terminal of the project would keep it in the list.
            workbench
                .workspaces
                .retain(|w| w.path.as_ref() != Some(&listed.path));
            workbench.ask_to_remove_project(listed.path.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(projects.list().len(), 1);
    click_selector("confirm-remove-project", cx);
    cx.run_until_parked();
    assert_eq!(projects.list().len(), 0);
    assert!(folder.is_dir());
    let _ = std::fs::remove_dir_all(&root);
}

/// One with several sites asks which first; the list is searched, so that the choice is in sight.
fn add_the_datadog_of_the_usual_site(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    user: &std::path::Path,
) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.search_mcp_catalog("datadog", window, cx);
        });
    });
    cx.run_until_parked();
    click_selector("mcp-add-datadog", cx);
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| {
        assert_eq!(workbench.agents.mcp_servers.len(), 1);
    });
    click_selector("mcp-listed-go", cx);
    cx.run_until_parked();
    let written = std::fs::read_to_string(user).expect("written");
    assert!(
        written.contains("https://mcp.datadoghq.com/v1/mcp"),
        "{written}"
    );
}

#[gpui_kit::test]
fn an_mcp_server_is_added_beside_those_of_the_agents_and_removed_once_told(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcpview-{}", std::process::id()));
    std::fs::create_dir_all(root.join(".codex")).expect("directory");
    let theirs = "[mcp_servers.theirs]\ncommand = \"run\"\n";
    std::fs::write(root.join(".codex/config.toml"), theirs).expect("write");
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.session_roots.as_mut().expect("roots").codex = root.join(".codex");
            workbench.read_mcp();
            assert!(
                workbench
                    .settings
                    .mcp
                    .found
                    .iter()
                    .any(|f| f.server.name == "theirs")
            );
            workbench.open_mcp_form(window, cx);
            let form = workbench.settings.mcp.form.as_ref().expect("the dialog");
            let (name, pasted) = (form.name.clone(), form.pasted.clone());
            name.update(cx, |input, cx| input.set_value("mine", window, cx));
            pasted.update(cx, |input, cx| input.set_value("npx server", window, cx));
            workbench.save_mcp_form(window, cx);
            assert!(workbench.settings.mcp.form.is_none());
            assert_eq!(workbench.agents.mcp_servers[0].name, "mine");
            workbench.ask_to_remove_server("mine".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("name = \"mine\""), "{written}");
    click_selector("confirm-remove-server", cx);
    cx.run_until_parked();
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(!written.contains("mine"), "{written}");
    // One of the catalog is added by a press; one with a usual address is only filled in.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(1200.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.open_mcp_form(window, cx));
    });
    click_selector("mcp-add-vercel", cx);
    cx.run_until_parked();
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("https://mcp.vercel.com"), "{written}");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.open_mcp_form(window, cx));
    });
    add_the_datadog_of_the_usual_site(&view, cx, &user);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.open_mcp_form(window, cx));
    });
    // One of an agent is moved only once told, and its file is copied first.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.close_mcp_form_for_test(window, cx);
            let found = &workbench.settings.mcp.found;
            let theirs: Vec<_> = found
                .iter()
                .filter(|f| f.server.name == "theirs")
                .cloned()
                .collect();
            workbench.ask_to_move_servers(theirs, window, cx);
        });
    });
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asks first");
    assert!(
        said.contains(".codex/config.toml") && said.contains("theirs"),
        "{said}"
    );
    let kept = std::fs::read_to_string(root.join(".codex/config.toml")).expect("read");
    assert_eq!(kept, theirs);
    press("confirm-move-server", cx);
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("name = \"theirs\""), "{written}");
    let left = std::fs::read_to_string(root.join(".codex/config.toml")).expect("read");
    assert!(!left.contains("theirs"), "{left}");
    // The copy of the file is as it was.
    let kept = std::fs::read_to_string(root.join(".codex/config.toml.bak")).expect("read");
    assert_eq!(kept, theirs);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_account_is_added_signed_in_used_and_removed_once_told(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-accountview-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    // A stand-in for Claude Code, found in the search path.
    let program = root.join("claude");
    crate::stand_in::write(&program, "#!/bin/sh\n");
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    let folder = root.join("accounts/claude/work");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.set_accounts_home(Some(root.join("accounts")));
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.open_account_form("claude", None, window, cx);
            let name = workbench
                .settings
                .accounts
                .form
                .as_ref()
                .expect("the dialog")
                .name
                .clone();
            name.update(cx, |input, cx| input.set_value("work", window, cx));
            workbench.save_account_form(window, cx);
            assert!(workbench.settings.accounts.form.is_none());
            assert!(folder.is_dir());
            let account = workbench.agents.accounts[0].clone();
            workbench.ask_to_remove_account(account, window, cx);
        });
    });
    cx.run_until_parked();
    // Asking removes nothing.
    assert!(folder.is_dir());
    click_selector("confirm-remove-account", cx);
    cx.run_until_parked();
    assert!(!folder.exists());
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(!written.contains("name = \"work\""), "{written}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_markdown_preview_has_a_table_of_contents_that_goes_to_a_heading(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-contents-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("guide.md");
    let filler = "A line of text.\n\n".repeat(60);
    std::fs::write(
        &file,
        format!("# Start\n\n## Below\n\n{filler}## Far\n\n{filler}"),
    )
    .expect("write");
    let (view, cx) = cx.add_window_view(|window, cx| {
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), Vec::new())),
            working_directory: Some(root.clone()),
        };
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("contents").is_none());
    click_selector("contents-button", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("contents-title-2").is_some());
    let top = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, Workbench::preview_top)
    };
    assert_eq!(top(cx), Some(0));
    click_selector("contents-title-2", cx);
    cx.refresh().expect("drawn");
    // The heading is the first block that is in view.
    assert_eq!(top(cx), Some(62));

    // Collapsed to the first level, only its heading is listed.
    click_selector("contents-level-1", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("contents-title-0").is_some());
    assert!(cx.debug_bounds("contents-title-1").is_none());
    click_selector("contents-fold-0", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("contents-title-1").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_is_typed_into_a_block_after_the_file_was_formatted_stays(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-mdformat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("guide.md");
    std::fs::write(&file, "Words here.\n\nLast.\n").expect("write");
    let (view, cx) = cx.add_window_view(|window, cx| {
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), Vec::new())),
            working_directory: Some(root.clone()),
        };
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.editing.config.format_on_save = true;
            let format = ["sed", "-i", "s/words/Words/g"].map(str::to_owned);
            workbench.set_formatters([("md".to_owned(), format.into())].into());
            workbench.view_file(&file, window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let preview = cx.debug_bounds("markdown-preview").expect("shown");
    let at = preview.origin + gpui_kit::point(gpui_kit::px(20.0), gpui_kit::px(8.0));
    cx.simulate_event(gpui_kit::MouseDownEvent {
        button: gpui_kit::MouseButton::Left,
        position: at,
        modifiers: gpui_kit::Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("more words");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let on_disk = || std::fs::read_to_string(&file).expect("read");
    assert_eq!(on_disk(), "more Words\n\nLast.\n");
    cx.simulate_input(" end");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(on_disk(), "more Words end\n\nLast.\n");
    std::fs::remove_dir_all(&root).expect("remove");
}

/// In the field of a block, whose first line is "Other words." with the cursor at its end.
fn slash_menu_of_a_block(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    let text = |cx: &mut VisualTestContext| cx.read_entity(view, Workbench::shown_source);
    // A slash at the start of a line offers blocks: the keys choose one, and Escape puts the menu away.
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("/head");
    cx.run_until_parked();
    assert!(cx.debug_bounds("slash-menu").is_some());
    cx.simulate_keystrokes("down down up enter");
    cx.run_until_parked();
    assert!(text(cx).starts_with("Other words.\n## \n"), "{}", text(cx));
    assert!(cx.debug_bounds("slash-menu").is_none());
    cx.simulate_keystrokes("backspace backspace backspace");
    cx.simulate_input("/zz");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("slash-menu").is_none());
    assert!(cx.debug_bounds("block-field").is_some());
    cx.simulate_keystrokes("backspace backspace backspace backspace");
    cx.run_until_parked();
    assert!(text(cx).starts_with("Other words.\n\n"), "{}", text(cx));
}

#[gpui_kit::test]
fn a_block_and_a_check_box_of_a_markdown_preview_are_edited_and_saved(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-mdedit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("guide.md");
    std::fs::write(&file, "Words here.\n\n- [ ] a task\n\nLast.\n").expect("write");
    let (view, cx) = cx.add_window_view(|window, cx| {
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), Vec::new())),
            working_directory: Some(root.clone()),
        };
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let preview = cx.debug_bounds("markdown-preview").expect("shown");
    // In the first row of the text.
    let at = preview.origin + gpui_kit::point(gpui_kit::px(20.0), gpui_kit::px(8.0));
    cx.simulate_event(gpui_kit::MouseDownEvent {
        button: gpui_kit::MouseButton::Left,
        position: at,
        modifiers: gpui_kit::Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui_kit::MouseUpEvent {
        button: gpui_kit::MouseButton::Left,
        position: at,
        modifiers: gpui_kit::Modifiers::default(),
        click_count: 2,
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("block-field").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Other words.");
    cx.run_until_parked();
    // A button of the toolbar changes the block, and the field stays for what is typed next.
    let text = |cx: &mut VisualTestContext| cx.read_entity(&view, Workbench::shown_source);
    cx.simulate_keystrokes("ctrl-a");
    click_selector("md-bold", cx);
    assert!(text(cx).starts_with("**Other words.**\n"));
    click_selector("md-bold", cx);
    assert!(text(cx).starts_with("Other words.\n"));
    cx.simulate_keystrokes("right");
    slash_menu_of_a_block(&view, cx);
    // A pasted picture is saved beside the document and linked at the cursor.
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(
        &gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"png".to_vec()),
    ));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("block-field").is_none());
    // Nothing is on disk before it is saved.
    let on_disk = || std::fs::read_to_string(&file).expect("read");
    assert_eq!(on_disk(), "Words here.\n\n- [ ] a task\n\nLast.\n");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let saved = std::fs::read_dir(&root)
        .expect("directory")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .find(|name| name.starts_with("orcxide-paste-"))
        .expect("the picture");
    assert_eq!(std::fs::read(root.join(&saved)).expect("read"), b"png");
    let words = format!("Other words.![]({saved})");
    assert_eq!(on_disk(), format!("{words}\n\n- [ ] a task\n\nLast.\n"));

    let marker = format!("{words}\n\n- ").len();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.toggle_shown_task(marker..marker + 3, true, window, cx);
        });
    });
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(on_disk(), format!("{words}\n\n- [x] a task\n\nLast.\n"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_rows_and_columns_of_a_table_are_added_and_deleted_in_the_preview(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-mdtable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("guide.md");
    std::fs::write(&file, "| a | b |\n| --- | --- |\n| 1 | 2 |\n").expect("write");
    let (view, cx) = cx.add_window_view(|window, cx| {
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), Vec::new())),
            working_directory: Some(root.clone()),
        };
        let backend = Backend::Local(None);
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let preview = cx.debug_bounds("markdown-preview").expect("shown");
    // In the header of the table.
    let at = preview.origin + gpui_kit::point(gpui_kit::px(20.0), gpui_kit::px(8.0));
    cx.simulate_event(gpui_kit::MouseDownEvent {
        button: gpui_kit::MouseButton::Left,
        position: at,
        modifiers: gpui_kit::Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui_kit::MouseUpEvent {
        button: gpui_kit::MouseButton::Left,
        position: at,
        modifiers: gpui_kit::Modifiers::default(),
        click_count: 2,
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("md-rows").is_some());
    let text = |cx: &mut VisualTestContext| cx.read_entity(&view, Workbench::shown_source);
    // Tab goes from the last cell to a new row.
    cx.simulate_keystrokes("ctrl-a right tab");
    cx.simulate_input("3");
    cx.run_until_parked();
    assert_eq!(text(cx), "| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 |  |\n");
    // "Delete row", the third of the rows' menu.
    menu_item("md-rows", "down down down enter", cx);
    assert_eq!(text(cx), "| a | b |\n| --- | --- |\n| 1 | 2 |\n");
    // "Insert column right".
    menu_item("md-columns", "down down enter", cx);
    assert!(
        text(cx).starts_with("| a |  | b |\n| --- | --- | --- |\n"),
        "{}",
        text(cx)
    );
    // "Delete table" closes the field; the file is as it was until it is saved.
    menu_item("md-columns", "down down down down enter", cx);
    assert_eq!(text(cx).trim(), "");
    assert!(cx.debug_bounds("block-field").is_none());
    assert!(
        std::fs::read_to_string(&file)
            .expect("read")
            .starts_with("| a | b |")
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Open the menu of a button and choose with keys.
fn menu_item(selector: &'static str, keys: &str, cx: &mut VisualTestContext) {
    press(selector, cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

/// Scout and Rex, made in this order.
fn two_bots<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf) {
    let (view, cx, root) = with_bots(name, cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            let store = workbench.bots.store.clone().expect("store");
            for name in ["Scout", "Rex"] {
                let settings = orcxide_core::BotSettings {
                    agent: "claude".to_owned(),
                    model: None,
                    effort: None,
                    work: orcxide_core::OwnWork::default(),
                    directory: None,
                    permissions: None,
                    project: None,
                    paused: false,
                    muted: false,
                    notifications: orcxide_core::BotNotifications::default(),
                    secret_grants: Vec::new(),
                    items_stale: None,
                };
                store.create(name, settings).expect("made");
            }
            workbench.read_bots();
            cx.notify();
        });
    });
    cx.run_until_parked();
    (view, cx, root)
}

#[gpui_kit::test]
fn a_folder_shows_letters_or_a_picture_and_says_when_the_picture_goes(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-folder-icons", cx);
    let store = orcxide_core::Bots::new(root.join("bots")).folders();
    let icon = || store.read().expect("read").folders[0].icon.clone();
    menu_item("new-bot", "down down down enter", cx);
    cx.simulate_input("Work");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let change = |cx: &mut VisualTestContext| {
        let id = store.read().expect("read").folders[0].id.clone();
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.ask_bot_folder(FolderAsk::Icon(id), window, cx);
            });
        });
        cx.run_until_parked();
    };
    let file = root.join("face.png");
    std::fs::write(&file, square_png()).expect("written");
    change(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.folder_picture_picked(&file, cx);
        });
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(icon().starts_with("image:"), "{}", icon());
    // Another icon deletes the picture, which the dialog says; leaving it keeps it.
    change(cx);
    assert!(cx.debug_bounds("folder-picture-lost").is_none());
    press("folder-icon-3", cx);
    assert!(cx.debug_bounds("folder-picture-lost").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(icon().starts_with("image:"));
    change(cx);
    press("folder-icon-3", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(icon(), "code");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn bots_go_into_a_folder_by_dragging_and_stay_when_it_is_deleted(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-folders", cx);
    let store = orcxide_core::Bots::new(root.join("bots")).folders();
    let top = |cx: &mut VisualTestContext, selector| {
        cx.run_until_parked();
        cx.debug_bounds(selector).expect("shown").origin.y
    };
    // By hand the newest is on top.
    assert!(top(cx, "bot-1") < top(cx, "bot-0"));
    // Dragging the older one up puts it there.
    drag("bot-0", "bot-1", cx);
    assert!(top(cx, "bot-0") < top(cx, "bot-1"));

    menu_item("new-bot", "down down down enter", cx);
    cx.simulate_input("Work");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store.read().expect("read").folders[0].name, "Work");
    drag("bot-1", "folder-Work", cx);
    assert_eq!(store.read().expect("read").folders[0].keys, ["rex"]);

    // Deleting asks first and says what stays.
    menu_of("folder-Work", "up enter", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("All conversations are kept"), "{said}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store.read().expect("read").folders.len(), 1);
    menu_of("folder-Work", "up enter", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(store.read().expect("read").folders, []);
    assert_eq!(bot_names(&view, cx), ["Scout", "Rex"]);
    assert!(cx.debug_bounds("bot-1").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

fn drag(from: &'static str, onto: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let at = cx.debug_bounds(from).expect("shown").center();
    let to = cx.debug_bounds(onto).expect("shown").center();
    let held = gpui_kit::MouseButton::Left;
    let none = gpui_kit::Modifiers::default();
    cx.simulate_mouse_down(at, held, none);
    cx.simulate_mouse_move(
        at + gpui_kit::point(gpui_kit::px(8.), gpui_kit::px(0.)),
        held,
        none,
    );
    cx.run_until_parked();
    cx.simulate_mouse_move(to, held, none);
    cx.run_until_parked();
    cx.simulate_mouse_up(to, held, none);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_group_chat_gives_the_mentioned_bot_a_turn_and_deleting_it_asks(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-group", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    let groups = store.groups();
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(groups.list().expect("read")[0].name, "Scout & Rex");
    assert!(cx.debug_bounds("group-1").is_some(), "the row");

    let before = active_path(&view, cx);
    cx.simulate_input("@Rex look at this");
    cx.simulate_keystrokes("enter");
    // The turn is given to the structured chat that starts, not typed into it.
    let said = told(&root, "turn {", cx);
    assert!(said.contains(".groups/1-1.md"), "{said}");
    let turn = std::fs::read_to_string(root.join("bots/rex/.groups/1-1.md")).expect("turn");
    assert!(turn.contains("@Rex look at this"), "{turn}");
    // The room stays in front, and only the bot that was mentioned has a chat.
    assert_eq!(active_path(&view, cx), before);
    let chats = |cx: &VisualTestContext, home: &str| {
        let home = root.join("bots").join(home);
        cx.read_entity(&view, |workbench, _| {
            let found = workbench
                .workspaces
                .iter()
                .find(|w| w.path.as_ref() == Some(&home));
            found.map_or(0, |w| w.tabs.len())
        })
    };
    assert_eq!((chats(cx, "rex"), chats(cx, "scout")), (1, 0));
    assert!(cx.debug_bounds("asked-0").is_some());

    let rex = store.get("rex").expect("rex");
    groups
        .reply(1, None, &rex, "Looked.", &store.list(), 2)
        .expect("replied");
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_groups(window, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("asked-0").is_none());

    // A pasted picture is posted with what is typed, and deleting the group says that its copy goes.
    let picture = gpui_kit::ClipboardItem::new_image(&gpui_kit::Image::from_bytes(
        gpui_kit::ImageFormat::Png,
        b"png".to_vec(),
    ));
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            assert!(this.paste_into_group(1, &picture, cx));
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("group-attached-0").is_some());
    press("group-detach-0", cx);
    assert!(cx.debug_bounds("group-attached-0").is_none());
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.paste_into_group(1, &picture, cx);
        });
    });
    cx.update(|window, cx| view.update(cx, |this, cx| this.post_to_group(1, window, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("posted-3-0").is_some(), "shown");
    press("group-delete", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Its bots are not deleted."), "{said}");
    assert!(said.contains("Files: 1"), "{said}");
    assert!(said.contains("Messages: 3"), "{said}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(groups.list().expect("read").len(), 1);
    press("group-delete", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(groups.list().expect("read"), []);
    assert!(!root.join("bots/rex/.groups/1-1.md").exists());
    assert_eq!(bot_names(&view, cx), ["Scout", "Rex"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_new_thread_of_a_group_starts_the_members_on_chats_of_their_own(cx: &mut TestAppContext) {
    let (_view, cx, root) = two_bots("bot-group-thread", cx);
    let groups = orcxide_core::Bots::new(root.join("bots")).groups();
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("@Rex in the room");
    cx.simulate_keystrokes("enter");
    told(&root, "turn {", cx);

    press("thread-new", cx);
    assert!(cx.debug_bounds("thread-1").is_some(), "the thread");
    assert!(cx.debug_bounds("mention-0").is_some(), "nothing said in it");
    cx.simulate_input("@Rex about the release");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let group = groups.list().expect("read").remove(0);
    assert_eq!(group.threads[0].title, "@Rex about the release");
    let turn = std::fs::read_to_string(root.join("bots/rex/.groups/1-2.md")).expect("turn");
    assert!(!turn.contains("in the room"), "{turn}");
    assert!(turn.contains("in your final message"), "{turn}");
    let chats = |members: &[orcxide_core::Member]| {
        members
            .iter()
            .find(|m| m.bot == "rex")
            .and_then(|m| m.chat.clone())
    };
    let (first, second) = (chats(&group.members), chats(group.members_in(Some(1))));
    assert!(first.is_some() && second.is_some() && first != second);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_member_that_asks_is_answered_in_the_room_and_can_be_stopped(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-group-stop", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    let groups = store.groups();
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("@Rex look");
    cx.simulate_keystrokes("enter");
    told(&root, "turn {", cx);
    let chat = groups.list().expect("read")[0].members[1].chat.clone();
    let chat = chat.expect("a chat");
    let request = r#"{"tool_name":"Bash","tool_input":{"command":"npm test"}}"#;
    std::fs::write(crate::status::permission_file(&chat), request).expect("request");
    std::fs::write(&chat, "waiting").expect("status");
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    press("allow-0", cx);
    // It is answered once: the card goes until the agent asks for something else.
    assert!(cx.debug_bounds("allow-0").is_none());

    press("group-stop-0", cx);
    assert!(cx.debug_bounds("asked-0").is_none());
    let rex = store.get("rex").expect("rex");
    assert!(
        groups
            .reply(1, None, &rex, "late", &store.list(), 2)
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_items_of_the_members_are_listed_beside_the_room_and_lead_to_their_bot(
    cx: &mut TestAppContext,
) {
    let (view, cx, root) = two_bots("bot-group-items", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let change = orcxide_core::ItemChange {
        title: Some("Ship it".to_owned()),
        ..orcxide_core::ItemChange::default()
    };
    let made = store.items().add("rex", change, None, 1);
    assert_eq!(made, Ok(1));
    cx.update(|_, cx| view.update(cx, |this, _| this.read_items()));
    press("group-items-button", cx);
    // It was not written in a chat of the group.
    assert!(cx.debug_bounds("group-item-1").is_none());
    press("items-offer", cx);
    assert!(cx.debug_bounds("group-item-1").is_some());
    press("items-of-0", cx);
    assert!(cx.debug_bounds("group-item-1").is_none(), "of Scout only");
    press("items-offer", cx);
    press("items-everywhere", cx);
    press("group-item-1", cx);
    let open = cx.read_entity(&view, |this, _| {
        this.bot_here().map(|bot| bot.folder.clone())
    });
    assert_eq!(open.as_deref(), Some("rex"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_group_in_a_window_of_its_own_posts_there_and_leads_back(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-group-window", cx);
    let groups = orcxide_core::Bots::new(root.join("bots")).groups();
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    press("group-popout", cx);
    assert!(
        cx.debug_bounds("group-popout").is_none(),
        "gone from the main window"
    );
    let popped = cx.read_entity(&view, |this, _| this.group_window(1));
    let popped = popped.expect("a second window");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    {
        let mut own = VisualTestContext::from_window(popped, cx);
        own.run_until_parked();
        // Nothing that asks in a dialog is offered there.
        assert!(own.debug_bounds("group-delete").is_none());
        own.simulate_input("@Rex from the window");
        own.simulate_keystrokes("enter");
        own.run_until_parked();
    }
    assert_eq!(groups.list().expect("read")[0].messages.len(), 1);
    // The main window gives the turn, in the chats it has.
    told(&root, "turn {", cx);
    // Its row shows that window and not the room here.
    press("group-1", cx);
    assert!(cx.debug_bounds("group-popout").is_none());
    cx.update(|_, cx| {
        popped
            .update(cx, |_, window, _| window.remove_window())
            .expect("closed");
    });
    cx.run_until_parked();
    press("group-1", cx);
    assert!(cx.debug_bounds("group-popout").is_some(), "back");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_tools_of_a_bot_are_checked_when_asked_and_inherited_ones_are_listed(
    cx: &mut TestAppContext,
) {
    let (view, cx, root) = in_the_home_of_scout("bot-tool-check", cx);
    let home = root.join("bots/scout");
    let text = r#"{"mcpServers":{"notes":{"command":"notes-mcp"}}}"#;
    std::fs::write(home.join(".mcp.json"), text).expect("written");
    crate::bot_tool_paste::add(
        &home,
        "/orcxide/no-such-program serve",
        Some("gone"),
        &[],
        true,
    )
    .expect("added");
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
        });
    });
    press("bot-banner", cx);
    press("bot-gear", cx);
    assert!(cx.debug_bounds("inherited-tools").is_some());
    let checked = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |this, _| this.tool_checks()))
    };
    // Nothing is started before it is asked.
    assert_eq!(checked(cx), Vec::new());
    press("check-tools", cx);
    let started = Instant::now();
    let found = loop {
        cx.run_until_parked();
        let found = checked(cx);
        if found.iter().all(|(_, found)| found.is_some()) {
            break found;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no answer");
        std::thread::sleep(Duration::from_millis(10));
    };
    let gone = (
        "gone".to_owned(),
        Some(crate::mcp::Connection::CommandNotFound),
    );
    assert_eq!(found, [gone]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The soul of Scout, in its editor in the settings.
fn in_the_soul_of_scout<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf) {
    let (view, cx, root) = in_the_home_of_scout(name, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    press("bot-settings-soul", cx);
    (view, cx, root)
}

#[gpui_kit::test]
fn the_soul_is_saved_when_left_and_a_change_under_it_is_asked_about(cx: &mut TestAppContext) {
    let (_view, cx, root) = in_the_soul_of_scout("bot-soul-editor", cx);
    let soul = root.join("bots/scout/SOUL.md");
    let read = || std::fs::read_to_string(&soul).expect("soul");
    let before = read();
    press("soul-edit-tab", cx);
    cx.simulate_input("Mine. ");
    press("soul-read-tab", cx);
    let saved = read();
    assert!(saved.contains("Mine. ") && saved != before, "{saved}");

    press("soul-edit-tab", cx);
    cx.simulate_input("Typed. ");
    std::fs::write(&soul, "Theirs.\n").expect("written");
    press("soul-back", cx);
    // Neither text is lost until one is chosen.
    assert_eq!(read(), "Theirs.\n");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(read().contains("Typed. "), "{}", read());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_tidy_up_writes_what_the_agent_answered_and_is_undone_once_agreed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("bot-tidy", cx);
    let memory = root.join("bots/scout/MEMORY.md");
    let before = "- 2026-01-05 Ships on Fridays\n- 2026-01-04 Ships  on Fridays\n";
    std::fs::write(&memory, before).expect("memory");
    let answer = "BEGIN MEMORY.md\\n- 2026-01-04 Ships on Fridays\\n- 2026-01-06 Reviews go to Kim\\nEND MEMORY.md";
    let stand_in = root.join("bin/claude");
    crate::stand_in::write(
        &stand_in,
        &format!("#!/bin/sh\ncat >/dev/null\nprintf '{answer}\\n'\n"),
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    press("bot-settings-upkeep", cx);
    press("tidy-now", cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("tidy-undo").is_none() {
        assert!(Instant::now() < deadline, "no summary");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let tidied = std::fs::read_to_string(&memory).expect("memory");
    assert!(tidied.contains("Reviews go to Kim"), "{tidied}");
    assert_eq!(tidied.matches("Fridays").count(), 1, "{tidied}");

    press("tidy-undo", cx);
    assert!(asked(&view, cx).is_some());
    assert!(
        std::fs::read_to_string(&memory)
            .expect("memory")
            .contains("Kim")
    );
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let undone = std::fs::read_to_string(&memory).expect("memory");
    assert!(
        !undone.contains("Kim") && undone.contains("Ships  on Fridays"),
        "{undone}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn who_may_ask_a_bot_on_github_is_listed_and_removed_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-github", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    press("bot-settings-github", cx);
    press("github-on", cx);
    let record = || {
        orcxide_core::Bots::new(root.join("bots"))
            .github()
            .get("scout")
            .expect("record")
    };
    assert!(record().on);
    // The field of the person takes the keys, and Add keeps what is in it.
    let field = cx.debug_bounds("github-allow").expect("shown");
    let left = gpui_kit::point(field.left() - gpui_kit::px(60.), field.center().y);
    cx.simulate_click(left, gpui_kit::Modifiers::default());
    cx.simulate_input("@kim");
    press("github-allow", cx);
    assert_eq!(record().people, ["kim"]);

    press("github-person-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("@kim"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(record().people, ["kim"]);
    press("github-person-0", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(record().people, [] as [String; 0]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_copy_of_a_bot_is_saved_over_a_file_only_once_agreed_and_makes_a_bot_once_reviewed(
    cx: &mut TestAppContext,
) {
    let (view, cx, root) = in_the_home_of_scout("bot-copy", cx);
    let file = root.join("scout.json");
    std::fs::write(&file, "mine").expect("written");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    press("bot-settings-share", cx);
    press("share-save", cx);
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("scout.json"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).expect("kept"), "mine");
    press("share-save", cx);
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let copy = std::fs::read_to_string(&file).expect("written");
    assert!(copy.contains("\"name\": \"Scout\""), "{copy}");

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.ask_new_bot(window, cx));
    });
    press("bot-from-file", cx);
    cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    cx.run_until_parked();
    let said = asked(&view, cx).expect("reviewed");
    assert!(said.contains("Create Scout from this copy?"), "{said}");
    let bots = orcxide_core::Bots::new(root.join("bots"));
    assert_eq!(bots.list().len(), 1);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(bots.list().iter().any(|bot| bot.name == "Scout 2"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_pasted_tool_keeps_its_values_and_tells_which_have_none(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-paste", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    let field = cx.debug_bounds("add-tool").expect("shown");
    let left = gpui_kit::point(field.left() - gpui_kit::px(60.), field.center().y);
    cx.simulate_click(left, gpui_kit::Modifiers::default());
    cx.simulate_input("TOKEN=hidden OTHER= npx db-server");
    press("add-tool", cx);
    let home = root.join("bots/scout");
    let tools = crate::bot_tools::read(&home).expect("kept");
    assert_eq!(tools[0].env_vars, ["TOKEN", "OTHER"]);
    let kept = crate::bot_tools::values(&home, &tools[0].name).expect("values");
    assert_eq!(
        kept.into_iter().collect::<Vec<_>>(),
        [("TOKEN".to_owned(), "hidden".to_owned())]
    );
    let said = view
        .update(cx, |workbench, _| workbench.tool_said())
        .expect("told");
    assert!(said.contains("OTHER") && !said.contains("TOKEN"), "{said}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_issue_of_a_tracker_is_shown_and_commented(cx: &mut TestAppContext) {
    const ISSUE: &str = r#"{"data":{"viewer":{"assignedIssues":{"nodes":[]}},"issue":{"id":"u-1",
        "identifier":"EN-1","title":"Add it","url":"https://linear.app/x/issue/EN-1","priority":0,
        "state":{"name":"Todo"}}}}"#;
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let (url, served) = crate::github::trackers::tests::answering(&[
        ISSUE,
        r#"{"data":{"issue":{"id":"u-1"}}}"#,
        r#"{"data":{"commentCreate":{"success":true}}}"#,
        ISSUE,
        ISSUE,
    ]);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url.clone()),
        ];
        this.open_ticket(Tracker::Linear, "EN-1".to_owned(), window, cx);
    });
    cx.run_until_parked();
    let title = Field::TicketTitle("EN-1".to_owned());
    let written = cx.read_entity(&view, |this, cx| {
        this.review.lines[&title].read(cx).value().to_string()
    });
    assert_eq!(written, "Add it");
    let comment = Field::TicketComment("EN-1".to_owned());
    // Nothing is sent without a text.
    view.update_in(cx, |this, window, cx| this.send_ticket_comment(window, cx));
    type_into(&view, comment.clone(), "Looks good", cx);
    view.update_in(cx, |this, window, cx| this.send_ticket_comment(window, cx));
    cx.run_until_parked();
    assert_eq!(typed(&view, &comment, cx), "");
    let asked = served.join().expect("served");
    assert!(asked[2].contains(r#""body":"Looks good""#), "{}", asked[2]);
}

#[gpui_kit::test]
fn a_new_issue_of_a_tracker_is_created_and_shown(cx: &mut TestAppContext) {
    const CHOICES: &str =
        r#"{"data":{"teams":{"nodes":[{"id":"t1","key":"EN","name":"Eng"}]},"team":{}}}"#;
    const ISSUE: &str = r#"{"data":{"viewer":{"assignedIssues":{"nodes":[]}},"issue":{"id":"u-9",
        "identifier":"EN-9","title":"A title","url":"https://linear.app/x/issue/EN-9"}}}"#;
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let (url, served) = crate::github::trackers::tests::answering(&[
        CHOICES,
        CHOICES,
        r#"{"data":{"issueCreate":{"success":true,"issue":{"identifier":"EN-9"}}}}"#,
        ISSUE,
        ISSUE,
    ]);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url.clone()),
        ];
        this.new_ticket(Tracker::Linear, window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let title = view.update(cx, |this, cx| {
            this.line_field(Field::NewTicketTitle("linear"), window, cx)
        });
        title.update(cx, |input, cx| input.set_value("A title", window, cx));
    });
    type_into(&view, Field::NewTicketBody("linear"), "Words", cx);
    view.update_in(cx, |this, window, cx| this.create_ticket(window, cx));
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        assert!(this.review.new_ticket.is_none());
        assert_eq!(this.review.ticket.as_ref().expect("shown").key, "EN-9");
    });
    assert_eq!(said(&view, cx), "Created EN-9");
    assert_eq!(typed(&view, &Field::NewTicketBody("linear"), cx), "");
    let asked = served.join().expect("served");
    assert!(
        asked[2].contains(r#""teamId":"t1","title":"A title","priority":0,"description":"Words""#),
        "{}",
        asked[2]
    );
}

#[gpui_kit::test]
fn a_picked_element_is_copied_and_needs_an_agent_to_be_sent(cx: &mut TestAppContext) {
    use crate::design::{Picked, tests::BUTTON};

    let (view, cx) = workbench(cx);
    let picked = Picked::read(BUTTON).expect("read");
    let contents = picked.contents();
    view.update_in(cx, |this, window, cx| {
        this.browser.grabbed = Some(Grabbed::new(picked.clone(), None));
        this.send_grab(window, cx);
        assert!(this.browser.grabbed.is_some());
        assert_eq!(
            this.browser.said.as_deref(),
            Some("Start an agent in this workspace first")
        );
        this.copy_contents(cx);
        assert!(this.browser.grabbed.is_none());
    });
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(contents)
    );
}

#[gpui_kit::test]
fn annotations_are_added_changed_copied_and_deleted(cx: &mut TestAppContext) {
    use crate::design::{Picked, tests::BUTTON};

    let (view, cx) = workbench(cx);
    let picked = Picked::read(BUTTON).expect("read");
    view.update_in(cx, |this, window, cx| {
        this.open_card(picked.clone(), None, window, cx);
        // Without a comment the card stays.
        this.keep_annotation(window, cx);
        let card = this.browser.annotations.card.as_ref().expect("card");
        card.comment.clone().update(cx, |input, cx| {
            input.set_value("Make it red", window, cx);
        });
        let item = gpui_kit::ClipboardItem::new_string("words".to_owned());
        assert!(!this.paste_into_card(&item, cx));
        this.keep_annotation(window, cx);
        assert!(this.browser.annotations.card.is_none());
        this.open_card(picked.clone(), Some(0), window, cx);
        let card = this.browser.annotations.card.as_ref().expect("card");
        card.comment.clone().update(cx, |input, cx| {
            input.set_value("Make it blue", window, cx);
        });
        this.keep_annotation(window, cx);
        this.copy_annotations(cx);
    });
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    let copied = copied.expect("copied");
    assert!(copied.contains("### 1. button \"Go\""), "{copied}");
    assert!(copied.ends_with("**Feedback:** Make it blue"), "{copied}");
    view.update_in(cx, |this, window, cx| {
        // What the command line is told of the tab.
        let page = this.browser.shown.clone();
        let told = this.unsent_notes(&page).expect("notes");
        assert_eq!(told["annotations"][0]["comment"], "Make it blue");
        assert_eq!(told["markdown"].as_str(), Some(copied.as_str()));
        this.delete_note(0, window, cx);
        assert_eq!(this.browser.annotations.notes[&this.browser.shown], []);
        assert_eq!(this.unsent_notes(&page), None);
    });
}

#[gpui_kit::test]
fn what_is_written_to_disk_is_taken_over_unless_something_is_typed(cx: &mut TestAppContext) {
    use super::file_view::Outside;

    let root = std::env::temp_dir().join(format!("orcxide-follow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("a.txt");
    let write = |text: &str| std::fs::write(&file, text).expect("written");
    let read = || std::fs::read_to_string(&file).expect("read");
    write("one\n");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    let follow = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.read_entity(&view, Workbench::shown_text)
    };
    // Nothing is typed: what was written is shown by itself.
    write("two\n");
    assert_eq!(follow(cx), ("two\n".to_owned(), Outside::Same, false));

    // Something is typed: it stays, and autosave does not write over what is on disk.
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.set_autosave(true)));
    cx.simulate_input("mine ");
    write("theirs\n");
    for _ in 0..3 {
        assert_eq!(
            follow(cx),
            ("mine two\n".to_owned(), Outside::Changed, false)
        );
    }
    assert_eq!(read(), "theirs\n");
    press("compare", cx);
    assert!(follow(cx).2);
    press("compare", cx);

    // Keeping the edits lets the next save replace the file.
    press("keep-edits", cx);
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(read(), "mine two\n");

    // Reloading gives them up, and Undo brings them back.
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.set_autosave(false)));
    cx.simulate_input("more ");
    write("again\n");
    assert_eq!(follow(cx).1, Outside::Changed);
    press("reload-disk", cx);
    assert_eq!(follow(cx), ("again\n".to_owned(), Outside::Same, false));
    cx.simulate_keystrokes("ctrl-z");
    assert!(follow(cx).0.contains("more "));

    // Overwriting is what its button says.
    write("newer\n");
    assert_eq!(follow(cx).1, Outside::Changed);
    press("overwrite", cx);
    assert!(read().contains("more "), "{:?}", read());

    // A file that is removed is not made again unless it is saved.
    std::fs::remove_file(&file).expect("removed");
    assert_eq!(follow(cx).1, Outside::Deleted);
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.set_autosave(true)));
    cx.simulate_input("x");
    follow(cx);
    follow(cx);
    assert!(!file.exists());
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert!(read().contains('x'));
    assert_eq!(follow(cx).1, Outside::Same);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_explorer_shows_files_that_are_made_and_removed_while_it_is_open(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-listed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.toggle_side(super::side::Side::Files, window, cx);
        });
    });
    // A slow read, as on a busy machine, puts the next one off, by five minutes at most. That long is waited in steps
    // of the shortest wait, as every step runs, and draws, all that the window does now and then.
    let assert_listed = |cx: &mut VisualTestContext, expected: &[&str]| {
        let mut rows = Vec::new();
        for _ in 0..100 {
            cx.executor().advance_clock(Duration::from_secs(3));
            cx.run_until_parked();
            rows = cx.read_entity(&view, |workbench, _| workbench.listed_rows());
            if rows == expected {
                break;
            }
        }
        assert_eq!(rows, expected);
    };
    assert_listed(cx, &[]);
    std::fs::write(root.join("made"), "").expect("written");
    assert_listed(cx, &["made"]);
    std::fs::remove_file(root.join("made")).expect("removed");
    assert_listed(cx, &[]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn folders_with_one_folder_share_a_row_and_each_is_pressed_by_itself(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-compact-rows-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src/main/app")).expect("created");
    std::fs::write(root.join("src/main/app/code"), "").expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.toggle_side(super::side::Side::Files, window, cx);
        });
    });
    cx.run_until_parked();
    let listed =
        |cx: &VisualTestContext| cx.read_entity(&view, |workbench, _| workbench.listed_rows());
    let chosen =
        |cx: &VisualTestContext| cx.read_entity(&view, |workbench, _| workbench.explorer_state().0);
    assert_eq!(listed(cx), ["src"]);
    click_selector("entry-0", cx);
    assert_eq!(listed(cx), ["src/main"]);
    click_selector("entry-0-1", cx);
    assert_eq!(listed(cx), ["src/main/app"]);
    assert_eq!(chosen(cx).as_deref(), Some("src/main"));
    // Left and Right go from folder to folder of the row.
    cx.simulate_keystrokes("left");
    assert_eq!(chosen(cx).as_deref(), Some("src"));
    cx.simulate_keystrokes("right right");
    assert_eq!(chosen(cx).as_deref(), Some("src/main/app"));
    cx.simulate_keystrokes("space");
    assert_eq!(listed(cx), ["src/main/app", "src/main/app/code"]);
    // Pressing a folder in the middle folds it, which ends the row there.
    click_selector("entry-0-1", cx);
    assert_eq!(listed(cx), ["src/main"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_menu_of_the_explorer_copies_files_and_opens_them_elsewhere(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-hand-on-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    std::fs::write(root.join("read.md"), "# Title").expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.toggle_side(super::side::Side::Files, window, cx);
        });
    });
    cx.run_until_parked();
    let menu = |cx: &mut VisualTestContext| {
        let row = cx.debug_bounds("entry-0").expect("the row").center();
        cx.simulate_mouse_down(
            row,
            gpui_kit::MouseButton::Right,
            gpui_kit::Modifiers::default(),
        );
        cx.run_until_parked();
    };
    // New File, New Folder, Copy.
    menu(cx);
    click_selector("menu-item-2", cx);
    let copied = cx.read_from_clipboard().expect("copied");
    let [gpui_kit::ClipboardEntry::ExternalPaths(paths)] = copied.entries.as_slice() else {
        panic!("not a file: {copied:?}");
    };
    assert_eq!(paths.paths(), [root.join("read.md")]);
    // New File, New Folder, Copy, the two paths, Duplicate, the browser, the preview.
    menu(cx);
    click_selector("menu-item-7", cx);
    assert!(view.read_with(cx, |workbench, _| workbench.shows_preview()));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_folder_of_a_folder_project_is_added_as_a_project_after_asking(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-add-inner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("outer/inner")).expect("created");
    std::fs::write(root.join("outer/inner/file"), "").expect("written");
    let outer = root.join("outer").canonicalize().expect("real");
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let add = |folder: PathBuf, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.admit(folder, window, cx));
        });
        cx.run_until_parked();
    };
    add(outer.clone(), cx);
    // A folder without git is asked about first.
    click_selector("open-folder", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(outer.clone());
            workbench.toggle_side(super::side::Side::Files, window, cx);
        });
    });
    cx.run_until_parked();
    let row = cx.debug_bounds("entry-0").expect("the folder").center();
    cx.simulate_mouse_down(
        row,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.run_until_parked();
    // New File, New Folder, Copy, the two paths, Add as Project.
    click_selector("menu-item-5", cx);
    let asked = view.read_with(cx, |workbench, _| workbench.asked());
    let asked = asked.expect("asked");
    assert!(
        asked.contains(&outer.join("inner").display().to_string()),
        "{asked}"
    );
    click_selector("add-project", cx);
    // The folder has no git either, which is asked about as from the sidebar.
    click_selector("open-folder", cx);
    let added = view.read_with(cx, |workbench, _| {
        let projects = workbench.sidebar.projects.iter();
        projects
            .map(|p| p.repository.path.clone())
            .collect::<Vec<_>>()
    });
    assert!(added.contains(&outer.join("inner")), "{added:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_group_of_a_folder_takes_in_the_repositories_that_came_since(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-refresh-group-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = |name: &str| {
        let path = root.join("folder").join(name);
        std::fs::create_dir_all(&path).expect("created");
        git(&path, &["init", "-q", "-b", "main"]);
    };
    repository("one");
    repository("two");
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let folder = root.join("folder");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.admit(folder, window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.group_reviewed(true, cx);
            workbench.import_reviewed(super::admission::Import::Separately, window, cx);
        });
    });
    let grouped = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let projects = workbench.sidebar.projects.iter();
            projects
                .filter(|p| p.repository.settings.group.is_some())
                .count()
        })
    };
    cx.run_until_parked();
    until(cx, "imported", |cx| grouped(cx) == 2);
    repository("three");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let id = workbench.project_groups()[0].id.clone();
            workbench.refresh_group(&id, window, cx);
        });
    });
    cx.run_until_parked();
    until(cx, "refreshed", |cx| grouped(cx) == 3);
    let _ = std::fs::remove_dir_all(&root);
}

/// A repository whose `main` and that of its remote have each a commit of their own.
fn parted(root: &Path) -> PathBuf {
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(root.join("seed")).expect("directory");
    let seed = root.join("seed");
    let written = |directory: &Path, name: &str| {
        std::fs::write(directory.join(name), "x\n").expect("write");
        git(directory, &["add", "-A"]);
        git(directory, &["commit", "-qm", name]);
    };
    git(&seed, &["init", "-q", "-b", "main"]);
    written(&seed, "first");
    git(root, &["clone", "-q", "--bare", "seed", "remote.git"]);
    git(root, &["clone", "-q", "remote.git", "work"]);
    git(root, &["clone", "-q", "remote.git", "other"]);
    let work = root.join("work");
    for [name, value] in [
        ["user.name", "t"],
        ["user.email", "t@example.com"],
        ["core.hooksPath", "none"],
        ["commit.gpgsign", "false"],
        ["pull.ff", "true"],
        ["pull.rebase", "false"],
    ] {
        git(&work, &["config", name, value]);
    }
    written(&root.join("other"), "theirs-commit");
    git(&root.join("other"), &["push", "-q"]);
    written(&work, "mine-commit");
    git(&work, &["fetch", "-q"]);
    work
}

#[gpui_kit::test]
fn what_overwrites_commits_is_asked_about_with_them_named(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-parted-{}", std::process::id()));
    let work = parted(&root);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(work.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    let asked = |cx: &VisualTestContext| cx.read_entity(&view, |workbench, _| workbench.asked());
    let tip = |directory: &Path, of: &str| {
        let found = std::process::Command::new("git")
            .current_dir(directory)
            .args(["rev-parse", "--verify", of])
            .output()
            .expect("git");
        assert!(found.status.success());
        found.stdout
    };
    let head = || tip(&work, "HEAD");
    let remote = || tip(&root.join("remote.git"), "main");
    let (mine, theirs) = (head(), remote());

    press("force-push", cx);
    let said = asked(cx).expect("asked");
    assert!(said.contains("theirs-commit"), "{said}");
    press("cancel", cx);
    assert_eq!(remote(), theirs);

    press("rebase-base", cx);
    let said = asked(cx).expect("asked");
    assert!(said.contains("mine-commit"), "{said}");
    press("cancel", cx);
    assert_eq!(head(), mine);

    press("amend", cx);
    let said = asked(cx).expect("asked");
    assert!(said.contains("mine-commit"), "{said}");
    press("cancel", cx);
    assert_eq!(head(), mine);

    press("force-push", cx);
    press("force-push-yes", cx);
    assert_eq!(remote(), mine);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_search_follows_its_options_as_they_are_pressed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-options-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    std::fs::write(root.join("a"), "Needle needles\nneedle\n").expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
        });
    });
    cx.simulate_keystrokes("ctrl-shift-f");
    cx.run_until_parked();
    cx.simulate_input("needle");
    // It is searched for once the typing rests.
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let lines = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let hits = &workbench.search.as_ref().expect("search").hits;
            hits.iter().map(|h| (h.line, h.column)).collect::<Vec<_>>()
        })
    };
    assert_eq!(lines(cx), [(1, 1), (2, 1)]);
    press("match-case", cx);
    assert_eq!(lines(cx), [(1, 8), (2, 1)]);
    press("match-word", cx);
    assert_eq!(lines(cx), [(2, 1)]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn several_changes_are_chosen_and_only_those_that_are_seen_are_acted_on(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-several-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let root = root.canonicalize().expect("canonical");
    git(&root, &["init", "-q", "-b", "main"]);
    for name in ["a", "b", "c"] {
        std::fs::write(root.join(name), "old\n").expect("write");
    }
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "one"]);
    for name in ["a", "b", "c"] {
        std::fs::write(root.join(name), "new\n").expect("write");
    }
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    let chosen = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, Workbench::chosen_files)
    };
    let choose = |path: &str, held: gpui_kit::Modifiers, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.press_change(path, held, window, cx);
            });
        });
    };
    choose("a", gpui_kit::Modifiers::control(), cx);
    choose("c", gpui_kit::Modifiers::shift(), cx);
    assert_eq!(chosen(cx), ["a", "b", "c"]);
    choose("b", gpui_kit::Modifiers::control(), cx);
    assert_eq!(chosen(cx), ["a", "c"]);
    press("discard-selected", cx);
    let said = cx.read_entity(&view, |workbench, _| workbench.asked());
    let said = said.expect("asked");
    assert!(said.contains('a') && said.contains('c'), "{said}");
    press("discard", cx);
    let read = |name: &str| std::fs::read_to_string(root.join(name)).expect("read");
    assert_eq!(
        [read("a"), read("b"), read("c")],
        ["old\n", "new\n", "old\n"]
    );
    // The changed file itself is opened, not its diff.
    press("open-changed-0", cx);
    let open = cx.read_entity(&view, |workbench, _| {
        workbench.file().map(|file| file.path.clone())
    });
    assert_eq!(open, Some(root.join("b")));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_groups_of_changes_are_staged_and_unstaged_at_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-change-groups-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    git(&root, &["init", "-q", "-b", "main"]);
    for name in ["a", "sub/b"] {
        std::fs::write(root.join(name), "old\n").expect("write");
    }
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "one"]);
    for name in ["a", "sub/b", "new"] {
        std::fs::write(root.join(name), "new\n").expect("write");
    }
    git(&root, &["add", "a"]);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    std::fs::write(root.join("a"), "newer\n").expect("write");
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    let staged = || orcxide_core::source(&root).expect("source").staged;
    // `a` is staged in part, and discarding it says that what is staged goes with the rest.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_discard(Some(vec!["a".to_owned()]), window, cx);
        });
    });
    cx.run_until_parked();
    let asked = view.read_with(cx, |workbench, _| workbench.asked());
    let asked = asked.expect("asked");
    assert!(
        asked.contains("Staged changes of these files are lost too: 1\na"),
        "{asked}"
    );
    cx.simulate_keystrokes("escape");
    // A row under "Changes" loses only what is not staged.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_discard_unstaged(vec!["a".to_owned()], window, cx);
        });
    });
    cx.run_until_parked();
    let asked = view.read_with(cx, |workbench, _| workbench.asked());
    let asked = asked.expect("asked");
    assert!(
        asked.contains("Staged changes are kept.") && !asked.contains("lost too"),
        "{asked}"
    );
    cx.simulate_keystrokes("escape");
    press("unstage-group-Staged", cx);
    assert_eq!(staged(), [] as [String; 0]);
    press("stage-group-Changes", cx);
    assert_eq!(staged(), ["a", "new", "sub/b"]);

    // In the tree, a folder is staged, unstaged and discarded as one.
    press("unstage-group-Staged", cx);
    press("view-as-tree", cx);
    press("stage-folder-1", cx);
    assert_eq!(staged(), ["sub/b"]);
    press("unstage-folder-4", cx);
    assert_eq!(staged(), [] as [String; 0]);
    let text = || std::fs::read_to_string(root.join("sub/b")).expect("read");
    press("discard-folder-1", cx);
    let asked = view.read_with(cx, |workbench, _| workbench.asked());
    let asked = asked.expect("asked");
    assert!(asked.contains("will be lost: 1\nsub/b"), "{asked}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(text(), "new\n");
    press("discard-folder-1", cx);
    press("discard", cx);
    assert_eq!(text(), "old\n");

    // "Open in File Explorer" of a change.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_in_explorer(&root.join("sub/b"), window, cx);
        });
    });
    cx.run_until_parked();
    let chosen = view.read_with(cx, |workbench, _| workbench.explorer_state().0);
    assert_eq!(chosen.as_deref(), Some("sub/b"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_explorer_hides_narrows_and_folds_what_it_lists(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-hide-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("out")).expect("directory");
    std::fs::create_dir_all(root.join("src")).expect("directory");
    for (name, text) in [
        (".gitignore", "out/\n"),
        ("out/log", ""),
        ("src/main.rs", "needle\n"),
        ("other", "needle\n"),
    ] {
        std::fs::write(root.join(name), text).expect("write");
    }
    git(&root, &["init", "-q", "-b", "main"]);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.toggle_side(super::side::Side::Files, window, cx);
        });
    });
    cx.run_until_parked();
    let listed =
        |cx: &VisualTestContext| cx.read_entity(&view, |workbench, _| workbench.listed_rows());
    assert_eq!(listed(cx), ["out", "src", ".gitignore", "other"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.choose_row(1, window, cx);
        });
    });
    assert_eq!(
        listed(cx),
        ["out", "src", "src/main.rs", ".gitignore", "other"]
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.terminal_in("src", window, cx));
    });
    let started = cx.read_entity(&view, |workbench, cx| {
        let terminal = workbench.active_view().expect("terminal");
        terminal.read(cx).working_directory()
    });
    assert_eq!(
        started,
        root.canonicalize().ok().map(|root| root.join("src"))
    );
    press("collapse-all", cx);
    assert_eq!(listed(cx).len(), 4);
    press("filter-files", cx);
    cx.simulate_input("main");
    cx.run_until_parked();
    assert_eq!(listed(cx), ["src/main.rs"]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(listed(cx).len(), 4);
    // Typing in the tree searches for what is typed, and Ctrl+F selects what was searched for.
    cx.simulate_input("m");
    cx.run_until_parked();
    cx.simulate_input("ai");
    cx.run_until_parked();
    assert_eq!(listed(cx), ["src/main.rs"]);
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("other");
    cx.run_until_parked();
    assert_eq!(listed(cx), ["other"]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    assert_eq!(listed(cx).len(), 4);
    cx.simulate_input("main");
    cx.run_until_parked();
    assert_eq!(listed(cx), ["src/main.rs"]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.find_in_folder("./src/**".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    // The words are typed in the search, which has the keys.
    cx.simulate_input("needle");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let found = cx.read_entity(&view, |workbench, _| {
        let hits = &workbench.search.as_ref().expect("search").hits;
        hits.iter().map(|h| h.path.clone()).collect::<Vec<_>>()
    });
    assert_eq!(found, ["src/main.rs"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_plugin_of_a_catalog_is_installed_after_a_yes(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-catalog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let source = crate::marketplace::tests::catalog(&root);
    let market = crate::marketplace::Market::new(root.join("config"));
    market.refresh(&source).expect("add");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config/config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.open_settings_at(Section::Plugins, window, cx);
        });
    });
    let click = |cx: &mut VisualTestContext, what: &'static str| {
        cx.run_until_parked();
        let found = cx.debug_bounds(what).expect(what);
        cx.simulate_click(found.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
    };
    let installed = market.plugins().join("t.say");
    // No is no.
    click(cx, "plugin-install-t.say");
    click(cx, "plugin-cancel");
    assert!(!installed.exists());
    click(cx, "plugin-install-t.say");
    assert!(!installed.exists());
    click(cx, "plugin-confirm");
    assert!(installed.join("plugin.toml").exists());
    // What there is to see of a plugin, with nothing to agree to.
    click(cx, "plugin-details-t.say");
    assert!(cx.debug_bounds("plugin-cancel").is_none());
    click(cx, "plugin-confirm");
    // Updates that ask for nothing install unasked until that is turned off.
    let policy = || std::fs::read_to_string(root.join("config/config.toml")).unwrap_or_default();
    click(cx, "plugin-auto");
    assert!(policy().contains("plugin_update_policy = \"manual\""));
    click(cx, "plugin-auto");
    assert!(policy().contains("plugin_update_policy = \"auto\""));
    // Removing asks first.
    click(cx, "plugin-remove-t.say");
    assert!(installed.exists());
    click(cx, "plugin-confirm");
    assert!(!installed.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_is_dictated_is_put_into_the_terminal(cx: &mut TestAppContext) {
    let models = crate::speech::tests::tempfile_directory("dictation");
    let model = crate::speech::model("whisper-tiny").expect("known");
    let (view, cx) = workbench(cx);
    let set = |cx: &mut VisualTestContext, enabled| {
        view.update(cx, |workbench, _| {
            workbench.set_speech_models(models.clone());
            workbench.set_voice(crate::config::VoiceConfig {
                enabled,
                model: model.id.to_owned(),
                ..Default::default()
            });
            // It writes two samples and then listens on, as a microphone does.
            workbench.stand_in_for_speech(
                &["sh", "-c", "printf abcd; exec sleep 30"],
                |_, samples, _| Ok(format!("um, echo heard{}", samples.len())),
            );
        });
    };
    let release = |cx: &mut VisualTestContext| {
        cx.simulate_event(gpui_kit::KeyUpEvent {
            keystroke: gpui_kit::Keystroke::parse("ctrl-e").expect("a key"),
        });
        cx.run_until_parked();
    };
    // Without voice dictation nothing comes of the key.
    set(cx, false);
    cx.simulate_keystrokes("ctrl-e");
    release(cx);
    assert!(cx.debug_bounds("dictation-dismiss").is_none());
    // Without a model it says where to get one.
    set(cx, true);
    cx.simulate_keystrokes("ctrl-e");
    release(cx);
    assert!(cx.debug_bounds("dictation-settings").is_some());
    press("dictation-dismiss", cx);

    std::fs::create_dir_all(models.join(model.id)).expect("directory");
    std::fs::write(model.path(&models), "stand-in").expect("write");
    cx.simulate_keystrokes("ctrl-e");
    // The repeats of a key that stays down are one press.
    cx.simulate_keystrokes("ctrl-e");
    release(cx);
    assert!(cx.debug_bounds("dictation-finish").is_some());
    std::thread::sleep(Duration::from_millis(300));
    cx.simulate_keystrokes("ctrl-e");
    release(cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |workbench, cx| {
        screen(workbench, cx).contains("echo heard2")
    }) {
        assert!(Instant::now() < deadline, "not put into the terminal");
        cx.executor().run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(cx.debug_bounds("dictation-finish").is_none());
    // The model stays loaded for a quarter of an hour.
    assert!(view.read_with(cx, |workbench, _| workbench.speech_model_loaded()));
    cx.executor().advance_clock(Duration::from_mins(14));
    cx.run_until_parked();
    assert!(view.read_with(cx, |workbench, _| workbench.speech_model_loaded()));
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert!(view.read_with(cx, |workbench, _| !workbench.speech_model_loaded()));
    let _ = std::fs::remove_dir_all(models);
}

#[gpui_kit::test]
fn a_term_of_the_vocabulary_is_added_and_removed_after_a_yes(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("vocabulary");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.open_settings_at(super::settings::Section::Voice, window, cx);
        });
    });
    // The vocabulary is below the speech models: the window is made tall enough to show it.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(4000.0)));
    cx.run_until_parked();
    let kept = || std::fs::read_to_string(root.join("config.toml")).unwrap_or_default();
    press("term-field", cx);
    cx.simulate_input("Supabase");
    press("term-add", cx);
    assert!(kept().contains("term = \"Supabase\""), "{}", kept());
    press("term-remove-0", cx);
    // Cancel is what a key answers at first.
    assert!(kept().contains("Supabase"));
    press("term-remove", cx);
    assert!(!kept().contains("Supabase"), "{}", kept());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn the_words_of_a_phrase_are_shown_while_one_speaks(cx: &mut TestAppContext) {
    let models = crate::speech::tests::tempfile_directory("live-words");
    let model = crate::speech::model("whisper-tiny").expect("known");
    std::fs::create_dir_all(models.join(model.id)).expect("directory");
    std::fs::write(model.path(&models), "stand-in").expect("write");
    let (view, cx) = workbench(cx);
    view.update(cx, |workbench, _| {
        workbench.set_speech_models(models.clone());
        workbench.set_voice(crate::config::VoiceConfig {
            enabled: true,
            model: model.id.to_owned(),
            ..Default::default()
        });
        // A second of speech, then two of silence.
        let spoken =
            "head -c 32000 /dev/zero | tr '\\0' '\\100'; head -c 64000 /dev/zero; exec sleep 30";
        workbench.stand_in_for_speech(&["sh", "-c", spoken], |_, _, _| Ok("so far".to_owned()));
    });
    cx.simulate_keystrokes("ctrl-e");
    cx.simulate_event(gpui_kit::KeyUpEvent {
        keystroke: gpui_kit::Keystroke::parse("ctrl-e").expect("a key"),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("dictation-words").is_none() {
        assert!(Instant::now() < deadline, "no words while listening");
        cx.executor().advance_clock(Duration::from_millis(5));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cx.debug_bounds("dictation-finish").is_some());
    press("dictation-cancel", cx);
    assert!(cx.debug_bounds("dictation-words").is_none());
    let _ = std::fs::remove_dir_all(models);
}

#[gpui_kit::test]
fn a_dictation_that_nobody_speaks_into_ends_by_itself(cx: &mut TestAppContext) {
    let models = crate::speech::tests::tempfile_directory("silence");
    let model = crate::speech::model("whisper-tiny").expect("known");
    std::fs::create_dir_all(models.join(model.id)).expect("directory");
    std::fs::write(model.path(&models), "stand-in").expect("write");
    let (view, cx) = workbench(cx);
    view.update(cx, |workbench, _| {
        workbench.set_speech_models(models.clone());
        workbench.set_voice(crate::config::VoiceConfig {
            enabled: true,
            model: model.id.to_owned(),
            ..Default::default()
        });
        // Silence: samples of nothing.
        workbench.stand_in_for_speech(
            &["sh", "-c", "printf '\\0\\0'; exec sleep 30"],
            |_, _, _| Ok("echo quiet".to_owned()),
        );
    });
    cx.simulate_keystrokes("ctrl-e");
    cx.simulate_event(gpui_kit::KeyUpEvent {
        keystroke: gpui_kit::Keystroke::parse("ctrl-e").expect("a key"),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |workbench, cx| {
        screen(workbench, cx).contains("echo quiet")
    }) {
        assert!(Instant::now() < deadline, "it went on listening");
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(models);
}

#[gpui_kit::test]
fn a_microphone_is_chosen_and_tried(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("microphone");
    let model = crate::speech::model("whisper-tiny").expect("known");
    std::fs::create_dir_all(root.join(model.id)).expect("directory");
    std::fs::write(model.path(&root), "stand-in").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.set_speech_models(root.clone());
            workbench.set_voice(crate::config::VoiceConfig {
                enabled: true,
                model: model.id.to_owned(),
                ..Default::default()
            });
            // It says which source it was told to listen to.
            workbench.stand_in_for_speech(
                &["sh", "-c", "printf '\\0\\100'; exec sleep 30"],
                |_, _, _| Ok("echo tried".to_owned()),
            );
            workbench.open_settings_at(super::settings::Section::Voice, window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(4000.0)));
    let wait = |cx: &mut VisualTestContext, shown: &'static str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            if cx.debug_bounds(shown).is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "{shown} is not shown");
            cx.executor().advance_clock(Duration::from_millis(100));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(cx, "microphone-0");
    press("microphone-0", cx);
    let kept = std::fs::read_to_string(root.join("config.toml")).expect("kept");
    assert!(kept.contains("microphone = \"stand-in\""), "{kept}");
    press("microphone-test", cx);
    // It ends by itself after ten of the seconds of a test, is played, and is done.
    wait(cx, "microphone-again");
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn a_key_of_a_service_is_saved_and_removed_after_a_yes(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("speech-key");
    let tools = crate::bot_tool_oauth::tests::keyring(&root);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.stand_in_for_services(
                &[
                    "sh",
                    "-c",
                    "cat >/dev/null; printf 'HTTP/1.1 400 No\\r\\n\\r\\n{}'",
                ],
                tools.clone(),
            );
            workbench.open_settings_at(super::settings::Section::Voice, window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(4000.0)));
    let attributes = [("kind", std::ffi::OsStr::new("speech-openai"))];
    press("openai-key-field", cx);
    cx.simulate_input("sk-stand-in");
    press("openai-key-save", cx);
    assert_eq!(
        tools.lookup_entry(&attributes).as_deref(),
        Ok("sk-stand-in")
    );
    press("openai-key-forget", cx);
    // Cancel is what a key answers at first.
    assert!(tools.lookup_entry(&attributes).is_ok());
    press("openai-key-remove", cx);
    assert!(tools.lookup_entry(&attributes).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn dictated_text_is_cleaned_up_only_after_a_yes(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("cleanup");
    let model = crate::speech::model("whisper-tiny").expect("known");
    std::fs::create_dir_all(root.join(model.id)).expect("directory");
    std::fs::write(model.path(&root), "stand-in").expect("write");
    let (view, cx) = workbench(cx);
    let turned_on = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        view.read_with(cx, |workbench, _| workbench.cleanup_agreed())
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.open_settings_at(super::settings::Section::Voice, window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(4000.0)));
    press("cleanup-turn-on", cx);
    // Cancel is what a key answers at first, and nothing was turned on by asking.
    assert!(!turned_on(&view, cx));
    press("cleanup-agree", cx);
    assert!(turned_on(&view, cx));
    let kept = std::fs::read_to_string(root.join("config.toml")).expect("kept");
    assert!(kept.contains("ai_cleanup_agent = \"claude\""), "{kept}");
    press("cleanup-turn-off", cx);
    assert!(!turned_on(&view, cx));
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn a_file_is_shared_only_after_a_yes_and_can_be_taken_back(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("artifact-view");
    let (url, seen) = crate::artifacts::tests::service();
    let page = root.join("page.md");
    std::fs::write(&page, "# One\n").expect("page");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.set_artifact_records(root.join("shares.json"));
            workbench.view_file(&page, window, cx);
        });
    });
    let sent = || seen.lock().expect("seen").len();
    let wait = |cx: &mut VisualTestContext, what: &'static str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while cx.debug_bounds(what).is_none() {
            assert!(Instant::now() < deadline, "{what} is not shown");
            std::thread::sleep(Duration::from_millis(20));
            cx.run_until_parked();
        }
    };
    // Without a service nothing is asked and nothing is sent.
    press("artifact-share", cx);
    assert!(cx.debug_bounds("artifact-generate").is_none());
    view.update(cx, |workbench, _| {
        workbench.set_artifact_service(url.clone());
    });
    press("artifact-share", cx);
    assert_eq!(sent(), 0);
    press("artifact-generate", cx);
    wait(cx, "artifact-copy");
    assert_eq!(sent(), 1);
    press("artifact-update", cx);
    wait(cx, "artifact-unshare");
    press("artifact-unshare", cx);
    assert_eq!(sent(), 2);
    press("artifact-unshare-confirm", cx);
    wait(cx, "artifact-share");
    assert_eq!(sent(), 3);
    let _ = std::fs::remove_dir_all(root);
}

#[path = "tab_groups/tests.rs"]
mod tab_groups;

#[gpui_kit::test]
fn a_pane_gets_a_title_equal_shares_and_gives_its_conversation(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let status = std::env::temp_dir().join(format!("orcxide-pane-{}", std::process::id()));
    std::fs::write(status.with_extension("session"), "abc-1\n").expect("write");
    cx.simulate_keystrokes("ctrl-shift-d");
    let (first, split) = cx.update_entity(&view, |this, _| {
        let tab = this.tab().expect("tab");
        let panes = tab.layout.panes();
        let Node::Split { id, .. } = &tab.layout else {
            panic!("no split");
        };
        let split = *id;
        this.resized(split, &[100, 500]);
        this.panes.get_mut(&panes[1]).expect("pane").status_file = Some(status.clone());
        (panes[0], split)
    });

    cx.dispatch_action(super::CopySessionId);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("abc-1"));

    cx.dispatch_action(super::EqualizePanes);
    cx.read_entity(&view, |this, _| {
        let layout = &this.tab().expect("tab").layout;
        assert!(matches!(layout, Node::Split { id, sizes, .. }
            if sizes.is_empty() && *id != split));
    });

    cx.dispatch_action(super::SetPaneTitle);
    cx.run_until_parked();
    cx.simulate_input("logs");
    cx.simulate_keystrokes("enter");
    let title = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let second = this.tab().expect("tab").layout.panes()[1];
            assert_ne!(second, first);
            this.panes[&second].title.clone()
        })
    };
    assert_eq!(title(cx).as_deref(), Some("logs"));
    cx.dispatch_action(super::ClearPaneTitle);
    assert_eq!(title(cx), None);
    let _ = std::fs::remove_file(status.with_extension("session"));
}

#[gpui_kit::test]
fn a_split_and_a_closed_pane_give_equal_shares(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let resize = |cx: &mut VisualTestContext| {
        cx.update_entity(&view, |this, _| {
            let Node::Split { id, .. } = &this.tab().expect("tab").layout else {
                panic!("no split");
            };
            let split = *id;
            this.resized(split, &[100, 500]);
        });
    };
    let equal = |cx: &mut VisualTestContext, of: usize| {
        cx.read_entity(&view, |this, _| {
            let layout = &this.tab().expect("tab").layout;
            assert!(
                matches!(layout, Node::Split { sizes, children, .. }
                    if sizes.is_empty() && children.len() == of),
                "{layout:?}"
            );
        });
    };
    cx.simulate_keystrokes("ctrl-shift-d");
    resize(cx);
    cx.simulate_keystrokes("ctrl-shift-d");
    equal(cx, 3);
    resize(cx);
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    equal(cx, 2);
}

#[gpui_kit::test]
fn the_settings_of_ghostty_are_imported_once_agreed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("made");
    let ghostty = root.join("ghostty");
    std::fs::write(
        &ghostty,
        "font-size = 18\nbackground = #000000\nwindow-padding-x = 9\n",
    )
    .expect("write");
    let user = root.join("config.toml");
    std::fs::write(&user, "[terminal.colors]\nred = \"#ff0000\"\n").expect("write");
    let files = super::SettingsFiles {
        user: user.clone(),
        managed: root.join("managed.toml"),
    };
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.toggle_settings(window, cx);
            let source = crate::terminal_import::Source::Ghostty;
            workbench.offer_import(source, std::slice::from_ref(&ghostty), window, cx);
        });
    });
    cx.run_until_parked();
    let untouched = std::fs::read_to_string(&user).expect("there");
    assert!(!untouched.contains("size"), "{untouched}");

    // The second button is the import; the keys start on Cancel.
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let config =
        crate::config::Config::load_from(Some(&user), &root.join("managed.toml")).expect("read");
    assert_eq!(config.terminal.padding_x, 9);
    assert!((config.font.size - 18.0).abs() < f32::EPSILON);
    assert_eq!(config.terminal.colors["background"], "#000000");
    assert_eq!(config.terminal.colors["red"], "#ff0000");
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.terminal.padding_x, 9);
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_new_terminal_runs_the_chosen_shell_and_the_mouse_can_move_the_keys(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let terminal = crate::config::TerminalConfig {
        shell: "cat".to_owned(),
        shell_args: Some(Vec::new()),
        focus_follows_mouse: true,
        ..crate::config::TerminalConfig::default()
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_terminal(FontConfig::default(), terminal, cx);
            assert_eq!(
                workbench.new_shell().command,
                Some(("cat".to_owned(), Vec::new()))
            );
        });
    });
    cx.simulate_keystrokes("ctrl-shift-d");
    cx.run_until_parked();
    let (first, second) = cx.read_entity(&view, |workbench, _| {
        let tab = workbench.tab().expect("tab");
        let panes = tab.layout.panes();
        assert_eq!(tab.active, panes[1]);
        assert!(workbench.dimmed(panes[0]));
        assert!(!workbench.dimmed(panes[1]));
        (panes[0], panes[1])
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(window.is_window_active());
        view.update(cx, |workbench, cx| {
            workbench.pane_hovered(first, window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.tab().expect("tab").active, first);
        assert!(workbench.dimmed(second));
    });
}

#[gpui_kit::test]
fn a_pinned_tab_comes_first_stays_with_the_others_closed_and_is_asked_about(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t ctrl-t");
    cx.run_until_parked();
    let ids = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let tabs = this.workspace().tabs.iter().map(|tab| tab.id);
            tabs.collect::<Vec<_>>()
        })
    };
    let [first, second, third] = ids(cx)[..] else {
        panic!("three tabs");
    };

    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_tab_pin(third, window, cx));
    });
    assert_eq!(ids(cx), [third, first, second]);
    // Nothing is moved before it.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let group = this.workspace().groups.focused_id();
            this.move_item(Item::Terminal(second), group, 0, window, cx);
        });
    });
    assert_eq!(ids(cx), [third, second, first]);

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let panes = this.workspace().tabs[0].layout.panes();
            this.request_close(panes, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(ids(cx).len(), 3, "it asks first");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(ids(cx), [second, first]);
}

#[gpui_kit::test]
fn the_pin_of_a_file_is_kept_from_closing_all_editor_tabs(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-pin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("made");
    let (kept, other) = (root.join("kept.txt"), root.join("other.txt"));
    std::fs::write(&kept, "a\n").expect("write");
    std::fs::write(&other, "b\n").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.view_file(&kept, window, cx);
            let id = this.file().expect("shown").id;
            this.toggle_file_pin(id, cx);
            this.view_file(&other, window, cx);
            let terminal = this.workspace().tabs[0].id;
            // The pinned file is before the terminal that is not pinned.
            this.sync_groups();
            assert_eq!(
                this.strip_items()[..2],
                [Item::File(id), Item::Terminal(terminal)]
            );
        });
    });
    cx.dispatch_action(super::CloseAllEditorTabs);
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        let open: Vec<_> = this.files.iter().map(|file| file.path.clone()).collect();
        assert_eq!(open, std::slice::from_ref(&kept));
        let workspace = this.workspace().path.as_deref();
        let saved = this.saved_files(workspace);
        assert!(saved.len() == 1 && saved[0].pinned && saved[0].path == kept);
    });
    let _ = std::fs::remove_dir_all(&root);
}

/// A window over a project of its own, in a new temporary directory named for `name`.
pub(super) fn with_project<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workbench>,
    &'a mut VisualTestContext,
    PathBuf,
    PathBuf,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(repository.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    (view, cx, root, repository)
}

/// Wait, with what happens on other threads, until `done`.
pub(super) fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    // A loaded machine that runs every test beside this one takes far longer than an idle one.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(cx) {
        assert!(Instant::now() < deadline, "not {what}");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn what_listens_on_a_port_of_a_workspace_is_stopped_at_once(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("ports", cx);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
    let mut server = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(&repository)
        .stdin(std::os::fd::OwnedFd::from(listener))
        .spawn()
        .expect("sleep");

    press("status-ports", cx);
    until(cx, "listed", |cx| cx.debug_bounds("port-stop-0").is_some());
    assert!(cx.debug_bounds("port-mark-0-0").is_some(), "on its card");
    // As in Orca, nothing is asked.
    press("port-stop-0", cx);
    assert_eq!(asked(&view, cx), None);
    until(cx, "stopped", |_| {
        server.try_wait().expect("status").is_some()
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_port_of_an_ssh_host_is_forwarded_and_the_forward_removed_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root, _) = with_project("forward", cx);
    // A free port here, which the stand-in host says that it listens on.
    let port = {
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
        free.local_addr().expect("address").port()
    };
    let bin = root.join("bin");
    std::fs::create_dir(&bin).expect("directory");
    crate::stand_in::write(
        bin.join("ssh"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n-N) echo \"$@\" > {0}/tunnel; exec sleep 60;;\n\
             *) echo '  sl  local_address'; \
             echo '   0: 0100007F:{port:04X} 00000000:0000 0A 0:0 0:0 0 0 0 7';;\nesac\n",
            root.display()
        ),
    );
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(format!("{}:/usr/bin:/bin", bin.display()).into());
            this.tab_mut().expect("a tab").host = Some(crate::saved::OnHost {
                agent: None,
                host: "box".to_owned(),
                directory: None,
                session: None,
            });
            this.toggle_side(super::side::Side::Ports, window, cx);
        });
    });
    until(cx, "detected", |cx| {
        cx.debug_bounds("forward-detected-0").is_some()
    });
    press("forward-detected-0", cx);
    press("forward-submit", cx);
    let tunnel = root.join("tunnel");
    until(cx, "started", |_| tunnel.exists());
    let started = std::fs::read_to_string(&tunnel).expect("read");
    let forwarded = format!("-L 127.0.0.1:{port}:localhost:{port} -- box");
    assert!(started.contains(&forwarded), "{started}");

    // Changed, the tunnel is opened anew with what the form says now: here another port of the host.
    let other = port.wrapping_add(1).max(1);
    press("forward-edit-0", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&other.to_string());
    press("forward-submit", cx);
    let changed = format!("-L 127.0.0.1:{port}:localhost:{other} -- box");
    until(cx, "changed", |_| {
        std::fs::read_to_string(&tunnel).is_ok_and(|said| said.contains(&changed))
    });
    assert_eq!(cx.debug_bounds("forward-remove-1"), None);

    press("forward-remove-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.contains("Connections through this forward are closed."),
        "{said}"
    );
    press("cancel", cx);
    assert!(cx.debug_bounds("forward-remove-0").is_some());
    press("forward-remove-0", cx);
    press("remove-forward", cx);
    assert_eq!(cx.debug_bounds("forward-remove-0"), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn closing_the_last_tab_leaves_the_window_on_its_landing_page(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(shape(&view, cx), (vec![], 0));
    assert!(cx.debug_bounds("landing-add-project").is_some());
    assert!(cx.debug_bounds("landing-create").is_some());
    // No workspace is chosen for a new tab to be of.
    cx.simulate_keystrokes("ctrl-t");
    assert_eq!(shape(&view, cx), (vec![], 0));
    // The keys of the window go on working.
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(cx.debug_bounds("landing").is_some());
}

#[gpui_kit::test]
fn a_terminal_is_ended_from_the_resource_manager_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    press("status-resources", cx);
    press("terminal-end-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Kill Terminal 1?"), "{said}");
    assert!(said.contains("Any unsaved work in them is lost."), "{said}");
    cx.simulate_keystrokes("enter");
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));

    // All of them: the window stays on its landing page.
    let before = cx.read_entity(&view, |this, _| {
        this.panes.keys().copied().collect::<Vec<_>>()
    });
    press("status-resources", cx);
    press("resources-end-all", cx);
    press("end-terminals", cx);
    assert_eq!(shape(&view, cx), (vec![], 0));
    cx.read_entity(&view, |this, _| {
        assert!(before.iter().all(|pane| !this.panes.contains_key(pane)));
    });
    assert!(cx.debug_bounds("landing").is_some());
}

#[gpui_kit::test]
fn terminals_chosen_in_the_resource_manager_are_ended_together_once_agreed(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    cx.simulate_keystrokes("ctrl-t");
    press("status-resources", cx);
    for row in ["terminal-row-0", "terminal-row-1"] {
        let at = cx.debug_bounds(row).expect("a row").center();
        cx.simulate_click(at, gpui_kit::Modifiers::control());
    }
    // Chosen, not gone to.
    assert!(cx.debug_bounds("resources-card").is_some());
    press("resources-end-picked", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("End 2 terminals?"), "{said}");
    assert!(said.contains("Any unsaved work in them is lost."), "{said}");
    assert_eq!(shape(&view, cx), (vec![1, 1, 1], 2));
    press("end-terminals", cx);
    assert_eq!(shape(&view, cx), (vec![1], 0));
}

#[gpui_kit::test]
fn the_ptys_tab_shows_each_terminal_and_ends_all_of_a_workspace(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    press("status-resources", cx);
    press("resources-ptys-tab", cx);
    // The lines are shut at first, and there is one for the workspace.
    assert!(cx.debug_bounds("pty-row-0").is_none());
    press("pty-group-0", cx);
    press("pty-row-0", cx);
    assert!(cx.debug_bounds("pty-details-0").is_some());
    // One in which nothing runs is ended at once.
    until(cx, "idle", |cx| {
        cx.read_entity(&view, |this, cx| {
            this.panes
                .values()
                .all(|pane| pane.view.read(cx).running() == orcxide_terminal::Running::Nothing)
        })
    });
    press("pty-end-0", cx);
    assert_eq!(asked(&view, cx), None);
    assert_eq!(shape(&view, cx), (vec![1], 0));
    // With a program in one, "End all" asks, and names what is lost.
    cx.update(|_, cx| {
        let pane = view.read(cx).active_view().expect("a pane");
        pane.read(cx).send_bytes(b"sleep 60\n".to_vec());
    });
    until(cx, "running", |cx| {
        cx.read_entity(&view, |this, cx| {
            this.panes.values().any(|pane| {
                matches!(
                    pane.view.read(cx).running(),
                    orcxide_terminal::Running::Program(_)
                )
            })
        })
    });
    assert!(cx.debug_bounds("resources-card").is_some());
    press("pty-end-all-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("End all terminals?"), "{said}");
    assert!(said.contains("(sleep)"), "{said}");
    press("end-terminals", cx);
    assert_eq!(shape(&view, cx), (vec![], 0));
}

#[gpui_kit::test]
fn a_terminal_with_no_tab_is_ended_and_one_another_shows_is_not(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-orphan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let directory = RuntimeDirectory::new(root.clone());
    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, cx);

    // One that a command started and left, and one that it still shows.
    let spawn = |client: &Client, program: &str, arguments: &[&str]| {
        let arguments = arguments.iter().map(|&a| a.to_owned()).collect();
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some((program.to_owned(), arguments)),
            working_directory: Some("/".into()),
        };
        let size = orcxide_terminal::Size {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        client.spawn(options, None, size).expect("spawn")
    };
    let leaving = Client::connect(&directory).expect("connect");
    let (_, left) = spawn(&leaving, "sleep", &["60"]);
    drop(leaving);
    let keeping = Client::connect(&directory).expect("connect");
    let (_shown, kept) = spawn(&keeping, "sh", &[]);

    until(cx, "seen", |cx| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.read_terminals(window, cx)));
        cx.run_until_parked();
        cx.read_entity(&view, |this, _| this.terminal_counts().1 == 1)
    });
    press("status-resources", cx);
    press("orphans-end", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.contains("Terminals with no tab that will be ended: "),
        "{said}"
    );
    press("end-terminals", cx);
    until(cx, "ended", |_| {
        !keeping.sessions().expect("sessions").contains(&left)
    });
    assert!(keeping.sessions().expect("sessions").contains(&kept));

    // As in Orca, one in which nothing runs is ended without a question.
    let leaving = Client::connect(&directory).expect("connect");
    let (_, idle) = spawn(&leaving, "sh", &[]);
    drop(leaving);
    until(cx, "idle", |cx| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.read_terminals(window, cx)));
        cx.run_until_parked();
        let waits = keeping
            .terminals()
            .expect("terminals")
            .iter()
            .any(|session| {
                session.session == idle
                    && session.process.map(orcxide_terminal::running)
                        == Some(orcxide_terminal::Running::Nothing)
            });
        waits && cx.read_entity(&view, |this, _| this.terminal_counts().1 == 1)
    });
    press("status-resources", cx);
    press("orphans-end", cx);
    assert_eq!(asked(&view, cx), None);
    until(cx, "ended", |_| {
        !keeping.sessions().expect("sessions").contains(&idle)
    });

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_resource_manager_goes_to_a_terminal_and_to_the_clean_up(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    press("status-resources", cx);
    press("sort-name", cx);
    press("terminal-row-0", cx);
    assert_eq!(shape(&view, cx), (vec![1, 1], 0));
    press("status-resources", cx);
    press("resources-clean-up", cx);
    cx.read_entity(&view, |this, _| assert!(this.cleanup.is_some()));
    press("status-resources", cx);
    press("resources-space", cx);
    assert!(cx.debug_bounds("space-rescan").is_some());
}

#[gpui_kit::test]
fn the_inbox_is_filtered_read_and_shows_what_an_agent_said(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            let tabs = &mut this.workspaces[this.active].tabs;
            tabs[0].status = Some(crate::status::Status::Done);
            tabs[0].unread = true;
            tabs[1].status = Some(crate::status::Status::Failed);
            tabs[1].unread = true;
        });
    });
    let unread = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let tabs = &this.workspaces[this.active].tabs;
            tabs.iter().map(|tab| tab.unread).collect::<Vec<_>>()
        })
    };
    cx.dispatch_action(super::ShowActivity);
    cx.run_until_parked();
    assert!(cx.debug_bounds("activity-row-1").is_some());
    press("filter-done", cx);
    assert!(cx.debug_bounds("activity-row-0").is_some());
    assert!(cx.debug_bounds("activity-row-1").is_none());
    press("filter-all", cx);
    press("filter-needs-you", cx);
    assert!(cx.debug_bounds("activity-row-0").is_none());
    press("filter-all", cx);

    // Choosing one shows its detail and reads it; it stays among the unread ones.
    press("unreads", cx);
    press("activity-row-0", cx);
    assert_eq!(unread(cx).iter().filter(|unread| **unread).count(), 1);
    assert!(cx.debug_bounds("activity-row-1").is_some());
    press("activity-mark", cx);
    assert_eq!(unread(cx), [true, true]);
    press("mark-all-read", cx);
    assert_eq!(unread(cx), [false, false]);
    press("unreads", cx);
    press("unreads", cx);
    assert!(cx.debug_bounds("activity-row-0").is_none());

    press("unreads", cx);
    press("activity-row-0", cx);
    press("activity-open", cx);
    cx.read_entity(&view, |this, _| assert!(this.overlay.is_none()));
}

#[gpui_kit::test]
fn the_inbox_is_searched_by_what_an_agent_was_asked_and_said(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let directory = std::env::temp_dir().join(format!("orcxide-inbox-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("directory");
    let file = directory.join("agent");
    crate::said::keep(&file, "working", r#"{"prompt":"mend the Roof"}"#).expect("kept");
    crate::said::keep(
        &file,
        "done",
        r#"{"last_assistant_message":"Tiles replaced"}"#,
    )
    .expect("kept");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            let tab = &mut this.workspaces[this.active].tabs[0];
            tab.status = Some(crate::status::Status::Done);
            tab.status_file = Some(file.clone());
        });
    });
    cx.dispatch_action(super::ShowActivity);
    for (query, found) in [("roof", true), ("tiles", true), ("chimney", false)] {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let (input, _) = this.inbox.search.as_ref().expect("a search field");
                input.update(cx, |input, cx| input.set_value(query, window, cx));
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("activity-row-0").is_some(),
            found,
            "{query}"
        );
    }
    let _ = std::fs::remove_dir_all(directory);
}

/// A terminal of the daemon that nobody shows: the command that started it is gone.
fn unwatched(directory: &RuntimeDirectory, there: &Path) -> u64 {
    let client = Client::connect(directory).expect("connect");
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("cat".to_owned(), Vec::new())),
        working_directory: Some(there.to_owned()),
    };
    let size = orcxide_terminal::Size {
        columns: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    client.spawn(options, None, size).expect("spawn").1
}

/// The ID of the task and the handle that are printed in a terminal lead to the worker's terminal; one that names no
/// terminal of this daemon leads nowhere.
fn links_lead_to_terminals(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    worker: u64,
    parent: u64,
) {
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(view, |this, _| {
            this.panes[&this.tab().expect("a tab").active].session
        })
    };
    for (link, leads) in [
        ("task_1".to_owned(), worker),
        ("task_2".to_owned(), parent),
        (format!("term_{worker}"), worker),
        (format!("term_{worker}x"), parent),
    ] {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.show_session(parent, window, cx);
                if link.starts_with("term_") {
                    this.open_terminal_of(&link, window, cx);
                } else {
                    this.open_task_terminal(&link, window, cx);
                }
            });
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), Some(leads), "{link}");
    }
}

#[gpui_kit::test]
fn subagents_and_workers_are_listed_under_their_agent(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-children-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    let first = ["commit", "-q", "--allow-empty", "-m", "first"];
    git(&repository, &first);
    let directory = RuntimeDirectory::new(root.join("run"));
    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, cx);
    let added = Client::connect(&directory)
        .expect("connect")
        .change(|request| orcxide_protocol::ClientMessage::AddRepository {
            request,
            directory: repository.clone(),
        });
    added.expect("added");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let store = crate::automations::Store::new(root.join("store"));
            this.bots.automations = Some(store);
            this.refresh(window, cx);
            this.show_workspace(Some(repository.clone()), window, cx);
            // The lines of the agents, which a "Minimal" card folds.
            this.prefs.card_style = crate::config::CardStyle::Classic;
        });
    });
    cx.run_until_parked();

    // The agent of the tab, a subagent it runs, and a worker that its terminal started.
    let session = unwatched(&directory, &repository);
    let file = root.join("status");
    std::fs::write(&file, "working").expect("status");
    crate::subagents::keep(
        &file,
        "claude",
        "SubagentStart",
        r#"{"agent_id":"a1","agent_type":"Explore"}"#,
    )
    .expect("kept");
    let parent = cx.update(|_, cx| {
        view.update(cx, |this, _| {
            let tab = this.tab_mut().expect("a tab");
            tab.status = Some(crate::status::Status::Working);
            tab.status_file = Some(file.clone());
            let pane = tab.active;
            this.panes[&pane].session.expect("in the daemon")
        })
    });
    let since = cx.read_entity(&view, |this, _| match &this.backend {
        Backend::Daemon(client) => client.since.clone(),
        Backend::Local(_) => unreachable!(),
    });
    let orphans = |count: usize, cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.read_terminals(window, cx)));
        cx.run_until_parked();
        cx.read_entity(&view, |this, _| this.terminal_counts().1 == count)
    };
    until(cx, "seen", |cx| orphans(1, cx));
    std::fs::create_dir_all(root.join("store")).expect("store");
    let state = serde_json::json!({
        "tasks": [{"id": "task_1", "spec": "mend the roof"}],
        "dispatches": [{
            "id": "ctx_1", "task_id": "task_1", "daemon": since, "status": "dispatched",
            "creator": format!("term_{parent}"), "assignee_handle": format!("term_{session}"),
            "worker": {"state": "ready", "agent": "codex", "directory": repository},
        }],
    });
    std::fs::write(
        root.join("store/orchestration-state.json"),
        state.to_string(),
    )
    .expect("state");
    cx.update(|_, cx| view.update(cx, Workbench::read_children));
    cx.run_until_parked();

    assert!(cx.debug_bounds("card-child-0-0").is_some(), "subagent");
    // A worker that works is not a terminal left over.
    until(cx, "not left over", |cx| orphans(0, cx));
    // The worker's row opens its terminal, which stays a row under its agent.
    press("card-child-0-1", cx);
    cx.read_entity(&view, |this, _| {
        let tab = this.tab().expect("a tab");
        assert_eq!(this.panes[&tab.active].session, Some(session));
        assert_eq!(this.workspace().tabs.len(), 2);
    });
    assert!(cx.debug_bounds("card-agent-1").is_none());
    press("card-child-0-1", cx);
    cx.read_entity(&view, |this, _| assert_eq!(this.workspace().tabs.len(), 2));
    press("card-child-0-0", cx);
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.workspace().current, 0);
    });
    links_lead_to_terminals(&view, cx, session, parent);

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_finished_worker_says_when_it_closes_and_is_kept_open_until_allowed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-kept-worker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("store")).expect("directory");
    let directory = RuntimeDirectory::new(root.join("run"));
    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, cx);
    let (session, since) = cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.bots.automations = Some(crate::automations::Store::new(root.join("store")));
            let pane = this.tab().expect("a tab").active;
            let Backend::Daemon(client) = &this.backend else {
                unreachable!()
            };
            (
                this.panes[&pane].session.expect("in the daemon"),
                client.since.clone(),
            )
        })
    });
    let file = root.join("store/orchestration-state.json");
    let state = serde_json::json!({
        "dispatches": [{
            "id": "ctx_1", "task_id": "task_1", "daemon": since, "status": "completed",
            "creator": "term_0", "assignee_handle": format!("term_{session}"),
            "worker": {"state": "succeeded", "agent": "codex", "directory": root, "own_terminal": true,
                "release_at": jiff::Timestamp::now().as_second() + 90},
        }],
    });
    std::fs::write(&file, state.to_string()).expect("state");
    let worker = || {
        let text = std::fs::read_to_string(&file).expect("state");
        let state: serde_json::Value = serde_json::from_str(&text).expect("json");
        state["dispatches"][0]["worker"].clone()
    };
    cx.update(|_, cx| view.update(cx, Workbench::read_lifetimes));
    cx.run_until_parked();
    assert!(cx.debug_bounds("worker-banner").is_some());

    press("keep-worker", cx);
    assert_eq!(worker()["user_kept"], true);
    assert_eq!(worker()["release_at"], serde_json::Value::Null);
    assert!(cx.debug_bounds("worker-banner").is_none());
    let tab = cx.read_entity(&view, |this, _| {
        let tab = this.tab().expect("a tab");
        assert!(this.holds_kept_worker(tab));
        tab.id
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.allow_auto_close(tab, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(worker()["user_kept"], false);
    assert!(worker()["release_at"].is_i64(), "{}", worker());
    assert!(cx.debug_bounds("worker-banner").is_some());

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_closes_with_a_worker_names_it_after_the_mark_of_its_agent(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let pane = this.tab().expect("tab").active;
            this.tab_mut().expect("tab").agent = Some("codex".to_owned());
            this.panes.get_mut(&pane).expect("pane").session = Some(7);
            let bound = crate::cli::Lifetime::Bound {
                worker: 7,
                closes: None,
            };
            this.sidebar.lifetimes.insert(7, bound);
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("agent-codex-bound").is_some());
    assert!(cx.debug_bounds("bound-worker").is_some());
}

#[gpui_kit::test]
fn a_worker_is_stopped_from_the_dock_only_once_what_is_lost_was_confirmed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-stop-worker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("store")).expect("directory");
    let directory = RuntimeDirectory::new(root.join("run"));
    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, cx);
    let worker = unwatched(&directory, &root);
    let since = cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.bots.automations = Some(crate::automations::Store::new(root.join("store")));
            let Backend::Daemon(client) = &this.backend else {
                unreachable!()
            };
            client.since.clone()
        })
    });
    let file = root.join("store/orchestration-state.json");
    let state = serde_json::json!({
        "dispatches": [{
            "id": "ctx_1", "task_id": "task_1", "daemon": since, "status": "dispatched",
            "assignee_handle": format!("term_{worker}"),
            "worker": {"state": "ready", "agent": "codex", "own_terminal": true, "user_kept": true},
        }],
    });
    std::fs::write(&file, state.to_string()).expect("state");
    let status = || {
        let text = std::fs::read_to_string(&file).expect("state");
        let state: serde_json::Value = serde_json::from_str(&text).expect("json");
        state["dispatches"][0]["worker"]["state"].clone()
    };
    let there = || {
        let client = Client::connect(&directory).expect("connect");
        client.sessions().expect("sessions").contains(&worker)
    };
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_stop_worker("ctx_1".to_owned(), "mend the roof", window, cx);
        });
    });
    cx.run_until_parked();
    // Nothing is stopped before it is confirmed.
    assert!(cx.debug_bounds("stop-worker").is_some());
    assert_eq!(status(), "ready");
    assert!(there());
    press("stop-worker", cx);
    assert_eq!(status(), "stopped");
    until(cx, "closed", |_| !there());

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn mail_that_waits_for_the_agent_is_shown_and_deleted_only_once_confirmed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-waiting-mail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("store")).expect("directory");
    let directory = RuntimeDirectory::new(root.join("run"));
    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, cx);
    let file = root.join("store/orchestration-state.json");
    let conversation = root.join("conversation.jsonl");
    std::fs::write(&conversation, "").expect("conversation");
    let status = root.join("status");
    std::fs::write(&status, "working").expect("status");
    let session = cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.bots.automations = Some(crate::automations::Store::new(root.join("store")));
            let pane = this.tab().expect("a tab").active;
            this.panes[&pane].session.expect("in the daemon")
        })
    });
    let state = serde_json::json!({"messages": [{
        "id": "msg_1", "to_handle": format!("term_{session}"), "from_handle": "term_99",
        "subject": "the roof leaks", "type": "status", "read": 0,
    }]});
    std::fs::write(&file, state.to_string()).expect("state");
    let waiting = || {
        let text = std::fs::read_to_string(&file).expect("state");
        let state: serde_json::Value = serde_json::from_str(&text).expect("json");
        state["messages"][0]["read"] == 0
    };
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let tab = this.tab_mut().expect("a tab");
            tab.agent = Some("claude".to_owned());
            tab.status_file = Some(status.clone());
            let pane = tab.active;
            this.panes.get_mut(&pane).expect("pane").status_file = Some(status.clone());
            crate::status::keep_session(
                &status,
                "claude",
                &format!("s\n{}", conversation.display()),
            )
            .expect("session");
            this.toggle_chat(window, cx);
            this.read_chat_workers(cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("waiting-mail-0").is_some());
    // It opens, to be read before it is decided on.
    assert!(cx.debug_bounds("waiting-mail-body-0").is_none());
    press("mail-open-0", cx);
    assert!(cx.debug_bounds("waiting-mail-body-0").is_some());
    press("mail-edit-0", cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.type_in_waiting_mail("mend it\nbefore the rain", window, cx);
        });
    });
    press("mail-save-0", cx);
    let text = std::fs::read_to_string(&file).expect("state");
    let edited: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(edited["messages"][0]["subject"], "mend it");
    assert_eq!(edited["messages"][0]["body"], "before the rain");
    assert!(waiting(), "it still waits");
    press("mail-delete-0", cx);
    assert!(waiting(), "nothing is deleted before it is confirmed");
    press("delete-mail", cx);
    assert!(!waiting());
    assert!(cx.debug_bounds("waiting-mail-0").is_none());
    // Nor is it mail that the agent was given: a later notice must not be shown as this message.
    let store = crate::automations::Store::new(root.join("store"));
    assert_eq!(crate::cli::inbox(&store, "", session), []);

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_worker_opens_as_a_chat_where_agents_do(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-worker-chat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("store")).expect("directory");
    let directory = RuntimeDirectory::new(root.join("run"));
    let daemon = serve(&directory, &root);
    let (view, cx) = connected(&directory, cx);
    let worker = unwatched(&directory, &root);
    let (creator, since) = cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.agents.default_surface = crate::config::Surface::Chat;
            this.bots.automations = Some(crate::automations::Store::new(root.join("store")));
            let pane = this.tab().expect("a tab").active;
            let Backend::Daemon(client) = &this.backend else {
                unreachable!()
            };
            (
                this.panes[&pane].session.expect("in the daemon"),
                client.since.clone(),
            )
        })
    });
    let reports = root.join("status");
    std::fs::write(&reports, "done").expect("status");
    let state = serde_json::json!({
        "dispatches": [{
            "id": "ctx_1", "task_id": "task_1", "daemon": since, "status": "dispatched",
            "creator": format!("term_{creator}"), "assignee_handle": format!("term_{worker}"),
            "worker": {"state": "ready", "agent": "claude", "directory": root, "status_file": reports},
        }],
    });
    std::fs::write(
        root.join("store/orchestration-state.json"),
        state.to_string(),
    )
    .expect("state");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.show_worker(worker, window, cx));
    });
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert_eq!(
            this.tab().and_then(|tab| tab.status_file.clone()),
            Some(reports.clone())
        );
        assert_eq!(this.overlay, Some(super::Overlay::Chat));
    });

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_workspace_of_a_run_is_opened_with_the_terminals_made_for_it(cx: &mut TestAppContext) {
    use crate::automations::{Cause, Outcome, Run, Store};

    let root = std::env::temp_dir().join(format!("orcxide-run-workspace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let directory = RuntimeDirectory::new(root.clone());
    let daemon = serve(&directory, &root);
    let workspace = root.join("work");
    std::fs::create_dir_all(&workspace).expect("directory");
    let (view, cx) = connected(&directory, cx);
    std::fs::create_dir_all(root.join("store")).expect("store");
    let store = Store::new(root.join("store"));
    let automation = r#"{"name":"nightly","schedule":"0 3 * * *","agent":"claude","directory":"/tmp",
                         "prompt":"sweep","since":0,"precheck":null,"grace_minutes":720,"reuse":false,
                         "options":{"surface":"chat"}}"#;
    let automation: serde_json::Value = serde_json::from_str(automation).expect("an automation");
    store
        .write("automations.json", &[automation])
        .expect("added");
    let agent = unwatched(&directory, &workspace);
    let setup = unwatched(&directory, &workspace);
    let mut run = Run::new(100, Outcome::Started(agent), Cause::Manual);
    run.workspace = Some(workspace.clone());
    let status = root.join("status");
    std::fs::write(&status, "working").expect("status");
    run.status_file = Some(status);
    run.tabs = vec![("Setup".to_owned(), setup)];
    run.daemon = cx.read_entity(&view, |this, _| match &this.backend {
        Backend::Daemon(client) => Some(client.since.clone()),
        Backend::Local(_) => None,
    });
    store.record("nightly", run).expect("recorded");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_automations(store);
            this.toggle_automations(window, cx);
        });
    });
    cx.run_until_parked();

    press("automation-row-0", cx);
    press("automation-recent-0", cx);
    press("run-open-workspace", cx);
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let tabs = this.workspace().tabs.iter();
            let tabs: Vec<_> = tabs
                .map(|t| (this.panes[&t.active].session, t.name.clone()))
                .collect();
            let chat = this.overlay == Some(super::Overlay::Chat);
            (this.workspace().path.clone(), tabs, chat)
        })
    };
    let want = vec![(Some(agent), None), (Some(setup), Some("Setup".to_owned()))];
    // Its agent opens in chat.
    assert_eq!(shown(cx), (Some(workspace), want.clone(), true));
    // Opened again, the terminals that have a tab get no second one.
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_automations(window, cx)));
    cx.run_until_parked();
    press("automation-row-0", cx);
    press("automation-recent-0", cx);
    press("run-open-workspace", cx);
    assert_eq!(shown(cx).1, want);

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_space_of_workspaces_is_shown_and_one_deleted_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("space", cx);
    let worktree = root.join("workspaces/heavy");
    let added = ["worktree", "add", "-q", "-b", "heavy"];
    std::fs::create_dir_all(root.join("workspaces")).expect("directory");
    git(
        &repository,
        &[added.as_slice(), &[worktree.to_str().expect("a name")]].concat(),
    );
    std::fs::write(repository.join(".git/info/exclude"), "cache/\n").expect("exclude");
    std::fs::create_dir_all(worktree.join("cache")).expect("directory");
    std::fs::write(worktree.join("cache/blob"), vec![1; 2_000_000]).expect("write");
    cx.update(|window, cx| view.update(cx, |this, cx| this.refresh(window, cx)));
    until(cx, "listed", |cx| {
        cx.read_entity(&view, |this, _| {
            this.sidebar
                .projects
                .first()
                .is_some_and(|p| p.worktrees.len() == 2)
        })
    });

    cx.update(|window, cx| view.update(cx, |this, cx| this.show_space(window, cx)));
    // Nothing is scanned until it is asked for.
    assert!(cx.debug_bounds("space-mark-0").is_none());
    press("space-rescan", cx);
    until(cx, "scanned", |cx| {
        cx.debug_bounds("space-mark-1").is_some()
    });
    until(cx, "checked", |cx| {
        cx.read_entity(&view, |this, _| {
            let cleanup = this.cleanup.as_ref().expect("shown");
            cleanup.changed(&worktree).is_some()
        })
    });
    press("space-rescan", cx);
    until(cx, "scanned again", |cx| {
        cx.debug_bounds("space-mark-1").is_some()
    });
    // The largest comes first; the main worktree cannot be chosen.
    press("space-mark-1", cx);
    assert!(cx.debug_bounds("space-delete").is_none());
    // A box of the chart shows the folders of its workspace.
    press("space-box-0", cx);
    assert!(cx.debug_bounds("space-zoom").is_some());
    press("space-zoom", cx);
    // Ordered the other way round, the main worktree is first.
    press("space-by-size", cx);
    press("space-mark-0", cx);
    assert!(cx.debug_bounds("space-delete").is_none());
    press("space-by-size", cx);
    press("space-row-0", cx);
    assert!(cx.debug_bounds("space-go").is_some());
    press("space-mark-0", cx);
    press("space-delete", cx);
    until(cx, "said", |cx| {
        asked(&view, cx).is_some_and(|said| said.contains("cache"))
    });
    cx.simulate_keystrokes("escape");
    assert!(worktree.is_dir());
    press("space-delete", cx);
    until(cx, "said", |cx| {
        asked(&view, cx).is_some_and(|said| said.contains("cache"))
    });
    press("remove", cx);
    until(cx, "removed", |cx| {
        !worktree.exists() && cx.debug_bounds("space-row-1").is_none()
    });
    assert!(repository.is_dir());
    let _ = std::fs::remove_dir_all(root);
}

#[path = "file_view/notebook/tests.rs"]
mod notebook;

#[path = "ticket/tests.rs"]
mod tickets;

#[path = "linear_project/tests.rs"]
mod linear_projects;

#[path = "jira_copy/tests.rs"]
mod jira_prompts;

#[path = "new_ticket/tests.rs"]
mod new_tickets;

#[path = "handoff/tests.rs"]
mod hand_off;

#[path = "chat/tests.rs"]
mod chat_view;

#[gpui_kit::test]
fn the_default_agent_the_zoom_and_the_apps_follow_the_settings(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-ui-prefs-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    crate::stand_in::write(bin.join("claude"), "#!/bin/sh\n");
    crate::stand_in::write(bin.join("codex"), "#!/bin/sh\n");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(bin.clone().into_os_string());
            this.set_settings_files(Some(super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            assert_eq!(this.default_agent_name().as_deref(), Some("Claude"));
            for (value, name) in [("codex", Some("Codex")), ("blank", None)] {
                this.put_setting("agents.default", Some(value.into()), window, cx);
                assert_eq!(this.default_agent_name().as_deref(), name);
            }
            this.put_setting("appearance.ui_zoom", Some(1.0.into()), window, cx);
            // The directory is what the program is given.
            this.open_in_app("true", &root, cx);
        });
        let size = f32::from(gpui_kit::component::Theme::global(cx).font_size);
        assert!((size - 19.2).abs() < 0.01, "{size}");
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_floating_terminal_has_tabs_of_its_own_over_the_workspace(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let floating = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| this.prefs.floating.saved(Some, |_| None))
    };
    // Off until it is turned on.
    cx.simulate_keystrokes("ctrl-alt-a");
    cx.run_until_parked();
    assert_eq!(floating(cx), None);

    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_floating(crate::config::FloatingConfig {
                enabled: true,
                ..Default::default()
            });
            cx.notify();
        });
    });
    press("floating-button", cx);
    press("floating-empty-terminal", cx);
    let opened = floating(cx).expect("a tab");
    assert!(opened.open);
    assert_eq!(opened.sessions.len(), 1);

    // The keys for tabs are about the panel while it has the focus.
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    assert_eq!(
        floating(cx).map(|f| (f.sessions.len(), f.current)),
        Some((2, 1))
    );
    assert_eq!(shape(&view, cx), (vec![1], 0));
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert_eq!(
        floating(cx).map(|f| (f.sessions.len(), f.current)),
        Some((1, 0))
    );

    // Hidden, its program stays; the keys are those of the workspace again.
    cx.simulate_keystrokes("ctrl-alt-a ctrl-t");
    cx.run_until_parked();
    assert_eq!(
        floating(cx).map(|f| (f.open, f.sessions.len())),
        Some((false, 1))
    );
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));

    press("floating-button", cx);
    press("floating-size", cx);
    assert!(floating(cx).is_some_and(|f| f.open && f.maximized));
    press("floating-close-0", cx);
    assert_eq!(floating(cx), None);
    assert!(cx.debug_bounds("floating-panel").is_some());
}

#[gpui_kit::test]
fn the_floating_terminal_keeps_markdown_notes_and_stays_open_without_a_tab(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    let notes = std::env::temp_dir().join(format!("orcxide-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&notes);
    std::fs::create_dir_all(&notes).expect("directory");
    let floating = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            this.prefs.floating.saved(
                |id| this.panes.contains_key(&id).then_some(id),
                |id| {
                    let file = this.files.iter().find(|file| file.id == id)?;
                    Some(crate::saved::SavedFile {
                        path: file.path.clone(),
                        preview: false,
                        pinned: false,
                        untitled: file.untitled,
                    })
                },
            )
        })
    };
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_floating(crate::config::FloatingConfig {
                enabled: true,
                directory: notes.display().to_string(),
                ..Default::default()
            });
            cx.notify();
        });
    });
    // Without a tab it says what can be opened.
    press("floating-button", cx);
    assert!(cx.debug_bounds("floating-panel").is_some());
    assert_eq!(floating(cx), None);
    press("floating-empty-note", cx);
    let saved = floating(cx).expect("a note");
    assert_eq!(saved.sessions, [] as [u64; 0]);
    assert_eq!(saved.notes.len(), 1);
    assert!(saved.notes[0].1.path.starts_with(&notes));
    assert!(saved.notes[0].1.path.is_file());
    // The keys of files are about it, and closing it, untouched, takes the file away.
    let made = saved.notes[0].1.path.clone();
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert_eq!(floating(cx), None);
    assert!(!made.exists());
    press("floating-empty-minimize", cx);
    assert!(cx.debug_bounds("floating-panel").is_none());
}

#[gpui_kit::test]
fn the_artifacts_page_says_how_to_set_up_sharing_without_a_service(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_artifacts(window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("artifacts").is_some());
    assert!(cx.debug_bounds("artifacts-refresh").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("artifacts").is_none());
}

#[gpui_kit::test]
fn the_artifacts_page_lists_what_was_shared_and_deletes_it_after_a_yes(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("artifact-page");
    let (url, seen) = crate::artifacts::tests::service();
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.set_artifact_records(root.join("shares.json"));
            this.set_artifact_service(url.clone());
            this.toggle_artifacts(window, cx);
        });
    });
    let wait = |cx: &mut VisualTestContext, what: &'static str, shown: bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            if cx.debug_bounds(what).is_some() == shown {
                break;
            }
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(cx, "artifact-0", true);
    let sent = || seen.lock().expect("seen").len();
    assert_eq!(sent(), 1);
    press("artifact-row-delete-0", cx);
    assert_eq!(sent(), 1);
    press("artifact-delete-confirm", cx);
    wait(cx, "artifact-0", false);
    assert!(
        seen.lock().expect("seen")[1]
            .0
            .starts_with("delete /v1/artifacts/one")
    );
}

/// A keyring that keeps the one value it is given in a file of `root`.
fn keyring_in(root: &std::path::Path) -> orcxide_core::SecretTools {
    let keyring = root.join("secret-tool");
    crate::stand_in::write(
        &keyring,
        "#!/bin/sh\nkept=$(dirname \"$0\")/kept\ncase $1 in store) cat > \"$kept\" ;; \
         lookup) cat \"$kept\" ;; clear) rm -f \"$kept\" ;; esac\n",
    );
    orcxide_core::SecretTools {
        secret_tool: keyring,
        ..orcxide_core::SecretTools::default()
    }
}

/// The value is gone from the keyring: Source Control says so and leads to the settings.
fn the_panel_says_the_secret_is_gone(
    root: &std::path::Path,
    repository: &std::path::Path,
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
) {
    std::fs::remove_file(root.join("kept")).expect("remove");
    std::fs::write(root.join("secret-tool"), "#!/bin/sh\nexit 1\n").expect("write");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.workspace_mut().path = Some(repository.to_owned());
            this.overlay = None;
            this.side = None;
            this.toggle_side(super::side::Side::Changes, window, cx);
        });
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while cx.debug_bounds("secrets-missing").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            cx.read_entity(view, |this, _| format!(
                "{:?}",
                this.sidebar.missing_secrets
            ))
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    press("secrets-configure", cx);
    assert!(cx.debug_bounds("secret-add").is_some());
}

#[gpui_kit::test]
fn a_secret_of_a_project_is_kept_in_the_keyring_and_given_to_its_terminals(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-ui-secret-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    std::fs::write(repository.join("orca.yaml"), "secrets:\n  - name: DB_URL\n")
        .expect("orca.yaml");
    let tools = keyring_in(&root);
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects")
    .with_secret_tools(tools.clone());
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3200.)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.prefs.keyring.0 = tools;
            this.set_settings_files(Some(super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
        });
    });
    while view.read_with(cx, |workbench, _| workbench.sidebar.projects.is_empty()) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let projects = super::settings::Section::Projects;
            this.open_settings_at(projects, window, cx);
            this.edit_project(repository.clone(), window, cx);
        });
    });
    // What the file declares is listed, and can not be taken out here.
    assert!(cx.debug_bounds("secret-edit-0").is_some());
    assert!(cx.debug_bounds("secret-remove-0").is_none());
    press("secret-add", cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.fill_secret(&repository, "api_token", "s3cret-typed", window, cx);
        });
    });
    press("secret-save", cx);
    let saved = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let project = this.sidebar.projects.first();
            project.map_or_default(|p| p.repository.settings.secrets.clone())
        })
    };
    while saved(cx).is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert_eq!(saved(cx)[0].name, "API_TOKEN");
    let kept = std::fs::read_to_string(root.join("kept")).expect("kept");
    assert_eq!(kept, "s3cret-typed");
    let written = std::fs::read_to_string(root.join("registry.json")).expect("written");
    assert!(!written.contains("s3cret"), "{written}");

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let shell = SpawnOptions {
                environment: Vec::new(),
                command: Some((
                    "sh".to_owned(),
                    vec!["-c".to_owned(), "echo got=$API_TOKEN; cat".to_owned()],
                )),
                working_directory: Some(repository.clone()),
            };
            this.open_tab(shell, None, window, cx);
        });
    });
    wait_for(&view, "got=s3cret-typed", cx);

    the_panel_says_the_secret_is_gone(&root, &repository, &view, cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_button_for_a_workspace_on_a_project_row_does_not_fold_the_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-plus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.backend = Backend::Local(Some(Arc::new(projects)));
            workbench.refresh(window, cx);
        });
    });
    while view.read_with(cx, |workbench, _| workbench.sidebar.projects.is_empty()) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    let folded =
        |cx: &VisualTestContext| cx.read_entity(&view, |this, _| this.kept.view.list.folded.len());
    press("new-worktree-0", cx);
    assert_eq!(folded(cx), 0);
    // The heading itself still folds.
    cx.simulate_keystrokes("escape");
    press("project-0", cx);
    assert_eq!(folded(cx), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_editor_takes_the_keys_of_its_operations(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-editing-files-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("a.rs");
    std::fs::write(&file, "let x = 1;\nlet xs = x;\nf(x);\n").expect("write");
    cx.update(|window, cx| {
        super::bind_fixed_keys(cx);
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    let text = |cx: &VisualTestContext| cx.read_entity(&view, Workbench::text_of_file);
    let press = |cx: &mut VisualTestContext, keys: &str| {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    };
    press(cx, "ctrl-home ctrl-/");
    assert_eq!(text(cx), "// let x = 1;\nlet xs = x;\nf(x);\n");
    press(cx, "ctrl-/ alt-down");
    assert_eq!(text(cx), "let xs = x;\nlet x = 1;\nf(x);\n");
    press(cx, "ctrl-z");
    assert_eq!(text(cx), "let x = 1;\nlet xs = x;\nf(x);\n");
    press(cx, "ctrl-shift-k");
    assert_eq!(text(cx), "let xs = x;\nf(x);\n");
    press(cx, "ctrl-enter");
    cx.simulate_input("g();");
    assert_eq!(text(cx), "let xs = x;\ng();\nf(x);\n");
    // To the line that is typed, then the word there and its next places, which are written over together.
    press(cx, "ctrl-g");
    cx.simulate_input("1:10");
    press(cx, "enter");
    let at = cx.read_entity(&view, Workbench::cursor_in_file);
    assert_eq!(at, Some((file.clone(), 1, 10)));
    press(cx, "ctrl-d ctrl-d");
    cx.simulate_input("y");
    assert_eq!(text(cx), "let xs = y;\ng();\nf(y);\n");
    // Escape leaves the bar with the cursor where it was.
    press(cx, "ctrl-g escape");
    press(cx, "ctrl-home ctrl-d ctrl-shift-l");
    cx.simulate_input("z");
    assert_eq!(text(cx), "z xs = y;\ng();\nf(y);\n");
    // As in Orca, Ctrl+L shows the right sidebar in the text of a file too.
    press(cx, "ctrl-l");
    view.read_with(cx, |workbench, _| assert!(workbench.side.is_some()));
    press(cx, "ctrl-l");
    view.read_with(cx, |workbench, _| assert!(workbench.side.is_none()));
    assert_eq!(text(cx), "z xs = y;\ng();\nf(y);\n");
    // The cursor goes back to where it was, until the text changes.
    press(cx, "ctrl-home end");
    let column = |cx: &VisualTestContext| {
        cx.read_entity(&view, Workbench::cursor_in_file)
            .map(|(_, _, column)| column)
    };
    assert_eq!(column(cx), Some(10));
    press(cx, "ctrl-u");
    assert_eq!(column(cx), Some(1));
    assert_eq!(text(cx), "z xs = y;\ng();\nf(y);\n");
    let _ = std::fs::remove_dir_all(&root);
}

/// A repository with one workspace that holds an ignored file, and the settings of the window.
fn cleanable<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (
    PathBuf,
    PathBuf,
    Entity<Workbench>,
    &'a mut VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    // Old, so that only the index says when a worktree was worked in.
    git(
        &repository,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
            "--date=2020-01-01T00:00:00Z",
        ],
    );
    let old = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(["commit", "-q", "--amend", "--no-edit", "--allow-empty"])
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .current_dir(&repository)
        .status()
        .expect("git");
    assert!(old.success());
    std::fs::write(repository.join(".git/info/exclude"), "*.log\n").expect("write");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let wanted = orcxide_core::NewWorktree {
        name: "done".to_owned(),
        ..orcxide_core::NewWorktree::default()
    };
    let done = projects.create(&repository, &wanted).expect("create").path;
    std::fs::write(done.join("run.log"), "log").expect("write");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    let files = crate::workbench::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let log = root.join("cleanup.log");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            let rules = crate::config::CleanupConfig::default();
            workbench.set_cleanup(rules, Some(log), window, cx);
        });
    });
    cx.run_until_parked();
    (root, done, view, cx)
}

#[gpui_kit::test]
fn a_cleanup_rule_is_turned_on_only_after_saying_what_goes(cx: &mut TestAppContext) {
    let (root, done, view, cx) = cleanable(cx, "rule-on");
    let file = root.join("config.toml");
    let change = |key: &'static str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.change_setting(key, None, window, cx);
            });
        });
        cx.run_until_parked();
    };
    // Orca's unchanged rule waits a day, so the new workspace stays; nothing is said to go.
    change("cleanup.unchanged", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.starts_with("Turn on Delete unchanged workspaces?"),
        "{said}"
    );
    assert!(said.contains("No additional workspaces match"), "{said}");
    assert!(!file.exists());
    cx.simulate_keystrokes("escape");
    assert!(asked(&view, cx).is_none() && !file.exists());
    change("cleanup.unchanged", cx);
    press("cleanup-agree", cx);
    let written = std::fs::read_to_string(&file).expect("written");
    assert!(written.contains("unchanged = true"), "{written}");
    assert!(done.exists());
    // Turning it off asks nothing.
    change("cleanup.unchanged", cx);
    assert!(asked(&view, cx).is_none());
    let written = std::fs::read_to_string(&file).expect("written");
    assert!(written.contains("unchanged = false"), "{written}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_rules_run_now_after_naming_what_is_lost(cx: &mut TestAppContext) {
    let (root, done, view, cx) = cleanable(cx, "run-now");
    // A day has not passed, so only the rule of a finished worker takes it: a released one made this worktree.
    let state = serde_json::json!({"dispatches": [{"id": "d", "worker": {
        "directory": done, "made_worktree": true, "released": true}}]});
    std::fs::write(root.join("orchestration-state.json"), state.to_string()).expect("write");
    let rules = crate::config::CleanupConfig {
        orchestration_workers: true,
        ..crate::config::CleanupConfig::default()
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.follow_cleanup(rules));
    });
    let run = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.ask_to_run_rules(window, cx));
        });
        cx.run_until_parked();
        asked(&view, cx).expect("asked")
    };
    // Just made, it is taken for in use.
    let said = run(cx);
    assert!(said.contains("No workspace matches"), "{said}");
    cx.simulate_keystrokes("escape");
    make_old(&done);
    let said = run(cx);
    assert!(said.contains("run.log"), "{said}");
    assert!(said.contains(&done.display().to_string()), "{said}");
    assert!(done.exists());
    press("cleanup-run", cx);
    cx.run_until_parked();
    assert!(!done.exists());
    let record = std::fs::read_to_string(root.join("cleanup-run.json")).expect("record");
    assert!(record.contains(&done.display().to_string()), "{record}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Take the worktree for one that nobody worked in for two hours.
fn make_old(worktree: &Path) {
    let index = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "index"])
        .current_dir(worktree)
        .output()
        .expect("git");
    let index = String::from_utf8(index.stdout).expect("a path");
    let index = std::fs::File::options()
        .write(true)
        .open(worktree.join(index.trim()))
        .expect("index");
    let then = std::time::SystemTime::now() - Duration::from_secs(7200);
    index.set_modified(then).expect("set");
}

#[gpui_kit::test]
fn a_project_can_turn_the_cleanup_off_or_have_its_own_rules(cx: &mut TestAppContext) {
    let (root, _done, view, cx) = cleanable(cx, "own-rules");
    let file = root.join("config.toml");
    std::fs::write(&file, "[cleanup]\nmerged = true\n").expect("write");
    let repository = root.join("repo");
    let choose = |wanted, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let rules =
                    crate::config::Config::load_from(Some(&file), &root.join("managed.toml"));
                workbench.follow_cleanup(rules.expect("read").cleanup);
                workbench.set_cleanup_policy(&repository, wanted, window, cx);
            });
        });
        cx.run_until_parked();
    };
    let rules = || {
        let read = crate::config::Config::load_from(Some(&file), &root.join("managed.toml"));
        read.expect("read").cleanup.rules(&repository)
    };
    choose(CleanupPolicy::Off, cx);
    assert!(asked(&view, cx).is_none());
    assert!(!rules().any());
    // Its own start from what it has now, which is nothing: no question.
    choose(CleanupPolicy::Custom, cx);
    assert!(asked(&view, cx).is_none() && !rules().any());
    // Back to the rules of all, which turns one on here.
    choose(CleanupPolicy::Global, cx);
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.starts_with("Turn on cleanup rules of the project?"),
        "{said}"
    );
    assert!(!rules().merged);
    press("cleanup-agree", cx);
    assert!(rules().merged);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn no_more_terminals_run_than_the_settings_allow(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let refused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.open_shell_tab(window, cx);
                let pane = workbench.active_view().expect("a pane");
                pane.read(cx).failure()
            })
        })
    };
    let limit = |most: u16, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |workbench, cx| {
                let terminal = crate::config::TerminalConfig {
                    max_terminals: most,
                    ..crate::config::TerminalConfig::default()
                };
                workbench.set_terminal(FontConfig::default(), terminal, cx);
            });
        });
    };
    limit(2, cx);
    assert_eq!(refused(cx), None);
    let said = refused(cx).expect("refused");
    assert!(said.contains("terminal.max_terminals"), "{said}");
    limit(0, cx);
    assert_eq!(refused(cx), None);
}

#[gpui_kit::test]
fn a_confirmation_that_is_told_so_is_not_asked_again(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let run = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("ctrl-shift-d");
        cx.simulate_input("sleep 30");
        cx.simulate_keystrokes("enter");
        wait_until_busy(&view, cx);
        cx.simulate_keystrokes("ctrl-w");
    };
    run(cx);
    assert!(asked(&view, cx).is_some());
    // The box is before Cancel when going backwards; Return ticks it.
    cx.simulate_keystrokes("shift-tab enter");
    assert!(asked(&view, cx).is_some());
    // From the box: Cancel, then "Stop".
    cx.simulate_keystrokes("tab tab enter");
    assert_eq!(asked(&view, cx), None);
    assert_eq!(shape(&view, cx), (vec![1], 0));
    run(cx);
    assert_eq!(asked(&view, cx), None);
    assert_eq!(shape(&view, cx), (vec![1], 0));
}

#[gpui_kit::test]
fn the_general_settings_change_what_the_window_shows(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    assert!(cx.debug_bounds("rail-tasks").is_some());
    view.update(cx, |workbench, cx| {
        let mut config = crate::config::Config::default();
        config.appearance.show_tasks_button = false;
        workbench.set_general(&config);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("rail-tasks").is_none());
    assert!(cx.debug_bounds("rail-automations").is_some());
}

#[gpui_kit::test]
fn the_keys_move_along_the_rail_and_press_an_entry(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.run_until_parked();
    // The activity, which the keys are on.
    cx.update(|window, cx| {
        let keys = view.read(cx).rail_keys(cx)[1].clone();
        keys.focus(window, cx);
    });
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let keys = view.read(cx).rail_keys(cx);
            keys.iter().position(|key| key.is_focused(window))
        })
    };
    cx.simulate_keystrokes("down");
    assert_eq!(at(cx), Some(2), "the tasks are below it");
    cx.simulate_keystrokes("home");
    assert_eq!(at(cx), Some(0));
    cx.simulate_keystrokes("end down down");
    assert_eq!(at(cx), Some(1), "it goes round");
    cx.simulate_keystrokes("enter");
    // A key presses as it is let go.
    let keystroke = gpui_kit::Keystroke::parse("enter").expect("a key");
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.overlay, Some(super::Overlay::Activity));
    });
}

#[gpui_kit::test]
fn the_rail_is_customized_hidden_and_comes_out_at_the_edge(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-rail-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("a folder");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });
    let press = |cx: &mut VisualTestContext, what: &'static str| {
        cx.run_until_parked();
        let shown = cx.debug_bounds(what).expect(what);
        cx.simulate_click(shown.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
    };
    let written = || std::fs::read_to_string(&user).unwrap_or_default();

    // As in Orca, Skills is not on the rail until it is asked for.
    assert!(cx.debug_bounds("rail-skills").is_none());
    press(cx, "rail-customize");
    press(cx, "rail-show-rail-skills");
    assert!(written().contains("show_skills_button = true"));
    assert!(cx.debug_bounds("rail-skills").is_some());

    // A window too low for every page folds them into "More", from the bottom up.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(300.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("rail-more").is_some());
    assert!(cx.debug_bounds("rail-automations").is_none());
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));

    // A press beside the menu closes it, which may lie over the handle.
    let beside = gpui_kit::point(gpui_kit::px(900.), gpui_kit::px(100.));
    cx.simulate_click(beside, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    // The handle is seen, and takes a press, while the pointer is on the rail.
    let handle = cx.debug_bounds("rail-hide").expect("the handle").center();
    cx.simulate_mouse_move(handle, None, gpui_kit::Modifiers::default());
    press(cx, "rail-hide");
    assert!(written().contains("app_rail_auto_hide = true"));
    // It stays under the pointer, and goes a while after the pointer left.
    let away = gpui_kit::point(gpui_kit::px(600.), gpui_kit::px(400.));
    let wait = |cx: &mut VisualTestContext, millis| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(millis));
        cx.run_until_parked();
    };
    cx.simulate_mouse_move(away, None, gpui_kit::Modifiers::default());
    wait(cx, 400);
    assert!(cx.debug_bounds("rail-settings").is_none());
    let edge = gpui_kit::point(gpui_kit::px(2.), gpui_kit::px(400.));
    cx.simulate_mouse_move(edge, None, gpui_kit::Modifiers::default());
    wait(cx, 100);
    assert!(cx.debug_bounds("rail-settings").is_some());
    cx.simulate_mouse_move(away, None, gpui_kit::Modifiers::default());
    wait(cx, 100);
    assert!(cx.debug_bounds("rail-settings").is_some());
    wait(cx, 300);
    assert!(cx.debug_bounds("rail-settings").is_none());

    // Turned off and on again from the menu, it goes without the pointer having been on it.
    cx.simulate_mouse_move(edge, None, gpui_kit::Modifiers::default());
    wait(cx, 100);
    press(cx, "rail-customize");
    press(cx, "rail-auto-hide");
    assert!(written().contains("app_rail_auto_hide = false"));
    press(cx, "rail-customize");
    press(cx, "rail-auto-hide");
    wait(cx, 400);
    assert!(cx.debug_bounds("rail-settings").is_none());
}

#[gpui_kit::test]
fn a_worktree_made_outside_can_be_left_out(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-external-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    git(&repository, &["worktree", "add", "-q", "../elsewhere"]);
    git(
        &repository,
        &["worktree", "add", "-q", "../workspaces/repo/ours"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            shell_in_the_root(),
            backend,
            FontConfig::default(),
            window,
            cx,
        )
    });
    let listed = |hide: bool, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.set_worktrees_root(root.join("workspaces"));
                workbench.set_workspaces(crate::config::WorkspacesConfig {
                    hide_external: hide,
                    ..Default::default()
                });
                workbench.refresh(window, cx);
            });
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            workbench.sidebar.projects[0].worktrees.len()
        })
    };
    assert_eq!(listed(false, cx), 3);
    assert_eq!(listed(true, cx), 2);
    // What a tool makes under the checkout is hidden until its place is shown, even where the others are listed.
    git(
        &repository,
        &["worktree", "add", "-q", ".claude/worktrees/theirs"],
    );
    assert_eq!(listed(false, cx), 3);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_workspaces(crate::config::WorkspacesConfig {
                shown_places: vec!["claude".to_owned()],
                ..Default::default()
            });
            workbench.refresh(window, cx);
        });
    });
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(view.read(cx).sidebar.projects[0].worktrees.len(), 3));
    // A folder is taken off the list only once that is confirmed, with its name.
    let place = root.join("elsewhere");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_workspaces(crate::config::WorkspacesConfig {
                places: vec![place.clone()],
                ..Default::default()
            });
            workbench.ask_remove_place(None, place.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let asked = view.read(cx).confirmation.as_ref().expect("asked");
        let named = asked.lines.iter().any(
            |line| matches!(line, super::confirm::Line::Text(said) if said.contains("elsewhere")),
        );
        assert!(named);
        assert_eq!(
            view.read(cx).listed_places().0,
            std::slice::from_ref(&place)
        );
    });
    let _ = std::fs::remove_dir_all(&root);
}

/// The panes of the tab that is shown that stayed after their program ended.
fn wait_until_ended(view: &Entity<Workbench>, cx: &VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().run_until_parked();
        let ended = cx.read_entity(view, |workbench, cx| {
            let view = workbench.active_view();
            view.is_some_and(|view| view.read(cx).ended())
        });
        if ended {
            return;
        }
        assert!(Instant::now() < deadline, "the pane did not stay");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn a_program_that_ends_at_once_keeps_its_pane_to_be_restarted_or_closed(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some((
            "sh".to_owned(),
            vec!["-c".to_owned(), "echo gone".to_owned()],
        )),
        working_directory: Some("/".into()),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_tab(options, None, window, cx);
        });
    });
    wait_until_ended(&view, cx);
    wait_for(&view, "gone", cx);
    let tabs = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().tabs.len())
    };
    assert_eq!(tabs(cx), 2);

    click_selector("ended-restart", cx);
    wait_until_ended(&view, cx);
    assert_eq!(tabs(cx), 2);

    click_selector("ended-close", cx);
    cx.run_until_parked();
    assert_eq!(tabs(cx), 1);
}

#[gpui_kit::test]
fn the_menu_of_a_pane_expands_it_and_copies_its_ids(cx: &mut TestAppContext) {
    use crate::terminal_view::Asked;

    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::SplitRight);
    let ask = |asked: Asked, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let id = workbench.active_pane().expect("a pane");
                workbench.pane_asked(id, asked, window, cx);
            });
        });
        cx.run_until_parked();
    };
    let zoomed = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            workbench.tab().is_some_and(|tab| tab.zoomed)
        })
    };
    ask(Asked::Expand, cx);
    assert!(zoomed(cx));
    ask(Asked::Expand, cx);
    assert!(!zoomed(cx));

    let copied = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|item| item.text());
    ask(Asked::CopyPaneId, cx);
    let (tab, pane) = cx.read_entity(&view, |workbench, _| {
        let tab = workbench.tab().expect("a tab");
        (tab.id, tab.active)
    });
    assert_eq!(copied(cx), Some(format!("{tab}:{pane}")));
    // Without a daemon no terminal has a handle.
    ask(Asked::CopyTerminalId, cx);
    assert_eq!(copied(cx), Some(format!("{tab}:{pane}")));
}

#[gpui_kit::test]
fn a_directory_of_a_terminal_link_is_unfolded_in_the_file_list(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("outer/inner")).expect("created");
    std::fs::write(root.join("outer/inner/file"), "").expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.show_in_explorer(&root.join("outer/inner"), window, cx);
        });
    });
    cx.run_until_parked();
    let rows = cx.read_entity(&view, |workbench, _| workbench.listed_rows());
    assert!(rows.iter().any(|row| row.ends_with("file")), "{rows:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_dropped_picture_stays_on_the_title_of_its_pane(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("recent-picture-0").is_none());
    let picture = std::env::temp_dir().join("orcxide-kept.png");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let pane = workbench.active_view().expect("a pane").clone();
            pane.update(cx, |pane, cx| {
                pane.drop_files(std::slice::from_ref(&picture), window, cx);
            });
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("recent-picture-0").is_some());
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.terminal.header_image_previews = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("recent-picture-0").is_none());
}

#[gpui_kit::test]
fn a_bot_that_replies_only_no_reply_is_not_unread_and_notifies_nothing(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-quiet", cx);
    let notify = root.join("notify");
    let notified = root.join("notified");
    let script = format!("#!/bin/sh\necho \"$5|$6\" >> '{}'\n", notified.display());
    crate::stand_in::write(&notify, &script);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_notifications(crate::config::NotificationsConfig {
                suppress_when_focused: false,
                ..Default::default()
            });
            workbench.programs.notify = notify.clone();
            workbench.ask_new_bot(window, cx);
            workbench.create_bot("scout", window, cx);
        });
    });
    told(&root, "bots/scout", cx);
    let home = root.join("bots/scout");
    let file = cx.read_entity(&view, |workbench, _| {
        let mut tabs = workbench.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.find_map(|tab| tab.status_file.clone())
            .expect("a chat")
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(None, window, cx);
        });
    });
    let mut finish = |reply: &str| {
        for state in ["working", "done"] {
            let payload = serde_json::json!({ "last_assistant_message": reply }).to_string();
            crate::said::keep(&file, state, &payload).expect("said");
            std::fs::write(&file, state).expect("status");
            cx.update(|window, cx| {
                view.update(cx, |workbench, cx| workbench.read_statuses(window, cx));
            });
        }
        cx.read_entity(&view, |workbench, _| workbench.is_unread(&home))
    };
    assert!(!finish("NO_REPLY"));
    assert!(finish("Ready."));
    let started = Instant::now();
    let said = loop {
        let said = std::fs::read_to_string(&notified).unwrap_or_default();
        if !said.is_empty() {
            break said;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no notification"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(said.contains("Ready."), "{said}");
    assert!(!said.contains("NO_REPLY"), "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_row_of_a_bot_says_what_it_does_and_that_it_is_paused(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-row-line", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_new_bot(window, cx);
            workbench.create_bot("scout", window, cx);
        });
    });
    told(&root, "bots/scout", cx);
    let file = cx.read_entity(&view, |workbench, _| {
        let mut tabs = workbench.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.find_map(|tab| tab.status_file.clone())
            .expect("a chat")
    });
    let line = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.read_statuses(window, cx));
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let facts = workbench.bots.facts.get("scout").expect("facts");
            facts.line(0).map(|(_, text)| text)
        })
    };
    let asks = r#"{"tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which branch?"}]}}"#;
    crate::said::keep(&file, "waiting", asks).expect("said");
    std::fs::write(&file, "waiting").expect("status");
    assert_eq!(line(cx).as_deref(), Some("Which branch?"));
    assert!(cx.debug_bounds("needs-scout").is_some());
    crate::said::keep(
        &file,
        "done",
        r#"{"last_assistant_message":"The build is green."}"#,
    )
    .expect("said");
    std::fs::write(&file, "done").expect("status");
    assert_eq!(line(cx).as_deref(), Some("The build is green."));
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.change_bot_settings("scout", |settings| settings.paused = true, cx);
        });
    });
    assert_eq!(line(cx).as_deref(), Some("Paused"));
    assert!(cx.debug_bounds("paused-scout").is_some());
    let saved = orcxide_core::Bots::new(root.join("bots")).get("scout");
    assert!(saved.expect("read").settings.paused);
    // A folded section still shows the face of the bot, which opens it.
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.fold_bots(true);
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-0").is_none());
    assert!(cx.debug_bounds("face-scout").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn several_bots_are_picked_paused_hidden_and_deleted_together(cx: &mut TestAppContext) {
    let (view, cx, root) = with_bots("bot-batch", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    for name in ["Scout", "Sage", "Owl"] {
        let settings = orcxide_core::BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        store.create(name, settings).expect("made");
    }
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.read_bots();
            cx.notify();
        });
    });
    cx.run_until_parked();
    let ctrl = gpui_kit::Modifiers {
        control: true,
        ..gpui_kit::Modifiers::default()
    };
    for row in ["bot-0", "bot-1"] {
        let at = cx.debug_bounds(row).expect("row").center();
        cx.simulate_click(at, ctrl);
    }
    let picked = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let picked = workbench.bots.selected.iter().cloned();
            picked.collect::<Vec<_>>()
        })
    };
    let chosen = picked(cx);
    assert_eq!(chosen.len(), 2, "{chosen:?}");
    // Nothing is opened by picking.
    assert_eq!(shape(&view, cx).1, 0);
    cx.update(|window, cx| view.update(cx, |this, cx| this.ask_bots_deletion(window, cx)));
    cx.run_until_parked();
    let lines = cx.read_entity(&view, |workbench, _| {
        let asked = workbench.confirmation.as_ref().expect("asked");
        let lines = asked.lines.iter().map(|line| match line {
            super::confirm::Line::Text(text)
            | super::confirm::Line::Heading(text)
            | super::confirm::Line::Warning(text)
            | super::confirm::Line::Item(text) => text.as_str(),
        });
        lines.collect::<Vec<_>>().join("\n")
    });
    let names = cx.read_entity(&view, |workbench, _| {
        let of = workbench.bots.list.iter();
        of.filter(|bot| chosen.contains(&bot.folder))
            .map(|bot| bot.name.clone())
            .collect::<Vec<_>>()
    });
    for name in &names {
        assert!(lines.contains(name.as_str()), "{lines}");
    }
    assert!(lines.contains("stay on disk"), "{lines}");
    // Cancelling loses nothing.
    cx.simulate_keystrokes("escape");
    assert_eq!(store.list().len(), 3);

    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.change_bot_settings(&chosen[0], |settings| settings.paused = true, cx);
            workbench.change_folders(|layout| layout.hidden.paused = true, cx);
        });
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        ["bot-0", "bot-1", "bot-2"]
            .into_iter()
            .filter(|row| cx.debug_bounds(row).is_some())
            .count()
    };
    assert_eq!(shown(cx), 2);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.change_folders(
                |layout| layout.hidden = orcxide_core::HiddenBots::default(),
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert_eq!(shown(cx), 3);

    cx.update(|window, cx| view.update(cx, |this, cx| this.ask_bots_deletion(window, cx)));
    cx.run_until_parked();
    press("delete-bots", cx);
    cx.run_until_parked();
    let left = store.list();
    assert_eq!(left.len(), 1);
    assert!(!chosen.contains(&left[0].folder));
    assert_eq!(picked(cx), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_is_handed_to_a_bot_which_is_told_of_it_and_holds_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = with_bots("bot-hand", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let scout = store.create("Scout", settings).expect("made");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.read_bots();
            cx.notify();
        });
    });
    let work = root.join("fix-relay");
    std::fs::create_dir_all(&work).expect("directory");

    // Nothing is handed over without a bot.
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.ask_hand_over(work.clone(), window, cx));
        });
        cx.run_until_parked();
    };
    let confirm = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.confirm_field(window, cx)));
        cx.run_until_parked();
    };
    ask(cx);
    cx.simulate_input("merge it by Friday");
    confirm(cx);
    assert!(store.handed().read().expect("read").is_empty());

    let row: &'static str = Box::leak(format!("hand-{}", scout.folder).into_boxed_str());
    press(row, cx);
    confirm(cx);
    let told_so = told(&root, "merge it by Friday", cx);
    assert!(
        told_so.contains("your owner just handed you the workspace fix-relay"),
        "{told_so}"
    );
    assert_eq!(store.handed().read().expect("read")[&work], scout.folder);
    // The bot hears of it in a chat of its own, which is not its Home Chat.
    cx.read_entity(&view, |workbench, _| {
        let tabs = &workbench.workspace().tabs;
        let titled = tabs.last().and_then(|tab| tab.custom_title.as_deref());
        assert_eq!(titled, Some("Took over fix-relay"));
    });
    assert_eq!(orcxide_core::HomeChat::read(&scout.home), None);
    // It is under its bot, which takes it out of its project's list.
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.read_bot_rows();
            assert!(this.under_a_bot(&work));
            // The chat is listed by the name of its tab.
            let chats = &this.bots.trees[&scout.folder];
            assert!(chats.iter().any(|chat| chat.name == "Took over fix-relay"));
        });
    });

    // A new bot for it is named after the work, takes it over and is told of it instead of greeting.
    ask(cx);
    press("hand-new-bot", cx);
    confirm(cx);
    let told_so = told(&root, "I've taken over fix-relay", cx);
    assert!(told_so.contains("It has no agents open."), "{told_so}");
    let held = store.handed().read().expect("read")[&work].clone();
    assert_ne!(held, scout.folder);
    assert_eq!(store.get(&held).expect("made").name, "Relay");
}

#[gpui_kit::test]
fn a_bot_has_one_home_chat_which_clicking_it_opens_and_continues(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = with_bots("bot-home-chat", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let scout = store.create("Scout", settings).expect("made");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.read_bots();
            cx.notify();
        });
    });

    press("bot-0", cx);
    // How many terminals the home has, shown or not.
    let tabs = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let homes = workbench.workspaces.iter();
            let homes = homes.filter(|w| w.path.as_ref() == Some(&scout.home));
            homes.map(|w| w.tabs.len()).sum::<usize>()
        })
    };
    assert_eq!(tabs(cx), 1);
    let home = orcxide_core::HomeChat::read(&scout.home).expect("kept");
    let file = home.tab.expect("its terminal");
    // The agent tells of its conversation.
    std::fs::write(file.with_extension("session"), "0a1b2c").expect("told");
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.follow_home_chats()));
    let kept = orcxide_core::HomeChat::read(&scout.home).expect("kept");
    assert_eq!(kept.session.as_deref(), Some("0a1b2c"));
    // Its tab is "Home" and stands before the strip.
    cx.run_until_parked();
    assert!(cx.debug_bounds("home-tab").is_some());
    // The tab of a chat of the bot has its picture.
    let tab = cx.read_entity(&view, |workbench, _| workbench.tab().expect("tab").id);
    let marked = Box::leak(format!("tab-bot-{tab}").into_boxed_str());
    assert!(cx.debug_bounds(marked).is_some());

    // Another click shows the same chat.
    press("bot-0", cx);
    assert_eq!(tabs(cx), 1);

    // A second click of the two names the bot where its row shows it.
    let row = cx.debug_bounds("bot-0").expect("the row").center();
    cx.simulate_event(gpui_kit::MouseDownEvent {
        button: gpui_kit::MouseButton::Left,
        position: row,
        click_count: 2,
        ..gpui_kit::MouseDownEvent::default()
    });
    cx.simulate_event(gpui_kit::MouseUpEvent {
        button: gpui_kit::MouseButton::Left,
        position: row,
        click_count: 2,
        ..gpui_kit::MouseUpEvent::default()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-name-field").is_some());
    cx.simulate_input("Seeker");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store.get("scout").expect("bot").name, "Seeker");
    assert!(cx.debug_bounds("bot-name-field").is_none());

    // Once its terminal is closed, the conversation is continued.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let panes = workbench.workspace().tabs[0].layout.panes();
            workbench.close_panes(&panes, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(tabs(cx), 0);
    press("bot-0", cx);
    assert_eq!(tabs(cx), 1);
    told(&root, "--resume 0a1b2c", cx);
}

#[gpui_kit::test]
fn the_chats_and_workspaces_of_a_bot_are_listed_under_it_and_fold(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = with_bots("bot-tree", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let scout = store.create("Scout", settings).expect("made");
    let work = root.join("fix-relay");
    std::fs::create_dir_all(&work).expect("directory");
    store.handed().give(&work, &scout.folder).expect("handed");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.read_bots();
            cx.notify();
        });
    });
    cx.run_until_parked();

    // The Home Chat is listed before there is one, and what the bot holds is folded under it.
    assert!(cx.debug_bounds("tree-scout-0").is_some());
    assert!(cx.debug_bounds("worker-scout-0-0").is_none());
    press("fold-scout-0", cx);
    assert!(cx.debug_bounds("worker-scout-0-0").is_some());
    press("tree-scout-0", cx);
    assert_eq!(active_path(&view, cx), Some(scout.home));

    // A side chat can be deleted from its menu, and the Home Chat, which goes on, cannot.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let bot = workbench.bots.list[0].clone();
            assert!(workbench.start_bot_chat(&bot, None, window, cx));
            workbench.follow_bot_rows(cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
    let tabs = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().tabs.len())
    };
    let before = tabs(cx);
    press("chat-menu-scout-1", cx);
    // Open and Delete chat, with a line between them.
    cx.simulate_keystrokes("down down enter");
    press("delete-chat", cx);
    assert_eq!(tabs(cx), before - 1);
    assert!(cx.debug_bounds("tree-scout-1").is_none());

    // The whole list of a bot folds, and stays so.
    press("fold-scout", cx);
    assert!(cx.debug_bounds("tree-scout-0").is_none());
    assert!(
        store
            .folders()
            .read()
            .expect("read")
            .folded_bots
            .contains("scout")
    );
    // A folded bot unfolds when one of its workers becomes the shown workspace.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(work.clone()), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("tree-scout-0").is_some());

    // A workspace where nothing runs can be left out.
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.change_folders(|layout| layout.hide_sleeping_workers = true, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("fold-scout-0").is_none());
}

/// What was typed to the stand-in agents, once it has `expected`.
fn sent_to(root: &Path, expected: &str, cx: &VisualTestContext) -> String {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let typed = std::fs::read_to_string(root.join("typed")).unwrap_or_default();
        if typed.contains(expected) {
            return typed;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no {expected:?} in {typed:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn the_results_of_a_bots_automations_land_in_its_home_chat(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = with_bots("bot-results", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let scout = store.create("Scout", settings).expect("made");
    let automations = crate::automations::Store::new(root.join("automations"));
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_automations(crate::automations::Store::new(root.join("automations")));
            workbench.read_bots();
            cx.notify();
        });
    });
    press("bot-0", cx);
    told(&root, "--append-system-prompt-file", cx);
    let results = orcxide_core::ChatResults::new(&scout.home);
    results
        .leave(orcxide_core::ResultNote {
            run: "1".to_owned(),
            automation: "nightly".to_owned(),
            finished: true,
            result: "All is well.".to_owned(),
            at: 100,
            ..orcxide_core::ResultNote::default()
        })
        .expect("left");
    let follow = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.follow_results(window, cx)));
        cx.run_until_parked();
    };
    // It stands above the terminal of the Home Chat until the agent has read it.
    follow(cx);
    assert!(cx.debug_bounds("unread-results").is_some());
    assert!(cx.debug_bounds("result-caption").is_none());
    press("result-100", cx);
    assert!(cx.debug_bounds("result-caption").is_some());
    press("open-run", cx);
    assert!(cx.read_entity(&view, |this, _| this.overlay
        == Some(super::Overlay::Automations)));
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_automations(window, cx)));
    results.read_now().expect("read");
    follow(cx);
    assert!(cx.debug_bounds("unread-results").is_none());

    // What is owed is typed into the chat that is open.
    results
        .owe("2", "Result of \"nightly\":\n\nTwo wait.")
        .expect("owed");
    follow(cx);
    sent_to(&root, "Result of \"nightly\": Two wait.", cx);
    assert_eq!(results.owed(), []);

    // The prompt of an automation that is not there any more is dropped.
    results.owe("run:gone", "never said").expect("owed");
    follow(cx);
    assert_eq!(results.owed(), []);

    // Without its terminal a new chat is told of it, and what is shown stays.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let panes = workbench.workspace().tabs[0].layout.panes();
            workbench.close_panes(&panes, window, cx);
            workbench.enter_workspace(None);
            cx.notify();
        });
    });
    cx.run_until_parked();
    crate::cli::automation::add(
        &automations,
        &scout.home,
        "nightly",
        &[
            "--schedule",
            "0 3 * * *",
            "--runs-in",
            "chat",
            "--prompt",
            "look around",
        ],
    )
    .expect("added");
    results.owe("run:nightly", "look around").expect("owed");
    follow(cx);
    told(&root, "look around", cx);
    assert_eq!(active_path(&view, cx), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_wait_of_a_bot_is_cancelled_only_when_confirmed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-waits", cx);
    let store = || crate::automations::Store::new(root.join("automations"));
    let home = root.join("bots/scout");
    crate::cli::automation::add(
        &store(),
        &home,
        "stretch",
        &[
            "--once",
            "--by",
            &jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + 3600)
                .expect("time")
                .to_string(),
            "--prompt",
            "Remind me to stretch.",
        ],
    )
    .expect("added");
    view.update(cx, |workbench, _| workbench.set_automations(store()));
    press("bot-banner", cx);
    // Cancelling is asked even when removing an automation is not.
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.prefs.confirmations.automations = false;
        });
    });
    press("delete-automation-0", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Cancel waiting for stretch?"), "{said}");
    assert!(said.contains("Remind me to stretch."), "{said}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store().automations().expect("read").len(), 1);
    press("delete-automation-0", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(store().automations().expect("read"), []);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_item_is_snoozed_and_stale_ones_are_canceled_only_when_confirmed(cx: &mut TestAppContext) {
    use orcxide_core::{ItemChange, ItemStatus};
    let (view, cx, root) = in_the_home_of_scout("bot-stale", cx);
    let store = orcxide_core::Bots::new(root.join("bots")).items();
    let change = ItemChange {
        title: Some("Old news".to_owned()),
        ..ItemChange::default()
    };
    store.add("scout", change, None, 1).expect("added");
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    let status = || store.list().expect("read")[0].status;
    press("bot-banner", cx);
    press("cancel-stale-items", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Cancel 1 stale item?"), "{said}");
    assert!(said.contains("#1 Old news"), "{said}");
    assert!(said.contains("Nothing is deleted."), "{said}");
    // The key that is chosen at the start cancels.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(status(), ItemStatus::Planned);
    press("cancel-stale-items", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(status(), ItemStatus::Canceled);

    let change = ItemChange {
        title: Some("Later".to_owned()),
        ..ItemChange::default()
    };
    store.add("scout", change, None, 1).expect("added");
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    // Stale items are folded away until their group is opened.
    press("group-stale", cx);
    press("item-2", cx);
    press("snooze-tomorrow", cx);
    assert!(
        store
            .list()
            .expect("read")
            .iter()
            .any(|i| i.number == 2 && i.snoozed_until.is_some())
    );
    assert!(cx.debug_bounds("cancel-stale-items").is_none());
    assert!(cx.debug_bounds("item-unsnooze").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn items_are_searched_picked_and_moved_and_wait_on_what_is_typed(cx: &mut TestAppContext) {
    use orcxide_core::{ItemChange, ItemStatus};
    let (view, cx, root) = in_the_home_of_scout("bot-item-moves", cx);
    // All of an open item is in sight.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let store = orcxide_core::Bots::new(root.join("bots")).items();
    for title in ["Alpha", "Beta", "Gamma"] {
        let change = ItemChange {
            title: Some(title.to_owned()),
            status: Some(ItemStatus::InProgress),
            ..ItemChange::default()
        };
        let now = jiff::Timestamp::now().as_second();
        store.add("scout", change, None, now).expect("added");
    }
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    press("bot-banner", cx);
    let of = |number| {
        let all = store.list().expect("read");
        all.into_iter().find(|i| i.number == number).expect("there")
    };
    // The newest is first: picking it and, with Shift, the last picks all between them.
    press("pick-3", cx);
    let place = cx.debug_bounds("pick-1").expect("a box").center();
    cx.simulate_click(place, gpui_kit::Modifiers::shift());
    press("pill-waiting", cx);
    press("wait-set", cx);
    assert_eq!(of(1).status, ItemStatus::InProgress, "nothing to wait on");
    let note = cx.read_entity(&view, |this, _| {
        this.page_here().expect("page").1.list.note.clone()
    });
    cx.update(|window, cx| note.update(cx, |note, cx| note.set_value("CI", window, cx)));
    press("wait-set", cx);
    assert!([1, 2, 3].map(of).iter().all(|i| i.wait == "CI"));
    assert!(cx.debug_bounds("clear-selection").is_none());

    // Canceling several asks first and names them.
    press("pick-1", cx);
    press("pick-2", cx);
    press("pill-canceled", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.starts_with("Cancel 2 items?"), "{said}");
    assert!(
        said.contains("#1 Alpha") && said.contains("#2 Beta"),
        "{said}"
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(of(1).status, ItemStatus::Waiting);
    press("pill-canceled", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(of(2).status, ItemStatus::Canceled);

    // Closed items are folded away until their group is opened.
    assert!(cx.debug_bounds("item-1").is_none());
    press("group-closed", cx);
    assert!(cx.debug_bounds("item-1").is_some());

    let search = cx.read_entity(&view, |this, _| {
        this.page_here().expect("page").1.list.search_field()
    });
    cx.update(|window, cx| search.update(cx, |s, cx| s.set_value("gam", window, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("item-3").is_some());
    assert!(cx.debug_bounds("item-1").is_none());
    cx.update(|window, cx| search.update(cx, |s, cx| s.set_value("", window, cx)));
    cx.run_until_parked();

    // Given to the owner from its view, and attached files go with the comment.
    press("item-3", cx);
    press("assign-you", cx);
    assert!(of(3).assigned_owner);
    let shot = root.join("shot.log");
    std::fs::write(&shot, "l").expect("file");
    cx.update(|_, cx| view.update(cx, |this, cx| this.attach_files(vec![shot], cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("unattach-0").is_some());
    press("item-comment", cx);
    let said = of(3);
    let files = &said.events.last().expect("a comment").files;
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(
        files[0].ends_with("bots.items.files/3/shot.log"),
        "{files:?}"
    );
    assert!(cx.debug_bounds("unattach-0").is_none());

    a_picture_is_pasted_and_words_are_dictated_into_the_comment(&view, &root, cx);

    // A snooze until a chosen time.
    press("snooze-custom", cx);
    press("quarter-on", cx);
    press("snooze-until", cx);
    let until = of(3).snoozed_until.expect("snoozed");
    assert!(until > jiff::Timestamp::now().as_second());
    let _ = std::fs::remove_dir_all(&root);
}

/// The comment box of the open item takes a pasted picture and what is dictated.
fn a_picture_is_pasted_and_words_are_dictated_into_the_comment(
    view: &Entity<Workbench>,
    root: &std::path::Path,
    cx: &mut VisualTestContext,
) {
    let input = cx.read_entity(view, |this, _| {
        this.page_here().expect("page").1.item_input.clone()
    });
    cx.update(|window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(
        &gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"png".to_vec()),
    ));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    assert!(cx.debug_bounds("unattach-0").is_some());
    press("unattach-0", cx);
    assert!(cx.debug_bounds("item-dictate").is_none(), "voice is off");

    let models = root.join("speech");
    let model = crate::speech::model("whisper-tiny").expect("known");
    std::fs::create_dir_all(models.join(model.id)).expect("directory");
    std::fs::write(model.path(&models), "stand-in").expect("write");
    view.update(cx, |this, cx| {
        this.set_speech_models(models.clone());
        this.set_voice(crate::config::VoiceConfig {
            enabled: true,
            model: model.id.to_owned(),
            ..Default::default()
        });
        this.stand_in_for_speech(&["sh", "-c", "printf abcd; exec sleep 30"], |_, _, _| {
            Ok("spoken words".to_owned())
        });
        cx.notify();
    });
    cx.run_until_parked();
    press("item-dictate", cx);
    std::thread::sleep(Duration::from_millis(300));
    press("item-dictate", cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while input.read_with(cx, |input, _| !input.value().contains("spoken words")) {
        assert!(Instant::now() < deadline, "not put into the comment box");
        cx.executor().run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.update(|window, cx| input.update(cx, |input, cx| input.set_value("", window, cx)));
    view.update(cx, |this, cx| {
        this.set_voice(crate::config::VoiceConfig::default());
        cx.notify();
    });
}

#[gpui_kit::test]
fn a_bot_says_after_how_long_its_items_are_stale(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-item-stale-days", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let days = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| this.bots.list[0].settings.stale_days())
    };
    assert_eq!(days(cx), Some(5));
    press("bot-banner", cx);
    press("bot-gear", cx);
    press("bot-stale-4", cx);
    assert_eq!(days(cx), None);
    press("bot-stale-0", cx);
    assert_eq!(days(cx), Some(3));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_bot_looks_around_and_its_owner_starts_or_dismisses_what_it_suggests(cx: &mut TestAppContext) {
    use orcxide_core::{LookEvery, NewSuggestion};
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("bot-look", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let looks = orcxide_core::Bots::new(root.join("bots")).looks();
    let now = orcxide_core::look_now();
    looks
        .change("scout", |look| {
            let run = look.begin(now);
            for title in ["One", "Two", "Three", "Four"] {
                let new = NewSuggestion {
                    title: title.to_owned(),
                    why: "Now.".to_owned(),
                    ask: format!("Do {title}."),
                    link: Some(format!("https://github.com/o/r/pull/{}", title.len())),
                };
                look.suggest(&run, new, now).ok();
            }
            look.end(&run, now, orcxide_core::LookEnd::Done);
            Ok(())
        })
        .expect("seeded");
    let read = || looks.get("scout").expect("read");
    press("bot-banner", cx);
    assert!(cx.debug_bounds("suggestion-2").is_some());
    assert!(cx.debug_bounds("look-row").is_some());
    press("suggestions-head", cx);
    assert!(cx.debug_bounds("suggestion-2").is_none(), "folded");
    assert!(read().folded);
    press("suggestions-head", cx);
    let first = read().open(now)[0].id;
    hover(
        Box::leak(format!("suggestion-{first}").into_boxed_str()),
        cx,
    );
    press(
        Box::leak(format!("look-dismiss-{first}").into_boxed_str()),
        cx,
    );
    assert_eq!(read().open(now).len(), read().suggestions.len() - 1);
    let started = read().open(now)[0].id;
    let start: &'static str = Box::leak(format!("look-start-{started}").into_boxed_str());
    hover(
        Box::leak(format!("suggestion-{started}").into_boxed_str()),
        cx,
    );
    press(start, cx);
    assert!(read().open(now).iter().all(|s| s.id != started));
    // The request is not sent: it waits until the chat takes a paste that stays unsent.
    let typed = std::fs::read_to_string(root.join("typed")).unwrap_or_default();
    assert!(!typed.contains("Do Two."), "{typed}");

    let runs = read().runs.len();
    hover("suggestions-head", cx);
    press("look-now", cx);
    let asked = told(&root, "bot look-guard", cx);
    assert!(asked.contains("--setting-sources"), "{asked}");
    let waited = Instant::now();
    while read().runs.len() == runs || read().runs.last().is_some_and(|run| run.ended.is_none()) {
        assert!(
            waited.elapsed() < Duration::from_secs(20),
            "the look did not end"
        );
        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
    }
    assert_eq!(read().runs.last().expect("a run").error, None);
    // A look that finished and found nothing clears the list.
    assert_eq!(read().open(now), Vec::<&orcxide_core::Suggestion>::new());

    // Two bots look at the same time.
    let store = orcxide_core::Bots::new(root.join("bots"));
    let scout = store.get("scout").expect("bot");
    let other = store.create("Owl", scout.settings.clone()).expect("made");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.start_look(scout, window, cx);
            workbench.start_look(other, window, cx);
            assert_eq!(workbench.bots.looking.len(), 2);
        });
    });
    let waited = Instant::now();
    while cx.read_entity(&view, |workbench, _| !workbench.bots.looking.is_empty()) {
        assert!(
            waited.elapsed() < Duration::from_secs(20),
            "a look did not end"
        );
        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
    }

    press("bot-gear", cx);
    press("look-every-3", cx);
    assert_eq!(read().setting.every, LookEvery::Mornings);
    press("look-weekdays", cx);
    assert!(!read().setting.weekdays_only);
    press("look-on", cx);
    assert!(!read().setting.on);
    superseded_looks_leave_the_list(&view, &root, cx);
    drop(view);
    let _ = std::fs::remove_dir_all(&root);
}

/// The chat of a look that its limit stopped is closed once a later look finished, unless it was gone on in.
fn superseded_looks_leave_the_list(
    view: &Entity<Workbench>,
    root: &std::path::Path,
    cx: &mut VisualTestContext,
) {
    use orcxide_core::{ChatNotes, LookEnd};
    let store = orcxide_core::Bots::new(root.join("bots"));
    let scout = store.get("scout").expect("bot");
    let records = root.join("claude/projects/p");
    std::fs::create_dir_all(&records).expect("directory");
    let now = orcxide_core::look_now();
    store
        .looks()
        .change("scout", |look| {
            look.runs.clear();
            // The record of "gone-on" was written long after its look ended.
            for (chat, ended, end) in [
                ("limited", now, LookEnd::Limited(None)),
                ("gone-on", now - 3600, LookEnd::Limited(None)),
                ("latest", now, LookEnd::Done),
            ] {
                std::fs::write(records.join(format!("{chat}.jsonl")), "{}\n").expect("write");
                let run = look.begin(ended);
                look.kept_as(&run, chat);
                look.end(&run, ended, end);
            }
            Ok(())
        })
        .expect("seeded");
    view.update(cx, |workbench, cx| {
        workbench.session_roots = Some(orcxide_core::Roots::under(root));
        workbench.close_superseded_looks(&scout, cx);
    });
    let notes = ChatNotes::read(&scout.home).expect("notes");
    let closed = ["limited", "gone-on", "latest"].map(|chat| notes.removed(chat));
    assert_eq!(closed, [true, false, false]);
}

#[gpui_kit::test]
fn a_chat_shows_the_cards_of_its_bot_and_they_are_acted_on_there(cx: &mut TestAppContext) {
    use orcxide_core::{BotOffer, BotOffers, ItemChange, ItemStatus};
    let (view, cx, root) = in_the_home_of_scout("bot-cards", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    let store = orcxide_core::Bots::new(root.join("bots"));
    let offer = BotOffer {
        watches: "The open pull requests.".to_owned(),
        at: 1,
        chat: status.clone(),
        name: "nit".to_owned(),
        purpose: "Reviews pull requests.".to_owned(),
        agent: "claude".to_owned(),
        ..BotOffer::default()
    };
    BotOffers::new(&store.get("scout").expect("bot").home)
        .add(offer)
        .expect("offered");
    let change = ItemChange {
        title: Some("Ship".to_owned()),
        status: Some(ItemStatus::NeedsYou),
        questions: vec![orcxide_core::ItemQuestion {
            prompt: "Which day?".to_owned(),
            options: vec![orcxide_core::ItemReply {
                label: "Monday".to_owned(),
                detail: None,
            }],
            ..orcxide_core::ItemQuestion::default()
        }],
        ..ItemChange::default()
    };
    store
        .items()
        .add("scout", change, status, 2)
        .expect("added");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.follow_items(window, cx);
            this.follow_results(window, cx);
        });
    });
    assert!(
        cx.debug_bounds("card-option-1-0-0").is_none(),
        "the card only says what is asked"
    );
    press("card-item-1", cx);
    press("option-0-0", cx);
    let answered = store.items().list().expect("read").remove(0);
    assert_eq!(answered.questions, Vec::<orcxide_core::ItemQuestion>::new());
    assert!(
        answered
            .events
            .iter()
            .any(|event| event.text.contains("Monday"))
    );
    assert_eq!(store.list().len(), 1, "nothing is made before it is said");
    let closed = cx.debug_bounds("offer-1").expect("the card").size.height;
    press("offer-details-1", cx);
    let open = cx.debug_bounds("offer-1").expect("the card").size.height;
    assert!(open > closed, "the details unfold");
    press("offer-create-1", cx);
    let made = store.get("nit").expect("made");
    let soul = std::fs::read_to_string(made.home.join("SOUL.md")).expect("soul");
    assert!(soul.contains("Reviews pull requests."), "{soul}");
    assert!(cx.debug_bounds("offer-1").is_none(), "nothing waits");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
// Here and not with the other tests of the sidebar: keys of a menu read as words to the check of translations.
fn the_menu_of_an_agent_row_marks_copies_and_dismisses(cx: &mut TestAppContext) {
    let scratch = sidebar::Scratch::new("agent-row", &["topic"]);
    let topic = scratch.worktree("topic");
    let (view, cx) = scratch.window(cx);
    sidebar::show(&view, &topic, cx);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            // The lines of the agents, which a "Minimal" card folds.
            this.prefs.card_style = crate::config::CardStyle::Classic;
            let workspaces = this.workspaces.iter_mut();
            for tab in workspaces.flat_map(|w| &mut w.tabs) {
                tab.status = Some(crate::status::Status::Done);
            }
            cx.notify();
        });
    });
    cx.run_until_parked();
    let row = |cx: &mut VisualTestContext| {
        let ids = (0..400).map(|id| &*format!("card-agent-{id}").leak());
        ids.into_iter().find(|id| cx.debug_bounds(id).is_some())
    };
    let shown = row(cx).expect("the row of the agent");
    let unread = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let mut tabs = this.workspaces.iter().flat_map(|w| &w.tabs);
            tabs.any(|tab| tab.unread)
        })
    };
    assert!(!unread(cx));
    // Open, Mark Unread, Copy ID where the terminal is the daemon's, Dismiss agent.
    menu_of(shown, "down down enter", cx);
    assert!(unread(cx));
    menu_of(shown, "up up enter", cx);
    assert!(
        row(cx).is_none(),
        "the menu of the agent, not of the workspace"
    );
}

#[gpui_kit::test]
fn a_bot_is_granted_the_secrets_of_its_project_one_by_one(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-grants", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    let repository = orcxide_core::Repository {
        path: root.join("app"),
        name: "app".to_owned(),
        folder: true,
        settings: orcxide_core::RepositorySettings {
            secrets: vec![orcxide_core::ProjectSecret {
                name: "DEPLOY_KEY".to_owned(),
                source: None,
            }],
            ..orcxide_core::RepositorySettings::default()
        },
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.sidebar.projects.push(orcxide_core::Project {
                repository: repository.clone(),
                worktrees: Vec::new(),
                details: std::collections::BTreeMap::new(),
                problem: None,
                task_folders: std::collections::BTreeMap::default(),
            });
            workbench.open_bot_settings("scout", window, cx);
            workbench.set_of_bot(|bot| bot.project = Some(repository.path.clone()), cx);
        });
    });
    cx.run_until_parked();
    let grants = || {
        let store = orcxide_core::Bots::new(root.join("bots"));
        store.get("scout").expect("scout").settings.secret_grants
    };
    assert_eq!(grants(), [] as [String; 0]);
    press("bot-secret-0", cx);
    assert_eq!(grants(), ["DEPLOY_KEY"]);
    press("bot-secret-0", cx);
    assert_eq!(grants(), [] as [String; 0]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_webhook_is_signed_and_its_key_and_hook_go_only_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-hooks", cx);
    // The page with a hook on it is long.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    let automations = crate::automations::Store::new(root.join("config"));
    view.update(cx, |workbench, _| {
        workbench.set_automations(crate::automations::Store::new(root.join("config")));
    });
    let hook = || automations.automations().expect("read").remove(0);
    let asked = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        view.read_with(cx, |workbench, _| {
            let asked = workbench.confirmation.as_ref().expect("asked");
            asked.title.clone()
        })
    };
    press("bot-banner", cx);
    press("new-automation", cx);
    cx.simulate_input("hook");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_automation_prompt("Look", window, cx);
        });
    });
    press("start-4", cx);
    press("create-automation", cx);
    assert!(cx.debug_bounds("webhooks-card").is_some());
    let first = hook().token.expect("a key");

    // A signature is made at once, and replacing it asks first.
    press("sign-hook-0", cx);
    press("save-secret", cx);
    let secret = hook().signature.expect("signed").secret;
    press("signing-close", cx);
    press("sign-hook-0", cx);
    press("save-secret", cx);
    assert_eq!(asked(&view, cx), "Change signing secret");
    assert_eq!(hook().signature.expect("signed").secret, secret);
    cx.simulate_keystrokes("escape");

    press("rotate-hook-0", cx);
    assert_eq!(asked(&view, cx), "Rotate the key for “hook”?");
    assert_eq!(hook().token.as_ref(), Some(&first));
    // Both long choices leave Cancel inside the dialog, which is as wide as its rows.
    let cancel = cx.debug_bounds("cancel").expect("Cancel");
    let lines = cx.debug_bounds("confirmation-lines").expect("the lines");
    assert!(cancel.left() >= lines.left(), "{cancel:?} {lines:?}");
    press("rotate-keep", cx);
    let rotated = hook();
    assert_ne!(rotated.token.as_ref(), Some(&first));
    assert_eq!(rotated.old_key.expect("kept a day").key, first);

    press("delete-hook-0", cx);
    assert_eq!(asked(&view, cx), "Delete “hook” and its webhook?");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(automations.automations().expect("read").len(), 1);
    press("delete-hook-0", cx);
    press("delete-hook-both", cx);
    assert_eq!(automations.automations().expect("read"), []);
    let _ = std::fs::remove_dir_all(&root);
}

const EDIT_ANSWERS: &str = r#"
"pr view 7 "*) printf '%s' '{"id":"PR_1","title":"Fix it","body":"why","state":"OPEN","url":"https://github.com/o/n/pull/7","headRefOid":"abc","author":{"login":"a"},"labels":[{"name":"old"}],"reviewRequests":[{"login":"r"}],"comments":[{"id":"IC_1","author":{"login":"c"},"createdAt":"2026-01-02T00:00:00Z","body":"hello"}]}';;
"pr diff 7 --repo github.com/o/n") printf 'diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-one\n+two\n';;
"label list --repo github.com/o/n "*) printf '%s' '[{"name":"bug"},{"name":"old"}]';;
"api --hostname github.com repos/o/n/assignees?per_page=100") printf '%s' '[{"login":"a"},{"login":"b"}]';;
"repo view github.com/o/n "*) printf '%s' '{"viewerDefaultMergeMethod":"SQUASH","mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":false}';;
"api --hostname github.com graphql -f query=query"*) printf '%s' '{"data":{"nodes":[{"id":"IC_1","reactionGroups":[{"content":"HEART","viewerHasReacted":true,"reactors":{"totalCount":1}}]}]}}';;
"api --hostname github.com graphql -f query=mutation"*) ;;
"api --hostname github.com --method "*) cat >> given;;
"#;

#[gpui_kit::test]
fn a_project_is_given_source_control_ai_settings_of_its_own(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-ui-own-ai-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(4000.)));
    cx.run_until_parked();
    let user = root.join("config.toml");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.set_settings_files(Some(super::SettingsFiles {
                user: user.clone(),
                managed: root.join("managed.toml"),
            }));
        });
    });
    while view.read_with(cx, |workbench, _| workbench.sidebar.projects.is_empty()) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let projects = super::settings::Section::Projects;
            this.open_settings_at(projects, window, cx);
            this.edit_project(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    let written = || std::fs::read_to_string(&user).unwrap_or_default();
    click_on(cx, "source-ai-off");
    assert!(written().contains("enabled = false"), "{}", written());
    click_on(cx, "draft-on");
    let defaults = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| this.review_defaults(Some(&repository)))
    };
    assert!(defaults(cx).draft);
    click_on(cx, "draft-inherit");
    assert!(!defaults(cx).draft);
    // A recipe of its own is saved, and only given up once that was agreed.
    click_on(cx, "own-recipe-0");
    click_on(cx, "recipe-agent-0-0");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.save_recipe(
                orcxide_core::source_ai::ActionId::ALL[0],
                Some(&repository),
                &orcxide_core::source_ai::Recipe {
                    template: Some("Mine".to_owned()),
                    ..Default::default()
                },
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(written().contains("Mine"), "{}", written());
    click_on(cx, "own-recipe-inherit-0");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(written().contains("Mine"), "{}", written());
    click_on(cx, "own-recipe-inherit-0");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(!written().contains("Mine"), "{}", written());
    let _ = std::fs::remove_dir_all(&root);
}

fn click_on(cx: &mut VisualTestContext, name: &'static str) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, gpui_kit::Modifiers::default());
    cx.run_until_parked();
}

/// Refuse the question that is open, then ask it again with `ask` and agree. Nothing that writes runs before that.
fn refuse_then_agree(
    view: &Entity<Workbench>,
    root: &Path,
    written: &str,
    cx: &mut VisualTestContext,
    ask: impl Fn(&mut VisualTestContext),
) -> String {
    ask(cx);
    let said = asked(view, cx).expect("a question");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!calls(root).contains(written), "{}", calls(root));
    ask(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(calls(root).contains(written), "{}", calls(root));
    said
}

/// Do what `act` does, which is sent without a question, as in Orca.
fn sent_at_once(
    view: &Entity<Workbench>,
    root: &Path,
    written: &str,
    cx: &mut VisualTestContext,
    act: impl Fn(&mut VisualTestContext),
) {
    act(cx);
    assert_eq!(asked(view, cx), None);
    cx.run_until_parked();
    assert!(calls(root).contains(written), "{}", calls(root));
}

#[gpui_kit::test]
fn a_pull_request_is_changed_from_its_page_once_agreed(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "edit-pull", EDIT_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target.clone(), root.clone(), window, cx);
    });
    cx.run_until_parked();
    let read = view.read_with(cx, |this, _| {
        let open = this.review.open.as_ref().expect("shown");
        open.detail.clone().expect("read")
    });
    assert_eq!(read.labels_offered, ["bug", "old"]);
    assert_eq!(read.people, ["a", "b"]);
    assert_eq!(read.reviewers, ["r"]);
    assert_eq!(read.merge_methods, ["SQUASH", "MERGE"]);

    // The reaction of the user is taken back.
    sent_at_once(&view, &root, "removeReaction", cx, |cx| {
        click_on(cx, "reaction-1-0");
    });
    assert!(calls(&root).contains("subjectId=IC_1"));

    // The first label that is offered is not on it, so choosing it puts it on.
    sent_at_once(&view, &root, "--add-label=bug", cx, |cx| {
        click_on(cx, "item-labels");
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
    });
    // The second is on it: what takes it away is asked about.
    let said = refuse_then_agree(&view, &root, "--remove-label=old", cx, |cx| {
        click_on(cx, "item-labels");
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
    });
    assert!(said.contains("Labels removed: old"), "{said}");

    click_on(cx, "item-edit");
    let key = Field::EditBody(target.clone());
    assert_eq!(typed(&view, &key, cx), "why");
    type_into(&view, key, "because", cx);
    let said = refuse_then_agree(&view, &root, "--method PATCH repos/o/n/pulls/7", cx, |cx| {
        click_on(cx, "item-save");
    });
    assert!(said.contains("What it says now is replaced:"), "{said}");
    assert!(said.contains("why") && said.contains("because"), "{said}");

    // A comment on the line that the change adds.
    view.update_in(cx, |this, window, cx| {
        this.show_item_tab(review::Tab::Files, window, cx);
        let added = DiffLinePosition::new("a", DiffSide::Modified, 1);
        this.item_line_clicked(&added, window, cx);
    });
    cx.run_until_parked();
    let again = target.clone();
    type_into(&view, Field::LineComment(target), "rename this", cx);
    let posted = "--method POST repos/o/n/pulls/7/comments";
    sent_at_once(&view, &root, posted, cx, |cx| click_on(cx, "line-send"));
    let given = std::fs::read_to_string(root.join("given")).expect("given");
    assert!(
        given.contains(r#""path":"a","line":1,"side":"RIGHT""#),
        "{given}"
    );

    // The lines that are selected, from the one that goes to the one that comes.
    view.update_in(cx, |this, window, cx| {
        let range = DiffLineRange::new("a", DiffSide::Original, 1, 1);
        let range = range.with_end_side(DiffSide::Modified);
        this.item_range_chosen(&range, window, cx);
    });
    cx.run_until_parked();
    type_into(&view, Field::LineComment(again), "both", cx);
    sent_at_once(&view, &root, posted, cx, |cx| click_on(cx, "line-send"));
    let given = std::fs::read_to_string(root.join("given")).expect("given");
    assert!(
        given.contains(r#""start_line":1,"start_side":"LEFT""#),
        "{given}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

const VIEWED_ANSWERS: &str = r#"
"pr view 7 "*) printf '%s' '{"id":"PR_1","title":"Fix it","state":"OPEN","url":"https://github.com/o/n/pull/7"}';;
"pr diff 7 --repo github.com/o/n") printf 'diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-one\n+two\ndiff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-one\n+two\n';;
*viewerViewedState*) printf '%s' '{"data":{"repository":{"viewedPullRequest":{"files":{"pageInfo":{"hasNextPage":false},"nodes":[{"path":"a","viewerViewedState":"UNVIEWED"},{"path":"b","viewerViewedState":"VIEWED"}]}}}}}';;
*unmarkFileAsViewed*) echo boom >&2; exit 1;;
*markFileAsViewed*) ;;
*) echo '{}';;
"#;

#[gpui_kit::test]
fn a_file_of_a_pull_request_is_marked_as_viewed_and_unmarked_again_when_github_refuses(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "viewed-files", VIEWED_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.show_item_tab(review::Tab::Files, window, cx);
    });
    cx.run_until_parked();
    let marked = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, _| {
            let open = this.review.open.as_ref().expect("shown");
            let marks = &open.detail.as_ref().expect("read").marks;
            marks.values().map(|mark| mark.viewed).collect::<Vec<_>>()
        })
    };
    assert_eq!(marked(cx), [false, true]);
    let folded = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, cx| {
            let changes = &this.review.open.as_ref().expect("shown").changes;
            let view = changes.view.read(cx);
            ["a", "b"].map(|path| view.is_file_collapsed(path))
        })
    };
    assert_eq!(folded(cx), [false, true]);
    // The headers take the width of the view once it was laid out, at the next frame.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    // It is sent without a question, as in Orca.
    sent_at_once(&view, &root, "markFileAsViewed", cx, |cx| {
        click_on(cx, "item-viewed-a");
    });
    assert!(calls(&root).contains("-f pullRequestId=PR_1 -f path=a"));
    assert_eq!(marked(cx), [true, true]);
    assert_eq!(folded(cx), [true, true]);

    // What GitHub refuses is shown as it was.
    click_on(cx, "item-viewed-b");
    assert!(
        calls(&root).contains("unmarkFileAsViewed"),
        "{}",
        calls(&root)
    );
    assert_eq!(marked(cx), [true, true]);
    let said = view.read_with(cx, |this, _| this.review.said.clone());
    assert_eq!(
        said.as_deref(),
        Some("Failed to sync viewed state with GitHub.")
    );
    let _ = std::fs::remove_dir_all(&root);
}

const FILES_ANSWERS: &str = r#"
"pr view 7 "*) printf '%s' '{"id":"PR_1","title":"Fix it","state":"OPEN","url":"https://github.com/o/n/pull/7","baseRefOid":"1111111111111111111111111111111111111111","headRefOid":"2222222222222222222222222222222222222222"}';;
"pr diff 7 --repo github.com/o/n") printf 'diff --git a/src/a.txt b/src/a.txt\n--- a/src/a.txt\n+++ b/src/a.txt\n@@ -9 +9 @@\n-nine\n+  nine\n';;
"api --hostname github.com repos/o/n/compare/"*) printf '%s' '{"merge_base_commit":{"sha":"3333333333333333333333333333333333333333"}}';;
*"contents/src/a.txt?ref=3333333333333333333333333333333333333333") printf 'one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n';;
*"contents/src/a.txt?ref=2222222222222222222222222222222222222222") printf 'one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n  nine\n';;
"api --hostname github.com repos/o/n/pulls/7/comments"*) printf '%s' '[{"id":5,"user":{"login":"c"},"created_at":"2026-01-02T00:00:00Z","body":"why","path":"src/a.txt","line":9}]';;
*) echo '{}';;
"#;

#[gpui_kit::test]
fn the_files_of_a_pull_request_are_read_whole_and_shown_as_chosen(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "pull-files", FILES_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();
    // Nothing of the files is asked for before they are looked at.
    assert!(!calls(&root).contains("compare/"), "{}", calls(&root));
    view.update_in(cx, |this, window, cx| {
        this.show_item_tab(review::Tab::Files, window, cx);
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, _| {
            let open = this.review.open.as_ref().expect("shown");
            open.changes.shown.join("")
        })
    };
    let whole = shown(cx);
    // All of the file is there to unfold, from the commit the pull request started from.
    assert!(whole.contains("\n one\n"), "{whole}");
    assert!(whole.contains("-nine\n+  nine\n"), "{whole}");

    click_on(cx, "pull-split");
    click_on(cx, "pull-unified");
    click_on(cx, "pull-tree-hide");
    assert_eq!(cx.debug_bounds("pull-file-0"), None);
    click_on(cx, "pull-tree-show");
    click_on(cx, "pull-file-0");
    click_on(cx, "pull-reply-0");
    let replying = view.read_with(cx, |this, _| {
        this.review.open.as_ref().expect("shown").replying.clone()
    });
    assert_eq!(replying.map(|(thread, _)| thread), Some(5));
    let _ = std::fs::remove_dir_all(&root);
}

const FILTER_ANSWERS: &str = r#"
"pr list "*) printf '%s' '[{"number":3,"title":"Fix","url":"https://github.com/o/n/pull/3","state":"OPEN","author":{"login":"zed"}}]';;
"issue list "*) printf '%s' '[]';;
"run list "*) printf '%s' '[]';;
"label list "*) printf '%s' '[{"name":"bug"}]';;
"api repos/{owner}/{repo}/assignees?per_page=100") printf '%s' '[{"login":"ann"}]';;
"repo view --json url") printf '%s' '{"url":"https://github.com/o/n"}';;
"api --hostname github.com -X GET search/issues "*) printf '%s' '{"total_count":100}';;
"#;

#[gpui_kit::test]
fn the_tasks_are_narrowed_paged_and_listed_of_several_repositories(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "narrow", FILTER_ANSWERS, cx);
    let file = root.join("tasks-view.json");
    view.update_in(cx, |this, window, cx| {
        this.set_task_view_file(file.clone());
        this.tasks.repository = Some(root.clone());
        this.filter_tasks(|filter| filter.labels = vec!["bug".to_owned()], window, cx);
    });
    cx.run_until_parked();
    assert!(
        calls(&root).contains("--search=is:open label:\"bug\" sort:created-desc"),
        "{}",
        calls(&root)
    );
    // One page: nothing is counted.
    assert!(!calls(&root).contains("search/issues"));

    // The view is kept, and a window that starts with the file has it.
    click_on(cx, "filter-default");
    let kept = std::fs::read_to_string(&file).expect("kept");
    assert!(kept.contains(r#""labels":["bug"]"#), "{kept}");

    view.update_in(cx, |this, window, cx| {
        this.filter_tasks(|filter| filter.labels.clear(), window, cx);
        this.review.filter.page = 1;
        this.ask_page(window, cx);
    });
    cx.run_until_parked();
    // A hundred of each match, in pages of 36.
    assert!(cx.debug_bounds("page-3").is_some() && cx.debug_bounds("page-4").is_none());
    click_on(cx, "page-3");
    view.read_with(cx, |this, _| assert_eq!(this.review.filter.page, 2));

    let repositories = vec![root.join("one"), root.join("two")];
    for one in &repositories {
        std::fs::create_dir_all(one).expect("directory");
    }
    view.update_in(cx, |this, window, cx| {
        this.review.filter.page = 0;
        this.choose_repositories(repositories.clone(), window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        assert_eq!(this.tasks.items.len(), 2);
        assert_eq!(this.shown_target(1).expect("a target").1, repositories[1]);
    });
    let kept = std::fs::read_to_string(&file).expect("kept");
    assert!(
        kept.contains("two") && kept.contains(r#""labels":["bug"]"#),
        "{kept}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_list_of_gitlab_stands_in_orcas_columns(cx: &mut TestAppContext) {
    use crate::github::items::{About, Checks, Item, Kind};
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    view.update(cx, |this, cx| {
        this.tasks.repository = Some(std::env::temp_dir());
        this.tasks.gitlab = true;
        this.tasks.items = vec![Item {
            number: 3,
            title: "Broken".to_owned(),
            url: String::new(),
            kind: Kind::MergeRequest,
            checks: Checks::None,
            done: "",
            about: About::default(),
        }];
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-heading-gitlab").is_some());
    assert!(cx.debug_bounds("task-heading").is_none());
}

const ROW_ANSWERS: &str = r#"
"pr list "*) printf '%s' '[]';;
"issue list "*) printf '%s' '[{"number":4,"title":"Broken","url":"https://github.com/o/n/issues/4","state":"OPEN","author":{"login":"zed"},"assignees":[{"login":"ann"}],"labels":[{"name":"bug","color":"ff0000"}],"updatedAt":"2026-01-02T00:00:00Z"}]';;
"run list "*) printf '%s' '[]';;
"label list "*) printf '%s' '[]';;
"api repos/{owner}/{repo}/assignees?per_page=100") printf '%s' '[{"login":"ann"}]';;
"repo view --json url") printf '%s' '{"url":"https://github.com/o/n"}';;
"issue close "*) ;;
"#;

#[gpui_kit::test]
fn an_issue_says_who_has_it_in_its_row_and_is_closed_from_there(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "rows", ROW_ANSWERS, cx);
    view.update_in(cx, |this, window, cx| {
        this.tasks.repository = Some(root.clone());
        this.filter_tasks(|filter| filter.labels = vec!["bug".to_owned()], window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-heading").is_some());
    assert!(
        cx.debug_bounds("task-assignees-0").is_some(),
        "{}",
        calls(&root)
    );
    press("task-state-0", cx);
    // The first is what the issue is now, and cannot be chosen.
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(calls(&root).contains("issue close"), "{}", calls(&root));

    // "Close as duplicate" opens the page of the issue with its search for the other one.
    press("task-state-0", cx);
    cx.simulate_keystrokes("down down down enter");
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        let open = this.review.open.as_ref().expect("the page of the issue");
        assert!(open.duplicate.is_some());
    });
    let _ = std::fs::remove_dir_all(&root);
}

const MERGE_ROWS: &str = r#"
"pr list "*) printf '%s' '[{"number":7,"title":"Fix it","url":"https://github.com/o/n/pull/7","state":"OPEN","author":{"login":"zed"},"reviewRequests":[{"login":"ann"},{"login":"bo"}],"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","statusCheckRollup":[{"conclusion":"SUCCESS"}]}]';;
"run list "*) printf '%s' '[]';;
"issue list "*) printf '%s' '[]';;
"label list "*) printf '%s' '[]';;
"api repos/{owner}/{repo}/assignees?per_page=100") printf '%s' '[]';;
"repo view --json url") printf '%s' '{"url":"https://github.com/o/n"}';;
"pr view 7 --repo github.com/o/n --json headRefOid"*) printf '%s' '{"headRefOid":"abc"}';;
"#;

#[gpui_kit::test]
fn a_pull_request_is_merged_from_its_column_of_the_list(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "merge-rows", MERGE_ROWS, cx);
    view.update_in(cx, |this, window, cx| {
        this.tasks.repository = Some(root.clone());
        this.filter_tasks(|filter| filter.labels = vec!["bug".to_owned()], window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        let about = &this.tasks.items[0].about;
        assert_eq!(about.standing.status, "CLEAN", "{}", calls(&root));
    });
    assert!(cx.debug_bounds("task-reviewers-0").is_some());
    press("task-merge-0", cx);
    // Auto-merge is not offered for what can be merged now, so the first of the menu is to squash.
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    // Nothing is merged without a yes.
    assert!(!calls(&root).contains("pr merge"), "{}", calls(&root));
    let said = asked(&view, cx).expect("a question");
    let command = "gh pr merge 7 --repo github.com/o/n --squash --match-head-commit=abc";
    assert!(said.contains(command), "{said}");
    let _ = std::fs::remove_dir_all(&root);
}

/// As `GH`, with a column of issue types, a parent issue and what adds items.
const GH_ITEMS: &str = r#"#!/bin/sh
body=$(cat)
case $body in
*viewer*) echo '{"data":{"viewer":{"login":"me","projectsV2":{"nodes":[{"number":1,"title":"Road"}]},"organizations":{"nodes":[]}}}}' ;;
*issueTypes*) echo '{"data":{"repository":{"issueTypes":{"nodes":[{"id":"K1","name":"Bug"},{"id":"K2","name":"Task"}]}}}}' ;;
*updateIssueIssueType*) printf '%s' "$body" > "$0.typed"; echo '{"data":{}}' ;;
*addProjectV2ItemById*) printf '%s' "$body" > "$0.added"; echo '{"data":{}}' ;;
*"resource(url"*) echo '{"data":{"resource":{"id":"C9"}}}' ;;
*"items(first"*) echo '{"data":{"node":{"items":{"totalCount":1,"pageInfo":{"hasNextPage":false},"nodes":[{"id":"I1","type":"ISSUE","content":{"id":"C1","title":"Fix it","number":4,"url":"https://github.com/me/x/issues/4","issueType":{"id":"K1","name":"Bug"},"parent":{"number":2,"title":"Epic","url":"https://github.com/me/x/issues/2"}},"fieldValues":{"nodes":[]}}]}}}}' ;;
*) echo '{"data":{"user":{"projectV2":{"id":"P","title":"Road","url":"https://github.com/users/me/projects/1","views":{"nodes":[{"number":1,"name":"Table","layout":"TABLE_LAYOUT","filter":"","fields":{"nodes":[{"id":"T","name":"Title","dataType":"TITLE"},{"id":"K","name":"Issue type","dataType":"ISSUE_TYPE"},{"id":"U","name":"Parent issue","dataType":"PARENT_ISSUE"}]},"groupByFields":{"nodes":[]},"sortByFields":{"nodes":[]}}]}}}}}' ;;
esac
"#;

#[gpui_kit::test]
fn a_project_is_pinned_its_columns_arranged_and_items_typed_and_added(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-items-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let script = root.join("gh");
    std::fs::write(&script, GH_ITEMS).expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script.display().to_string()];
            workbench.set_project_file(root.join("github-project"));
            workbench.toggle_tasks(window, cx);
        });
    });
    cx.run_until_parked();
    press("mode-projects", cx);
    // Pinned, and still there for a window that reads the file again.
    press("project-pin-0", cx);
    let kept = || std::fs::read_to_string(root.join("github-project.json")).expect("kept");
    assert!(kept().contains(r#""pinned":[{"owner":"me""#), "{}", kept());
    press("project-0", cx);
    assert!(kept().contains(r#""recent":[{"owner":"me""#), "{}", kept());

    // The edge of the title column is dragged to the left.
    let edge = cx.debug_bounds("column-edge-0").expect("an edge");
    let edge = edge.center();
    let to = gpui_kit::point(edge.x - gpui_kit::px(100.), edge.y);
    cx.simulate_mouse_down(
        edge,
        gpui_kit::MouseButton::Left,
        gpui_kit::Modifiers::default(),
    );
    // The first move starts the drag, and the next one is heard by what is dragged over.
    for _ in 0..2 {
        cx.simulate_mouse_move(
            to,
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::default(),
        );
    }
    cx.simulate_mouse_up(
        to,
        gpui_kit::MouseButton::Left,
        gpui_kit::Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        kept().contains(r#""widths":{"https://github.com/users/me/projects/1/views/1":{"T":"#),
        "{}",
        kept()
    );

    // The first column that the menu offers is hidden, which is the one of the type that every view has.
    assert!(cx.debug_bounds("cell-1-1").is_some());
    press("project-columns", cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("cell-1-1").is_none());

    // Another type for the issue, asked about first.
    press("cell-1-2", cx);
    press("project-choice-1", cx);
    let said = asked(&view, cx).expect("a question");
    assert!(said.contains("The type Bug is replaced."), "{said}");
    assert!(!root.join("gh.typed").exists());
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let typed = std::fs::read_to_string(root.join("gh.typed")).expect("typed");
    assert!(
        typed.contains(r#""type":"K2""#) && typed.contains(r#""issue":"C1""#),
        "{typed}"
    );

    // An item is added by its address once that is agreed to.
    press("project-add", cx);
    cx.simulate_input("https://github.com/me/x/issues/9");
    press("project-add-send", cx);
    assert!(asked(&view, cx).is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!root.join("gh.added").exists());
    press("project-add-send", cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let added = std::fs::read_to_string(root.join("gh.added")).expect("added");
    assert!(added.contains(r#""content":"C9""#), "{added}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_the_status_bar_shows_is_chosen_and_the_sidebar_is_tinted(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-status-items-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = workbench(cx);
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.put_setting(
                "appearance.status_bar_ports",
                Some(false.into()),
                window,
                cx,
            );
            workbench.put_setting(
                "appearance.status_bar_resources",
                Some(false.into()),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-bar").is_some());
    assert!(cx.debug_bounds("status-ports").is_none());
    assert!(cx.debug_bounds("status-resources").is_none());
    cx.read_entity(&view, |workbench, _| {
        assert!(workbench.prefs.tint.is_none());
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.put_setting("appearance.status_bar_ports", Some(true.into()), window, cx);
            workbench.put_setting(
                "appearance.sidebar_appearance",
                Some("tinted".into()),
                window,
                cx,
            );
            workbench.put_setting(
                "appearance.sidebar_tint_strength",
                Some(0.9.into()),
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-ports").is_some());
    // A strength over the most counts as the most.
    cx.read_entity(&view, |workbench, _| {
        let (color, strength) = workbench.prefs.tint.expect("tinted");
        assert_eq!(Some(color), orcxide_terminal::Rgb::parse("#18181b"));
        assert!((strength - 0.35).abs() < 1e-6);
    });
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(
        written.contains("sidebar_appearance = \"tinted\""),
        "{written}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn ctrl_tab_goes_along_the_strip_where_that_is_chosen(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.set_tabs(crate::config::TabsConfig {
                ctrl_tab_order: crate::config::TabOrder::Sequential,
                ..Default::default()
            });
        });
    });
    cx.simulate_keystrokes("ctrl-t ctrl-t alt-1");
    assert_eq!(current_tab(&view, cx), 0);
    // By use the third would come, as it was shown before the first.
    cx.simulate_keystrokes("ctrl-tab");
    cx.run_until_parked();
    assert_eq!(current_tab(&view, cx), 1);
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.run_until_parked();
    assert_eq!(current_tab(&view, cx), 2);
}

#[gpui_kit::test]
fn a_file_that_is_looked_at_keeps_its_tab_where_preview_tabs_are_off(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-no-preview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let [a, b] = ["a", "b"].map(|name| {
        let file = root.join(name);
        std::fs::write(&file, "one\n").expect("written");
        file
    });
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_tabs(crate::config::TabsConfig {
                preview_tabs: false,
                ..Default::default()
            });
            workbench.preview_file(&a, window, cx);
            workbench.preview_file(&b, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(file_tabs(&view, cx).len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_the_explorer_and_the_changes_show_is_remembered(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-kept-views-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let (view, cx) = workbench(cx);
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.put_setting("files.show_ignored", Some(false.into()), window, cx);
            workbench.put_setting("source_control.view_mode", Some("tree".into()), window, cx);
        });
    });
    cx.read_entity(&view, |workbench, _| {
        assert!(workbench.prefs.hide_ignored);
        assert_eq!(
            workbench.prefs.source_control.view_mode,
            crate::config::ChangesView::Tree
        );
    });
    let written = std::fs::read_to_string(&user).expect("written");
    let config = crate::config::Config::parse(&written).expect("valid");
    assert!(!config.files.show_ignored);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_font_and_line_height_of_the_terminal_are_set_in_the_window(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-term-font-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let (view, cx) = workbench(cx);
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.put_setting("font.family", Some("Geist".into()), window, cx);
            workbench.put_setting("font.line_height", Some(1.8.into()), window, cx);
        });
    });
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.font.family.as_deref(), Some("Geist"));
        assert!((workbench.font.line_height - 1.8).abs() < 1e-6);
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.put_setting("font.family", None, window, cx);
        });
    });
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.font.family, None);
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_custom_app_icon_is_taken_only_when_it_is_fit_and_removing_it_keeps_the_file(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-own-icon-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let picture = root.join("mine.png");
    image::RgbaImage::new(64, 64).save(&picture).expect("saved");
    let wide = root.join("wide.png");
    image::RgbaImage::new(128, 64).save(&wide).expect("saved");
    let (view, cx) = workbench(cx);
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let user = files.user.clone();
    let chosen = |user: &std::path::Path| {
        let config = crate::config::Config::load_from(Some(user), &user.with_extension("no"));
        let appearance = config.expect("config").appearance;
        (appearance.app_icon, appearance.app_icon_file)
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            super::Workbench::take_app_icon(wide, window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(
            workbench.sidebar.problem(),
            Some("App icons must be square.")
        );
    });
    assert_eq!(chosen(&user).1, "");
    cx.update(|window, cx| {
        view.update(cx, |_, cx| {
            super::Workbench::take_app_icon(picture.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        chosen(&user),
        (
            crate::config::AppIcon::Custom,
            picture.to_string_lossy().into_owned()
        )
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.put_setting("appearance.app_icon", None, window, cx);
            workbench.put_setting("appearance.app_icon_file", None, window, cx);
        });
    });
    assert_eq!(chosen(&user).1, "");
    assert!(picture.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_pet_floats_once_it_is_turned_on_and_takes_only_an_image(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-pet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let text = root.join("notes.txt");
    std::fs::write(&text, "not a picture").expect("written");
    let (view, cx) = workbench(cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("pet").is_none(), "off by default");
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.put_setting("appearance.pet", Some(true.into()), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pet").is_some());
    assert!(cx.debug_bounds("status-pet").is_some());
    cx.update(|_, cx| view.update(cx, |workbench, cx| workbench.take_pet(&text, cx)));
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(
            workbench.sidebar.problem(),
            Some("Pick a PNG, JPEG, GIF, WebP or SVG image.")
        );
        assert_eq!(workbench.kept.view.pet_image, "");
    });
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.arrange_window(|view| view.pet_hidden = true, cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pet").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_theme_of_claude_code_is_replaced_only_once_that_was_agreed_to(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-claude-colors-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("claude");
    std::fs::create_dir_all(&dir).expect("created");
    std::fs::write(dir.join("settings.json"), r#"{"theme":"dark"}"#).expect("written");
    let theme = || std::fs::read_to_string(dir.join("settings.json")).expect("settings");
    let (view, cx) = workbench(cx);
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let claude = dir.clone();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.follow_claude_theme(claude, window, cx);
            let on = Some(true.into());
            workbench.put_setting("terminal.claude_theme_sync", on, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(theme().contains("\"dark\""), "asked first: {}", theme());
    click_selector("claude-theme", cx);
    cx.run_until_parked();
    assert!(theme().contains("custom:orcxide"), "{}", theme());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.put_setting("terminal.claude_theme_sync", None, window, cx);
        });
    });
    assert!(theme().contains("\"dark\""), "{}", theme());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_tool_that_wants_a_sign_in_is_signed_in_to_and_out(cx: &mut TestAppContext) {
    use crate::bot_tool_oauth::{Status, tests as app};

    // The app answers on threads of its own, which the test waits for.
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("bot-sign-in", cx);
    let keyring = app::keyring(&root);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.prefs.keyring.0 = keyring;
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    let (at, state, _) = app::app();
    let field = cx.debug_bounds("add-tool").expect("shown");
    let left = gpui_kit::point(field.left() - gpui_kit::px(60.), field.center().y);
    cx.simulate_click(left, gpui_kit::Modifiers::default());
    cx.simulate_input(&format!("{at}/mcp"));
    press("add-tool", cx);
    let home = root.join("bots/scout");
    let name = crate::bot_tools::read(&home).expect("kept")[0].name.clone();
    let status = || crate::bot_tools::sign_ins(&home).get(&name).copied();
    until(cx, "offered", |_| status() == Some(Status::SignedOut));

    press("sign-in-0", cx);
    until(cx, "no page", |cx| cx.opened_url().is_some());
    let page = cx.opened_url().expect("opened");
    let back =
        std::thread::spawn(move || app::browser(&page, "code=the-code&state=STATE&iss=ISSUER"));
    until(cx, "not signed in", |_| status() == Some(Status::SignedIn));
    assert!(back.join().expect("came back").contains("Signed in"));

    until(cx, "no button", |cx| {
        cx.debug_bounds("sign-out-0").is_some()
    });
    press("sign-out-0", cx);
    let said = asked(&view, cx).expect("asks first");
    assert!(said.contains("Sign out of"), "{said}");
    assert_eq!(status(), Some(Status::SignedIn));
    cx.simulate_keystrokes("tab enter");
    until(cx, "not signed out", |_| {
        status() == Some(Status::SignedOut) && state.lock().expect("app").revoked.len() == 2
    });
    assert_eq!(state.lock().expect("app").revoked, ["r1", "a1"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn resting_on_the_row_of_a_bot_shows_its_card_with_what_needs_the_owner(cx: &mut TestAppContext) {
    use orcxide_core::{ItemChange, ItemStatus};
    let (view, cx, root) = two_bots("bot-hover", cx);
    let items = orcxide_core::Bots::new(root.join("bots")).items();
    let change = ItemChange {
        title: Some("Ship it".to_owned()),
        status: Some(ItemStatus::NeedsYou),
        ..ItemChange::default()
    };
    items.add("scout", change, None, 1).expect("added");
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    cx.run_until_parked();

    let wait = |cx: &mut VisualTestContext, millis| {
        cx.executor().advance_clock(Duration::from_millis(millis));
        cx.run_until_parked();
    };
    let away = gpui_kit::point(gpui_kit::px(900.), gpui_kit::px(600.));
    let leave = |cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(away, None, gpui_kit::Modifiers::default());
        wait(cx, 1000);
    };
    hover("bot-0", cx);
    wait(cx, 300);
    assert!(cx.debug_bounds("bot-card").is_none(), "not at once");
    wait(cx, 300);
    let card = cx.debug_bounds("bot-card").expect("the card");
    let row = cx.debug_bounds("bot-0").expect("the row");
    assert!(card.origin.x >= row.right(), "beside the row");
    assert!(cx.debug_bounds("card-review-1").is_some());
    assert!(cx.debug_bounds("card-items-1").is_some());
    leave(cx);
    assert!(cx.debug_bounds("bot-card").is_none());

    // A press puts it away until the pointer comes again.
    hover("bot-0", cx);
    wait(cx, 600);
    let at = cx.debug_bounds("bot-0").expect("the row").center();
    cx.simulate_mouse_down(
        at,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-card").is_none());
    cx.simulate_keystrokes("escape");
    leave(cx);

    // Review opens the bot with its Home at the side.
    hover("bot-0", cx);
    wait(cx, 600);
    press("card-review-1", cx);
    assert_eq!(active_path(&view, cx), Some(root.join("bots/scout")));
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.side, Some(super::side::Side::BotHome));
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_faces_of_a_folded_section_show_the_card_and_the_menu_of_their_bot(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-faces", cx);
    press("bots-fold", cx);
    assert!(cx.debug_bounds("bot-0").is_none(), "folded");
    let face = cx.debug_bounds("face-rex").expect("a face");
    hover("face-rex", cx);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let card = cx.debug_bounds("bot-card").expect("the card");
    assert!(card.bottom() <= face.top(), "above the face");
    // The next face shows its card without a rest.
    hover("face-scout", cx);
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-card").is_some());

    press("face-scout", cx);
    assert_eq!(active_path(&view, cx), Some(root.join("bots/scout")));
    assert!(cx.debug_bounds("face-scout").is_some(), "still folded");

    // Rename from the menu of a face unfolds the section to the field.
    menu_of("face-scout", "down", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_row_of_a_group_chat_has_its_card_and_is_renamed_muted_and_marked(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-group-row", cx);
    let groups = orcxide_core::Bots::new(root.join("bots")).groups();
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let group = || groups.list().expect("read")[0].clone();

    hover("group-1", cx);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    assert!(cx.debug_bounds("group-card").is_some());

    cx.simulate_mouse_move(
        gpui_kit::point(gpui_kit::px(900.), gpui_kit::px(600.)),
        None,
        gpui_kit::Modifiers::default(),
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    // Open in New Window, Rename, Pin, Move to folder, Manage members, Mark, Mute, Delete group.
    menu_of("group-1", "down down enter", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Release");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(group().name, "Release");

    menu_of("group-1", "down down down down down down down enter", cx);
    assert!(group().muted);
    menu_of("group-1", "down down down down down down down enter", cx);
    assert!(!group().muted);

    let marked = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| this.bots.layout.unread.contains("group:1"))
    };
    menu_of("group-1", "down down down down down down enter", cx);
    assert!(marked(cx));
    press("group-1", cx);
    assert!(!marked(cx), "seen once opened");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_at_narrows_the_palette_to_the_bots(cx: &mut TestAppContext) {
    let (view, cx, _root) = two_bots("palette-bots", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_palette(super::palette::Kind::Jump, window, cx);
        });
    });
    cx.run_until_parked();
    let listed = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.palette_titles())
    };
    cx.simulate_input("@");
    let mut bots = listed(cx);
    bots.sort();
    assert_eq!(bots, ["Rex", "Scout"]);
    assert!(cx.debug_bounds("palette-bots").is_some());
    cx.simulate_input("zzz");
    assert_eq!(listed(cx), ["Search everything for \"@zzz\""]);
    cx.simulate_keystrokes("backspace backspace backspace");
    assert!(cx.debug_bounds("palette-bots").is_some());
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    assert!(cx.debug_bounds("palette-bots").is_none());
}

#[gpui_kit::test]
fn a_group_chat_is_picked_with_bots_and_muted_and_marked_with_them(cx: &mut TestAppContext) {
    let (view, cx, root) = two_bots("bot-group-batch", cx);
    let store = orcxide_core::Bots::new(root.join("bots"));
    menu_item("new-bot", "down down enter", cx);
    press("pick-scout", cx);
    press("pick-rex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let ctrl = gpui_kit::Modifiers {
        control: true,
        ..gpui_kit::Modifiers::default()
    };
    for row in ["bot-0", "group-1"] {
        let at = cx.debug_bounds(row).expect("row").center();
        cx.simulate_click(at, ctrl);
    }
    let picked = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            this.bots.selected.iter().cloned().collect::<Vec<_>>()
        })
    };
    assert_eq!(picked(cx), ["group:1", "scout"]);

    // Open 2 in New Window, Move to folder, Pause, Mark, Mute, Clear, Delete.
    menu_of("group-1", "down down down down down enter", cx);
    assert!(store.groups().list().expect("read")[0].muted);
    assert!(store.get("scout").expect("bot").settings.muted);
    assert!(!store.get("rex").expect("bot").settings.muted);
    assert_eq!(picked(cx), Vec::<String>::new());

    for row in ["bot-0", "group-1"] {
        let at = cx.debug_bounds(row).expect("row").center();
        cx.simulate_click(at, ctrl);
    }
    menu_of("bot-0", "down down down down enter", cx);
    cx.read_entity(&view, |this, _| {
        assert!(this.bots.layout.unread.contains("group:1"));
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_tidy_up_stands_among_the_automations_and_what_turns_itself_off_is_said_in_the_home_chat(
    cx: &mut TestAppContext,
) {
    use orcxide_core::{CardKind, ChatCards};
    let (view, cx, root) = in_the_home_of_scout("bot-turned-off", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let store = orcxide_core::Bots::new(root.join("bots"));
    let tidies = store.tidies();
    press("bot-banner", cx);
    let tidy = cx.debug_bounds("tidy-row").expect("the tidy-up");
    let look = cx.debug_bounds("look-row").expect("the look");
    assert_ne!(tidy.origin.y, look.origin.y);
    hover("tidy-row", cx);
    press("row-tidy-toggle", cx);
    assert!(!tidies.get("scout").expect("read").on);
    let paused = cx.debug_bounds("tidy-row").expect("still listed");
    assert!(
        paused.origin.y > cx.debug_bounds("look-row").expect("the look").origin.y,
        "a paused one is last"
    );
    hover("tidy-row", cx);
    press("row-tidy-toggle", cx);
    assert!(tidies.get("scout").expect("read").on);

    let home = store.get("scout").expect("bot").home;
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.note_in_home_chat(&home, CardKind::LookOff { count: 10 }, cx);
        });
    });
    let kept = ChatCards::new(&home).list().expect("read");
    assert_eq!(kept.len(), 1);
    assert_eq!(Some(&kept[0].chat), status.as_ref(), "in the Home Chat");
    let shown = cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let status = status.as_deref().expect("a chat");
            this.chat_cards(status, cx).len()
        })
    });
    assert_eq!(shown, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_proposed_bot_is_edited_before_it_is_made_and_takes_its_workspaces_over(
    cx: &mut TestAppContext,
) {
    use orcxide_core::{BotOffer, BotOffers, OfferedWorktree};
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("bot-offer-edit", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    let store = orcxide_core::Bots::new(root.join("bots"));
    let home = store.get("scout").expect("bot").home;
    let work = root.join("fix-login");
    std::fs::create_dir_all(&work).expect("a workspace");
    let offer = BotOffer {
        at: 1,
        chat: status,
        name: "nit".to_owned(),
        purpose: "Reviews pull requests.".to_owned(),
        watches: "The open pull requests.".to_owned(),
        agent: "claude".to_owned(),
        worktrees: vec![OfferedWorktree {
            path: work.clone(),
            name: "fix-login".to_owned(),
        }],
        ..BotOffer::default()
    };
    let offers = BotOffers::new(&home);
    offers.add(offer).expect("offered");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.follow_results(window, cx));
    });
    let open = |cx: &mut VisualTestContext| {
        hover("offer-1", cx);
        press("offer-edit-1", cx);
        assert!(cx.debug_bounds("offer-origin").is_some());
        assert!(cx.debug_bounds("offer-takes-over").is_some());
    };
    // Nothing was changed: it closes without a question.
    open(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("offer-origin").is_none());

    open(cx);
    let watches = cx.read_entity(&view, |this, _| {
        this.bots.offer_edit.as_ref().expect("open").lines[0].clone()
    });
    cx.update(|window, cx| {
        watches.update(cx, |line, cx| {
            line.set_value("The release branch.", window, cx);
        });
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("offer-origin").is_none(),
        "the question is shown"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("offer-origin").is_some(), "kept");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.confirm_field(window, cx));
    });
    cx.run_until_parked();
    let made = store.get("nit").expect("made");
    let soul = std::fs::read_to_string(made.home.join("SOUL.md")).expect("soul");
    assert!(soul.contains("- Watches: The release branch."), "{soul}");
    assert_eq!(
        store.handed().read().expect("read").get(&work),
        Some(&made.folder)
    );
    let offer = offers.list().expect("read").remove(0);
    assert_eq!((offer.created, offer.took), (Some(made.folder), 1));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_chat_shows_what_its_agent_saved_as_it_is_now(cx: &mut TestAppContext) {
    use orcxide_core::{CardKind, ChatCards};
    let (view, cx, root) = in_the_home_of_scout("bot-saved-cards", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let automations = crate::automations::Store::new(root.join("config"));
    view.update(cx, |workbench, _| {
        workbench.set_automations(crate::automations::Store::new(root.join("config")));
    });
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    let status = status.expect("a chat");
    let store = orcxide_core::Bots::new(root.join("bots"));
    let home = store.get("scout").expect("bot").home;
    press("bot-banner", cx);
    press("new-automation", cx);
    cx.simulate_input("hook");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_automation_prompt("Look", window, cx);
        });
    });
    press("start-4", cx);
    press("create-automation", cx);
    let hook = automations.automations().expect("read").remove(0);
    assert_eq!(hook.on, Some(crate::github::Trigger::Webhook));
    let mut scheduled = hook;
    scheduled.name = "morning".to_owned();
    scheduled.on = None;
    scheduled.token = None;
    scheduled.schedule = "0 9 * * 1-5".to_owned();
    automations
        .change(|all| {
            all.push(scheduled);
            Ok(())
        })
        .expect("added");
    crate::bot_tool_paste::add(&home, "uvx mcp-server-fetch", None, &[], false).expect("added");

    let cards = ChatCards::new(&home);
    let saved = |name: &str| CardKind::Automation {
        name: name.to_owned(),
        updated: false,
    };
    cards.add(1, status.clone(), saved("hook")).expect("kept");
    cards
        .add(2, status.clone(), saved("morning"))
        .expect("kept");
    let tool = CardKind::Tool {
        bot: "scout".to_owned(),
        name: "fetch".to_owned(),
    };
    cards.add(3, status, tool).expect("kept");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.follow_results(window, cx);
            let bot = this.bots.list[0].clone();
            this.open_home_chat(&bot, window, cx);
            this.toggle_chat(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-webhook-1").is_some(), "its URL");
    press("card-copy-1", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.is_some_and(|url| url.contains("/hooks/hook?key=")));

    press("card-2", cx);
    press("card-edit-2", cx);
    let written = cx.read_entity(&view, |this, cx| {
        let chat = this.chat.as_ref().expect("a chat");
        chat.composer.input.read(cx).value().to_string()
    });
    assert_eq!(written, "Change “morning” so that ");
    press("card-switch-2", cx);
    let paused = |name: &str| {
        let all = automations.automations().expect("read");
        all.iter().any(|a| a.name == name && a.paused)
    };
    assert!(paused("morning"));
    automations
        .change(|all| {
            all.retain(|a| a.name != "morning");
            Ok(())
        })
        .expect("removed");
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-switch-2").is_none(), "deleted");

    press("card-remove-3", cx);
    assert_eq!(crate::bot_tools::read(&home).expect("read").len(), 1);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(crate::bot_tools::read(&home).expect("read"), []);
    assert!(cx.debug_bounds("card-remove-3").is_none(), "removed");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_turn_that_changed_the_memory_says_so_in_its_chat(cx: &mut TestAppContext) {
    use orcxide_core::{CardKind, ChatCards};
    let (view, cx, root) = in_the_home_of_scout("bot-memory-card", cx);
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    let status = status.expect("a chat");
    let store = orcxide_core::Bots::new(root.join("bots"));
    let home = store.get("scout").expect("bot").home;
    let turn = |told: &str, cx: &mut VisualTestContext| {
        std::fs::write(&status, told).expect("told");
        cx.update(|window, cx| view.update(cx, |this, cx| this.read_statuses(window, cx)));
        cx.run_until_parked();
    };
    turn("working", cx);
    let memory = orcxide_core::read_memory(&home).expect("read");
    std::fs::write(home.join("MEMORY.md"), format!("{memory}\n- Likes tea\n")).expect("written");
    turn("waiting", cx);
    let cards = ChatCards::new(&home);
    assert_eq!(cards.list().expect("read"), [], "the turn goes on");
    turn("done", cx);
    let kept = cards.list().expect("read");
    assert_eq!(
        kept[0].card,
        CardKind::Memory {
            added: vec!["Likes tea".to_owned()],
            removed: Vec::new(),
            topics: Vec::new(),
            other: false,
        }
    );
    assert_eq!(kept[0].chat, status);
    turn("working", cx);
    turn("done", cx);
    assert_eq!(cards.list().expect("read").len(), 1, "nothing changed");
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_chat(window, cx)));
    cx.run_until_parked();
    press("card-1", cx);
    press("card-memory-1", cx);
    cx.run_until_parked();
    assert!(cx.read_entity(&view, |this, _| {
        this.page_here()
            .is_some_and(|(_, page)| page.view == super::bot_page::PageView::Memory)
    }));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_plan_of_an_import_is_answered_from_its_card(cx: &mut TestAppContext) {
    use orcxide_core::{CardKind, ChatCards, ImportPlan, PlanItem};
    let (view, cx, root) = in_the_home_of_scout("bot-import-card", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    let status = status.expect("a chat");
    let store = orcxide_core::Bots::new(root.join("bots"));
    let home = store.get("scout").expect("bot").home;
    let item = |group: &str, what: &str| PlanItem {
        group: group.to_owned(),
        what: what.to_owned(),
        to: None,
        why: "so".to_owned(),
    };
    let plan = ImportPlan {
        app: "OpenClaw".to_owned(),
        name: "Molty".to_owned(),
        again: false,
        items: vec![item("comes", "Soul"), item("comes", "Notes")],
    };
    let cards = ChatCards::new(&home);
    cards
        .add(1, status.clone(), CardKind::ImportPlan(plan))
        .expect("kept");
    std::fs::write(&status, "done").expect("told");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.follow_results(window, cx);
            this.toggle_chat(window, cx);
        });
    });
    cx.run_until_parked();
    press("card-not-now-1", cx);
    let kept = || cards.list().expect("read").remove(0);
    assert!(kept().dismissed);
    assert!(cx.debug_bounds("card-not-now-1").is_none());
    press("card-tick-1-1", cx);
    press("card-import-1", cx);
    assert_eq!(kept().sent, Some(vec![0]));
    assert!(cx.debug_bounds("card-import-1").is_none(), "asked");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_card_that_connects_github_opens_its_page_and_turns_connected(cx: &mut TestAppContext) {
    use orcxide_core::{CardKind, ChatCards};
    let (view, cx, root) = in_the_home_of_scout("bot-connector-card", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let status = cx.read_entity(&view, |this, _| {
        this.tab().and_then(|tab| tab.status_file.clone())
    });
    let status = status.expect("a chat");
    let store = orcxide_core::Bots::new(root.join("bots"));
    let home = store.get("scout").expect("bot").home;
    let card = CardKind::Connector {
        service: "github".to_owned(),
        workspace: None,
    };
    ChatCards::new(&home).add(1, status, card).expect("kept");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.follow_results(window, cx);
            this.toggle_chat(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-not-now-1").is_some());
    press("card-connect-1", cx);
    cx.run_until_parked();
    assert!(cx.read_entity(&view, |this, _| {
        this.page_here()
            .is_some_and(|(_, page)| page.view == super::bot_page::PageView::GitHub)
    }));
    crate::cli::bot::github::set(&store, "scout", "watch", Some("o/r")).expect("watched");
    crate::cli::bot::github::set(&store, "scout", "on", None).expect("on");
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-not-now-1").is_none(), "connected");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_view_of_the_past_sessions_hides_the_empty_and_the_sub_agents_are_listed(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
        super::bind_dashboard_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-past-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(project.join("told/subagents")).expect("directory");
    let cwd = serde_json::to_string(&root).expect("path");
    let write = |name: &str, lines: String| {
        std::fs::write(project.join(name), lines).expect("write");
    };
    write(
        "told.jsonl",
        format!("{{\"type\":\"user\",\"cwd\":{cwd},\"message\":{{\"content\":\"look\"}}}}\n"),
    );
    write(
        "told/subagents/agent-a.meta.json",
        "{\"toolUseId\":\"t1\",\"agentType\":\"Explore\",\"description\":\"Survey\"}".to_owned(),
    );
    write(
        "told/subagents/agent-a.jsonl",
        "{\"type\":\"user\",\"isSidechain\":true,\"message\":{\"content\":\"Look around\"}}\n"
            .to_owned(),
    );
    // Named and nothing said in it.
    write(
        "bare.jsonl",
        format!(
            "{{\"type\":\"user\",\"cwd\":{cwd},\"message\":{{\"content\":\"\"}}}}\n{{\"type\":\"custom-title\",\"customTitle\":\"Bare\"}}\n"
        ),
    );
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.toggle_side(super::side::Side::Sessions, window, cx);
        });
    });
    wait_for_rows(&view, cx, 2);
    let choose = |choice: &'static str, cx: &mut VisualTestContext| {
        press("view-options", cx);
        press(choice, cx);
        press("view-options", cx);
    };
    choose("hide-empty", cx);
    wait_for_rows(&view, cx, 1);
    choose("reset-view", cx);
    wait_for_rows(&view, cx, 2);
    choose("agent-claude", cx);
    wait_for_rows(&view, cx, 0);
    choose("agents-all", cx);
    wait_for_rows(&view, cx, 2);
    choose("hide-empty", cx);
    wait_for_rows(&view, cx, 1);
    press("past-turns-0", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("subagent-0").is_some());
    assert!(cx.debug_bounds("view-log-0").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_settings_of_orchestration_say_which_agents_have_the_skill_and_install_it(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-coverage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    crate::stand_in::write(bin.join("claude"), "#!/bin/sh\n");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.skill_roots = Some(orcxide_core::SkillRoots {
                claude: root.join("claude"),
                codex: root.join("codex"),
                shared: root.join("shared"),
                others: Vec::new(),
            });
            this.agent_path = Some(bin.clone().into_os_string());
            this.set_settings_files(Some(SettingsFiles {
                user: root.join("config/config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.open_settings_at(Section::Orchestration, window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("coverage-claude-Missing").is_some());
    press("orchestration-copy-command", cx);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some("orcxide skills install --skill orchestration")
    );
    press("orchestration-install", cx);
    assert!(root.join("claude/orchestration/SKILL.md").is_file());
    // Once every agent has it, no agent is picked out.
    assert!(cx.debug_bounds("coverage-claude-Missing").is_none());
    assert!(cx.debug_bounds("orchestration-example-4").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_row_of_the_search_gives_its_path_and_a_match_its_line(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-search-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.workspaces[this.active].path = Some(root.clone());
            this.toggle_search(window, cx);
            let shown = this.search.as_mut().expect("opened");
            shown.hits = vec![orcxide_core::Hit {
                path: "src/a.rs".to_owned(),
                line: 7,
                column: 1,
                text: "needle".to_owned(),
                found: 0..6,
            }];
            cx.notify();
        });
    });
    let copied = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|item| item.text());
    menu_of("result-0", "down enter", cx);
    assert_eq!(copied(cx).as_deref(), Some("src/a.rs"));
    menu_of("result-1", "down enter", cx);
    assert_eq!(copied(cx).as_deref(), Some("src/a.rs#L7"));
    let _ = std::fs::remove_dir_all(&root);
}

const DUPLICATE_ANSWERS: &str = r#"
"issue view 3 "*) printf '%s' '{"id":"I_3","title":"Same","state":"OPEN","url":"https://github.com/o/n/issues/3"}';;
"issue close 3 --repo github.com/o/n --duplicate-of 9") echo 'unknown flag: --duplicate-of' >&2; exit 1;;
*"duplicate: issue"*) printf '%s' '{"data":{"repository":{"issue":{"id":"I_3"},"duplicate":{"id":"I_9"}}}}';;
*closeIssue*) echo '{}';;
"api "*) echo '{}';;
"#;

#[gpui_kit::test]
fn an_issue_is_closed_as_a_duplicate_of_another(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "duplicate-issue", DUPLICATE_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/issues/3").expect("an issue");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();

    // What is not the number of another issue is said, and nothing is asked.
    click_on(cx, "item-close-duplicate");
    cx.simulate_input("3");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(asked(&view, cx), None);
    let wrong = view.read_with(cx, |this, _| {
        let open = this.review.open.as_ref().expect("shown");
        open.duplicate.and_then(|picker| picker.wrong)
    });
    assert_eq!(wrong, Some("Choose a different issue."));
    click_on(cx, "duplicate-back");

    // An issue is closed without a question, as in Orca. An old `gh` has no flag for it, so the mutation is run.
    sent_at_once(&view, &root, "duplicateIssueId=I_9", cx, |cx| {
        click_on(cx, "item-close-duplicate");
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("9");
        cx.run_until_parked();
        click_on(cx, "duplicate-number-0");
    });
    assert!(
        calls(&root).contains("--duplicate-of 9"),
        "{}",
        calls(&root)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_new_window_brings_back_the_messages_that_wait(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let path = std::env::temp_dir().join(format!("orcxide-ui-queue-{}", std::process::id()));
    let directory = RuntimeDirectory::new(path);
    let served = directory.clone();
    let places = Places {
        registry: directory.path().join("registry.json"),
        worktrees: directory.path().join("workspaces"),
    };
    let daemon = std::thread::spawn(move || orcxide_daemon::serve(&served, places));
    let waiting = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        cx.read_entity(view, |workbench, _| {
            let pane = workbench.workspace().tabs[0].active;
            workbench.sidebar.queued.get(&pane).cloned()
        })
    };
    {
        let (view, cx) = connected(&directory, first);
        cx.run_until_parked();
        cx.update(|_, cx| {
            view.update(cx, |workbench, _| {
                let pane = workbench.workspace().tabs[0].active;
                let queue = workbench.sidebar.queued.entry(pane).or_default();
                queue.put_back("claude", "later".to_owned());
                workbench.remember();
            });
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    let (view, cx) = connected(&directory, second);
    let kept = waiting(&view, cx).expect("still waiting");
    assert_eq!(kept.messages, ["later"]);
    assert_eq!(kept.kind, "claude");
    assert!(kept.paused);
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(directory.path());
}

#[gpui_kit::test]
fn chosen_elements_make_one_annotation_that_is_kept_until_an_agent_has_it(cx: &mut TestAppContext) {
    use crate::design::{Picked, tests::BUTTON};

    let (view, cx) = workbench(cx);
    let first = Picked::read(BUTTON).expect("read");
    let mut second = first.clone();
    second.target.selector = "a.stop".to_owned();
    view.update_in(cx, |this, window, cx| {
        this.toggle_annotating(window, cx);
        this.browser.selecting.toggle(first);
        this.browser.selecting.toggle(second);
        this.copy_selection(false, cx);
        this.annotate_selection(window, cx);
        assert_eq!(this.browser.selecting.selected, []);
        let card = this.browser.annotations.card.as_ref().expect("card");
        card.comment.clone().update(cx, |input, cx| {
            input.set_value("Line them up", window, cx);
        });
        this.keep_annotation(window, cx);
        let shown = this.browser.shown.clone();
        assert_eq!(this.browser.annotations.notes[&shown][0].more.len(), 1);

        // Nothing is dropped for an agent that is not there, or for a prompt that was not ours.
        this.send_annotations(u64::MAX, window, cx);
        this.prompt_entered("something else", window, cx);
        assert_eq!(this.browser.annotations.notes[&shown].len(), 1);
        assert_eq!(
            this.browser.said.as_deref(),
            Some("Terminal is no longer available")
        );
    });
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    let copied = copied.expect("copied");
    assert!(
        copied.starts_with("Attached browser context (2 elements)"),
        "{copied}"
    );
}

#[gpui_kit::test]
fn a_drawing_that_is_left_can_be_had_back(cx: &mut TestAppContext) {
    use crate::design::markup::{COLORS, Tool};

    let (view, cx) = workbench(cx);
    view.update_in(cx, |this, window, cx| {
        // One with nothing on it is not worth keeping.
        this.freeze_for_test();
        this.discard_markup(window, cx);
        assert!(this.browser.marking.discarded.is_none());

        let drawing = this.freeze_for_test();
        drawing.press(Tool::Pen, COLORS[0], 4., (1., 1.));
        drawing.release();
        this.discard_markup(window, cx);
        assert!(this.browser.marking.open.is_none());
        this.restore_markup(window, cx);
        let open = this.browser.marking.open.as_ref().expect("restored");
        assert_eq!(open.drawing.seen().len(), 1);
    });
}

const TIMELINE_ANSWERS: &str = r#"
"issue view 3 "*) printf '%s' '{"id":"I_3","title":"Same","state":"CLOSED","url":"https://github.com/o/n/issues/3","comments":[{"id":"C_1","author":{"login":"bea"},"createdAt":"2026-01-02T00:00:00Z","body":"Yes."}]}';;
*"issues/3/timeline"*) printf '%s' '[{"event":"assigned","node_id":"A_1","created_at":"2026-01-01T00:00:00Z","actor":{"login":"ann"},"assignee":{"login":"bea"}},{"event":"closed","node_id":"CE_1","created_at":"2026-01-03T00:00:00Z","actor":{"login":"ann"}}]';;
*timelineItems*) printf '%s' '{"data":{"repository":{"issue":{"timelineItems":{"nodes":[{"id":"CE_1","stateReason":"COMPLETED","closer":{"number":7,"title":"Do it","url":"https://github.com/o/n/pull/7"}}]}}}}}';;
"api "*) echo '{}';;
"#;

#[gpui_kit::test]
fn the_page_of_an_issue_tells_what_happened_among_what_was_said(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "issue-timeline", TIMELINE_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/issues/3").expect("an issue");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();

    let (events, said) = view.read_with(cx, |this, _| {
        let open = this.review.open.as_ref().expect("shown");
        let detail = open.detail.as_ref().expect("read");
        (detail.events.len(), detail.entries.len())
    });
    assert_eq!((events, said), (2, 1));
    // Each stands at its time: the comment between the two events.
    let top = |cx: &mut VisualTestContext, part: &'static str| {
        cx.debug_bounds(part).expect("shown").top()
    };
    let assigned = top(cx, "item-activity-0");
    let comment = top(cx, "item-entry-box-0");
    let closed = top(cx, "item-activity-1");
    assert!(assigned < comment && comment < closed);
    let _ = std::fs::remove_dir_all(&root);
}

const STRIP_ANSWERS: &str = r#"
"pr view 7 "*) printf '%s' '{"id":"PR_7","title":"Greet","state":"OPEN","url":"https://github.com/o/n/pull/7","baseRefName":"main","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","headRefOid":"abc","statusCheckRollup":[{"name":"build","conclusion":"SUCCESS"}]}';;
"pr diff 7 "*) printf '';;
*"reactionGroups"*) echo '{}';;
*graphql*) printf '%s' '{"data":{"repository":{"squashMergeAllowed":true,"mergeCommitAllowed":false,"rebaseMergeAllowed":false,"viewerPermission":"WRITE"}}}';;
"repo view "*) echo '{}';;
"api "*) echo '[]';;
"#;

#[gpui_kit::test]
fn the_strip_of_a_pull_request_says_where_it_stands_and_offers_the_merge(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let root = stand_in(&view, "strip-pull", STRIP_ANSWERS, cx);
    let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
    view.update_in(cx, |this, window, cx| {
        this.open_item(target, root.clone(), window, cx);
    });
    cx.run_until_parked();

    let detail = view.read_with(cx, |this, _| {
        let open = this.review.open.as_ref().expect("shown");
        open.detail.clone().expect("read")
    });
    assert_eq!(detail.broken, 0);
    assert_eq!(detail.standing.status, "CLEAN");
    assert_eq!(detail.merge_methods, ["SQUASH"]);
    assert!(cx.debug_bounds("item-strip").is_some());
    // Merging is asked about first.
    click_on(cx, "item-merge");
    cx.run_until_parked();
    assert!(asked(&view, cx).is_some(), "{}", calls(&root));
    assert!(!calls(&root).contains("pr merge"), "{}", calls(&root));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_tabs_of_the_right_sidebar_are_dragged_and_stand_beside_the_panel(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton};
    let (view, cx) = workbench(cx);
    view.update_in(cx, |this, window, cx| {
        this.toggle_side(super::side::Side::Ports, window, cx);
    });
    cx.run_until_parked();
    let at =
        |cx: &mut VisualTestContext, id: &'static str| cx.debug_bounds(id).expect("a tab").center();
    let (files, ports) = (at(cx, "side-files"), at(cx, "side-ports"));
    assert!(files.x < ports.x);

    cx.simulate_mouse_down(ports, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(files, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(files, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(at(cx, "side-ports").x < at(cx, "side-files").x);

    view.update(cx, |this, cx| {
        this.arrange_window(|view| view.side_bar = super::side::BarPosition::Side, cx);
    });
    cx.run_until_parked();
    let (files, ports) = (at(cx, "side-files"), at(cx, "side-ports"));
    assert!(
        ports.y < files.y && ports.x == files.x,
        "{ports:?} {files:?}"
    );
    assert!(ports.x > at(cx, "ports-panel").x);
}

#[gpui_kit::test]
fn the_list_of_jira_is_searched_narrowed_and_keeps_named_filters(cx: &mut TestAppContext) {
    const PROJECTS: &str = r#"{"values":[{"id":"10","key":"AB","name":"Alpha"}]}"#;
    const ISSUES: &str = r#"{"issues":[{"key":"AB-1","fields":{"summary":"Fix it",
        "status":{"name":"To Do","statusCategory":{"key":"new"}}}}]}"#;
    let (view, cx) = workbench(cx);
    let (url, served) =
        crate::github::trackers::tests::answering(&[PROJECTS, ISSUES, ISSUES, ISSUES]);
    view.update_in(cx, |this, _, _| {
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url.clone()),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
    });
    let settle = |cx: &mut VisualTestContext, shown: &dyn Fn(&Workbench) -> bool| {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |this, _| shown(this)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing came");
    };
    cx.dispatch_action(super::ShowTasks);
    settle(cx, &|this| this.tasks.tickets.len() == 1);
    view.read_with(cx, |this, _| {
        assert_eq!(this.review.jira.statuses, ["To Do"]);
    });
    view.update_in(cx, |this, window, cx| {
        this.tasks.tickets.clear();
        this.search_jira("project = AB", window, cx);
    });
    settle(cx, &|this| this.tasks.tickets.len() == 1);
    // What is searched for is given a name, and applied again.
    view.update_in(cx, |this, window, cx| {
        this.edit_saved_filter(None, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("Mine");
    view.update_in(cx, Workbench::save_filter);
    let id = view.read_with(cx, |this, _| {
        assert_eq!(this.review.jira.kept.saved[0].name, "Mine");
        assert_eq!(this.review.jira.kept.saved[0].jql, "project = AB");
        this.review.jira.kept.saved[0].id.clone()
    });
    view.update_in(cx, |this, window, cx| {
        this.tasks.tickets.clear();
        this.apply_saved_filter(&id, window, cx);
    });
    settle(cx, &|this| this.tasks.tickets.len() == 1);
    // Deleting it asks first, and keeps it until that is answered.
    view.update_in(cx, |this, window, cx| {
        this.ask_to_delete_filter(id.clone(), window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        let asked = this.confirmation.as_ref().expect("asked");
        assert!(asked.title.contains("Mine"), "{}", asked.title);
        assert_eq!(this.review.jira.kept.saved.len(), 1);
    });
    let asked = served.join().expect("served");
    assert!(
        asked[1].contains(r#""jql":"assignee = currentUser()"#),
        "{}",
        asked[1]
    );
    for asked in &asked[2..4] {
        assert!(asked.contains(r#""jql":"project = AB""#), "{asked}");
    }
}

#[gpui_kit::test]
fn a_card_of_the_board_of_jira_is_moved_by_the_change_that_leads_to_the_column(
    cx: &mut TestAppContext,
) {
    const PROJECTS: &str = r#"{"values":[{"id":"10","key":"AB","name":"Alpha"}]}"#;
    const ISSUES: &str = r#"{"issues":[{"key":"AB-1","fields":{"summary":"Fix it",
        "status":{"id":"1","name":"To Do","statusCategory":{"key":"new"}}}}]}"#;
    const BOARDS: &str = r#"{"values":[{"id":7}],"total":1}"#;
    const COLUMNS: &str = r#"{"columnConfig":{"columns":[{"name":"To Do","statuses":[{"id":"1"}]},
        {"name":"Done","statuses":[{"id":"9"}]}]}}"#;
    const TRANSITIONS: &str = r#"{"transitions":[{"id":"31","name":"Finish",
        "to":{"id":"9","name":"Done"}}]}"#;
    let (view, cx) = workbench(cx);
    let (url, served) = crate::github::trackers::tests::answering(&[
        PROJECTS,
        ISSUES,
        BOARDS,
        COLUMNS,
        TRANSITIONS,
        "",
        ISSUES,
    ]);
    view.update_in(cx, |this, _, _| {
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url.clone()),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
        this.review.jira.kept.board = true;
    });
    let settle = |cx: &mut VisualTestContext, shown: &dyn Fn(&Workbench) -> bool| {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |this, _| shown(this)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing came");
    };
    cx.dispatch_action(super::ShowTasks);
    settle(cx, &|this| {
        this.jira_sections().len() == 2 && this.tasks.tickets.len() == 1
    });
    assert!(cx.debug_bounds("jira-card-AB-1").is_some());
    assert!(cx.debug_bounds("jira-lane-1").is_some());
    let done = view.read_with(cx, |this, _| this.jira_sections()[1].key.clone());
    view.update_in(cx, |this, window, cx| {
        this.drop_jira_card("AB-1", &done, window, cx);
    });
    settle(cx, &|this| this.review.jira.moving.is_none());
    // A column is also moved with the arrow keys, from its title.
    let first = view.read_with(cx, |this, _| this.jira_sections()[0].key.clone());
    let title = cx.debug_bounds("jira-lane-title-0").expect("a title");
    cx.simulate_click(title.center(), gpui_kit::Modifiers::default());
    cx.simulate_keystrokes("right");
    view.read_with(cx, |this, _| assert_eq!(this.jira_sections()[1].key, first));
    cx.simulate_keystrokes("left");
    view.read_with(cx, |this, _| assert_eq!(this.jira_sections()[0].key, first));
    let asked = served.join().expect("served");
    assert!(
        asked[5].starts_with("POST /rest/api/3/issue/AB-1/transitions"),
        "{}",
        asked[5]
    );
    assert!(
        asked[5].contains(r#""transition":{"id":"31"}"#),
        "{}",
        asked[5]
    );
}

#[gpui_kit::test]
fn a_person_that_a_change_of_status_requires_is_not_collected_as_in_orca(cx: &mut TestAppContext) {
    const PROJECTS: &str = r#"{"values":[{"id":"10","key":"AB","name":"Alpha"}]}"#;
    const ISSUES: &str = r#"{"issues":[{"key":"AB-1","fields":{"summary":"Fix it",
        "status":{"id":"1","name":"To Do","statusCategory":{"key":"new"}}}}]}"#;
    const BOARDS: &str = r#"{"values":[{"id":7}],"total":1}"#;
    const COLUMNS: &str = r#"{"columnConfig":{"columns":[{"name":"To Do","statuses":[{"id":"1"}]},
        {"name":"Done","statuses":[{"id":"9"}]}]}}"#;
    const TRANSITIONS: &str = r#"{"transitions":[{"id":"31","name":"Finish",
        "to":{"id":"9","name":"Done"},"fields":{"c1":{"required":true,"name":"Reviewer",
        "schema":{"type":"user"}}}}]}"#;
    let (view, cx) = workbench(cx);
    let (url, served) = crate::github::trackers::tests::answering(&[
        PROJECTS,
        ISSUES,
        BOARDS,
        COLUMNS,
        TRANSITIONS,
    ]);
    view.update_in(cx, |this, _, _| {
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url.clone()),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
        this.review.jira.kept.board = true;
    });
    let settle = |cx: &mut VisualTestContext, shown: &dyn Fn(&Workbench) -> bool| {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |this, _| shown(this)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing came");
    };
    cx.dispatch_action(super::ShowTasks);
    settle(cx, &|this| {
        this.jira_sections().len() == 2 && this.tasks.tickets.len() == 1
    });
    let done = view.read_with(cx, |this, _| this.jira_sections()[1].key.clone());
    view.update_in(cx, |this, window, cx| {
        this.drop_jira_card("AB-1", &done, window, cx);
    });
    settle(cx, &|this| {
        this.review
            .jira
            .moving
            .as_ref()
            .is_some_and(|one| one.offered.is_some())
    });
    view.read_with(cx, |this, _| {
        let moving = this.review.jira.moving.as_ref().expect("asked");
        let offered = &moving.offered.as_ref().expect("read")[0];
        assert_eq!(offered.required.len(), 0);
        assert_eq!(offered.unsupported, ["Reviewer"]);
    });
    cx.run_until_parked();
    // Nothing to fill in and nothing to send.
    assert!(cx.debug_bounds("jira-move-send").is_none());
    let asked = served.join().expect("served");
    // The search is a POST; the change itself would be one to the transitions of the issue.
    assert!(
        !(asked.iter()).any(|one| one.starts_with("POST /rest/api/3/issue/")),
        "{asked:?}"
    );
}

#[gpui_kit::test]
fn a_project_and_a_view_of_linear_list_what_is_in_them(cx: &mut TestAppContext) {
    const NONE: &str = r#"{"data":{"viewer":{"assignedIssues":{"nodes":[]}}}}"#;
    const PROJECTS: &str = r#"{"data":{"projects":{"nodes":[{"id":"p1","name":"Launch",
        "url":"https://linear.app/x/project/p1","status":{"name":"Planned"}}]}}}"#;
    const OF_PROJECT: &str = r#"{"data":{"project":{"issues":{"nodes":[{"identifier":"EN-1",
        "title":"Ship","url":"https://linear.app/x/issue/EN-1","state":{"name":"Todo"}}]}}}}"#;
    const VIEWS: &str = r#"{"data":{"customViews":{"nodes":[{"id":"v1","name":"Mine",
        "modelName":"Issue"},{"id":"v2","name":"Other","modelName":"Initiative"}]}}}"#;
    const OF_VIEW: &str = r#"{"data":{"customView":{"issues":{"nodes":[{"identifier":"EN-2",
        "title":"Fix","url":"https://linear.app/x/issue/EN-2","state":{"name":"Todo"}}]}}}}"#;
    const OVERVIEW: &str = r#"{"data":{"project":{"id":"p1","name":"Launch"}}}"#;
    let (view, cx) = workbench(cx);
    let (url, served) = crate::github::trackers::tests::answering(&[
        NONE, PROJECTS, OVERVIEW, OF_PROJECT, VIEWS, OF_VIEW,
    ]);
    view.update_in(cx, |this, _, _| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url.clone()),
        ];
    });
    let settle = |cx: &mut VisualTestContext, shown: &dyn Fn(&Workbench) -> bool| {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |this, _| shown(this)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing came");
    };
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    let keys = |this: &Workbench| -> Vec<String> {
        this.tasks
            .tickets
            .iter()
            .map(|one| one.key.clone())
            .collect()
    };
    view.update_in(cx, |this, window, cx| {
        this.show_linear(super::tasks::linear::Mode::Projects, window, cx);
    });
    settle(cx, &|this| this.review.linear.projects.is_some());
    let project = view.read_with(cx, |this, _| {
        this.review.linear.projects.as_ref().expect("read")[0].clone()
    });
    assert_eq!(project.name, "Launch");
    view.update_in(cx, |this, window, cx| {
        this.open_in_linear(super::tasks::linear::Opened::Project(project), window, cx);
    });
    settle(cx, &|this| this.review.linear.detail.is_some());
    view.update_in(cx, |this, window, cx| {
        this.show_project_issues(true, window, cx);
    });
    settle(cx, &|this| keys(this) == ["EN-1"]);
    assert!(cx.debug_bounds("linear-back").is_some());
    view.update_in(cx, |this, window, cx| {
        this.show_linear(super::tasks::linear::Mode::Views, window, cx);
    });
    settle(cx, &|this| this.review.linear.views.is_some());
    let opened = view.read_with(cx, |this, _| {
        let views = this.review.linear.views.as_ref().expect("read");
        assert_eq!(views.len(), 1);
        views[0].clone()
    });
    view.update_in(cx, |this, window, cx| {
        this.open_in_linear(super::tasks::linear::Opened::View(opened), window, cx);
    });
    settle(cx, &|this| keys(this) == ["EN-2"]);
    let asked = served.join().expect("served");
    assert!(asked[3].contains(r#""id":"p1""#), "{}", asked[3]);
    assert!(asked[5].contains(r#""id":"v1""#), "{}", asked[5]);
}

#[gpui_kit::test]
fn a_project_of_linear_shows_its_overview_and_an_issue_made_there_starts_in_it(
    cx: &mut TestAppContext,
) {
    const NONE: &str = r#"{"data":{"viewer":{"assignedIssues":{"nodes":[]}}}}"#;
    const PROJECTS: &str = r#"{"data":{"projects":{"nodes":[{"id":"p1","name":"Launch",
        "teams":{"nodes":[{"id":"t1"}]}}],"pageInfo":{"hasNextPage":true}}}}"#;
    const OVERVIEW: &str = r#"{"data":{"project":{"id":"p1","name":"Launch","progress":0.5,"scope":1,
        "teams":{"nodes":[{"id":"t1","name":"Engine"}]},"projectMilestones":{"nodes":[{"name":"Beta"}]}}}}"#;
    let (view, cx) = workbench(cx);
    let (url, served) = crate::github::trackers::tests::answering(&[NONE, PROJECTS, OVERVIEW]);
    view.update_in(cx, |this, _, _| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url.clone()),
        ];
    });
    let settle = |cx: &mut VisualTestContext, shown: &dyn Fn(&Workbench) -> bool| {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |this, _| shown(this)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing came");
    };
    cx.dispatch_action(super::ShowTasks);
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.show_linear(super::tasks::linear::Mode::Projects, window, cx);
    });
    settle(cx, &|this| this.review.linear.projects.is_some());
    cx.run_until_parked();
    assert!(cx.debug_bounds("linear-cut-off").is_some());
    let row = cx.debug_bounds("linear-project-0").expect("a project");
    cx.simulate_click(
        gpui_kit::point(row.left() + px(5.), row.center().y),
        gpui_kit::Modifiers::default(),
    );
    settle(cx, &|this| this.review.linear.detail.is_some());
    cx.run_until_parked();
    assert!(cx.debug_bounds("linear-overview").is_some());
    view.read_with(cx, |this, _| {
        let detail = this.review.linear.detail.as_ref().expect("read");
        assert_eq!(detail.progress, Some(50));
        assert_eq!(detail.milestones, ["Beta"]);
    });
    // What the form asks next is not answered by the stand-in.
    let asked = served.join().expect("served");
    assert!(asked[2].contains("projectMilestones"), "{}", asked[2]);
    view.update_in(cx, |this, window, cx| {
        this.new_ticket(Tracker::Linear, window, cx);
        let new = this.review.new_ticket.as_ref().expect("a form");
        assert_eq!(new.draft.project.as_deref(), Some("p1"));
    });
}

#[gpui_kit::test]
fn the_issues_of_linear_are_shown_a_page_at_a_time_and_read_as_they_are_asked_for(
    cx: &mut TestAppContext,
) {
    let list = |count: usize, more: bool| {
        let nodes: Vec<String> = (1..=count)
            .map(|number| {
                format!(
                    r#"{{"identifier":"EN-{number}","title":"T","url":"https://linear.app/x/{number}"}}"#
                )
            })
            .collect();
        format!(
            r#"{{"data":{{"viewer":{{"assignedIssues":{{"nodes":[{}],"pageInfo":{{"hasNextPage":{more}}}}}}}}}}}"#,
            nodes.join(",")
        )
    };
    // The stand-in holds on to what it answers.
    let first: &'static str = list(36, true).leak();
    let second: &'static str = list(40, false).leak();
    let bodies: &'static [&'static str] = vec![first, second].leak();
    let (view, cx) = workbench(cx);
    let (url, served) = crate::github::trackers::tests::answering(bodies);
    view.update_in(cx, |this, _, _| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url.clone()),
        ];
    });
    let settle = |cx: &mut VisualTestContext, count: usize| {
        for _ in 0..500 {
            cx.run_until_parked();
            if view.read_with(cx, |this, _| this.tasks.tickets.len() == count) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nothing came");
    };
    // Tall enough for the pages under the rows to be pressed.
    cx.simulate_resize(size(px(1200.), px(2000.)));
    cx.dispatch_action(super::ShowTasks);
    settle(cx, 36);
    cx.run_until_parked();
    assert!(cx.debug_bounds("ticket-row-35").is_some());
    let next = cx.debug_bounds("linear-page-1").expect("a second page");
    cx.simulate_click(next.center(), gpui_kit::Modifiers::default());
    settle(cx, 40);
    cx.run_until_parked();
    assert!(cx.debug_bounds("ticket-row-35").is_none());
    assert!(cx.debug_bounds("ticket-row-36").is_some());
    let asked = served.join().expect("served");
    assert!(asked[0].contains("first: 36"), "{}", asked[0]);
    assert!(asked[1].contains("first: 72"), "{}", asked[1]);
}

/// The login is invented and `codex` is a script: it tells of two resets, and keeps what it is asked to spend.
#[gpui_kit::test]
fn a_reset_of_codex_is_asked_about_before_it_is_spent(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-reset-{}", std::process::id()));
    std::fs::create_dir_all(root.join("codex")).expect("directory");
    std::fs::write(root.join("codex/auth.json"), "{}").expect("write");
    let script = root.join("codex.sh");
    std::fs::write(
        &script,
        r#"
read -r first
echo '{"id":1,"result":{}}'
read -r second; read -r third
case "$third" in
*consume*) echo "$third" >> "$CODEX_HOME/spent"; echo '{"id":2,"result":{"outcome":"nothingToReset"}}' ;;
*) echo '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":90,"windowDurationMins":300}},"rateLimitResetCredits":{"availableCount":2,"nextExpiresAt":4000000000}}}' ;;
esac
"#,
    )
    .expect("write");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.set_usage_source(super::UsageSource {
                curl: vec!["false".to_owned()],
                codex: vec!["sh".to_owned(), script.display().to_string()],
                claude_installed: false,
                codex_installed: true,
                kimi: None,
                grok: None,
                others: super::rates::Others::default(),
            });
            workbench.poll_usage_limits(window, cx);
        });
    });
    until(cx, "the limits of Codex", |cx| {
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        cx.debug_bounds("usage-codex").is_some()
    });
    click_selector("usage-codex", cx);
    cx.run_until_parked();
    click_selector("usage-row-codex", cx);
    until(cx, "the reset", |cx| {
        cx.run_until_parked();
        cx.debug_bounds("codex-reset").is_some()
    });
    click_selector("codex-reset", cx);
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Reset Codex limit?"), "{said}");
    assert!(!root.join("codex/spent").exists());
    // Cancel spends nothing.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!root.join("codex/spent").exists());
    click_selector("codex-reset", cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    until(cx, "the spending", |cx| {
        cx.run_until_parked();
        root.join("codex/spent").exists()
    });
    // `/usage` of a chat shows the account that it uses, with the reset.
    cx.simulate_keystrokes("escape");
    let opened = cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_chat_usage("codex", window, cx)
        })
    });
    assert!(opened);
    cx.run_until_parked();
    assert!(cx.debug_bounds("chat-usage").is_some());
    assert!(cx.debug_bounds("codex-reset").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn themes_are_imported_chosen_and_deleted_only_once_agreed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-theme-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("made");
    let theme = root.join("night.yaml");
    let write_theme = |background: &str| {
        let said = format!(
            "name: Night\nbackground: '{background}'\nforeground: '#eee'\nterminal_colors:\n  normal:\n    red: '#aa0000'\n"
        );
        std::fs::write(&theme, said).expect("write");
    };
    write_theme("#101010");
    let user = root.join("config.toml");
    std::fs::write(&user, "").expect("write");
    let files = super::SettingsFiles {
        user: user.clone(),
        managed: root.join("managed.toml"),
    };
    let (view, cx) = workbench(cx);
    // Tall enough for the whole of the section.
    cx.simulate_resize(size(px(1200.), px(6000.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.open_settings_at(super::settings::Section::Terminal, window, cx);
        });
    });
    let kept = || std::fs::read_to_string(&user).expect("settings");
    let import = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        click_selector("import-yaml", cx);
        cx.update(|_, cx| {
            view.update(cx, |_, cx| {
                super::Workbench::read_themes(vec![theme.clone()], cx);
            });
        });
        cx.run_until_parked();
        click_selector("themes-import", cx);
        cx.run_until_parked();
    };
    import(cx);
    assert!(kept().contains("warp:night") && kept().contains("#101010"));
    // One of the same name is replaced only once agreed.
    write_theme("#202020");
    import(cx);
    assert!(kept().contains("#101010"));
    click_selector("replace-themes", cx);
    cx.run_until_parked();
    assert!(kept().contains("#202020") && !kept().contains("#101010"));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.choose_theme("custom:warp:night", window, cx);
        });
    });
    // The slot is that of the mode of the window.
    assert!(kept().contains("= \"custom:warp:night\""), "{}", kept());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.delete_theme("warp:night", window, cx);
        });
    });
    cx.run_until_parked();
    assert!(kept().contains("#202020"), "nothing before the answer");
    click_selector("delete-theme", cx);
    cx.run_until_parked();
    assert!(!kept().contains("warp:night"), "{}", kept());
    let _ = std::fs::remove_dir_all(&root);
}

/// Download the key of the app, and wait until `taken`.
fn lands_in_downloads(
    view: &gpui_kit::Entity<Workbench>,
    cx: &mut gpui_kit::VisualTestContext,
    root: &std::path::Path,
    taken: impl Fn() -> bool,
) {
    let downloads = root.join("Downloads");
    std::fs::create_dir_all(&downloads).expect("directory");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.bots.setups.downloads = Some(downloads.clone());
        });
    });
    let key = r#"{"installed":{"client_id":"c.apps.googleusercontent.com","client_secret":"s"}}"#;
    std::fs::write(downloads.join("client_secret_c.json"), key).expect("written");
    for _ in 0..400 {
        if taken() {
            break;
        }
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.bots.setups.stale();
                this.follow_results(window, cx);
            });
        });
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[gpui_kit::test]
fn a_setup_of_google_goes_from_card_to_card_as_its_owner_answers(cx: &mut TestAppContext) {
    use crate::google::setup::runs::Change;
    use crate::google::setup::{Asked, By, Mode, Status, Step};
    use orcxide_core::{CardKind, ChatCards};

    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("bot-google-setup", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let (google, _) = crate::google::tests::host("bot-google-setup-host", |_, _, _| {
        ("404 Not Found", serde_json::Value::Null)
    });
    let bot = orcxide_core::Bots::new(root.join("bots"))
        .get("scout")
        .expect("bot");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.settings.google.host = Some(google.clone());
            this.start_google_setup(&bot, "settings", false, window, cx);
        });
    });
    let cards = || -> Vec<String> {
        ChatCards::new(&bot.home)
            .list()
            .expect("cards")
            .into_iter()
            .filter_map(|card| match card.card {
                CardKind::GoogleSetup { card, .. } => Some(card),
                _ => None,
            })
            .collect()
    };
    let run = || google.store.setup_run("scout").expect("read").expect("run");
    let drawn = |card: &'static str, cx: &mut gpui_kit::VisualTestContext| {
        for _ in 0..200 {
            cx.update(|window, cx| view.update(cx, |this, cx| this.follow_results(window, cx)));
            cx.run_until_parked();
            if cx.debug_bounds(card).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("{card} is not shown");
    };
    assert_eq!(cards(), ["path"]);
    drawn("card-setup-1", cx);

    let answer = |asked: Asked, values: &[&str], cx: &mut gpui_kit::VisualTestContext| {
        let id = run().id;
        let values = values.iter().map(|&v| v.to_owned()).collect();
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.answer_setup("scout", &id, asked, values, cx);
            });
        });
    };
    answer(Asked::Path, &["guide-browser"], cx);
    assert_eq!(run().mode, Mode::GuideBrowser);
    assert_eq!(cards(), ["path", "services"]);
    drawn("card-setup-2", cx);
    answer(Asked::Services, &["gmail"], cx);
    assert_eq!(cards(), ["path", "services", "progress"]);

    // The bot starts a step, which in the owner's own browser is theirs.
    let change = Change::Step {
        step: Step::Project,
        status: Status::Active,
        note: None,
    };
    let (before, after) = google
        .store
        .change_setup_run("scout", By::Bot, &change, 1)
        .expect("active");
    crate::google::setup::cards::write(&google.store, &bot.home, None, before.as_ref(), &after)
        .expect("written");
    assert_eq!(cards().last().map(String::as_str), Some("step:project"));
    cx.update(|_, cx| view.update(cx, |this, _| this.read_cards()));
    drawn("card-setup-4", cx);
    answer(Asked::Step, &["done", "project"], cx);
    assert_eq!(run().status(Step::Project), Status::Done);

    // Without the key, Done on the key step offers the recovery instead.
    answer(Asked::Step, &["done", "client"], cx);
    assert!(run().key_missed.is_some());
    assert_eq!(run().status(Step::Client), Status::Pending);
    assert_eq!(cards().last().map(String::as_str), Some("progress"));
    drawn("card-setup-5", cx);

    // The key lands in Downloads: the watch takes it, and the sign-in is next.
    lands_in_downloads(&view, cx, &root, || {
        run().status(Step::Client) == Status::Done
    });
    assert_eq!(run().status(Step::Client), Status::Done);
    assert_eq!(cards().last().map(String::as_str), Some("connect"));
    drawn("card-setup-6", cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_workspace_for_a_work_item_starts_the_agent_with_a_draft(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-item-draft-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("directory");
    // It says what it reads only when a return is entered.
    crate::stand_in::write(
        bin.join("claude"),
        "#!/bin/sh\nprintf '\\033[?2004h'\nread line\necho \"sent $line\"\ncat\n",
    );
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(bin.clone().into_os_string());
            this.status_directory = Some(root.join("status"));
            let draft = "https://example.invalid/browse/EN-7".to_owned();
            this.start_for_item("/".into(), "/".into(), draft, window, cx);
        });
    });
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |this, cx| {
            let pane = this.active_pane().and_then(|id| this.panes.get(&id));
            pane.map_or_default(|p| p.view.read(cx).retained_text())
        })
    };
    until(cx, "the draft", |cx| {
        // It is typed once the screen of the agent has settled.
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        shown(cx).contains("browse/EN-7")
    });
    assert!(!shown(cx).contains("sent "), "{}", shown(cx));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_session_is_forked_into_a_workspace_of_its_own(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-fork-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.shell = Some(("sh".to_owned(), Vec::new()));
            this.create_worktree(repository.clone(), "work".to_owned(), window, cx);
        });
    });
    until(cx, "the worktree", |cx| {
        cx.read_entity(&view, |this, _| {
            this.workspace().path.is_some() && !this.workspace().tabs.is_empty()
        })
    });
    cx.simulate_input("echo forked-from-here");
    cx.simulate_keystrokes("enter");
    until(cx, "output", |cx| {
        cx.read_entity(&view, |this, cx| {
            let pane = this.active_pane().and_then(|id| this.panes.get(&id));
            pane.is_some_and(|p| p.view.read(cx).retained_text().contains("forked-from-here"))
        })
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let pane = this.active_pane().expect("a pane");
            this.ask_fork(pane, window, cx);
        });
    });
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Top-level fork"), "{said}");
    // As Orca draws it: only what makes the fork stands out.
    let asides = cx.read_entity(&view, |this, _| {
        this.confirmation
            .as_ref()
            .map(super::confirm::Confirmation::asides)
    });
    assert_eq!(asides, Some(vec!["fork-copy"]));
    press("fork-create", cx);
    let made = root.join("workspaces/repo/work-fork");
    until(cx, "the fork", |cx| {
        cx.read_entity(&view, |this, _| {
            this.workspace().path.as_ref() == Some(&made) && !this.workspace().tabs.is_empty()
        })
    });
    // With no agent in the pane, what one would have been given is on the clipboard.
    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .expect("copied");
    assert!(copied.contains("forked-from-here"), "{copied}");
    until(cx, "the name", |cx| {
        cx.read_entity(&view, |this, _| {
            this.details_of(&made).name.as_deref() == Some("Fork of work")
        })
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_command_line_is_registered_from_the_settings_and_browser_use_brings_its_skill(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-command-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let home = root.join("home");
    let program = root.join("built");
    std::fs::write(&program, "one").expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.hook_places = Some(crate::agent_hooks::Places {
                home: home.clone(),
                config: home.join(".config"),
                variables: std::collections::BTreeMap::new(),
            });
        });
    });
    let register = |from: Option<PathBuf>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |workbench, cx| {
                workbench.register_command_line(from, cx);
            });
        });
        cx.run_until_parked();
    };
    let installed = home.join(".local/bin/orcxide");
    register(Some(program), cx);
    assert!(installed.is_file());
    register(None, cx);
    assert!(!installed.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_search_of_the_settings_finds_the_command_line(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-cli-sought-{}", std::process::id()));
    let home = root.join("home");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.hook_places = Some(crate::agent_hooks::Places {
                home: home.clone(),
                config: home.join(".config"),
                variables: std::collections::BTreeMap::new(),
            });
            workbench.set_settings_files(Some(super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.open_settings_at(super::settings::Section::Editor, window, cx);
        });
    });
    cx.simulate_resize(size(px(1200.), px(3000.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("command-line-switch").is_none());
    cx.simulate_input("shell command");
    cx.run_until_parked();
    assert!(cx.debug_bounds("command-line-switch").is_some());
}

#[gpui_kit::test]
fn ctrl_f_puts_the_cursor_in_the_search_of_a_page(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_skills(window, cx));
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("abc");
    cx.run_until_parked();
    let typed = cx.read_entity(&view, |workbench, cx| {
        let search = workbench.skills.search.as_ref().expect("a search");
        search.0.read(cx).value().to_string()
    });
    assert_eq!(typed, "abc");
}

#[gpui_kit::test]
fn the_settings_offer_the_ways_to_their_file(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(3200.)));
    let root = std::env::temp_dir().join(format!("orcxide-settings-links-{}", std::process::id()));
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.set_settings_files(Some(super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
        });
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_settings_at(super::settings::Section::General, window, cx);
        });
    });
    cx.run_until_parked();
    for link in [
        "settings-file",
        "settings-file-open",
        "settings-file-reveal",
    ] {
        assert!(cx.debug_bounds(link).is_some(), "{link}");
    }
}

#[gpui_kit::test]
fn a_split_and_a_closed_pane_move_only_when_asked(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(super::SplitRight);
    cx.run_until_parked();
    assert!(cx.debug_bounds("split-cover").is_none());

    cx.update(|_, cx| view.update(cx, |this, _| this.terminal.animate_splits = true));
    cx.dispatch_action(super::SplitRight);
    cx.run_until_parked();
    assert!(cx.debug_bounds("split-cover").is_some());
    // It is over after its 180 ms.
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(cx.debug_bounds("split-cover").is_none());

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let id = this.active_pane().expect("a pane");
            this.close_pane(id, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("split-cover").is_some());
}

#[gpui_kit::test]
fn a_tiling_window_manager_leaves_only_a_close_button(cx: &mut TestAppContext) {
    use crate::config::Config;

    let (view, cx) = workbench(cx);
    assert!(cx.debug_bounds("window-close").is_none());
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let mut config = Config::default();
            config.appearance.tiling_window_mode = true;
            this.set_general(&config);
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("window-close").is_some());
}

#[gpui_kit::test]
fn a_cleanup_preview_names_what_each_rule_takes_and_can_keep_it(cx: &mut TestAppContext) {
    let (root, done, view, cx) = cleanable(cx, "preview");
    make_old(&done);
    let state = serde_json::json!({"dispatches": [{"id": "d", "worker": {
        "directory": done, "made_worktree": true, "released": true}}]});
    std::fs::write(root.join("orchestration-state.json"), state.to_string()).expect("write");
    let preview = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.preview_rules(window, cx));
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let preview = workbench.rounds.preview.as_ref().expect("asked");
            let titles = preview.rules.iter().map(|(title, _)| *title);
            titles.collect::<Vec<_>>()
        })
    };
    // Every rule is off, and the page still says what one would take.
    assert_eq!(preview(cx), ["Delete released worker workspaces"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.pin_and_keep(&done, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(preview(cx), Vec::<&str>::new());
    assert!(done.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_hidden_project_is_offered_only_where_it_is_chosen(cx: &mut TestAppContext) {
    let (root, _done, view, cx) = cleanable(cx, "hidden-pickers");
    let repository = root.join("repo");
    cx.run_until_parked();
    let offered = |chosen: Option<&Path>, cx: &mut VisualTestContext| {
        cx.read(|cx| view.read(cx).picker_projects(chosen).count())
    };
    assert_eq!(offered(None, cx), 1);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.sidebar.projects[0].repository.settings.hidden = true;
        });
    });
    assert_eq!(offered(None, cx), 0);
    assert_eq!(offered(Some(&repository), cx), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_fork_kept_up_to_date_is_pushed_when_it_is_chosen(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = super::diff::tests::scratch("forkui");
    std::fs::create_dir_all(root.join("upstream")).expect("directory");
    let upstream = root.join("upstream");
    super::diff::tests::repository(&upstream);
    git(&root, &["clone", "-q", "--bare", "upstream", "origin.git"]);
    git(&root, &["clone", "-q", "origin.git", "work"]);
    let work = root.join("work");
    git(&work, &["remote", "add", "upstream", "../upstream"]);
    git(&work, &["config", "core.hooksPath", "/dev/null"]);
    git(&upstream, &["commit", "-q", "--allow-empty", "-m", "newer"]);
    let projects = Arc::new(
        Projects::open(Places {
            registry: root.join("registry.json"),
            worktrees: root.join("workspaces"),
        })
        .expect("projects"),
    );
    let listed = projects.add(&work).expect("add");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.backend = Backend::Local(Some(projects.clone()));
            workbench.refresh(window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3200.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            let section = super::settings::Section::Projects;
            workbench.open_settings_at(section, window, cx);
            workbench.edit_project(listed.path.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let workbench = view.read(cx);
        let listed = workbench.sidebar.projects.len();
        assert_eq!((listed, workbench.project_form.is_some()), (1, true));
    });
    click_selector("fork-safe-auto", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("fork-said").is_some());
    let head = |repository: &std::path::Path| {
        let mut git = std::process::Command::new("git");
        git.current_dir(repository).args(["rev-parse", "main"]);
        git.output().expect("head").stdout
    };
    assert_eq!(head(&root.join("origin.git")), head(&upstream));
    // A profile of the project is that of its new tabs, only while it is there.
    for (chosen, of_tabs) in [(Some("gone"), "default"), (None, "default")] {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let chosen = chosen.map(str::to_owned);
                workbench.choose_project_profile(&listed.path, chosen, window, cx);
            });
        });
        cx.run_until_parked();
        let key = crate::browser::tabs::key(Some(&listed.path));
        assert_eq!(cx.read(|cx| view.read(cx).profile_of(&key)), of_tabs);
    }
    let kept = projects.list();
    assert_eq!(
        kept[0].repository.settings.fork_sync,
        orcxide_core::ForkSyncMode::SafeAuto
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn google_is_turned_off_for_a_bot_only_once_the_lost_accounts_are_named(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("bot-connectors", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let (google, _) = crate::google::tests::host("bot-connectors-host", |_, _, _| {
        ("404 Not Found", serde_json::Value::Null)
    });
    let access = crate::google::store::Access {
        accounts: Some(vec!["a@example.com".to_owned()]),
    };
    google
        .store
        .set_bot("scout", Some(access.clone()))
        .expect("set");
    let folder = orcxide_core::Bots::new(root.join("bots"))
        .get("scout")
        .expect("bot")
        .folder;
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.settings.google.host = Some(google.clone());
            this.open_bot_settings(&folder, window, cx);
        });
    });
    cx.run_until_parked();
    press("bot-connector-google", cx);
    // It is asked first: the choice is still there.
    assert_eq!(google.bot_access(&folder).expect("read"), Some(access));
    press("bot-google-forget", cx);
    assert_eq!(google.bot_access(&folder).expect("read"), None);
}

#[gpui_kit::test]
fn an_app_of_the_catalog_becomes_a_tool_of_the_bot(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-apps", cx);
    // The list is below the tools: a tall window has all of it.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(4000.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    press("add-apps", cx);
    // One that wants no sign-in: nothing outside is asked.
    press("apps-coding", cx);
    press("app-add-context7", cx);
    let tools = crate::bot_tools::read(&root.join("bots/scout")).expect("kept");
    assert_eq!(tools[0].name, "context7");
    assert_eq!(
        tools[0].url.as_deref(),
        Some("https://mcp.context7.com/mcp")
    );
    assert!(cx.debug_bounds("app-add-context7").is_none(), "it is added");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_header_of_an_mcp_server_is_kept_away_from_the_agents_and_goes_only_once_agreed(
    cx: &mut TestAppContext,
) {
    use crate::bot_tool_oauth::{Status, tests as app};

    // The app answers on threads of its own, which the test waits for.
    cx.executor().allow_parking();
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-mcpkeys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\n");
    let (at, state, _) = app::app();
    let files = super::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let text = format!("[[agents.mcp_servers]]\nname = \"app\"\nurl = \"{at}/mcp\"\n");
    std::fs::write(&files.user, text).expect("write");
    let home = root.join("mcp");
    let keyring = app::keyring(&root);
    let user = files.user.clone();
    let managed = files.managed.clone();
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1100.), gpui_kit::px(1400.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let config = crate::config::Config::load_from(Some(&user), &managed).expect("read");
            workbench.agents = config.agents;
            workbench.set_settings_files(Some(files));
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.prefs.keyring.0 = keyring;
            workbench.open_settings_at(super::settings::Section::McpServers, window, cx);
        });
    });
    // The app is on this machine; from here on its address is really asked.
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.settings.mcp.curl = Some(vec!["curl".to_owned()]);
        });
    });
    press("mcp-details-0", cx);
    let type_key = |value: &'static str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let fields = workbench.settings.mcp.fields.as_ref().expect("fields");
                let (name, field) = (fields.name.clone(), fields.value.clone());
                name.update(cx, |input, cx| input.set_value("X-Key", window, cx));
                field.update(cx, |input, cx| input.set_value(value, window, cx));
            });
        });
        press("mcp-key-save", cx);
    };
    let kept = || crate::bot_tools::values(&home, "app").expect("read");
    type_key("s3cret", cx);
    assert_eq!(kept()["X-Key"], "s3cret");
    let settings = std::fs::read_to_string(&user).expect("read");
    assert!(!settings.contains("s3cret"), "{settings}");
    let handed = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let launches = workbench.launches();
            let claude = launches.iter().find(|one| one.id == Some("claude"));
            claude.expect("found").mcp_servers[0].clone()
        })
    };
    let given = handed(cx);
    assert_eq!(given.url, None);
    assert_eq!(&given.args[..3], ["bot", "tools", "serve"]);
    // Another value takes its place only once agreed.
    type_key("newer", cx);
    let said = asked(&view, cx).expect("asks first");
    assert!(said.contains("X-Key"), "{said}");
    assert_eq!(kept()["X-Key"], "s3cret");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(kept()["X-Key"], "newer");

    // The app refuses a check, and its sign-in is offered.
    press("mcp-check-0", cx);
    let status = || crate::bot_tools::sign_ins(&home).get("app").copied();
    until(cx, "offered", |_| status() == Some(Status::SignedOut));
    until(cx, "no button", |cx| {
        cx.debug_bounds("mcp-sign-in").is_some()
    });
    press("mcp-sign-in", cx);
    until(cx, "no page", |cx| cx.opened_url().is_some());
    let page = cx.opened_url().expect("opened");
    let back =
        std::thread::spawn(move || app::browser(&page, "code=the-code&state=STATE&iss=ISSUER"));
    until(cx, "not signed in", |_| status() == Some(Status::SignedIn));
    assert!(back.join().expect("came back").contains("Signed in"));

    // Removing the server names what goes with it.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_to_remove_server("app".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let said = asked(&view, cx).expect("asks first");
    assert!(said.contains("saved values and sign-in"), "{said}");
    assert_eq!(kept()["X-Key"], "newer");
    press("confirm-remove-server", cx);
    until(cx, "not revoked", |_| {
        state.lock().expect("app").revoked.len() == 2
    });
    assert_eq!(crate::bot_tools::read(&home).expect("read"), []);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_blocked_clipboard_write_is_said_once_and_leaves_by_itself(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let pane = cx.read_entity(&view, |workbench, _| {
        workbench.panes[&workbench.active_pane().expect("a pane")]
            .view
            .clone()
    });
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            pane.update(cx, |_, cx| {
                cx.emit(crate::terminal_view::PaneEvent::CopyBlocked);
            });
        });
        cx.run_until_parked();
    };
    ask(cx);
    assert!(cx.debug_bounds("hint").is_some());
    cx.executor().advance_clock(Duration::from_secs(13));
    cx.run_until_parked();
    assert!(cx.debug_bounds("hint").is_none());
    ask(cx);
    assert!(cx.debug_bounds("hint").is_none());
}

#[gpui_kit::test]
fn who_had_projects_before_is_told_once_that_panes_share_the_space(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-shift-d");
    assert!(
        cx.debug_bounds("hint").is_none(),
        "a new profile is told nothing"
    );
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.splits_notice_for(false);
            workbench.splits_notice_for(true);
        });
    });
    cx.simulate_keystrokes("ctrl-shift-d");
    assert!(cx.debug_bounds("hint").is_none(), "decided once");
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.notices.splits_notice_pending()));
    cx.simulate_keystrokes("ctrl-w");
    assert!(cx.debug_bounds("hint").is_some());
    cx.update(|_, cx| view.update(cx, Workbench::close_hint));
    cx.simulate_keystrokes("ctrl-shift-d");
    assert!(cx.debug_bounds("hint").is_none());
}

#[gpui_kit::test]
fn a_tab_is_moved_to_a_chosen_workspace_or_to_one_it_is_held_over(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("tab-move", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_worktree(repository.clone(), "work".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let made = root.join("workspaces/repo/work");
    until(cx, "listed", |cx| {
        cx.read_entity(&view, |workbench, _| workbench.thread_places().len() == 3)
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(repository.clone()), window, cx);
        });
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().path.clone())
    };
    let moved = cx.read_entity(&view, |workbench, _| workbench.tab().expect("a tab").id);
    let item = crate::groups::Item::Terminal(moved);

    // "Move to Workspace…" lists the other one.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.ask_tab_move(item, window, cx));
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.palette_titles(), ["repo / work"]);
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(shown(cx).as_deref(), Some(made.as_path()));
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.tab().map(|tab| tab.id), Some(moved));
    });

    // Held over the card of the first one, that one opens; let go outside of it, the drag goes back.
    let left = gpui_kit::MouseButton::Left;
    let none = gpui_kit::Modifiers::default();
    let drag = |cx: &mut VisualTestContext| {
        let index = cx.read_entity(&view, |workbench, _| {
            workbench
                .workspace()
                .tabs
                .iter()
                .position(|t| t.id == moved)
        });
        let from = tab_middle(&view, index.expect("the tab"), cx);
        let to = cx.debug_bounds("workspace-0-0").expect("a card").center();
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(from + gpui_kit::point(px(8.), px(8.)), left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
    };
    drag(cx);
    assert_eq!(shown(cx).as_deref(), Some(repository.as_path()));
    let nowhere = gpui_kit::point(px(1.), px(1.));
    cx.simulate_mouse_move(nowhere, left, none);
    cx.simulate_mouse_up(nowhere, left, none);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(shown(cx).as_deref(), Some(made.as_path()));
}

#[gpui_kit::test]
fn a_workspace_that_is_being_made_has_a_row_of_its_own(cx: &mut TestAppContext) {
    let (view, cx, _, repository) = with_project("pending-row", cx);
    let pending = cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_worktree(repository.clone(), "work".to_owned(), window, cx);
            workbench.pending_for_test()
        })
    });
    assert_eq!(pending, ["work"]);
    cx.run_until_parked();
    until(cx, "made", |cx| {
        cx.read_entity(&view, |workbench, _| {
            workbench.pending_for_test().is_empty()
        })
    });
}

/// Ask for a workspace in the dialog, without letting `git` start yet.
fn ask_for_a_workspace(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    repository: &std::path::Path,
    name: &str,
    then: impl FnOnce(&mut Workbench, &mut gpui_kit::Window, &mut gpui_kit::Context<Workbench>),
) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.ask_worktree(repository.to_owned(), window, cx);
            workbench.sidebar.agent = None;
        });
    });
    cx.run_until_parked();
    cx.simulate_input(name);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.confirm_field(window, cx);
            assert!(workbench.sidebar.field.is_none(), "the dialog is gone");
            assert_eq!(workbench.pending_for_test(), [name]);
            then(workbench, window, cx);
        });
    });
}

#[gpui_kit::test]
fn a_workspace_that_is_cancelled_is_not_made(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("pending-cancel", cx);
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().path.clone())
    };
    let before = shown(cx);
    // From its row, which the panel does too.
    ask_for_a_workspace(&view, cx, &repository, "gone", |workbench, window, cx| {
        let ticket = workbench.sidebar.pending[0].ticket;
        assert_eq!(workbench.sidebar.pending_shown, Some(ticket));
        workbench.cancel_pending(ticket, window, cx);
        assert_eq!(workbench.pending_for_test(), Vec::<String>::new());
        assert_eq!(workbench.sidebar.pending_shown, None);
    });
    cx.run_until_parked();
    assert!(!root.join("workspaces/repo/gone").exists());
    let branches = orcxide_core::Git::run(
        &orcxide_core::Local,
        &repository,
        &["branch", "--list", "*gone*"],
    );
    assert_eq!(branches.expect("listed"), "");
    assert_eq!(shown(cx), before);
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.sidebar.problem(), None);
    });
}

#[gpui_kit::test]
fn a_workspace_that_could_not_be_made_keeps_its_row_to_retry_or_dismiss(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("pending-failed", cx);
    let taken = root.join("workspaces/repo/work");
    std::fs::create_dir_all(taken.join("mine")).expect("created");
    ask_for_a_workspace(&view, cx, &repository, "work", |_, _, _| {});
    until(cx, "failed", |cx| {
        cx.read_entity(&view, |workbench, _| {
            let pending = &workbench.sidebar.pending;
            pending.first().is_some_and(|one| one.error.is_some())
        })
    });
    assert!(cx.debug_bounds("pending-panel").is_some());
    assert!(taken.join("mine").exists(), "what was there stays");
    // Put right, and tried again.
    std::fs::remove_dir_all(&taken).expect("removed");
    let retry = cx.debug_bounds("retry-pending").expect("Retry");
    cx.simulate_click(retry.center(), gpui_kit::Modifiers::none());
    until(cx, "made", |cx| {
        cx.read_entity(&view, |workbench, _| {
            workbench.workspace().path.as_deref() == Some(taken.as_path())
                && workbench.pending_for_test().is_empty()
        })
    });
    assert!(cx.debug_bounds("pending-panel").is_none());

    // Another one is dismissed.
    let other = root.join("workspaces/repo/other");
    std::fs::create_dir_all(other.join("mine")).expect("created");
    ask_for_a_workspace(&view, cx, &repository, "other", |_, _, _| {});
    until(cx, "failed", |cx| {
        cx.debug_bounds("dismiss-pending").is_some()
    });
    let dismiss = cx.debug_bounds("dismiss-pending").expect("Dismiss");
    cx.simulate_click(dismiss.center(), gpui_kit::Modifiers::none());
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.pending_for_test(), Vec::<String>::new());
    });
    assert!(other.join("mine").exists());
}

#[gpui_kit::test]
fn the_projects_of_the_list_are_chosen_by_searching(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("project-filter", cx);
    let other = root.join("other");
    std::fs::create_dir_all(&other).expect("directory");
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "first"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.add_repository(other.clone(), window, cx);
        });
    });
    until(cx, "added", |cx| {
        cx.read_entity(&view, |workbench, _| workbench.filterable().len() == 2)
    });
    let chosen = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            workbench.kept.view.list.filters.projects.clone()
        })
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_project_filter(window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("oth");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(chosen(cx), [other.canonicalize().expect("canonical")]);
    assert!(cx.debug_bounds("project-chip-0").is_some());
    // Backspace in the empty field takes the last one off.
    cx.simulate_keystrokes("backspace");
    assert_eq!(chosen(cx), Vec::<PathBuf>::new());
    press("filter-project-0", cx);
    assert_eq!(chosen(cx).len(), 1);
    press("clear-projects", cx);
    assert_eq!(chosen(cx), Vec::<PathBuf>::new());
    // It stands under the heading of the projects.
    let heading = cx.debug_bounds("projects-heading").expect("the heading");
    let panel = cx.debug_bounds("project-filter").expect("the panel");
    assert!(panel.top() >= heading.bottom() - px(1.));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-filter").is_none());
    let _ = repository;
}

#[gpui_kit::test]
fn a_page_held_over_a_workspace_opens_it_and_is_dropped_there(cx: &mut TestAppContext) {
    let (view, cx, root, repository) = with_project("page-drag", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.create_worktree(repository.clone(), "work".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let made = root.join("workspaces/repo/work");
    until(cx, "listed", |cx| {
        cx.read_entity(&view, |workbench, _| workbench.thread_places().len() == 3)
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(made.clone()), window, cx);
        });
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().path.clone())
    };
    let owner = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.page_owner_for_test("p"))
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.give_page_for_test("p", "https://p.example/");
            workbench.show_address_for_test("https://p.example/", window, cx);
        });
    });
    cx.run_until_parked();

    let left = gpui_kit::MouseButton::Left;
    let none = gpui_kit::Modifiers::default();
    let from = cx.debug_bounds("page-tab-0").expect("the page").center();
    let card = cx.debug_bounds("workspace-0-0").expect("a card").center();
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(from + gpui_kit::point(px(8.), px(8.)), left, none);
    cx.simulate_mouse_move(card, left, none);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert_eq!(shown(cx).as_deref(), Some(repository.as_path()));
    let body = cx.debug_bounds("group-body-0").expect("the group").center();
    cx.simulate_mouse_move(body, left, none);
    cx.simulate_mouse_up(body, left, none);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(owner(cx), Some(repository.display().to_string()));
    assert_eq!(shown(cx).as_deref(), Some(repository.as_path()));

    // A page does not go from this computer to a workspace of an SSH host.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let there = crate::browser::tabs::ssh_key("box", None);
            workbench.move_page("p", &there, window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(owner(cx), Some(repository.display().to_string()));
}

#[gpui_kit::test]
fn the_menu_of_a_page_tab_copies_what_names_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.give_page_for_test("p", "https://p.example/");
            workbench.show_address_for_test("https://p.example/", window, cx);
        });
    });
    // Pin, Duplicate, Copy Tab ID: there is no other workspace to move it to.
    menu_of("page-tab-0", "down down down enter", cx);
    assert_eq!(
        cx.read_from_clipboard().and_then(|held| held.text()),
        Some("orcxideTabId: p\ntabKind: browser\nbrowserPageId: p".to_owned())
    );
}

#[gpui_kit::test]
fn the_bubble_of_a_link_grows_when_the_pointer_stays_on_it(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let point = |link: &str, milliseconds: u64, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.point_at_link_for_test(link, window, cx);
            });
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(milliseconds));
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            let (link, grown) = workbench.link_bubble_for_test();
            (link.map(ToOwned::to_owned), grown)
        })
    };
    let (one, two) = ("https://one.example/", "https://two.example/");
    assert_eq!(point(one, 100, cx), (Some(one.to_owned()), false));
    assert_eq!(point(one, 1600, cx), (Some(one.to_owned()), true));
    // It stays grown on the next link, and starts small again after it went away.
    assert_eq!(point(two, 100, cx), (Some(two.to_owned()), true));
    assert_eq!(point("", 300, cx), (None, false));
    assert_eq!(point(one, 100, cx), (Some(one.to_owned()), false));
}

#[gpui_kit::test]
fn closing_the_other_pages_is_asked_about_first(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.give_page_for_test("p", "https://p.example/");
            workbench.give_page_for_test("q", "https://q.example/");
            workbench.ask_close_other_pages("p", window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("close-others").is_some());
    assert!(cx.debug_bounds("confirmation-lines").is_some());
    let kept = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.page_owner_for_test("q"))
    };
    assert!(
        kept(cx).is_some(),
        "nothing is closed before it is confirmed"
    );
}

#[gpui_kit::test]
fn a_tab_moves_to_another_workspace_with_its_program(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    let other = std::env::temp_dir().join(format!("orcxide-tab-move-{}", std::process::id()));
    std::fs::create_dir_all(&other).expect("a directory");
    let (moved, pane) = cx.read_entity(&view, |workbench, _| {
        let tab = workbench.tab().expect("a tab");
        (tab.id, tab.active)
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let item = crate::groups::Item::Terminal(moved);
            workbench.move_tab_to_workspace(item, other.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.workspace().path.as_deref(), Some(other.as_path()));
        // The tab alone came, without a new shell beside it, and its pane lives.
        assert_eq!(workbench.workspace().tabs.len(), 1);
        assert_eq!(workbench.tab().map(|tab| tab.id), Some(moved));
        assert!(workbench.panes.contains_key(&pane));
        assert_eq!(workbench.workspaces[0].tabs.len(), 1);
    });
    let _ = std::fs::remove_dir_all(&other);
}

#[gpui_kit::test]
fn turning_history_deletion_on_names_the_chats_of_gone_workspaces(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("repo");
    std::fs::create_dir_all(root.join("workspaces/repo")).expect("directory");
    std::fs::create_dir_all(&repository).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    let records = root.join("claude/projects/p");
    std::fs::create_dir_all(&records).expect("directory");
    let chat = |name: &str, place: &std::path::Path, said: &str| {
        let line = serde_json::json!({"type": "user", "cwd": place, "message": {"content": said}});
        let file = records.join(name);
        std::fs::write(&file, format!("{line}\n")).expect("write");
        file
    };
    let gone = chat(
        "a.jsonl",
        &root.join("workspaces/repo/old"),
        "mend the roof",
    );
    let kept = chat("b.jsonl", &repository, "keep me");
    let user = root.join("config.toml");
    let files = crate::workbench::SettingsFiles {
        user: user.clone(),
        managed: root.join("managed.toml"),
    };
    let turn = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.change_setting("chat.delete_with_workspace", None, window, cx);
            });
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| workbench.asked())
    };
    view.update(cx, |workbench, _| {
        workbench.session_roots = Some(orcxide_core::Roots::under(&root));
        workbench.set_settings_files(Some(files));
    });
    let said = turn(cx).expect("asked");
    assert!(
        said.contains("Chats that will be deleted and can’t be recovered: 1\nmend the roof"),
        "{said}"
    );
    assert!(!said.contains("keep me"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    // Cancelled, nothing is deleted and the setting stays off.
    assert!(gone.exists() && !user.exists());
    turn(cx);
    cx.refresh().expect("drawn");
    click_selector("turn-on", cx);
    cx.run_until_parked();
    assert!(!gone.exists() && kept.exists());
    let written = std::fs::read_to_string(&user).expect("settings");
    assert!(
        written.contains("delete_with_workspace = true"),
        "{written}"
    );
    let later = chat(
        "c.jsonl",
        &root.join("workspaces/repo/removed-since"),
        "paint the door",
    );
    a_later_look_asks_before_it_deletes(&view, &later, &kept, cx);
    let _ = std::fs::remove_dir_all(&root);
}

/// The logins and the answers are invented, and `curl` is a script that answers by the token it is given.
#[gpui_kit::test]
fn the_status_bar_is_about_the_selected_account(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-rates-selected-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (folder, token) in [("claude", "usual-token"), ("work", "work-token")] {
        std::fs::create_dir_all(root.join(folder)).expect("directory");
        std::fs::write(
            root.join(folder).join(".credentials.json"),
            format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}"}}}}"#),
        )
        .expect("write");
    }
    let script = root.join("curl.sh");
    std::fs::write(
        &script,
        "case \"$(cat)\" in *work-token*) used=80;; *) used=10;; esac\nprintf '{\"five_hour\":{\"utilization\":%s}}\\n200 ' \"$used\"\n",
    )
    .expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.agents.accounts = vec![crate::config::Account {
                agent: "claude".to_owned(),
                name: "work".to_owned(),
                directory: root.join("work"),
            }];
            workbench
                .agents
                .selected
                .insert("claude".to_owned(), "work".to_owned());
            workbench.set_usage_source(super::UsageSource {
                curl: vec!["sh".to_owned(), script.display().to_string()],
                codex: Vec::new(),
                claude_installed: true,
                codex_installed: false,
                kimi: None,
                grok: None,
                others: super::rates::Others::default(),
            });
            workbench.poll_usage_limits(window, cx);
        });
    });
    // Without its card open, the account that new sessions use was asked.
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read_entity(&view, |workbench, _| {
        workbench.used_of_selected_claude() != [80]
    }) {
        assert!(Instant::now() < deadline, "no answer");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    // The card lists the accounts, and a press on one makes it the one that is used.
    let config = root.join("config.toml");
    let work = root.join("work").display().to_string();
    std::fs::write(
        &config,
        format!("[[agents.accounts]]\nagent = \"claude\"\nname = \"work\"\ndirectory = {work:?}\n"),
    )
    .expect("write");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(super::SettingsFiles {
                user: config.clone(),
                managed: root.join("managed.toml"),
            }));
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();
    click_selector("usage-claude", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("usage-roster").is_some());
    click_selector("usage-row-claude", cx);
    cx.run_until_parked();
    click_selector("account-switch-0", cx);
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert!(!workbench.agents.selected.contains_key("claude"));
    });
    assert!(cx.debug_bounds("account-manage").is_some());
    // The settings say what each account has used.
    click_selector("account-manage", cx);
    cx.run_until_parked();
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("account-usage-1").is_none() {
        assert!(Instant::now() < deadline, "no usage");
        std::thread::sleep(Duration::from_millis(10));
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.poll_usage_limits(window, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A workspace that went later is found by the next look, which only says so.
fn a_later_look_asks_before_it_deletes(
    view: &Entity<Workbench>,
    later: &std::path::Path,
    kept: &std::path::Path,
    cx: &mut VisualTestContext,
) {
    let look = |cx: &mut VisualTestContext| {
        view.update(cx, |workbench, cx| {
            workbench.prefs.chat.delete_with_workspace = true;
            workbench.notices.sweep = super::history_sweep::HistorySweep::default();
            workbench.follow_history_sweep(cx);
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.run_until_parked();
    };
    look(cx);
    assert!(later.exists() && cx.read_entity(view, |w, _| w.asked()).is_none());
    click_selector("swept-review", cx);
    cx.run_until_parked();
    let said = cx.read_entity(view, |w, _| w.asked()).expect("asked");
    assert!(
        said.contains("Chats that will be deleted and can’t be recovered: 1\npaint the door"),
        "{said}"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(later.exists() && cx.debug_bounds("swept-review").is_none());
    look(cx);
    click_selector("swept-review", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("delete-swept", cx);
    cx.run_until_parked();
    assert!(!later.exists() && kept.exists());
}

#[gpui_kit::test]
fn running_agents_follow_the_account_and_busy_ones_are_asked_about(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("orcxide-move-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let program = root.join("claude");
    // Says that it is done, as its hook would, and stays in front.
    crate::stand_in::write(
        &program,
        "#!/bin/sh\nif [ \"$1 $2\" = \"--dangerously-skip-permissions --resume\" ]; then echo \"resumed $3 in ${CLAUDE_CONFIG_DIR##*/}\"; else echo started; fi\nprintf s-1 > \"${ORCXIDE_STATUS}.session\"\necho done > \"$ORCXIDE_STATUS\"\nprintf '\\033[?2004h'\nwhile read -r line; do :; done\n",
    );
    for account in ["work", "home"] {
        // Both can read the conversation, as accounts that share their history.
        let history = root.join(account).join("projects/p");
        std::fs::create_dir_all(&history).expect("history");
        std::fs::write(history.join("s-1.jsonl"), "{}\n").expect("transcript");
    }
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.clone().into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.agents.accounts = ["work", "home"]
                .map(|name| crate::config::Account {
                    agent: "claude".to_owned(),
                    name: name.to_owned(),
                    directory: root.join(name),
                })
                .into();
            let launches = workbench.launches();
            let work = launches
                .into_iter()
                .find(|l| l.key.as_deref() == Some("claude:work"))
                .expect("the account");
            workbench.start_agent(work, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    let follow = |from: &str, to: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let change = (Some(from.to_owned()), Some(to.to_owned()));
                workbench.follow_account("claude", change, false, window, cx);
            });
        });
        cx.run_until_parked();
    };
    let agent = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            workbench.workspace().tabs[1].agent.clone()
        })
    };
    // One that is kept stays where it is.
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.agents.claude_running_sessions = "keep".to_owned();
        });
    });
    follow("work", "home", cx);
    assert_eq!(agent(cx).as_deref(), Some("claude:work"));
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.agents.claude_running_sessions = String::new();
        });
    });
    // An idle one is started again with its conversation, without a question.
    follow("work", "home", cx);
    wait_for(&view, "resumed s-1 in home", cx);
    assert_eq!(agent(cx).as_deref(), Some("claude:home"));
    assert!(cx.read_entity(&view, |workbench, _| workbench.confirmation.is_none()));
    // One with something typed is asked about, and the question says what is lost.
    cx.update(|_, cx| {
        let pane = view.read(cx).active_view().expect("a pane");
        pane.read(cx).send_bytes(b"half a prompt".to_vec());
    });
    follow("home", "work", cx);
    assert_eq!(agent(cx).as_deref(), Some("claude:home"));
    let said = asked(&view, cx).expect("a question");
    assert!(said.contains("Switched to work"), "{said}");
    assert!(said.contains("typed and not sent is lost"), "{said}");
    press("restart-sessions", cx);
    wait_for(&view, "resumed s-1 in work", cx);
    assert_eq!(agent(cx).as_deref(), Some("claude:work"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_menu_of_a_terminal_copies_what_it_shows(cx: &mut TestAppContext) {
    use crate::terminal_view::Asked;

    let (view, cx) = workbench(cx);
    cx.simulate_input("echo context-of-the-terminal");
    cx.simulate_keystrokes("enter");
    until(cx, "output", |cx| {
        cx.read_entity(&view, |this, cx| {
            let pane = this.active_pane().and_then(|id| this.panes.get(&id));
            pane.is_some_and(|p| {
                p.view
                    .read(cx)
                    .retained_text()
                    .contains("context-of-the-terminal")
            })
        })
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let id = this.active_pane().expect("a pane");
            this.pane_asked(id, Asked::CopyContext, window, cx);
        });
    });
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.is_some_and(|text| text.contains("context-of-the-terminal")));
}

#[gpui_kit::test]
fn the_approval_of_orca_yaml_is_taken_back_only_after_the_commands_are_named(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::component::init);
    let root = std::env::temp_dir().join(format!("orcxide-ui-approval-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    std::fs::write(
        repository.join("orca.yaml"),
        "scripts:\n  setup: make ready\n",
    )
    .expect("orca.yaml");
    let projects = Projects::open(Places {
        registry: root.join("registry.json"),
        worktrees: root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, backend, FontConfig::default(), window, cx)
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3200.)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            this.set_settings_files(Some(super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
        });
    });
    while view.read_with(cx, |workbench, _| workbench.sidebar.projects.is_empty()) {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let projects = super::settings::Section::Projects;
            this.open_settings_at(projects, window, cx);
            this.edit_project(repository.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("orca-yaml-revoke").is_none());
    press("orca-yaml-approve", cx);
    press("confirm-approve", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("orca-yaml-approve").is_none());

    press("orca-yaml-revoke", cx);
    let said = cx.read_entity(&view, |workbench, _| workbench.asked());
    assert!(said.expect("asked").contains("make ready"));
    // Nothing is taken back until that is answered.
    assert!(cx.debug_bounds("orca-yaml-approve").is_none());
    press("confirm-revoke", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("orca-yaml-approve").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn one_file_at_a_time_is_dropped_on_a_page(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let two = ["/w/a.html".into(), "/w/b.html".into()];
            this.open_dropped_file(&two, window, cx);
            assert_eq!(
                this.browser_said(),
                Some("Drop contains too many paths.".to_owned())
            );
        });
    });
}

#[gpui_kit::test]
fn a_local_base_that_is_behind_is_asked_about_from_the_second_time(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let behind = || orcxide_core::Behind {
        branch: "main".to_owned(),
        commits: 2,
    };
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.guide.setup.kept = crate::education::Education::default();
            this.suggest_for("/w/one".into(), behind(), cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("stale-base").is_none());
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.suggest_for("/w/two".into(), behind(), cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("base-keep").is_some());
    press("base-not-now", cx);
    assert!(cx.debug_bounds("stale-base").is_none());
}

/// The command is registered and removed only after the question, which names the place.
#[gpui_kit::test]
fn the_command_is_registered_in_path_after_a_question(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-command-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    std::fs::write(root.join("program"), "").expect("write");
    let link = root.join("bin/orcxide");
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1200.), px(3400.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_command_link(link.clone(), root.join("program"));
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.open_settings_at(Section::General, window, cx);
        });
    });
    cx.run_until_parked();
    for registered in [true, false] {
        click_selector("command-link", cx);
        cx.run_until_parked();
        let asked = asked(&view, cx).expect("asked");
        assert!(asked.contains("orcxide"), "{asked}");
        assert_eq!(
            link.is_symlink(),
            !registered,
            "nothing is done before the answer"
        );
        click_selector("command-link-do", cx);
        cx.run_until_parked();
        assert_eq!(link.is_symlink(), registered);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_group_is_dragged_past_another_and_a_project_does_not_go_into_one(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-drag-group-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("registry"));
    let paths = ["one", "two", "three"].map(|name| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).expect("directory");
        git(&path, &["init", "-q", "-b", "main"]);
        projects.add(&path).expect("added");
        path
    });
    let (view, cx) = workbench(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    view.update_in(cx, |this, window, cx| {
        this.backend = Backend::Local(Some(projects));
        this.refresh(window, cx);
    });
    cx.run_until_parked();
    for (path, id) in [(&paths[0], "g"), (&paths[1], "g"), (&paths[2], "h")] {
        view.update_in(cx, |this, window, cx| {
            let group = orcxide_core::ProjectGroup {
                id: id.to_owned(),
                name: id.to_owned(),
                folder: None,
            };
            this.set_project_group(path, Some(group), window, cx);
        });
        cx.run_until_parked();
    }
    view.update(cx, |this, cx| {
        let order = super::listing::ProjectOrder::Manual;
        this.arrange_window(|view| view.list.project_order = order, cx);
    });
    cx.run_until_parked();
    let listed = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, cx| {
            let groups = this.groups(cx).into_iter();
            let projects = groups.filter_map(|group| match group.head {
                super::listing::Head::Project(at) => {
                    Some(this.sidebar.projects[at].repository.name.clone())
                }
                _ => None,
            });
            projects.collect::<Vec<_>>()
        })
    };
    assert_eq!(listed(cx), ["one", "two", "three"]);
    drag("project-group:h", "project-group:g", cx);
    assert_eq!(listed(cx), ["three", "one", "two"]);
    drag("project-group:h", "project-group:g", cx);
    assert_eq!(listed(cx), ["one", "two", "three"]);
    // Onto the heading of a group, a project stays where it is.
    drag("project-2", "project-group:g", cx);
    assert_eq!(listed(cx), ["one", "two", "three"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_pinned_page_comes_first_and_is_not_closed_with_the_others(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.give_page_for_test("p", "https://p.example/");
            workbench.give_page_for_test("q", "https://q.example/");
            workbench.pin_page("q", true, cx);
            workbench.ask_close_other_pages("p", window, cx);
        });
    });
    cx.run_until_parked();
    // The only other page is pinned: there is nothing to ask about.
    assert!(cx.debug_bounds("close-others").is_none());
    let row = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.page_row_for_test())
    };
    assert_eq!(row(cx), ["q", "p"]);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| workbench.pin_page("q", false, cx));
    });
    assert_eq!(row(cx), ["p", "q"]);
}

#[gpui_kit::test]
fn the_page_of_the_mobile_emulator_lists_the_devices_and_asks_nothing_while_off(
    cx: &mut TestAppContext,
) {
    let root = crate::speech::tests::tempfile_directory("emulator-page");
    let sdk = root.join("sdk");
    for folder in ["platform-tools", "emulator"] {
        std::fs::create_dir_all(sdk.join(folder)).expect("directory");
    }
    crate::stand_in::write(
        sdk.join("platform-tools/adb"),
        "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/asked\"\necho 'List of devices attached'\n",
    );
    crate::stand_in::write(sdk.join("emulator/emulator"), "#!/bin/sh\necho Pixel_8\n");
    let user = root.join("config.toml");
    let written = format!(
        "[mobile_emulator]\nopening = \"specific\"\nandroid_sdk_path = \"{}\"\n",
        sdk.display()
    );
    std::fs::write(&user, written).expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: user.clone(),
                managed: root.join("managed.toml"),
            }));
            workbench.open_settings_at(super::settings::Section::MobileEmulator, window, cx);
        });
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(3000.0)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("emulator-badge-Ready").is_some());
    assert!(cx.debug_bounds("emulator-device").is_some());
    assert!(cx.debug_bounds("android-sdk-clear").is_some());
    let asked = || std::fs::read_to_string(sdk.join("platform-tools/asked")).unwrap_or_default();
    let before = asked();
    assert!(before.contains("devices -l"), "{before}");
    // Turned off, nothing more is asked of `adb`.
    press("setting-mobile_emulator.enabled", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("emulator-badge-Disabled").is_some());
    assert_eq!(asked(), before);
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn the_tab_of_the_mobile_emulator_shows_the_device_and_asks_before_it_is_shut_down(
    cx: &mut TestAppContext,
) {
    let root = crate::speech::tests::tempfile_directory("emulator-pane");
    let sdk = root.join("sdk");
    let tools = sdk.join("platform-tools");
    for folder in ["platform-tools", "emulator"] {
        std::fs::create_dir_all(sdk.join(folder)).expect("directory");
    }
    image::RgbaImage::new(100, 200)
        .save(tools.join("screen.png"))
        .expect("a picture");
    crate::stand_in::write(
        tools.join("adb"),
        r#"#!/bin/sh
here="$(dirname "$0")"
echo "$*" >> "$here/asked"
case "$*" in
  "devices -l") printf 'List of devices attached\nemulator-5554 device model:sdk\n' ;;
  *"emu avd name") printf 'Pixel_8\nOK\n' ;;
  *sys.boot_completed) echo 1 ;;
  *"screencap -p") cat "$here/screen.png" ;;
  *"dumpsys window displays") echo 'mDisplayId=0 init=100x200 cur=100x200' ;;
esac
"#,
    );
    crate::stand_in::write(sdk.join("emulator/emulator"), "#!/bin/sh\necho Pixel_8\n");
    let user = root.join("config.toml");
    let written = format!(
        "[mobile_emulator]\nopening = \"specific\"\ndefault_device = \"Pixel_8\"\nandroid_sdk_path = \"{}\"\n",
        sdk.display()
    );
    std::fs::write(&user, written).expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: user.clone(),
                managed: root.join("managed.toml"),
            }));
            workbench.emulator.state = Some(root.join("state"));
            workbench.open_emulator(window, cx);
        });
    });
    cx.run_until_parked();
    let asked = || std::fs::read_to_string(tools.join("asked")).unwrap_or_default();
    assert!(cx.debug_bounds("emulator-tab").is_some());
    assert!(cx.debug_bounds("emulator-screen").is_some(), "{}", asked());
    press("emulator-screen", cx);
    assert!(asked().contains("input tap"), "{}", asked());
    press("emulator-home", cx);
    assert!(asked().contains("input keyevent 3"), "{}", asked());
    press("emulator-shutdown", cx);
    assert!(!asked().contains("emu kill"), "{}", asked());
    press("emulator-shutdown-confirm", cx);
    assert!(asked().contains("emu kill"), "{}", asked());
}

fn wait_until_shown(selector: &'static str, cx: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if cx.debug_bounds(selector).is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "{selector} is not shown");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
fn a_newer_release_is_downloaded_checked_and_installed_when_update_is_pressed(
    cx: &mut TestAppContext,
) {
    let root = crate::speech::tests::tempfile_directory("app-update");
    let (home, source) = (root.join("home"), root.join("source"));
    std::fs::create_dir_all(&source).expect("directory");
    std::fs::write(source.join("orcxide"), "the new program").expect("written");
    let archive = root.join("release.tar.gz");
    let packed = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&source)
        .arg("orcxide")
        .status()
        .expect("tar");
    assert!(packed.success());
    // Downloads are the files that are named as the address ends.
    let curl = root.join("curl");
    crate::stand_in::write(
        &curl,
        "#!/bin/sh\nwhile [ \"$1\" != -- ]; do [ \"$1\" = --output ] && to=\"$2\"; shift; done\ncp \"$(dirname \"$0\")/${2##*/}\" \"$to\"\n",
    );
    std::fs::write(root.join("sum"), "0000  orcxide\n").expect("written");
    // As `orcxide app install` leaves it.
    let installed = || crate::cli::app::Places::new(&home, None);
    let first = root.join("first");
    std::fs::write(&first, "the old program").expect("written");
    crate::cli::app::install(&first, &installed()).expect("installed");
    let program = installed().program().to_owned();

    let arch = std::env::consts::ARCH;
    let name = format!("orcxide-99.0.0-{arch}-linux.tar.gz");
    let feed = format!(
        r#"{{"tag_name":"v99.0.0","html_url":"https://example.invalid/n","assets":[{{"name":"{name}","browser_download_url":"https://example.invalid/release.tar.gz"}},{{"name":"{name}.sha256","browser_download_url":"https://example.invalid/sum"}}]}}"#
    );
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            workbench.set_update_installer(installed(), &program, root.join("download"));
            workbench.download_updates_with(curl.display().to_string());
            workbench.ask_releases_of(crate::updates::serve("200 OK", feed.leak()));
            workbench.check_for_updates_in_settings(window, cx);
        });
    });
    // Tall enough for the row at the end of the general settings.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3400.)));
    wait_until_shown("settings-update-install", cx);
    press("settings-update-install", cx);
    wait_until_shown("settings-update-retry", cx);
    assert_eq!(
        std::fs::read_to_string(&program).expect("read"),
        "the old program"
    );

    let summed = std::process::Command::new("sha256sum")
        .arg(&archive)
        .output()
        .expect("sha256sum");
    let sum = String::from_utf8(summed.stdout).expect("text");
    let sum = sum.split_whitespace().next().expect("a sum");
    std::fs::write(root.join("sum"), format!("{sum}  {name}\n")).expect("written");
    press("settings-update-retry", cx);
    wait_until_shown("settings-update-restart", cx);
    assert_eq!(
        std::fs::read_to_string(&program).expect("read"),
        "the new program"
    );
}

#[gpui_kit::test]
fn a_window_material_that_the_window_does_not_have_yet_asks_for_a_restart(cx: &mut TestAppContext) {
    let root = crate::speech::tests::tempfile_directory("window-material-restart");
    let user = root.join("config.toml");
    std::fs::write(&user, "").expect("written");
    let (view, cx) = workbench(cx);
    let open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.set_settings_files(Some(SettingsFiles {
                    user: user.clone(),
                    managed: root.join("managed.toml"),
                }));
                workbench.open_settings_at(super::settings::Section::Appearance, window, cx);
            });
        });
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.0), gpui_kit::px(6000.0)));
        cx.run_until_parked();
    };
    open(cx);
    assert!(
        cx.debug_bounds("setting-appearance.window_material")
            .is_some()
    );
    assert!(cx.debug_bounds("window-material-banner").is_none());
    let written =
        "[appearance]\nwindow_material = \"translucent\"\n[terminal]\nbackground_opacity = 0.5\n";
    std::fs::write(&user, written).expect("written");
    open(cx);
    assert!(cx.debug_bounds("window-material-banner").is_some());
    // As the program is after it has started again.
    cx.update(|_, cx| crate::look::make_see_through(cx));
    open(cx);
    assert!(cx.debug_bounds("window-material-banner").is_none());
}
