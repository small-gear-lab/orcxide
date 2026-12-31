//! Real processes in a real PTY.

use std::time::{Duration, Instant};

use orcxide_terminal::{
    BadPattern, Cursor, Event, IMAGES_VARIABLE, Options, Position, ProgramState, Query,
    SelectionKind, Session, Size, Snapshot, SpawnOptions, Towards, Wipe,
};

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
        ..SpawnOptions::default()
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

/// Run a script and keep the session, to work on what it left on the screen.
fn finished(script: &str) -> Session {
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), script.to_owned()],
        )),
        ..SpawnOptions::default()
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    while events.try_recv() != Ok(Event::Exited) {
        assert!(Instant::now() < deadline, "the process did not end");
        std::thread::sleep(Duration::from_millis(1));
    }
    session
}

const fn at(row: u16, column: u16, right_half: bool) -> Position {
    Position {
        row,
        column,
        right_half,
    }
}

#[test]
fn text_is_selected_by_characters_words_and_lines() {
    let session = finished("printf 'hello world\\r\\n日本語です'");
    session.start_selection(SelectionKind::Characters, at(0, 6, false));
    session.update_selection(at(1, 3, true));
    assert_eq!(session.selected_text().as_deref(), Some("world\n日本"));
    assert!(session.snapshot().cells.iter().any(|c| c.selected));

    session.start_selection(SelectionKind::Words, at(0, 1, false));
    assert_eq!(session.selected_text().as_deref(), Some("hello"));
    session.start_selection(SelectionKind::Lines, at(0, 1, false));
    assert_eq!(session.selected_text().as_deref(), Some("hello world\n"));

    session.clear_selection();
    assert_eq!(session.selected_text(), None);
}

#[test]
fn a_search_goes_into_the_history_and_brings_the_match_into_view() {
    // 30 lines on a screen of 10: "line 3" is only in the history.
    let session = finished("i=0; while [ $i -lt 30 ]; do echo \"line $i.\"; i=$((i+1)); done");
    let search = |text: &str, case_sensitive| {
        let query = Query {
            text: text.to_owned(),
            case_sensitive,
            regex: false,
        };
        let _ = session.highlight((!text.is_empty()).then_some(&query));
        session.search(Towards::Older)
    };
    assert!(!search("Line 3.", true), "the case is told apart");
    assert!(search("Line 3.", false));
    assert_eq!(session.selected_text().as_deref(), Some("line 3."));
    let screen = session.snapshot();
    assert!((0..10).any(|row| screen.row_text(row) == "line 3."));
    assert!(!search("line 99", false));
    assert!(!search("", false));
}

#[test]
fn links_are_found_in_marked_and_wrapped_text() {
    // The second address is longer than the 40 columns.
    let session = finished(
        "printf '\\033]8;;https://marked.example/\\033\\\\here\\033]8;;\\033\\\\\\r\\nhttps://example.com/aaaaaaaaaa/bbbbbbbbbb/cccccccccc end'",
    );
    assert_eq!(
        session.link_at(at(0, 1, false)).as_deref(),
        Some("https://marked.example/")
    );
    let wrapped = Some("https://example.com/aaaaaaaaaa/bbbbbbbbbb/cccccccccc".to_owned());
    assert_eq!(session.link_at(at(1, 3, false)), wrapped);
    assert_eq!(session.link_at(at(2, 2, false)), wrapped);
    assert_eq!(session.link_at(at(3, 0, false)), None);
}

#[test]
fn the_output_is_handed_on_as_the_process_wrote_it() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let tap = seen.clone();
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec![
                "-c".to_owned(),
                "stty -opost; printf 'a\\033[1mb\\n'".to_owned(),
            ],
        )),
        ..SpawnOptions::default()
    };
    let (_session, events) = Session::spawn_with_output(options, SIZE, move |bytes| {
        tap.lock().expect("lock").extend_from_slice(bytes);
    })
    .expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    while events.try_recv() != Ok(Event::Exited) {
        assert!(Instant::now() < deadline, "the process did not end");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(*seen.lock().expect("lock"), b"a\x1b[1mb\n");
}

