//! The pane in a window without a display, with a real PTY behind it.

use std::time::{Duration, Instant};

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{
    AppContext as _, ClipboardItem, Entity, ExternalPaths, FileDropEvent, Image, ImageFormat,
    Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px,
};
use orcxide_terminal::{Cursor, Session, SpawnOptions};

use super::{FIRST_SIZE, PaneEvent, TerminalView, bind_keys};
use crate::config::{CursorStyle, FontConfig, LinkClick, TerminalConfig};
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
        ..SpawnOptions::default()
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        TerminalView::new(
            Session::spawn(options, FIRST_SIZE),
            FontConfig::default(),
            window,
            cx,
        )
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

/// The middle of a cell, as a point of the window.
fn cell(
    view: &Entity<TerminalView>,
    row: u16,
    column: f32,
    cx: &VisualTestContext,
) -> Point<Pixels> {
    let layout = cx
        .read_entity(view, |view, _| view.layout)
        .expect("the pane was drawn");
    point(
        layout.origin.x + layout.cell.width * column,
        layout.origin.y + layout.cell.height * (f32::from(row) + 0.5),
    )
}

#[gpui_kit::test]
fn a_drag_selects_and_the_text_is_copied(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'hello world'; sleep 30", cx);
    wait_for(&view, "hello world", cx);
    let (from, to) = (cell(&view, 0, 6.1, cx), cell(&view, 0, 10.9, cx));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.simulate_keystrokes("ctrl-shift-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("world".to_owned())
    );
}

#[gpui_kit::test]
fn a_control_click_opens_a_link(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'see https://example.com/x.'; sleep 30", cx);
    wait_for(&view, "see https://example.com/x.", cx);
    let link = cell(&view, 0, 8.5, cx);
    cx.simulate_click(link, Modifiers::control());
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/x"));
}

#[gpui_kit::test]
fn the_search_field_keeps_its_keys_from_the_program(cx: &mut TestAppContext) {
    let (view, cx) = pane(
        "echo needle; stty raw -echo; echo ready; head -c 1 | od -An -tx1; sleep 30",
        cx,
    );
    wait_for(&view, "ready", cx);
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("needle");
    cx.simulate_keystrokes("enter");
    let selected = cx.read_entity(&view, |view, _| {
        view.session
            .as_ref()
            .and_then(orcxide_terminal::Session::selected_text)
    });
    assert_eq!(selected.as_deref(), Some("needle"));
    // Back in the terminal, the first byte the program reads is this one.
    cx.simulate_keystrokes("escape");
    cx.simulate_input("z");
    wait_for(&view, "7a", cx);
}

#[gpui_kit::test]
fn a_program_that_asks_for_the_mouse_gets_clicks_and_the_wheel(cx: &mut TestAppContext) {
    let (view, cx) = pane(
        "stty raw -echo; printf '\\033[?1000h\\033[?1006h'; echo ready; head -c 28 | od -An -c -w28; sleep 30",
        cx,
    );
    wait_for(&view, "ready", cx);
    let at = cell(&view, 1, 2.5, cx);
    cx.simulate_click(at, Modifiers::default());
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0.0, 1.0)),
        ..ScrollEvent::default()
    });
    wait_for(
        &view,
        r"033   [   <   0   ;   3   ;   2   M 033   [   <   0   ;   3   ;   2   m 033   [   <   6   4   ;   3   ;   2   M",
        cx,
    );
}

#[gpui_kit::test]
fn a_program_can_put_text_on_the_clipboard(cx: &mut TestAppContext) {
    // "copied" in base64.
    let (view, cx) = pane("printf '\\033]52;c;Y29waWVk\\007'; echo done; sleep 30", cx);
    wait_for(&view, "done", cx);
    // The screen can show the text before the view has handled what the program asked for.
    let deadline = Instant::now() + Duration::from_secs(10);
    let copied = loop {
        cx.run_until_parked();
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        if copied.is_some() || Instant::now() > deadline {
            break copied;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(copied, Some("copied".to_owned()));
}

#[gpui_kit::test]
fn a_double_click_selects_the_word(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'hello world'; sleep 30", cx);
    wait_for(&view, "hello world", cx);
    let position = cell(&view, 0, 8.5, cx);
    for click_count in 1..=2 {
        cx.simulate_event(gpui_kit::MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..gpui_kit::MouseDownEvent::default()
        });
        cx.simulate_event(gpui_kit::MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..gpui_kit::MouseUpEvent::default()
        });
    }
    cx.simulate_keystrokes("ctrl-shift-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("world".to_owned())
    );
}

