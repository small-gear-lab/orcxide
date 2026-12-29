//! Sound and video in a tab, and the notes on a video. The clips are made here, and the sound goes nowhere.

use super::*;
use gstreamer::prelude::*;

fn directory(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("directory");
    directory
}

fn make(pipeline: &str, file: &Path) {
    gstreamer::init().expect("gstreamer");
    let line = format!("{pipeline} ! filesink location=\"{}\"", file.display());
    let pipeline = gstreamer::parse::launch(&line).expect("pipeline");
    pipeline
        .set_state(gstreamer::State::Playing)
        .expect("started");
    let ended = pipeline.bus().expect("bus").timed_pop_filtered(
        gstreamer::ClockTime::from_seconds(60),
        &[gstreamer::MessageType::Eos],
    );
    assert!(ended.is_some(), "the clip is not made");
    pipeline.set_state(gstreamer::State::Null).expect("stopped");
}

fn show(view: &Entity<Workbench>, file: &Path, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(file, window, cx));
    });
    cx.run_until_parked();
}

/// Let the player and the window go on until what is waited for is shown.
fn until(selector: &'static str, cx: &mut VisualTestContext) {
    let begun = Instant::now();
    while cx.debug_bounds(selector).is_none() {
        let patient = begun.elapsed() < Duration::from_secs(30);
        assert!(patient, "{selector}");
        pass(cx);
    }
}

fn until_gone(selector: &'static str, cx: &mut VisualTestContext) {
    let begun = Instant::now();
    while cx.debug_bounds(selector).is_some() {
        let patient = begun.elapsed() < Duration::from_secs(30);
        assert!(patient, "{selector} is still shown");
        pass(cx);
    }
}

fn pass(cx: &VisualTestContext) {
    std::thread::sleep(Duration::from_millis(20));
    cx.executor().advance_clock(Duration::from_millis(40));
    cx.run_until_parked();
}

fn plays_past(view: &Entity<Workbench>, seconds: f64, cx: &VisualTestContext) {
    let begun = Instant::now();
    loop {
        if view.read_with(cx, Workbench::media_position) >= seconds {
            break;
        }
        let patient = begun.elapsed() < Duration::from_secs(30);
        assert!(patient, "{seconds}");
        pass(cx);
    }
}

fn passes(times: usize, cx: &VisualTestContext) {
    for _ in 0..times {
        pass(cx);
    }
}

/// The bounds of what is shown, once it has a size and keeps it.
fn settled(
    selector: &'static str,
    cx: &mut VisualTestContext,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    let begun = Instant::now();
    let (mut last, mut kept) = (None, 0);
    loop {
        let now = cx.debug_bounds(selector);
        kept = if now == last { kept + 1 } else { 0 };
        last = now;
        if let Some(bounds) = now
            && kept >= 5
            && bounds.size.width > gpui_kit::px(1.)
            && bounds.size.height > gpui_kit::px(1.)
        {
            return bounds;
        }
        assert!(begun.elapsed() < Duration::from_secs(30), "{selector}");
        pass(cx);
    }
}

/// Press at a part of the picture, drag to another, and let go.
fn mark(from: (f32, f32), to: (f32, f32), cx: &mut VisualTestContext) {
    // The frame takes its size once its picture is there, which takes real time under load.
    let frame = settled("video-frame", cx);
    let at = |part: (f32, f32)| {
        gpui_kit::point(
            frame.origin.x + frame.size.width * part.0,
            frame.origin.y + frame.size.height * part.1,
        )
    };
    let none = gpui_kit::Modifiers::default();
    cx.simulate_mouse_down(at(from), gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_move(at(to), gpui_kit::MouseButton::Left, none);
    cx.simulate_mouse_up(at(to), gpui_kit::MouseButton::Left, none);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_video_is_played_noted_and_not_closed_without_asking(cx: &mut TestAppContext) {
    let root = directory("video-tab");
    let file = root.join("clip.webm");
    make(
        "videotestsrc num-buffers=90 ! video/x-raw,width=320,height=240,framerate=30/1 ! vp8enc deadline=1 ! webmmux",
        &file,
    );
    let (view, cx) = super::workbench(cx);
    show(&view, &file, cx);
    until("media-picture", cx);
    passes(10, cx);

    // Space plays the file of the tab, and again stops it.
    let position = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        view.read_with(cx, Workbench::media_position)
    };
    assert!(position(&view, cx) < 0.01);
    cx.simulate_keystrokes("space");
    plays_past(&view, 0.3, cx);
    cx.simulate_keystrokes("space");
    passes(10, cx);
    let stopped = position(&view, cx);
    passes(10, cx);
    assert!((position(&view, cx) - stopped).abs() < 0.001);

    click_selector("media-annotate", cx);
    passes(5, cx);
    until("video-frame", cx);
    mark((0.25, 0.25), (0.25, 0.25), cx);
    until("video-note-box", cx);
    cx.simulate_input("too-dark");
    cx.simulate_keystrokes("enter");
    passes(3, cx);
    assert!(cx.debug_bounds("video-note-box").is_none());
    assert!(cx.debug_bounds("video-note-1").is_some());

    // On another frame the mark of the first is not shown.
    cx.simulate_keystrokes("end");
    until_gone("video-note-1", cx);
    mark((0.5, 0.5), (0.9, 0.8), cx);
    until("video-note-box", cx);
    cx.simulate_input("crop-this");
    // Escape keeps the words.
    cx.simulate_keystrokes("escape");
    passes(3, cx);
    let text = view.read_with(cx, Workbench::media_notes);
    assert!(
        text.starts_with(&format!("Notes on {}:\nAt 0:0", file.display())),
        "{text}"
    );
    assert!(
        text.contains("\n1. [pin at (25%, 25%)] too-dark\n"),
        "{text}"
    );
    assert!(
        text.contains("\n2. [box from (50%, 50%) to (90%, 80%)] crop-this"),
        "{text}"
    );

    // A note that is removed comes back.
    click_selector("video-note-2", cx);
    until("video-note-box", cx);
    click_selector("video-note-drop", cx);
    passes(3, cx);
    assert!(
        !view
            .read_with(cx, Workbench::media_notes)
            .contains("crop-this")
    );
    click_selector("video-undo", cx);
    passes(3, cx);
    assert!(
        view.read_with(cx, Workbench::media_notes)
            .contains("crop-this")
    );

    // Escape again leaves the window of the notes, which stay with the tab.
    cx.simulate_keystrokes("escape");
    passes(3, cx);
    assert!(cx.debug_bounds("video-notes").is_none());
    kept_until_discarded(&view, &root, cx);
    let _ = std::fs::remove_dir_all(&root);
}

fn noted(view: &Entity<Workbench>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, Workbench::media_notes)
        .contains("crop-this")
}