#[test]
fn an_update_that_is_never_finished_is_shown_after_a_while() {
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec![
                "-c".to_owned(),
                "printf '\\033[?2026hheld'; sleep 30".to_owned(),
            ],
        )),
        ..SpawnOptions::default()
    };
    let (session, _events) = Session::spawn(options, SIZE).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    while session.snapshot().row_text(0) != "held" {
        assert!(Instant::now() < deadline, "the screen stayed empty");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_search_counts_what_matches_in_the_screen_and_the_history() {
    let options = SpawnOptions {
        command: Some((
            "sh".to_owned(),
            vec![
                "-c".to_owned(),
                "i=0; while [ $i -lt 100 ]; do echo Item $i; i=$((i+1)); done".to_owned(),
            ],
        )),
        ..SpawnOptions::default()
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    while !matches!(events.recv_blocking(), Ok(Event::Exited)) {}
    let count = |text: &str, case_sensitive, regex| {
        let query = Query {
            text: text.to_owned(),
            case_sensitive,
            regex,
        };
        session
            .highlight(Some(&query))
            .map(|()| session.found().count)
    };
    assert_eq!(count("item", false, false), Ok(100));
    assert_eq!(count("item", true, false), Ok(0));
    assert_eq!(count("Item 1.", false, false), Ok(0));
    assert_eq!(count("Item 1.$", false, true), Ok(10));
    assert_eq!(count("x*", false, true), Ok(0));
    assert_eq!(count("(", false, true), Err(BadPattern));
    assert_eq!(count("(", false, false), Ok(0));
    // The newest of them, and from there around to the oldest.
    assert_eq!(count("item", false, false), Ok(100));
    assert!(session.search(Towards::Older));
    assert_eq!(session.found().current, Some(99));
    assert!(session.search(Towards::Newer));
    assert_eq!(session.found().current, Some(0));
    assert_eq!(session.selected_text().as_deref(), Some("Item"));
}

#[test]
fn the_history_and_the_cursor_are_as_chosen_until_a_program_asks_otherwise() {
    let options = SpawnOptions {
        command: Some((
            "sh".to_owned(),
            vec![
                "-c".to_owned(),
                "printf '\\033]0;named\\007'; read go; i=0; while [ $i -lt 100 ]; do echo $i; i=$((i+1)); done; \
                 read go; printf '\\033[4 q'; echo asked; sleep 30"
                    .to_owned(),
            ],
        )),
        ..SpawnOptions::default()
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    let wait = |until: &dyn Fn(&Snapshot) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !until(&session.snapshot()) {
            assert!(Instant::now() < deadline, "{:?}", session.snapshot());
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let titles = || {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| matches!(event, Event::Title(_)))
            .count()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while titles() == 0 {
        assert!(Instant::now() < deadline, "no title");
        std::thread::sleep(Duration::from_millis(10));
    }
    session.configure(&Options {
        scroll_on_input: true,
        scrollback: 30,
        cursor: Cursor::Bar,
        word_separators: " ".to_owned(),
        images: true,
        blink: true,
    });
    // The title is not told again: it would be taken for news.
    assert_eq!(titles(), 0);
    session.input(&b"\n"[..]);
    wait(&|screen| (0..10).any(|row| screen.row_text(row) == "99"));
    let screen = session.snapshot();
    assert_eq!(screen.history, 30);
    assert_eq!((screen.shape, screen.blinks), (Cursor::Bar, true));
    session.input(&b"\n"[..]);
    // A steady underline, which the program asks for.
    wait(&|screen| (screen.shape, screen.blinks) == (Cursor::Underline, false));
}

/// A shell that writes `script` and then waits, once `last` is on its screen.
fn waiting(script: &str, last: &str) -> Session {
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), format!("{script}; sleep 30")],
        )),
        ..SpawnOptions::default()
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !session.lines().iter().any(|line| line == last) {
        assert!(Instant::now() < deadline, "no {last:?}");
        let _ = events.try_recv();
        std::thread::sleep(Duration::from_millis(5));
    }
    session
}