#[gpui_kit::test]
fn a_link_is_marked_under_the_pointer(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'see https://example.com/x now'; sleep 30", cx);
    wait_for(&view, "see https://example.com/x now", cx);
    let link = cell(&view, 0, 8.5, cx);
    cx.simulate_mouse_move(link, None, Modifiers::default());
    let marked = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |view, _| {
            view.link.as_ref().map(|link| link.cells.clone())
        })
    };
    let cells: Vec<(u16, u16)> = (4..25).map(|column| (0, column)).collect();
    assert_eq!(marked(cx), Some(cells));
    let away = cell(&view, 0, 1.5, cx);
    cx.simulate_mouse_move(away, None, Modifiers::default());
    assert_eq!(marked(cx), None);
}

#[gpui_kit::test]
fn the_menu_of_a_right_click_copies_what_is_selected(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'hello world'; sleep 30", cx);
    wait_for(&view, "hello world", cx);
    let (from, to) = (cell(&view, 0, 6.1, cx), cell(&view, 0, 10.9, cx));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_down(to, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    // The first entry.
    cx.simulate_keystrokes("down enter");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("world".to_owned())
    );
}

#[gpui_kit::test]
fn a_program_that_asks_for_the_mouse_keeps_the_right_button(cx: &mut TestAppContext) {
    let (view, cx) = pane(
        "stty raw -echo; printf '\\033[?1000h\\033[?1006h'; echo ready; head -c 18 | od -An -c -w18; sleep 30",
        cx,
    );
    wait_for(&view, "ready", cx);
    let at = cell(&view, 1, 2.5, cx);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    wait_for(
        &view,
        r"033   [   <   2   ;   3   ;   2   M 033   [   <   2   ;   3   ;   2   m",
        cx,
    );
    // No menu took the keys: what is typed now is for the terminal.
    let focused = cx.update(|window, cx| view.read(cx).focus.is_focused(window));
    assert!(focused);
    // With Shift the menu opens all the same.
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::shift());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::shift());
    cx.run_until_parked();
    let focused = cx.update(|window, cx| view.read(cx).focus.is_focused(window));
    assert!(!focused);
}

