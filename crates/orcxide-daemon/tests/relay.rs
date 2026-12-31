//! The relay as a host runs it, with pipes for the terminal and a home of its own.

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const RELAY: &str = env!("CARGO_BIN_EXE_orcxide-relay");

fn relay(home: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(RELAY);
    command.args(arguments).env("HOME", home).current_dir(home);
    command
}

struct Terminal {
    child: Child,
    input: ChildStdin,
    output: mpsc::Receiver<Vec<u8>>,
    seen: String,
}

impl Terminal {
    fn attach(home: &Path, script: &str) -> Self {
        let arguments = [
            "attach", "--key", "k-1", "--label", "a shell", "--", "sh", "-c", script,
        ];
        let mut child = relay(home, &arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the relay");
        let input = child.stdin.take().expect("piped");
        let mut from = child.stdout.take().expect("piped");
        let (send, output) = mpsc::channel();
        thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = from.read(&mut buffer) {
                if send.send(buffer[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            output,
            seen: String::new(),
        }
    }

    fn wait_for(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.seen.contains(text) {
            let left = deadline.saturating_duration_since(Instant::now());
            let more = self.output.recv_timeout(left);
            let more = more.unwrap_or_else(|_| panic!("no {text:?} in {:?}", self.seen));
            self.seen.push_str(&String::from_utf8_lossy(&more));
        }
    }

    /// As a lost connection does: the client goes, without a word to the server.
    fn drop_connection(mut self) {
        self.child.kill().expect("killed");
        self.child.wait().expect("waited");
    }
}

fn listed(home: &Path) -> serde_json::Value {
    let done = relay(home, &["list"]).output().expect("list");
    assert!(done.status.success(), "{done:?}");
    serde_json::from_slice(&done.stdout).expect("JSON")
}

#[test]
fn a_session_outlives_its_connection_and_is_ended_when_asked() {
    let home = std::env::temp_dir().join(format!("orcxide-relay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("home");

    // The bell is not to ring again.
    let script = "printf 'process %s\\007 tty %s\\n' $$ \"${SSH_TTY%/*}\"; \
                  while read -r line; do echo \"got $line\"; done";
    let mut first = Terminal::attach(&home, script);
    first.wait_for("tty /dev/pts");
    first.input.write_all(b"one\n").expect("typed");
    first.wait_for("got one");
    let process = first.seen.split("process ").nth(1).expect("said");
    let process = process.split('\x07').next().expect("number").to_owned();
    assert_eq!(listed(&home)[0]["shown"], true);
    first.drop_connection();

    let left = listed(&home);
    assert_eq!(left.as_array().map(Vec::len), Some(1), "{left}");
    assert_eq!(left[0]["label"], "a shell");

    // The same process, with what it had written; the program that is now asked for is not started.
    let mut again = Terminal::attach(&home, "echo another");
    again.wait_for("got one");
    assert!(again.seen.starts_with("\x1bc"), "{:?}", again.seen);
    assert!(
        again.seen.contains(&format!("process {process} tty")),
        "{:?}",
        again.seen
    );
    again.input.write_all(b"two\n").expect("typed");
    again.wait_for("got two");
    assert!(!again.seen.contains("another"), "{:?}", again.seen);

    // What is in front on its terminal is told, for the key only.
    let front = |key: &str| {
        let done = relay(&home, &["front", key]).output().expect("front");
        assert!(done.status.success(), "{done:?}");
        serde_json::from_slice::<Vec<Vec<String>>>(&done.stdout).expect("JSON")
    };
    let programs = front("k-1");
    assert!(
        programs
            .iter()
            .any(|words| words.iter().any(|w| w.contains("read -r line"))),
        "{programs:?}"
    );
    assert_eq!(front("k-2"), Vec::<Vec<String>>::new());

    let done = relay(&home, &["end", "k-1"]).status().expect("end");
    assert!(done.success());
    // The terminal that showed it ends as when its program does.
    assert!(again.child.wait().expect("waited").success());
    assert_eq!(listed(&home), serde_json::json!([]));
    let alive = Path::new("/proc").join(&process);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(alive.join("stat")).is_ok_and(|stat| !stat.contains(") Z ")) {
        assert!(Instant::now() < deadline, "the process still runs");
        thread::sleep(Duration::from_millis(10));
    }
    // Nothing that was written is kept on disk.
    let kept = Command::new("grep")
        .args(["-rl", "got one"])
        .arg(&home)
        .output()
        .expect("grep");
    assert_eq!(String::from_utf8_lossy(&kept.stdout), "");
    let _ = std::fs::remove_dir_all(&home);
}