#[test]
fn clearing_leaves_the_line_of_the_cursor_alone() {
    let session = waiting("seq 30; printf 'prompt$'", "prompt$");
    session.wipe(Wipe::Clear);
    let mut lines = session.lines();
    lines.retain(|line| !line.is_empty());
    assert_eq!(lines, ["prompt$"]);
    assert_eq!(session.snapshot().cursor, Some((0, 7)));
}

#[test]
fn all_that_is_retained_is_selected() {
    let session = waiting("seq 30; printf end", "end");
    session.select_all();
    let selected = session.selected_text().expect("selected");
    assert!(selected.starts_with("1\n2\n") && selected.trim_end().ends_with("end"));
}

#[test]
fn a_reset_ends_the_modes_a_program_left_on() {
    let script = "printf '\\033[?1049h\\033[?2004h\\033[?1000h\\033[?1h\\033[?25lon'";
    let session = waiting(script, "on");
    assert!(session.alternate_screen() && session.takes_paste());
    session.wipe(Wipe::Reset);
    assert!(!session.alternate_screen() && !session.takes_paste());
    assert!(!session.application_cursor());
    assert!(session.snapshot().cursor.is_some());
}

#[test]
fn a_picture_takes_the_cells_it_covers_and_scrolls_with_the_text() {
    // Two rows of kitty's protocol, sixteen pixels wide, then Sixel, between text.
    let session = finished(
        "printf 'top\\r\\n\\033_Ga=T,f=24,s=8,v=32,c=2,r=2;'; head -c 768 /dev/zero | base64 -w0; printf '\\033\\\\ after\\r\\n\\033Pq#1;2;100;0;0#1!16~\\033\\\\\\r\\nend'",
    );
    let screen = session.snapshot();
    let slices: Vec<_> = screen
        .pictures
        .iter()
        .map(|s| (s.row, s.column, s.width, s.line))
        .collect();
    assert_eq!(slices, [(1, 0, 2, 0), (2, 0, 2, 1), (3, 0, 2, 0)]);
    assert_eq!(screen.row_text(2), "   after");
    assert_eq!(screen.row_text(4), "end");
    let first = session.picture(screen.pictures[0].id).expect("kept");
    assert_eq!((first.picture.width, first.picture.height), (8, 32));
    assert_eq!(session.link_at(at(1, 0, false)), None);
}

#[test]
fn a_program_that_asks_gets_the_keyboard_of_kitty_and_the_answer_about_sixel() {
    let session = finished(
        "stty raw -echo; printf '\\033[>1u\\033[c'; answer=$(dd bs=1 count=11 2>/dev/null | tr -d '\\033'); printf '%s' \"$answer\"",
    );
    assert_eq!(session.snapshot().row_text(0), "[?62;4;22c");
    assert!(session.keyboard().disambiguate);
}

#[test]
fn no_picture_is_taken_by_a_process_that_was_started_without_them() {
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), "printf '\\033Pq~\\033\\\\text'".to_owned()],
        )),
        environment: vec![(IMAGES_VARIABLE.to_owned(), "0".to_owned())],
        ..SpawnOptions::default()
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    while events.recv_blocking().expect("events") != Event::Exited {}
    assert_eq!(session.snapshot().pictures.len(), 0);
    assert_eq!(session.snapshot().row_text(0), "text");
}

#[cfg(target_os = "linux")]
#[test]
fn a_shell_that_waits_is_what_reads_whatever_was_left_in_its_group() {
    // What a script started stays in its group, and so beside the shell that takes its place.
    let script = "sleep 30 & HISTFILE=/dev/null PS1='left> ' exec bash --norc --noprofile -i";
    let session = waiting(script, "left>");
    let left = |programs: Vec<Vec<String>>| programs.iter().any(|words| words[0] == "sleep");
    assert!(left(session.foreground_programs()));
    assert_eq!(session.reading_programs(), Vec::<Vec<String>>::new());
}