#[gpui_kit::test]
fn dropped_files_are_typed_and_a_picture_of_the_clipboard_is_saved_and_pasted(
    cx: &mut TestAppContext,
) {
    let (view, cx) = pane("stty -echo; echo ready; cat", cx);
    wait_for(&view, "ready", cx);
    let at = cx.read_entity(&view, |view, _| view.cell_middle(0, 0).expect("drawn"));
    let paths = ["/x/it's here.txt", "/x/plain"].map(PathBuf::from);
    cx.simulate_event(FileDropEvent::Entered {
        position: at,
        paths: ExternalPaths(paths.into_iter().collect()),
    });
    cx.simulate_event(FileDropEvent::Submit { position: at });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    wait_for(&view, "'/x/it'\\''s here.txt' /x/plain", cx);

    let picture = Image::from_bytes(ImageFormat::Png, b"not really a picture".to_vec());
    cx.write_to_clipboard(ClipboardItem::new_image(&picture));
    cx.simulate_keystrokes("ctrl-shift-v enter");
    let deadline = Instant::now() + Duration::from_secs(10);
    let saved = loop {
        cx.run_until_parked();
        let shown = cx.read_entity(&view, |view, _| view.screen_text());
        // The path is longer than a row may be.
        let joined: String = shown.lines().collect();
        if let Some(from) = joined.find("orcxide-paste-")
            && let Some(to) = joined[from..].find(".png")
        {
            break std::env::temp_dir().join(&joined[from..from + to + 4]);
        }
        assert!(Instant::now() < deadline, "no path in {shown:?}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(std::fs::read(&saved).expect("saved"), picture.bytes);
    std::fs::remove_file(saved).expect("removed");
}

#[gpui_kit::test]
fn the_scrollbar_goes_through_the_history_and_is_not_the_programs(cx: &mut TestAppContext) {
    let (view, cx) = pane(
        "i=1; while [ $i -le 200 ]; do echo line$i; i=$((i+1)); done; printf '\\033[H\\033[2J'; echo ready; sleep 30",
        cx,
    );
    wait_for(&view, "ready", cx);
    let offset = |cx: &VisualTestContext| {
        cx.read_entity(&view, |view, _| {
            view.session.as_ref().map(|s| s.snapshot().offset)
        })
    };
    // Without the pointer over it, the newest output shows no thumb.
    cx.simulate_mouse_move(point(px(-10.0), px(-10.0)), None, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&view, |view, _| view.thumb()), None);
    let thumb = |cx: &VisualTestContext| cx.read_entity(&view, |view, _| view.thumb());
    let over = cell(&view, 1, 1.0, cx);
    cx.simulate_mouse_move(over, None, Modifiers::default());
    let at_bottom = thumb(cx).expect("thumb").bounds;
    // A press at the top of the strip, and the drag that follows, reach the oldest line.
    let top = point(at_bottom.center().x, px(8.0));
    cx.simulate_mouse_down(top, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(top.x, px(0.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(top, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(offset(cx) > Some(150), "{:?}", offset(cx));
    assert!(thumb(cx).expect("thumb").bounds.top() < at_bottom.top());
    assert!(cx.read_entity(&view, |view, _| {
        view.session
            .as_ref()
            .and_then(Session::selected_text)
            .is_none()
    }));
}

#[gpui_kit::test]
fn the_search_counts_its_matches_and_takes_case_and_expressions(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo Needle needle n33dle; echo ready; sleep 30", cx);
    wait_for(&view, "ready", cx);
    let status = |cx: &VisualTestContext| {
        cx.read_entity(&view, |view, _| {
            view.find
                .as_ref()
                .and_then(|find| find.status.said())
                .map(|said| said.to_string())
        })
    };
    cx.simulate_keystrokes("ctrl-f");
    assert_eq!(status(cx), None);
    cx.simulate_input("needle");
    assert_eq!(status(cx).as_deref(), Some("1/2"));
    cx.simulate_keystrokes("enter");
    assert_eq!(status(cx).as_deref(), Some("2/2"));
    cx.simulate_keystrokes("enter");
    assert_eq!(status(cx).as_deref(), Some("1/2"));
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(status(cx).as_deref(), Some("2/2"));
    let marked = cx.read_entity(&view, |view, _| {
        view.session.as_ref().map(|session| {
            session
                .snapshot()
                .cells
                .iter()
                .filter(|cell| cell.found.is_some())
                .count()
        })
    });
    assert_eq!(marked, Some(12));
    // Escape closes the panel and takes the marks away; opened again, what was typed is replaced.
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("zzz");
    assert_eq!(status(cx).as_deref(), Some("No results"));
}

#[gpui_kit::test]
fn what_the_settings_say_reaches_an_open_pane(cx: &mut TestAppContext) {
    let (view, cx) = pane(
        "i=0; while [ $i -lt 1500 ]; do echo $i; i=$((i+1)); done; echo ready; sleep 30",
        cx,
    );
    let settings = TerminalConfig {
        cursor_style: CursorStyle::Underline,
        cursor_blink: false,
        scrollback_rows: 1_000,
        ..TerminalConfig::default()
    };
    let screen = |cx: &VisualTestContext| {
        cx.read_entity(&view, |view, _| {
            view.session.as_ref().map(Session::snapshot)
        })
        .expect("a session")
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.configure(FontConfig::default(), settings, cx);
        });
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(0..200).any(|row| screen(cx).row_text(row) == "ready") {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "{:?}", screen(cx));
        std::thread::sleep(Duration::from_millis(10));
    }
    let screen = screen(cx);
    assert_eq!(screen.history, 1_000);
    assert_eq!((screen.shape, screen.blinks), (Cursor::Underline, false));
}

#[gpui_kit::test]
fn a_zoom_changes_the_cells_of_one_pane_until_it_is_reset(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo ready; sleep 30", cx);
    wait_for(&view, "ready", cx);
    let rows = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read_entity(&view, |view, _| {
            view.session.as_ref().map(|session| session.size().rows)
        })
    };
    let usual = rows(cx);
    let zoom = |by: Option<f32>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |view, cx| view.zoom_by(by, cx)));
    };
    for _ in 0..3 {
        zoom(Some(1.0), cx);
    }
    assert!((cx.read_entity(&view, |view, _| view.size()) - 17.0).abs() < f32::EPSILON);
    assert!(rows(cx) < usual);
    zoom(None, cx);
    assert_eq!(rows(cx), usual);
}

