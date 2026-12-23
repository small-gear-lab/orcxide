//! Real processes in a real PTY.

use std::time::{Duration, Instant};

use orcxide_terminal::{Event, Session, Size, Snapshot, SpawnOptions};

const SIZE: Size = Size {
    columns: 40,
    rows: 10,
    cell_width: 8,
    cell_height: 16,
};

/// Run a shell script and return the screen once it has ended.
fn run(script: &str) -> Snapshot {
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), script.to_owned()],
        )),
        working_directory: None,
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match events.try_recv() {
            Ok(Event::Exited) => return session.snapshot(),
            Ok(_) => {}
            Err(_) => {
                assert!(Instant::now() < deadline, "the process did not end");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[test]
fn output_is_on_the_screen_with_wide_characters() {
    let screen = run("printf 'a日本b\\r\\nnext'");
    assert_eq!(screen.row_text(0), "a日本b");
    assert_eq!(screen.row_text(1), "next");
    let columns: Vec<_> = screen
        .cells
        .iter()
        .filter(|c| c.row == 0)
        .map(|c| (c.column, c.wide))
        .collect();
    assert_eq!(columns, [(0, false), (1, true), (3, true), (5, false)]);
}

#[test]
fn the_process_sees_the_size_and_the_terminal_type() {
    let screen = run("stty size; printf '%s' \"$TERM\"");
    assert_eq!(screen.row_text(0), "10 40");
    assert_eq!(screen.row_text(1), "xterm-256color");
}

#[test]
fn questions_to_the_terminal_are_answered() {
    // Ask for the cursor position (DSR 6) and print the answer, without its escape.
    let screen = run(
        "stty raw -echo; printf '\\033[6n'; answer=$(dd bs=1 count=6 2>/dev/null | tr -d '\\033'); printf '\\r\\n%s' \"$answer\"",
    );
    assert_eq!(screen.row_text(1), "[1;1R");
}

#[test]
fn text_after_japanese_and_emoji_stays_in_its_column() {
    // Each line ends in a bar at column 6. The last one is a letter with a combining mark, which takes one column.
    let screen =
        run("printf '日本語|\\r\\n🦀🎉ab|\\r\\nか\\343\\202\\231きく|\\r\\nabcde\\314\\201f|'");
    for row in 0..4 {
        let bar = screen
            .cells
            .iter()
            .find(|c| c.row == row && c.text == "|")
            .map(|c| c.column);
        assert_eq!(bar, Some(6), "row {row}: {:?}", screen.row_text(row));
    }
}
