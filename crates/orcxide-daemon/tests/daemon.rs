//! A daemon in this process, with real clients on its socket and real shells behind it.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use orcxide_core::Places;
use orcxide_protocol::{
    ClientMessage, Frame, RuntimeDirectory, ScreenWipe, ServerMessage, SessionId, TerminalSize,
    connect, read_frame, write_frame,
};

const SIZE: TerminalSize = TerminalSize {
    columns: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 16,
};

/// Nothing of the user is read or written.
fn places(directory: &RuntimeDirectory) -> Places {
    Places {
        registry: directory.path().join("registry.json"),
        worktrees: directory.path().join("workspaces"),
    }
}

struct Daemon {
    directory: RuntimeDirectory,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    fn start(name: &str) -> Self {
        // Short: the path of a socket is limited to about 100 bytes.
        let path: PathBuf =
            std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let directory = RuntimeDirectory::new(path);
        let served = directory.clone();
        let thread = thread::spawn(move || {
            assert!(orcxide_daemon::serve(&served, places(&served)).expect("serve"));
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while connect(&directory).is_err() {
            assert!(Instant::now() < deadline, "the daemon did not start");
            thread::sleep(Duration::from_millis(5));
        }
        Self {
            directory,
            thread: Some(thread),
        }
    }

    fn client(&self) -> Client {
        let stream = connect(&self.directory).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        Client(stream)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.client().send(&ClientMessage::Stop);
        self.thread.take().map(JoinHandle::join);
        let _ = std::fs::remove_dir_all(self.directory.path());
    }
}

struct Client(UnixStream);

impl Client {
    fn send(&mut self, message: &ClientMessage) {
        write_frame(&mut self.0, &Frame::message(message)).expect("send");
    }

    fn input(&mut self, session: SessionId, text: &str) {
        let frame = Frame::Input(session, text.as_bytes().to_vec());
        write_frame(&mut self.0, &frame).expect("send");
    }

    fn receive(&mut self) -> Frame {
        read_frame(&mut self.0).expect("read").expect("open")
    }

    fn message(&mut self) -> ServerMessage {
        loop {
            if let Frame::Message(payload) = self.receive() {
                return Frame::parse(&payload).expect("a message");
            }
        }
    }

    /// Read output until it contains `expected`.
    fn output_until(&mut self, expected: &str) -> String {
        let mut seen = Vec::new();
        loop {
            if let Frame::Output(_, bytes) = self.receive() {
                seen.extend(bytes);
                let text = String::from_utf8_lossy(&seen);
                if text.contains(expected) {
                    return text.into_owned();
                }
            }
        }
    }

    fn spawn(&mut self, script: &str) -> SessionId {
        self.send(&ClientMessage::Spawn {
            environment: Vec::new(),
            request: 1,
            command: Some(("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])),
            working_directory: Some("/".into()),
            beside: None,
            size: SIZE,
            restores: None,
        });
        match self.message() {
            ServerMessage::Spawned {
                session, process, ..
            } => {
                // A window needs it to tell what runs in the terminal.
                assert!(process.is_some());
                session
            }
            other => panic!("not spawned: {other:?}"),
        }
    }
}

#[test]
fn a_session_lives_on_and_its_screen_comes_back() {
    let daemon = Daemon::start("live");
    let mut first = daemon.client();
    let session = first.spawn("echo before; read line; echo \"got $line\"; sleep 30");
    first.output_until("before");
    drop(first);

    let mut second = daemon.client();
    second.send(&ClientMessage::Attach {
        request: 2,
        session,
    });
    assert!(matches!(second.message(), ServerMessage::Attached { .. }));
    second.output_until("before");
    assert_eq!(second.message(), ServerMessage::Replayed { session });
    second.input(session, "hello\r");
    second.output_until("got hello");
}

#[test]
fn what_is_replayed_comes_with_the_sizes_it_was_written_for() {
    let daemon = Daemon::start("sizes");
    let mut first = daemon.client();
    let session = first.spawn("echo before; read line; echo after; sleep 30");
    first.output_until("before");
    let wider = TerminalSize {
        columns: SIZE.columns + 20,
        ..SIZE
    };
    first.send(&ClientMessage::Resize {
        session,
        size: wider,
        wipe: None,
    });
    first.input(session, "go\r");
    first.output_until("after");

    let mut second = daemon.client();
    second.send(&ClientMessage::Attach {
        request: 2,
        session,
    });
    assert!(matches!(
        second.message(),
        ServerMessage::Attached { size, .. } if size == SIZE
    ));
    // What was written before the change, then the change, then the rest.
    second.output_until("before");
    assert_eq!(
        second.message(),
        ServerMessage::Resized {
            session,
            size: wider
        }
    );
    second.output_until("after");
    assert_eq!(second.message(), ServerMessage::Replayed { session });
}

#[test]
fn the_end_of_a_process_is_told_and_the_session_is_gone() {
    let daemon = Daemon::start("end");
    let mut client = daemon.client();
    let session = client.spawn("echo bye");
    client.output_until("bye");
    assert_eq!(client.message(), ServerMessage::Exited { session });
    client.send(&ClientMessage::Attach {
        request: 3,
        session,
    });
    assert!(matches!(
        client.message(),
        ServerMessage::Refused { request: 3, .. }
    ));
}

#[test]
fn a_shell_can_start_where_another_one_is_and_can_be_closed() {
    let daemon = Daemon::start("beside");
    let mut client = daemon.client();
    let first = client.spawn("cd /usr; echo there; sleep 30");
    client.output_until("there");
    client.send(&ClientMessage::Spawn {
        environment: Vec::new(),
        request: 4,
        command: Some(("pwd".to_owned(), Vec::new())),
        working_directory: None,
        beside: Some(first),
        size: SIZE,
        restores: None,
    });
    assert!(matches!(client.message(), ServerMessage::Spawned { .. }));
    client.output_until("/usr");
    assert!(matches!(client.message(), ServerMessage::Exited { .. }));

    client.send(&ClientMessage::Close { session: first });
    client.send(&ClientMessage::List { request: 5 });
    loop {
        if let ServerMessage::Sessions { sessions, .. } = client.message() {
            assert_eq!(sessions, []);
            break;
        }
    }
}

#[test]
fn the_layout_is_kept_and_a_second_daemon_does_not_start() {
    let daemon = Daemon::start("one");
    let mut client = daemon.client();
    client.send(&ClientMessage::SetLayout {
        layout: "tabs".to_owned(),
    });
    client.send(&ClientMessage::GetLayout { request: 6 });
    assert_eq!(
        client.message(),
        ServerMessage::Layout {
            request: 6,
            layout: Some("tabs".to_owned())
        }
    );
    assert!(!orcxide_daemon::serve(&daemon.directory, places(&daemon.directory)).expect("serve"));
    // The first one still answers.
    daemon.client();
}

#[test]
fn a_socket_left_over_does_not_stop_a_daemon() {
    let path = std::env::temp_dir().join(format!("orcxide-left-{}", std::process::id()));
    std::fs::create_dir_all(&path).expect("directory");
    std::fs::write(path.join("daemon.sock"), "").expect("left over");
    let daemon = Daemon::start("left");
    daemon.client();
}

#[test]
fn a_program_that_is_not_there_is_refused_and_nothing_else() {
    let daemon = Daemon::start("none");
    let mut client = daemon.client();
    client.send(&ClientMessage::Spawn {
        environment: Vec::new(),
        request: 7,
        command: Some(("/no/such/program".to_owned(), Vec::new())),
        working_directory: None,
        beside: None,
        size: SIZE,
        restores: None,
    });
    assert!(matches!(
        client.message(),
        ServerMessage::Refused { request: 7, .. }
    ));
}

#[test]
fn a_restarted_daemon_knows_what_was_lost_and_starts_in_its_directory() {
    let path = std::env::temp_dir().join(format!("orcxide-lost-{}", std::process::id()));
    let directory = RuntimeDirectory::new(path);
    let serve = || {
        let served = directory.clone();
        let thread = thread::spawn(move || orcxide_daemon::serve(&served, places(&served)));
        let deadline = Instant::now() + Duration::from_secs(10);
        while connect(&directory).is_err() {
            assert!(Instant::now() < deadline, "the daemon did not start");
            thread::sleep(Duration::from_millis(5));
        }
        let stream = connect(&directory).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        (Client(stream), thread)
    };
    let stop = |mut client: Client, thread: JoinHandle<std::io::Result<bool>>| {
        client.send(&ClientMessage::Stop);
        assert!(thread.join().expect("join").expect("serve"));
    };

    let (mut client, thread) = serve();
    let session = client.spawn("cd /usr; echo there; sleep 30");
    client.output_until("there");
    client.send(&ClientMessage::SetLayout {
        layout: "tabs".to_owned(),
    });
    stop(client, thread);

    let (mut client, thread) = serve();
    client.send(&ClientMessage::GetLayout { request: 2 });
    assert_eq!(
        client.message(),
        ServerMessage::Layout {
            request: 2,
            layout: Some("tabs".to_owned())
        }
    );
    client.send(&ClientMessage::Attach {
        request: 3,
        session,
    });
    assert_eq!(
        client.message(),
        ServerMessage::Refused {
            request: 3,
            reason: orcxide_protocol::LOST.to_owned(),
            lost: Some(orcxide_protocol::Lost {
                directory: Some("/usr".into()),
                conversation: None,
            }),
        }
    );
    client.send(&ClientMessage::Spawn {
        environment: Vec::new(),
        request: 4,
        command: Some(("pwd".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        beside: None,
        size: SIZE,
        restores: Some(session),
    });
    assert!(matches!(
        client.message(),
        ServerMessage::Spawned { session: new, .. } if new > session
    ));
    // What was on the screen comes first, then what the new program writes. One frame may carry both, when the program
    // wrote before the daemon answered.
    let written = client.output_until("/usr");
    let shown = written.find("there");
    assert!(
        shown.is_some() && shown < written.find("/usr"),
        "{written:?}"
    );
    stop(client, thread);
    let _ = std::fs::remove_dir_all(directory.path());
}

#[test]
fn repositories_are_added_and_listed() {
    let daemon = Daemon::start("repos");
    let repository = daemon.directory.path().join("repo");
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(&repository)
        .env_remove("GIT_DIR")
        .status()
        .expect("git");
    assert!(made.success());

    let mut client = daemon.client();
    client.send(&ClientMessage::AddRepository {
        request: 8,
        directory: repository,
    });
    assert!(matches!(
        client.message(),
        ServerMessage::Changed { request: 8, .. }
    ));
    client.send(&ClientMessage::Projects { request: 9 });
    match client.message() {
        ServerMessage::Projects { projects, .. } => {
            assert_eq!(projects.len(), 1);
            assert_eq!(projects[0].repository.name, "repo");
        }
        other => panic!("not the projects: {other:?}"),
    }
    client.send(&ClientMessage::AddRepository {
        request: 10,
        directory: "/no/such/directory".into(),
    });
    assert!(matches!(
        client.message(),
        ServerMessage::Refused { request: 10, .. }
    ));
}

#[test]
fn what_was_cleared_does_not_come_back() {
    let daemon = Daemon::start("wiped");
    let mut first = daemon.client();
    let session = first.spawn("echo secret; printf ready; sleep 30");
    first.output_until("ready");
    first.send(&ClientMessage::Resize {
        session,
        size: SIZE,
        wipe: Some(ScreenWipe::Clear),
    });
    first.send(&ClientMessage::List { request: 2 });
    assert!(matches!(first.message(), ServerMessage::Sessions { .. }));

    // What is replayed ends with what clears it.
    let mut second = daemon.client();
    second.send(&ClientMessage::Attach {
        request: 3,
        session,
    });
    assert!(matches!(second.message(), ServerMessage::Attached { .. }));
    let replayed = second.output_until("\x1b[3J");
    assert!(replayed.find("secret") < replayed.find("\x1b[3J"));
}

#[test]
fn no_more_sessions_run_than_the_limit_of_a_start() {
    let daemon = Daemon::start("limit");
    let mut client = daemon.client();
    client.spawn("sleep 30");
    client.send(&ClientMessage::Spawn {
        environment: vec![("ORCXIDE_TERMINAL_LIMIT".to_owned(), "1".to_owned())],
        request: 2,
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some("/".into()),
        beside: None,
        size: SIZE,
        restores: None,
    });
    let reason = loop {
        if let ServerMessage::Refused { reason, .. } = client.message() {
            break reason;
        }
    };
    assert!(reason.contains("terminal.max_terminals"), "{reason}");
}
