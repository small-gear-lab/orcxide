//! Clips that are made for the test are read and played, with the sound going nowhere.
#![cfg(target_os = "linux")]

use gstreamer::prelude::*;
use orcxide_media::{Player, Run, Sound, State};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn scratch(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("orcxide-media-{name}-{}", std::process::id()));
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
    let bus = pipeline.bus().expect("bus");
    let message = bus.timed_pop_filtered(
        gstreamer::ClockTime::from_seconds(60),
        &[gstreamer::MessageType::Eos, gstreamer::MessageType::Error],
    );
    assert!(
        matches!(
            message.as_ref().map(|message| message.view()),
            Some(gstreamer::MessageView::Eos(_))
        ),
        "{message:?}"
    );
    pipeline.set_state(gstreamer::State::Null).expect("stopped");
}

/// Two seconds of 64 by 48 pixels.
fn video(directory: &Path) -> PathBuf {
    let file = directory.join("clip.webm");
    make(
        "videotestsrc num-buffers=60 ! video/x-raw,width=64,height=48,framerate=30/1 ! vp8enc ! webmmux",
        &file,
    );
    file
}

fn until(player: &mut Player, what: &str, done: impl Fn(&State) -> bool) -> State {
    let begun = Instant::now();
    loop {
        let state = player.state();
        if done(&state) {
            return state;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(30),
            "{what}: {state:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_video_shows_its_pictures_is_moved_and_ends() {
    let directory = scratch("video");
    let mut player = Player::open(&video(&directory), true, Sound::Silent).expect("player");
    let state = until(&mut player, "read", |state| state.ready && !state.settling);
    assert_eq!(state.run, Run::Paused);
    assert_eq!(state.size, Some((64, 48)));
    assert!((state.duration.expect("duration") - 2.0).abs() < 0.1);
    assert!(state.seekable);
    let first = player.frame().expect("the first picture, while paused");
    assert_eq!((first.width, first.height), (64, 48));
    assert_eq!(first.bgra.len(), 64 * 48 * 4);
    assert!(player.frame().is_none(), "a picture is taken once");

    player.seek(1.0);
    let state = until(&mut player, "moved", |state| !state.settling);
    assert!((state.position - 1.0).abs() < 0.1, "{state:?}");
    let moved = player.frame().expect("the picture there");
    assert_ne!(moved.bgra, first.bgra);

    player.set_rate(2.0);
    player.play();
    let state = until(&mut player, "ended", |state| state.run == Run::Ended);
    assert!(state.duration.is_some());
    // Playing again starts over.
    player.play();
    let state = until(&mut player, "again", |state| {
        !state.settling && state.position < 1.0
    });
    assert_eq!(state.run, Run::Playing);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn a_sound_has_a_length_and_no_pictures() {
    let directory = scratch("sound");
    let file = directory.join("tone.wav");
    make(
        "audiotestsrc num-buffers=50 samplesperbuffer=441 ! audio/x-raw,rate=44100 ! wavenc",
        &file,
    );
    let mut player = Player::open(&file, false, Sound::Silent).expect("player");
    let state = until(&mut player, "read", |state| state.ready && !state.settling);
    assert_eq!(state.size, None);
    assert!((state.duration.expect("duration") - 0.5).abs() < 0.05);
    player.set_volume(0.5);
    player.set_muted(true);
    player.play();
    until(&mut player, "ended", |state| state.run == Run::Ended);
    assert!(player.frame().is_none());
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn what_is_no_video_fails() {
    let directory = scratch("broken");
    let file = directory.join("broken.mp4");
    std::fs::write(&file, "this is text").expect("written");
    let mut player = Player::open(&file, true, Sound::Silent).expect("player");
    until(&mut player, "failed", |state| state.run == Run::Failed);
    let _ = std::fs::remove_dir_all(directory);
}
