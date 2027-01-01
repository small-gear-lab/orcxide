//! The agents here are files of status and transcripts, as hooks and Claude Code write them.

use orcxide_protocol::TerminalSize;

use super::*;
use crate::cli::orca::test_call;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-agents-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("claude/projects/p")).expect("directory");
        let place = Self { root };
        place.write("t1", "done");
        place.write("t1.agent", "claude");
        place.write("t1.session", "s-1");
        place.write("t1.transcript", &place.transcript().display().to_string());
        // A shell: a status file that nothing was written into.
        place.write("t2", "");
        place.say("user", "hello");
        place.say("assistant", "hi there");
        place
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.root.join(name), text).expect("write");
    }

    fn transcript(&self) -> PathBuf {
        self.root.join("claude/projects/p/s-1.jsonl")
    }

    fn say(&self, role: &str, text: &str) {
        let content = if role == "user" {
            json!(text)
        } else {
            json!([{"type": "text", "text": text}])
        };
        let line = json!({"type": role, "message": {"role": role, "content": content}});
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.transcript())
            .expect("open");
        writeln!(file, "{line}").expect("write");
    }

    fn world(&self) -> World {
        let terminal = |session, name: &str| SessionInfo {
            session,
            size: TerminalSize {
                columns: 80,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            },
            working_directory: Some(self.root.clone()),
            title: Some("fixing".to_owned()),
            process: None,
            shown: None,
            status: Some(self.root.join(name)),
        };
        World {
            terminals: vec![terminal(1, "t1"), terminal(2, "t2")],
            projects: Vec::new(),
            roots: vec![Roots::under(&self.root.join("none"))],
            sends: self.root.join("sends"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn call<'a>(command: &str, words: &[&str]) -> Call<'a> {
    test_call(command, Path::new("/"), words)
}

#[test]
fn agents_are_listed_shown_and_read_by_their_session() {
    let place = Fixture::new("read");
    let world = place.world();
    let listed = list(&world, &call("agent list", &[])).expect("list");
    assert_eq!(listed.result["agents"].as_array().map(Vec::len), Some(1));
    assert!(
        listed
            .text
            .contains("claude terminal · done\n  id: orcxide_session_id:s-1"),
        "{}",
        listed.text
    );
    assert!(listed.text.contains("last reply: hi there"));
    let none = list(&world, &call("agent list", &["--state", "working"])).expect("list");
    assert_eq!(none.text, "No open agents.");
    assert!(list(&world, &call("agent list", &["--state", "idle"])).is_err());

    let shown = show(&world, &call("agent show", &["orcxide_session_id:s-1"])).expect("show");
    assert!(shown.text.contains("terminal: term_1"), "{}", shown.text);
    assert!(show(&world, &call("agent show", &["s-2"])).is_err());

    let said = read(&world, &call("agent read", &["s-1"])).expect("read");
    assert_eq!(said.text, "state: done\nuser: hello\nassistant: hi there");
    let one = read(&world, &call("agent read", &["s-1", "--limit", "1"])).expect("read");
    assert_eq!(one.result["limited"], true);
    assert!(read(&world, &call("agent read", &["s-1", "--limit", "101"])).is_err());
}

#[test]
fn a_message_is_sent_once_and_its_turn_waited_for() {
    let place = Fixture::new("send");
    let mut typed = Vec::new();
    let sent = send(
        &place.world(),
        &call("agent send", &["s-1", "hello"]),
        |session, text| {
            typed.push((session, text.to_owned()));
            Ok(())
        },
    )
    .expect("sent");
    assert_eq!(typed, [(1, "hello".to_owned())]);
    let request = sent.result["receipt"]["requestId"]
        .as_str()
        .expect("an ID")
        .to_owned();

    // A retry only says it again.
    let again = send(
        &place.world(),
        &call("agent send", &["s-1", "hello", "--retry-request", &request]),
        |_, _| panic!("sent twice"),
    )
    .expect("replayed");
    assert_eq!(again.text, sent.text);
    let other = call("agent send", &["s-1", "bye", "--retry-request", &request]);
    assert!(send(&place.world(), &other, |_, _| panic!("sent")).is_err());

    let world = || Ok(place.world());
    let waited = |timeout: &str| {
        let words = [request.as_str(), "--timeout", timeout];
        wait(
            &world,
            &call("agent wait", &words),
            Duration::from_millis(5),
        )
        .expect("waited")
    };
    // The same words were said before the send: that is not this message.
    let (reply, code) = waited("0");
    assert_eq!(
        (reply.result["status"].as_str(), code),
        (Some("timed_out"), 2)
    );
    place.say("user", "hello");
    place.write("t1", "working");
    assert_eq!(waited("0").1, 2);
    place.write("t1", "done");
    let (reply, code) = waited("1");
    assert_eq!((reply.result["status"].as_str(), code), (Some("done"), 0));
    place.write("t1.session", "s-2");
    assert_eq!(waited("0").0.result["status"], "fenced");

    let unknown = call("agent wait", &["s-1"]);
    let (reply, code) = wait(&world, &unknown, Duration::from_millis(5)).expect("waited");
    assert_eq!(
        (reply.result["reason"].as_str(), code),
        (Some("receipt_unavailable"), 1)
    );
}

#[test]
fn a_message_to_a_busy_agent_is_held_until_its_turn_ends_unless_it_is_to_go_now() {
    let place = Fixture::new("held");
    place.write("t1", "working");
    let hold = |text: &str| {
        let words = ["s-1", text];
        send(&place.world(), &call("agent send", &words), |_, _| {
            panic!("typed")
        })
        .expect("held")
    };
    let first = hold("one");
    assert_eq!(first.result["receipt"]["delivery"], "admitted_queued");
    hold("two");
    // Ahead of them.
    let mut typed = Vec::new();
    let mut note = |_, text: &str| {
        typed.push(text.to_owned());
        Ok(())
    };
    let now = call("agent send", &["s-1", "stop", "--now"]);
    let sent = send(&place.world(), &now, &mut note).expect("sent");
    assert_eq!(sent.result["receipt"]["delivery"], "admitted");
    deliver(&place.world(), &mut note);
    // The turn ends: one goes, and the next waits until the agent has said something of it.
    place.write("t1", "done");
    // A later one stays behind those held.
    hold("three");
    deliver(&place.world(), &mut note);
    deliver(&place.world(), &mut note);
    assert_eq!(typed, ["stop", "one"]);
    let request = first.result["receipt"]["requestId"].as_str().expect("ID");
    let world = || Ok(place.world());
    let words = [request, "--timeout", "0"];
    let waited = call("agent wait", &words);
    let every = Duration::from_millis(5);
    assert_eq!(wait(&world, &waited, every).expect("waited").1, 2);
    place.say("user", "one");
    std::thread::sleep(Duration::from_millis(20));
    place.write("t1", "done");
    assert_eq!(wait(&world, &waited, every).expect("waited").1, 0);
    deliver(&place.world(), |_, text| {
        typed.push(text.to_owned());
        Ok(())
    });
    assert_eq!(typed, ["stop", "one", "two"]);
}

#[test]
fn an_agent_that_asks_or_has_ended_is_sent_nothing() {
    let place = Fixture::new("refused");
    for state in ["waiting", "exited 0"] {
        place.write("t1", state);
        let refused = send(
            &place.world(),
            &call("agent send", &["s-1", "yes"]),
            |_, _| panic!("typed"),
        );
        assert!(refused.is_err(), "{state}");
    }
    assert!(!place.root.join("sends").exists());
}

#[test]
fn what_the_terminal_refuses_is_not_kept_as_sent() {
    let place = Fixture::new("gone");
    let sent = send(
        &place.world(),
        &call("agent send", &["s-1", "yes"]),
        |session, _| Err(crate::cli::terminal::refusal(session)),
    );
    let Err(refused) = sent else { panic!("sent") };
    assert_eq!(refused.code, "agent_not_open");
    assert_eq!(
        refused.message,
        "Terminal term_1 is not running a recognized agent. Nothing was sent."
    );
    let kept = fs::read_dir(place.root.join("sends"))
        .expect("made")
        .count();
    assert_eq!(kept, 0);
}

#[test]
fn installed_agents_are_listed_with_the_default() {
    let reply = named(&[("claude".to_owned(), "Claude Code".to_owned(), true)]);
    assert_eq!(
        reply.text,
        format!("{:<20} Claude Code (default)", "claude")
    );
    assert_eq!(named(&[]).result["agents"], json!([]));
}