/// The terminal of a process that is run elsewhere, after `output`.
fn shown(output: &str) -> Session {
    struct Nowhere;
    impl orcxide_terminal::Remote for Nowhere {
        fn input(&self, _: Vec<u8>) {}
        fn resize(&self, _: Size) {}
        fn close(&self) {}
        fn wiped(&self, _: orcxide_terminal::Wipe, _: Size) {}
    }
    let size = Size {
        columns: 20,
        rows: 6,
        cell_width: 8,
        cell_height: 16,
    };
    let (session, feeder, _) = Session::remote(size, Box::new(Nowhere));
    feeder.output(output.as_bytes());
    session
}

/// One red pixel.
const RED: &str = "/wAA";

#[test]
fn text_stays_under_and_over_a_picture_of_kitty_and_the_stacking_order_holds() {
    // "abcd", then from its first column a picture below the text of two columns, then one above it, lower.
    let session = shown(&format!(
        "abcd\r\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1,z=-1,C=1;{RED}\x1b\\\x1b_Ga=T,f=24,s=1,v=1,c=1,r=1,z=5,C=1;{RED}\x1b\\"
    ));
    let screen = session.snapshot();
    assert_eq!(screen.row_text(0), "abcd", "the text is not erased");
    let order: Vec<(i32, u16)> = screen.pictures.iter().map(|p| (p.z, p.width)).collect();
    assert_eq!(order, [(-1, 2), (5, 1)]);

    // Writing over them and erasing the line leave both; erasing the screen takes them.
    let session = shown(&format!(
        "\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1,C=1;{RED}\x1b\\xy\r\x1b[K"
    ));
    assert_eq!(session.snapshot().pictures[0].width, 2);
    let session = shown(&format!(
        "\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1,C=1;{RED}\x1b\\\x1b[2J"
    ));
    assert_eq!(session.snapshot().pictures.len(), 0);
    // And `a=d` takes what the screen shows.
    let session = shown(&format!(
        "\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1;{RED}\x1b\\\x1b_Ga=d\x1b\\"
    ));
    let gone = session.snapshot().pictures[0].id;
    assert!(session.picture(gone).is_none());
}

#[test]
fn the_cells_of_a_placeholder_show_their_part_of_a_picture() {
    // A box of 3 by 2 cells for the picture 9, then the second row of it: the first cell says where it is, the
    // others follow. A cell of an unknown number shows nothing.
    let session = shown(&format!(
        "\x1b_Ga=T,U=1,i=9,f=24,s=1,v=1,c=3,r=2,q=2;{RED}\x1b\\\x1b[38;5;9m\u{10EEEE}\u{30D}\u{305}\u{10EEEE}\u{10EEEE}\x1b[38;5;8m\u{10EEEE}\x1b[m"
    ));
    let screen = session.snapshot();
    assert_eq!(screen.row_text(0), "", "the characters are not drawn");
    let [slice] = screen.pictures[..] else {
        panic!("one run, not {:?}", screen.pictures);
    };
    assert_eq!(
        (slice.column, slice.width, slice.line, slice.start),
        (0, 3, 1, 0)
    );
    let placed = session.picture(slice.id).expect("kept");
    assert_eq!(placed.boxed, Some((3, 2)));
}

#[test]
fn a_program_that_asks_whether_its_status_is_taken_is_answered_and_heard() {
    // Ask, print the answer without its escapes, then say what it does.
    let script = "stty raw -echo; printf '\\033]7501;?\\033\\\\'; answer=$(dd bs=1 count=4 2>/dev/null | tr -d '\\033'); \
                  printf '%s' \"$answer\"; printf '\\033]7501;state=working\\007'";
    let options = SpawnOptions {
        command: Some((
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), script.to_owned()],
        )),
        ..SpawnOptions::default()
    };
    let (session, events) = Session::spawn(options, SIZE).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut said = Vec::new();
    loop {
        match events.try_recv() {
            Ok(Event::Exited) => break,
            Ok(Event::Program(state, _)) => said.push(state),
            Ok(_) => {}
            Err(_) => {
                assert!(Instant::now() < deadline, "the process did not end");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    assert_eq!(said, [ProgramState::Working]);
    assert_eq!(session.snapshot().row_text(0), "]75");
}
