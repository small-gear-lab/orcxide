//! Tabs and panes in a window without a display, with real shells behind them.

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_protocol::RuntimeDirectory;
use orcxide_terminal::SpawnOptions;

use super::{Workbench, bind_keys};
use crate::backend::{Backend, Client};
use crate::config::FontConfig;

fn workbench(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(options, Backend::Local, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    (view, cx)
}

/// The number of panes of each tab, and which tab is shown.
fn shape(view: &Entity<Workbench>, cx: &VisualTestContext) -> (Vec<usize>, usize) {
    cx.read_entity(view, |workbench, _| {
        let panes = workbench.tabs.iter().map(|tab| tab.layout.panes().len());
        (panes.collect(), workbench.current)
    })
}

#[gpui_kit::test]
fn keys_open_split_switch_and_close(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    assert_eq!(shape(&view, cx), (vec![1], 0));
    cx.simulate_keystrokes("ctrl-shift-d");
    cx.simulate_keystrokes("alt-shift-d");
    assert_eq!(shape(&view, cx), (vec![3], 0));
    cx.simulate_keystrokes("ctrl-shift-t");
    assert_eq!(shape(&view, cx), (vec![3, 1], 1));
    cx.simulate_keystrokes("ctrl-pageup");
    assert_eq!(shape(&view, cx), (vec![3, 1], 0));
    cx.simulate_keystrokes("ctrl-shift-w");
    assert_eq!(shape(&view, cx), (vec![2, 1], 0));
    cx.simulate_keystrokes("ctrl-pagedown ctrl-shift-w");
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
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let client = loop {
        if let Ok(client) = Client::connect(directory) {
            break client;
        }
        assert!(Instant::now() < deadline, "no daemon");
        std::thread::sleep(Duration::from_millis(5));
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            SpawnOptions::default(),
            Backend::Daemon(client),
            FontConfig::default(),
            window,
            cx,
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
    let daemon = std::thread::spawn(move || orcxide_daemon::serve(&served));

    {
        let (view, cx) = connected(&directory, first);
        cx.simulate_keystrokes("ctrl-shift-d");
        cx.simulate_keystrokes("ctrl-shift-t");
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

    let mut stream = orcxide_protocol::connect(&directory).expect("connect");
    orcxide_protocol::write_frame(
        &mut stream,
        &orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop),
    )
    .expect("stop");
    assert!(daemon.join().expect("join").expect("serve"));
    let _ = std::fs::remove_dir_all(directory.path());
}