#[gpui_kit::test]
fn keys_are_sent_as_a_program_that_asks_for_the_keyboard_of_kitty_wants_them(
    cx: &mut TestAppContext,
) {
    // Shift+Enter and Shift+Tab, seven bytes and six.
    let script = format!("printf '\\033[>1u'; {}", dump(13));
    let (view, cx) = pane(&script, cx);
    wait_for(&view, "ready", cx);
    cx.simulate_keystrokes("shift-enter shift-tab");
    wait_for(&view, "1b 5b 31 33 3b 32 75 1b 5b 39 3b 32 75", cx);
}

#[gpui_kit::test]
fn a_picture_in_the_output_is_drawn(cx: &mut TestAppContext) {
    let script = "printf '\\033Pq#1;2;100;0;0#1!16~\\033\\\\\\r\\nend'; sleep 30";
    let (view, cx) = pane(script, cx);
    wait_for(&view, "end", cx);
    cx.run_until_parked();
    let slices = cx.read_entity(&view, |view, _| {
        view.session.as_ref().map(|s| s.snapshot().pictures.len())
    });
    assert_eq!(slices, Some(1));
}

#[gpui_kit::test]
fn the_settings_say_what_reaches_the_clipboard(cx: &mut TestAppContext) {
    let (view, cx) = pane("printf '  one\\n    two\\n'; sleep 30", cx);
    wait_for(&view, "two", cx);
    let copied = |cx: &mut VisualTestContext| {
        view.update(cx, |view, cx| {
            view.select_all(cx);
            view.copy(cx);
        });
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        text.unwrap_or_default().trim_end().to_owned()
    };
    assert_eq!(copied(cx), "one\n  two");
    view.update(cx, |view, cx| {
        let settings = TerminalConfig {
            trim_on_copy: false,
            ..TerminalConfig::default()
        };
        view.configure(FontConfig::default(), settings, cx);
    });
    assert_eq!(copied(cx), "  one\n    two");
}

#[gpui_kit::test]
fn control_c_copies_a_selection_and_interrupts_without_one(cx: &mut TestAppContext) {
    let (view, cx) = pane(&format!("echo pick; {}", dump(3)), cx);
    wait_for(&view, "ready", cx);
    // Nothing selected: Ctrl+Shift+C is nobody's, Ctrl+C is the program's.
    cx.simulate_keystrokes("ctrl-shift-c ctrl-c");
    cx.write_to_clipboard(ClipboardItem::new_string("old".to_owned()));
    cx.dispatch_action(super::SelectAll);
    cx.simulate_keystrokes("ctrl-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(
        copied.is_some_and(|text| text.contains("pick")),
        "not copied"
    );
    // The key that copied was not sent; Shift+Insert and Ctrl+V paste.
    cx.write_to_clipboard(ClipboardItem::new_string("a".to_owned()));
    cx.simulate_keystrokes("shift-insert ctrl-v");
    wait_for(&view, "03 61 61", cx);
}

#[gpui_kit::test]
fn a_plain_click_on_a_link_offers_to_open_or_copy_it(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'see https://example.com/x now'; sleep 30", cx);
    wait_for(&view, "see https://example.com/x now", cx);
    let link = cell(&view, 0, 8.5, cx);
    cx.simulate_click(link, Modifiers::default());
    assert_eq!(cx.opened_url(), None);
    let press = |selector: &'static str, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let at = cx.debug_bounds(selector).expect("shown").center();
        cx.simulate_click(at, Modifiers::default());
    };
    press("link-copy", cx);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("https://example.com/x".to_owned())
    );
    press("link-row-0", cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/x"));
    cx.run_until_parked();
    assert!(cx.debug_bounds("link-card").is_none());
}

