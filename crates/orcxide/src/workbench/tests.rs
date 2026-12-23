//! Tabs and panes in a window without a display, with real shells behind them.

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::{Workbench, bind_keys};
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
    let (view, cx) =
        cx.add_window_view(|window, cx| Workbench::new(options, FontConfig::default(), window, cx));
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
