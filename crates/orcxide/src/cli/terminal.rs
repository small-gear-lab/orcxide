//! `orcxide terminal ...`: the terminals that the daemon keeps, for scripts and agents.

use crate::reader::Reader;
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use orcxide_terminal::{Event, Session, Size, SpawnOptions, limit};
use serde_json::json;

use super::usage;
use crate::backend::Client;

/// The size of a terminal that no window shows.
pub(super) const SIZE: Size = Size {
    columns: 120,
    rows: 40,
    cell_width: 8,
    cell_height: 19,
};

/// The rows of the screen, without the empty ones at its end.
fn screen(session: &Session) -> String {
    let snapshot = session.snapshot();
    let rows: Vec<String> = (0..session.size().rows)
        .map(|row| snapshot.row_text(row))
        .collect();
    rows.join("\n").trim_end().to_owned()
}

/// The number of a terminal, or its handle as `terminal list` shows it.
pub(super) fn number(word: &str) -> Result<u64, String> {
    word.strip_prefix("term_")
        .unwrap_or(word)
        .parse()
        .map_err(|_| format!("{word:?} is not the number of a terminal"))
}

/// What the commands say of a terminal that was refused, as Orca does.
pub(super) fn refusal(id: u64) -> String {
    format!("Terminal term_{id} is not running a recognized agent. Nothing was sent.")
}

/// The session of the terminal `id`, when an agent is what reads it.
pub(super) fn read_by_agent(client: &Client, reader: &Reader, id: u64) -> Result<Session, String> {
    let (session, _events) = client.attach(id, SIZE).map_err(|error| error.to_string())?;
    if reader.reads(&session, false) {
        Ok(session)
    } else {
        Err(refusal(id))
    }
}

/// Type `message` and Enter into the terminal of the agent `id`, when an agent is what reads it.
pub(super) fn enter_for_agent(
    client: &Client,
    reader: &Reader,
    id: u64,
    message: &str,
) -> Result<(), String> {
    let session = read_by_agent(client, reader, id)?;
    session.paste(message);
    session.input(&b"\r"[..]);
    // Answered after the input has arrived, so that it is not lost when this process ends.
    client
        .sessions()
        .map(drop)
        .map_err(|error| error.to_string())
}

/// How often the screen of an agent that starts is looked at, how many looks without a change mean that it waits for
/// input, and how many looks there are at most.
const LOOK: Duration = Duration::from_millis(200);
const SETTLED: u32 = 7;
const LOOKS: u32 = 150;

/// [`enter_for_agent`], of an agent that was just started: once it reads and its screen is still.
pub(super) fn enter_when_ready(
    client: &Client,
    reader: &Reader,
    id: u64,
    message: &str,
) -> Result<(), String> {
    let (session, _events) = client.attach(id, SIZE).map_err(|error| error.to_string())?;
    let (mut shown, mut still) = (None, 0);
    for _ in 0..LOOKS {
        thread::sleep(LOOK);
        let now = reader.reads(&session, false).then(|| screen(&session));
        still = if now.is_some() && now == shown {
            still + 1
        } else {
            0
        };
        shown = now;
        if still >= SETTLED {
            return enter_for_agent(client, reader, id, message);
        }
    }
    Err(format!(
        "term_{id} did not wait for input: its prompt was not typed"
    ))
}

/// Press keys in the terminal of the agent `id`, when an agent is what reads it.
pub(super) fn press_for_agent(
    client: &Client,
    reader: &Reader,
    id: u64,
    keys: &[u8],
) -> Result<(), String> {
    let session = read_by_agent(client, reader, id)?;
    session.input(keys.to_vec());
    // Answered after the input has arrived, so that it is not lost when this process ends.
    client
        .sessions()
        .map(drop)
        .map_err(|error| error.to_string())
}

pub fn run(
    client: &Client,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            let sessions = client.sessions().map_err(|error| error.to_string())?;
            if as_json {
                return writeln!(out, "{}", json!(sessions)).map_err(|error| error.to_string());
            }
            sessions
                .iter()
                .try_for_each(|id| writeln!(out, "{id}"))
                .map_err(|error| error.to_string())
        }
        ["create", ref options @ ..] => create(client, here, options, out),
        ["read", id] => {
            let (session, _events) = client
                .attach(number(id)?, SIZE)
                .map_err(|error| error.to_string())?;
            writeln!(out, "{}", screen(&session)).map_err(|error| error.to_string())
        }
        ["send", id, message, ref options @ ..] => {
            let enter = match options {
                [] => false,
                ["--enter"] => true,
                _ => return Err(usage()),
            };
            let (session, _events) = client
                .attach(number(id)?, SIZE)
                .map_err(|error| error.to_string())?;
            session.paste(message);
            if enter {
                session.input(&b"\r"[..]);
            }
            // Answered after the input has arrived, so that it is not lost when this process ends.
            client
                .sessions()
                .map(drop)
                .map_err(|error| error.to_string())
        }
        ["wait", id, ref options @ ..] => wait(client, number(id)?, options, out),
        ["close", id, ref options @ ..] => {
            let force = match options {
                [] => false,
                ["--force"] => true,
                _ => return Err(usage()),
            };
            let said = super::orca::older::close_terminal(client, here, force, number(id)?)?;
            writeln!(out, "{said}").map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}

