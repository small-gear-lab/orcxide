//! A team over a real daemon, a window that is only its socket, and a stand-in for `claude`; all of it in a
//! temporary directory.

use std::time::Instant;

use orcxide_core::Places;
use orcxide_protocol::{ConnectError, RuntimeDirectory};

use super::*;

struct World {
    root: PathBuf,
    terminals: Shown,
    window: UnixListener,
    leader: SessionId,
    team: Team,
}

fn spawned(client: &Client, script: &str, directory: &Path) -> SessionId {
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])),
        working_directory: Some(directory.to_owned()),
    };
    client.spawn(options, None, SIZE).expect("spawn").1
}

fn world(name: &str) -> World {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("directory");
    let root = root.canonicalize().expect("path");
    let runtime = RuntimeDirectory::new(root.join("run"));
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let served = runtime.clone();
    thread::spawn(move || orcxide_daemon::serve(&served, places));
    let deadline = Instant::now() + Duration::from_secs(10);
    let client = loop {
        match Client::connect(&runtime) {
            Ok(client) => break client,
            Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("{error}"),
        }
    };
    let leader = spawned(&client, "read x", &root);
    let socket = root.join("window.sock");
    let window = requests::listen(&socket).expect("listen");
    let environment = vec![("TEAM".to_owned(), "of-this-one".to_owned())];
    World {
        terminals: Shown {
            client,
            window: socket,
            shell: "/bin/sh".to_owned(),
        },
        window,
        leader,
        team: Team::new(leader, "/bin/sh".to_owned(), environment),
        root,
    }
}

impl World {
    fn tmux(&mut self, line: &[&str]) -> Result<String, String> {
        let words: Vec<String> = line.iter().map(|&word| word.to_owned()).collect();
        self.team
            .dispatch(&words, LEADER, &self.root, &mut self.terminals)
    }