/// Nothing loses the notes unasked: not closing the tab or the window, not a delete, and not a file that is read
/// again.
fn kept_until_discarded(view: &Entity<Workbench>, root: &Path, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(cx.read_entity(view, |workbench, _| workbench.confirmation.is_some()));
    assert!(noted(view, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(noted(view, cx));

    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let lines = workbench.unsaved_under(&[root.to_owned()], cx);
            assert_eq!(lines.len(), 1);
            assert!(!workbench.may_close_window(window, cx));
            assert!(workbench.confirmation.is_some());
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let id = workbench.file().expect("a file").id;
            workbench.reload_file(id, window, cx);
        });
    });
    passes(10, cx);
    assert!(noted(view, cx));

    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    click_selector("discard", cx);
    assert!(cx.read_entity(view, |workbench, _| workbench.file().is_none()));
}

#[gpui_kit::test]
fn a_sound_has_no_notes_and_a_broken_file_says_so(cx: &mut TestAppContext) {
    let root = directory("sound-tab");
    let sound = root.join("tone.wav");
    make(
        "audiotestsrc num-buffers=50 samplesperbuffer=441 ! audio/x-raw,rate=44100 ! wavenc",
        &sound,
    );
    let broken = root.join("broken.mp4");
    std::fs::write(&broken, "this is text").expect("written");
    let (view, cx) = super::workbench(cx);
    show(&view, &sound, cx);
    until("media-play", cx);
    assert!(cx.debug_bounds("media-annotate").is_none());
    assert!(cx.debug_bounds("media-picture").is_none());
    assert!(cx.debug_bounds("open-default-app").is_some());
    click_selector("media-play", cx);
    plays_past(&view, 0.4, cx);

    show(&view, &broken, cx);
    until("media-failed", cx);
    assert!(cx.debug_bounds("media-annotate").is_none());
    assert!(cx.debug_bounds("open-default-app").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_notes_of_a_video_go_to_an_agent_and_are_kept_when_it_takes_none(cx: &mut TestAppContext) {
    let root = directory("video-send");
    let file = root.join("clip.webm");
    make(
        "videotestsrc num-buffers=30 ! video/x-raw,width=320,height=240,framerate=30/1 ! vp8enc deadline=1 ! webmmux",
        &file,
    );
    let (view, cx) = super::workbench(cx);
    show(&view, &file, cx);
    until("media-picture", cx);
    passes(10, cx);
    click_selector("media-annotate", cx);
    passes(5, cx);
    until("video-frame", cx);
    mark((0.5, 0.5), (0.5, 0.5), cx);
    until("video-note-box", cx);
    cx.simulate_input("sharper");
    let send = |cx: &mut VisualTestContext| {
        click_selector("video-send", cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("enter");
        passes(3, cx);
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.workspace_mut().tabs[0].agent = Some("claude".to_owned());
        });
    });
    // A shell is all that runs, as when the agent ended. What was being written is kept as a note.
    send(cx);
    assert!(cx.debug_bounds("video-notes").is_some());
    assert!(cx.debug_bounds("video-note-box").is_none());
    assert!(
        view.read_with(cx, Workbench::media_notes)
            .contains("sharper")
    );

    // A program of the name of an agent, which takes pasted text, stands in for it.
    let beside = directory("video-send-agent");
    crate::stand_in::write(beside.join("claude"), "printf '\\033[?2004h'\ncat\n");
    let started = format!("sh {}\r", beside.join("claude").display());
    let pane = cx.read_entity(&view, |workbench, _| {
        let tab = &workbench.workspace().tabs[0];
        workbench.panes[&tab.active].view.clone()
    });
    cx.update(|_, cx| pane.read(cx).send_bytes(started.clone().into_bytes()));
    let reader = cx.read_entity(&view, |workbench, _| workbench.reader(None));
    let begun = Instant::now();
    while cx.read_entity(&pane, |pane, _| pane.prompting(&reader).is_none()) {
        let patient = begun.elapsed() < Duration::from_secs(30);
        assert!(patient, "{started}");
        pass(cx);
    }
    send(cx);
    passes(5, cx);
    assert!(cx.debug_bounds("video-notes").is_none(), "they arrived");
    assert_eq!(view.read_with(cx, Workbench::media_notes), "");
    let begun = Instant::now();
    while !cx
        .read_entity(&pane, |pane, _| pane.screen_text())
        .contains("1. [pin at (50%, 50%)] sharper")
    {
        assert!(begun.elapsed() < Duration::from_secs(30), "not there");
        pass(cx);
    }
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&beside);
}
