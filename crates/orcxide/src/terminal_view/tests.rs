//! The pane in a window without a display, with a real PTY behind it.

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::{TerminalView, bind_keys};
use crate::config::FontConfig;
use gpui_kit::EntityInputHandler as _;

/// A pane that runs a shell script, with the terminal left as a program finds it.
fn pane<'a>(
    script: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<TerminalView>, &'a mut VisualTestContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        command: Some(("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])),
        working_directory: None,
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        TerminalView::new(options, FontConfig::default(), window, cx)
    });
    cx.run_until_parked();
    (view, cx)
}

/// Wait until a row of the screen reads `expected`.
fn wait_for(view: &Entity<TerminalView>, expected: &str, cx: &VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let snapshot = cx.read_entity(view, |view, _| {
            view.session
                .as_ref()
                .map(orcxide_terminal::Session::snapshot)
        });
        let rows: Vec<String> =
            snapshot.map_or_default(|s| (0..40).map(|row| s.row_text(row)).collect());
        if rows.iter().any(|row| row.trim_start() == expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no row {expected:?} in {rows:#?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Shows in hex the first `count` bytes that arrive.
fn dump(count: usize) -> String {
    format!("stty raw -echo; echo ready; head -c {count} | od -An -tx1; sleep 30")
}

#[gpui_kit::test]
fn typed_text_reaches_the_program(cx: &mut TestAppContext) {
    let (view, cx) = pane("read line; echo \"got $line\"; sleep 30", cx);
    cx.simulate_input("hello");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "got hello", cx);
}

#[gpui_kit::test]
fn special_keys_are_sent_as_escape_sequences(cx: &mut TestAppContext) {
    let (view, cx) = pane(&dump(9), cx);
    wait_for(&view, "ready", cx);
    cx.simulate_keystrokes("tab shift-tab up ctrl-c escape");
    wait_for(&view, "09 1b 5b 5a 1b 5b 41 03 1b", cx);
}

#[gpui_kit::test]
fn a_composition_is_sent_only_when_it_is_committed(cx: &mut TestAppContext) {
    let (view, cx) = pane(&dump(6), cx);
    wait_for(&view, "ready", cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.replace_and_mark_text_in_range(None, "にほん", None, window, cx);
        });
    });
    // While composing, the keys are the input method's: nothing of this Enter is sent.
    cx.simulate_keystrokes("enter");
    assert_eq!(
        cx.read_entity(&view, |view, _| view.preedit.clone()),
        "にほん"
    );
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.replace_text_in_range(None, "日本", window, cx);
        });
    });
    wait_for(&view, "e6 97 a5 e6 9c ac", cx);
}