    fn until(&mut self, pane: &str, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let screen = self
                .tmux(&["capture-pane", "-p", "-t", pane])
                .expect("captured");
            if screen.contains(expected) {
                return;
            }
            assert!(Instant::now() < deadline, "no {expected:?} in {screen:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn asked(&self) -> Vec<Asked> {
        requests::take(&self.window)
    }
}

#[test]
fn teammates_are_made_written_to_read_and_ended_as_tmux_would() {
    let mut world = world("team");
    assert_eq!(world.tmux(&["-V"]).as_deref(), Ok("tmux 3.4\n"));
    assert_eq!(
        world.tmux(&["show-options", "-gv", "default-shell"]),
        Ok("/bin/sh\n".to_owned())
    );
    let first = world.tmux(&[
        "split-window",
        "-h",
        "-P",
        "-F",
        "#{pane_id} #{window_index}",
        "-e",
        "SAID=hello",
        "-e",
        "PATH=/nowhere",
        "echo $SAID $TEAM $TMUX_PANE",
    ]);
    assert_eq!(first.as_deref(), Ok("%2 0\n"));
    world.until("%2", "hello of-this-one %2");
    // The window is asked to show it beside the leader, to the right.
    let asked = world.asked();
    let [
        Asked::Split {
            beside,
            below,
            session,
        },
    ] = asked[..]
    else {
        panic!("{asked:?}");
    };
    assert_eq!((beside, below), (world.leader, false));

    // With the column of `main-vertical`, the next one goes below the first.
    world
        .tmux(&["select-layout", "main-vertical"])
        .expect("layout");
    let second = world.tmux(&["split-window", "-h", "-t", "%1", "-P"]);
    assert_eq!(second.as_deref(), Ok("%3\n"));
    let asked = world.asked();
    assert!(
        matches!(asked[..], [Asked::Split { beside, below: true, .. }] if beside == session),
        "{asked:?}"
    );
    assert_eq!(
        world.tmux(&["list-panes", "-F", "#{pane_id}:#{pane_active}"]),
        Ok("%1:1\n%2:0\n%3:0\n".to_owned())
    );

    world
        .tmux(&["send-keys", "-t", "%3", "echo typed-$TMUX_PANE", "Enter"])
        .expect("typed");
    world.until("%3", "typed-%3");
    world.tmux(&["select-pane", "-t", "%2"]).expect("focused");
    assert_eq!(world.asked(), [Asked::Focus(session)]);

    world
        .tmux(&["respawn-pane", "-k", "-t", "%2", "echo again-$TMUX_PANE"])
        .expect("started again");
    world.until("%2", "again-%2");
    assert!(matches!(world.asked()[..], [Asked::Split { .. }]));

    for refused in ["kill-pane", "respawn-pane"] {
        let said = world.tmux(&[refused, "-t", "%1"]).expect_err("refused");
        assert!(said.contains("leader"), "{said}");
    }
    assert_eq!(
        world.tmux(&["kill-server"]),
        Err("unsupported command: kill-server".to_owned())
    );
    world.tmux(&["kill-pane", "-t", "%3"]).expect("ended");
    world.tmux(&["kill-pane", "-t", "%2"]).expect("ended");
    assert_eq!(world.tmux(&["list-panes"]), Ok("%1\n".to_owned()));
    let left = world.terminals.client.terminals().expect("terminals");
    assert_eq!(
        left.iter().map(|t| t.session).collect::<Vec<_>>(),
        [world.leader]
    );

    // Without a window, no pane is left behind unseen.
    drop(world.window);
    fs::remove_file(&world.terminals.window).expect("closed");
    let words = ["split-window".to_owned()];
    let said = world
        .team
        .dispatch(&words, LEADER, &world.root, &mut world.terminals);
    assert_eq!(said, Err("no window is open".to_owned()));
    let left = world.terminals.client.terminals().expect("terminals");
    assert_eq!(left.len(), 1);
    let _ = fs::remove_dir_all(&world.root);
}

#[test]
fn claude_is_run_with_the_stand_in_first_and_the_arguments_it_was_given() {
    let world = world("claude");
    let root = world.root.clone();
    let program = |name: &str, script: &str| {
        let path = root.join(name);
        fs::write(&path, script).expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
        path
    };
    // Stands for this program: says what the stand-in passed to it.
    let orcxide = program("orcxide", "#!/bin/sh\necho \"$@\"\n");
    // Writes what it was given into a file, and calls tmux.
    let claude = program(
        "claude",
        "#!/bin/sh\n{ echo \"$@\"; echo $CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS $TMUX_PANE $TERM; \
         tmux split-window -h; } > \"$(dirname \"$0\")/seen\"\nexit 3\n",
    );
    let setup = Setup {
        client: world.terminals.client,
        leader: world.leader,
        window: world.terminals.window,
        directory: root.join("run").join("team"),
        program: orcxide,
        claude,
        path: std::env::var("PATH").unwrap_or_default(),
        shell: "/bin/sh".to_owned(),
    };
    let directory = setup.directory.clone();
    let code = lead(setup, &["--resume".to_owned(), "abc".to_owned()]).expect("ran");
    assert_eq!(format!("{code:?}"), format!("{:?}", ExitCode::from(3)));
    let seen = fs::read_to_string(root.join("seen")).expect("seen");
    assert_eq!(
        seen,
        "--teammate-mode auto --resume abc\n1 %1 screen-256color\nagent-teams-tmux split-window -h\n"
    );
    // The socket and the stand-in go with the team.
    assert!(!directory.exists());
    assert_eq!(
        arguments(&["--teammate-mode=tmux".to_owned()]),
        ["--teammate-mode=tmux"]
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_call_is_answered_only_with_the_token_of_the_team() {
    let mut world = world("token");
    let socket = world.root.join("team.sock");
    let listener = UnixListener::bind(&socket).expect("bind");
    let server = thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            answer(
                stream.expect("caller"),
                "right",
                &mut world.team,
                &mut world.terminals,
            )
            .expect("answered");
        }
        let _ = fs::remove_dir_all(&world.root);
    });
    let call = |token: &str| Call {
        token: token.to_owned(),
        pane: LEADER.to_owned(),
        directory: PathBuf::from("/"),
        words: vec!["-V".to_owned()],
    };
    let refused = ask(&socket, &call("wrong")).expect("answer");
    assert_eq!((refused.code, refused.stdout.as_str()), (1, ""));
    assert_eq!(refused.stderr, "tmux: invalid team token\n");
    let told = ask(&socket, &call("right")).expect("answer");
    assert_eq!((told.code, told.stdout.as_str()), (0, "tmux 3.4\n"));
    server.join().expect("server");
}