#[gpui_kit::test]
fn a_task_id_and_a_handle_are_links_with_nothing_to_copy(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'ran task_a1 on term_7'; sleep 30", cx);
    wait_for(&view, "ran task_a1 on term_7", cx);
    let asked = Rc::new(RefCell::new(Vec::new()));
    let told = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PaneEvent, _| {
            if matches!(event, PaneEvent::OpenTask(_) | PaneEvent::OpenTerminal(_)) {
                told.borrow_mut().push(event.clone());
            }
        })
        .detach();
    });
    for column in [5.5, 16.5] {
        let link = cell(&view, 0, column, cx);
        cx.simulate_click(link, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("link-card").is_some());
        assert!(cx.debug_bounds("link-copy").is_none());
        let row = cx.debug_bounds("link-row-0").expect("a row").center();
        cx.simulate_click(row, Modifiers::default());
        cx.run_until_parked();
    }
    assert_eq!(
        *asked.borrow(),
        [
            PaneEvent::OpenTask("task_a1".to_owned()),
            PaneEvent::OpenTerminal("term_7".to_owned())
        ]
    );
}

#[gpui_kit::test]
fn a_click_on_a_link_does_what_is_chosen_for_it(cx: &mut TestAppContext) {
    let (view, cx) = pane("echo 'see https://example.com/x now'; sleep 30", cx);
    wait_for(&view, "see https://example.com/x now", cx);
    let link = cell(&view, 0, 8.5, cx);
    let choose = |click, middle, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let settings = TerminalConfig {
                    link_click: click,
                    link_middle_click: middle,
                    ..TerminalConfig::default()
                };
                view.configure(FontConfig::default(), settings, cx);
            });
        });
        cx.run_until_parked();
    };
    let middle = |cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(link, MouseButton::Middle, Modifiers::default());
        cx.simulate_mouse_up(link, MouseButton::Middle, Modifiers::default());
        cx.run_until_parked();
    };
    choose(LinkClick::Usual, LinkClick::Usual, cx);
    cx.simulate_click(link, Modifiers::default());
    middle(cx);
    assert_eq!(cx.opened_url(), None);
    assert!(cx.debug_bounds("link-card").is_none());
    choose(LinkClick::Usual, LinkClick::Actions, cx);
    middle(cx);
    assert!(cx.debug_bounds("link-card").is_some());
    assert_eq!(cx.opened_url(), None);
    // The card that is open would take the next click.
    cx.update(|_, cx| view.update(cx, |view, _| view.actions = None));
    choose(LinkClick::Open, LinkClick::Usual, cx);
    cx.simulate_click(link, Modifiers::default());
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/x"));
}

#[gpui_kit::test]
fn typing_on_a_host_is_shown_before_it_is_echoed(cx: &mut TestAppContext) {
    // A program that echoes the first key and no other.
    let script = "stty raw -echo; printf '$ '; head -c 1 >/dev/null; printf a; sleep 30";
    let (view, cx) = pane(script, cx);
    wait_for(&view, "$", cx);
    view.update(cx, |view, _| {
        view.settings.predictive_echo = crate::config::PredictiveEcho::Always;
        view.host = Some(super::drop::HostFiles {
            reach: crate::remotes::Reach {
                options: Vec::new(),
                sshfs_options: Vec::new(),
                destination: "nowhere".to_owned(),
            },
            ssh: "ssh".into(),
            directory: None,
        });
    });
    let shown = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let view = view.read(cx);
            let session = view.session.as_ref().expect("running");
            let mut snapshot = session.snapshot();
            let style = view.settings.predictive_echo_style;
            view.echo.draw(&mut snapshot, &view.palette(cx), style);
            snapshot.row_text(0)
        })
    };
    cx.simulate_input("a");
    wait_for(&view, "$ a", cx);
    cx.run_until_parked();
    cx.simulate_input("b");
    assert_eq!(shown(cx), "$ ab");
    // Something else that is sent takes the prediction back.
    view.update(cx, |view, _| view.send_bytes(b"x".to_vec()));
    assert_eq!(shown(cx), "$ a");
}