fn create(
    client: &Client,
    here: &Path,
    options: &[&str],
    out: &mut impl Write,
) -> Result<(), String> {
    let (directory, program) = match options {
        ["--cwd", directory, rest @ ..] => (here.join(directory), rest),
        rest => (here.to_owned(), rest),
    };
    let command = match program {
        [] => None,
        ["--", program, arguments @ ..] => Some((
            (*program).to_owned(),
            arguments.iter().map(|&a| a.to_owned()).collect(),
        )),
        _ => return Err(usage()),
    };
    let mut options = SpawnOptions {
        environment: Vec::new(),
        command,
        working_directory: Some(directory),
    };
    limit(&mut options, crate::config::terminal_limit());
    let (_, id) = client
        .spawn(options, None, SIZE)
        .map_err(|error| error.to_string())?;
    writeln!(out, "{id}").map_err(|error| error.to_string())
}

/// Wait until the program ends, or until its screen shows a text, and print the screen.
fn wait(client: &Client, id: u64, options: &[&str], out: &mut impl Write) -> Result<(), String> {
    let mut wanted = None;
    let mut limit = None;
    let (pairs, rest) = options.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(usage());
    }
    for [option, value] in pairs {
        match *option {
            "--for" => wanted = Some(*value),
            "--timeout" => {
                let seconds = value.parse().map_err(|_| usage())?;
                limit = Some(Instant::now() + Duration::from_secs(seconds));
            }
            _ => return Err(usage()),
        }
    }
    let (session, events) = match client.attach(id, SIZE) {
        Ok(attached) => attached,
        // Nothing is left of its screen, but the end that is waited for has come.
        Err(error) if wanted.is_none() && error.to_string().contains(orcxide_protocol::ENDED) => {
            return Ok(());
        }
        Err(error) => return Err(error.to_string()),
    };
    loop {
        let mut ended = false;
        while let Ok(event) = events.try_recv() {
            match event {
                Event::Exited => ended = true,
                Event::Lost => return Err("the daemon is gone".to_owned()),
                _ => {}
            }
        }
        let shown = screen(&session);
        let found = wanted.is_some_and(|w| shown.contains(w));
        if found || (ended && wanted.is_none()) {
            return writeln!(out, "{shown}").map_err(|error| error.to_string());
        }
        if ended {
            return Err("the program ended without showing the text".to_owned());
        }
        if limit.is_some_and(|limit| Instant::now() > limit) {
            return Err("timed out".to_owned());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Places;
    use orcxide_protocol::{ConnectError, RuntimeDirectory};

    use super::*;

    #[test]
    fn a_script_runs_a_program_in_a_terminal_of_the_daemon() {
        let path = std::env::temp_dir().join(format!("orcxide-term-{}", std::process::id()));
        let directory = RuntimeDirectory::new(path.clone());
        let places = Places {
            registry: path.join("registry.json"),
            worktrees: path.join("worktrees"),
        };
        let served = directory.clone();
        let daemon = thread::spawn(move || orcxide_daemon::serve(&served, places));
        let deadline = Instant::now() + Duration::from_secs(10);
        let client = loop {
            match Client::connect(&directory) {
                Ok(client) => break client,
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        let ask = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            run(&client, Path::new("/"), &words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        let script = "read line; echo \"heard $line\"; read line";
        let id = ask(&["create", "--", "sh", "-c", script]).expect("create");
        let id = id.trim();
        assert_eq!(ask(&["list"]).expect("list").trim(), id);
        ask(&["send", id, "hello", "--enter"]).expect("send");
        let shown = ask(&["wait", id, "--for", "heard hello", "--timeout", "10"]).expect("wait");
        assert!(shown.contains("heard hello"));
        assert!(ask(&["read", id]).expect("read").contains("heard hello"));
        assert_eq!(
            ask(&["wait", id, "--timeout", "0"]),
            Err("timed out".to_owned())
        );
        // One whose program ended before it was asked about is over, not unknown.
        let over = ask(&["create", "--", "true"]).expect("create");
        let over = over.trim();
        while ask(&["list"])
            .expect("list")
            .lines()
            .any(|line| line == over)
        {
            assert!(Instant::now() < deadline, "it did not end");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(ask(&["wait", over]), Ok(String::new()));
        assert!(ask(&["wait", over, "--for", "text"]).is_err());
        assert!(ask(&["wait", "999"]).is_err());
        let refused = ask(&["close", id]).expect_err("kept");
        assert!(refused.contains("would be lost"), "{refused}");
        assert!(refused.contains("heard hello"), "{refused}");
        assert_eq!(ask(&["list"]).expect("list").trim(), id);
        let closed = ask(&["close", id, "--force"]).expect("close");
        assert!(closed.contains("heard hello"), "{closed}");
        assert_eq!(ask(&["list"]).expect("list"), "");
        assert!(ask(&["read", id]).is_err());

        let mut stream = orcxide_protocol::connect(&directory).expect("connect");
        let stop = orcxide_protocol::Frame::message(&orcxide_protocol::ClientMessage::Stop);
        orcxide_protocol::write_frame(&mut stream, &stop).expect("stop");
        daemon.join().expect("thread").expect("serve");
        let _ = std::fs::remove_dir_all(&path);
    }
}
