// One process of a command server for every agent session that uses it follows Orca
// (https://github.com/stablyai/orca), commit 219953a35:
//   src/main/mcp-servers/shared-process/shared-mcp-processes.ts
//   src/main/mcp-servers/shared-process/shared-mcp-process.ts
//   src/main/mcp-servers/shared-process/shared-mcp-peer.ts
//   src/main/mcp-servers/shared-process/shared-mcp-resource-subscriptions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A command server that is run once for all the agents that use it. An agent starts `orcxide mcp shared` in its
//! place, which carries what it says over a Unix socket to `orcxide mcp host`: the only client of the server. No
//! network port is opened.

use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{FlockOperation, flock};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::bot_tools;

mod hub;

use hub::{Hub, To};

/// `npx -y` fetches the package on its first run.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a host waits for its first agent.
const UNUSED_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(2);
/// How long an agent's side waits for a host that it started to listen.
const LISTEN_TIMEOUT: Duration = Duration::from_secs(10);

/// What a shared server is, as both sides are told on their command lines:
/// `DIRECTORY HOME NAME VARIABLES -- PROGRAM ARGS...`.
struct Server<'a> {
    directory: PathBuf,
    home: PathBuf,
    name: &'a str,
    /// The names of the variables of the environment that the server gets, with commas between.
    variables: &'a str,
    command: &'a str,
    args: &'a [String],
}

impl<'a> Server<'a> {
    fn of(words: &'a [String]) -> Result<Self, String> {
        match words {
            [directory, home, name, variables, dashes, command, args @ ..] if dashes == "--" => {
                Ok(Self {
                    directory: directory.into(),
                    home: home.into(),
                    name,
                    variables,
                    command,
                    args,
                })
            }
            _ => {
                Err("orcxide mcp shared DIRECTORY HOME NAME VARIABLES -- PROGRAM [ARGS...]".into())
            }
        }
    }

    /// The socket of the process that runs exactly this: one that is defined otherwise, or given other values, has
    /// another.
    fn socket(&self) -> Result<PathBuf, String> {
        let values = bot_tools::values(&self.home, self.name)?;
        let variables: Vec<(&str, Option<String>)> = self
            .variables
            .split(',')
            .filter(|name| !name.is_empty())
            .map(|name| (name, std::env::var(name).ok()))
            .collect();
        let of = serde_json::json!([
            self.home,
            self.name,
            self.command,
            self.args,
            values,
            variables
        ]);
        let digest = Sha256::digest(of.to_string().as_bytes());
        let hex = digest.iter().take(8).fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        Ok(self.directory.join(format!("mcp-{hex}.sock")))
    }
}

/// The words that start an agent's side, after `program`.
pub fn words(
    directory: &Path,
    home: &Path,
    name: &str,
    variables: &[String],
    command: &str,
    args: &[String],
) -> Vec<String> {
    let mut words = vec![
        "mcp".to_owned(),
        "shared".to_owned(),
        directory.display().to_string(),
        home.display().to_string(),
        name.to_owned(),
        variables.join(","),
        "--".to_owned(),
        command.to_owned(),
    ];
    words.extend(args.iter().cloned());
    words
}

/// The agent's side: be the server, on standard input and output.
pub fn shared(words: &[String]) -> Result<(), String> {
    let server = Server::of(words)?;
    let socket = server.socket()?;
    // What is read beyond the first line stays in the buffer that all of standard input shares.
    let mut first = String::new();
    if std::io::stdin().read_line(&mut first).map_err(failed)? == 0 {
        return Ok(());
    }
    let start = || {
        let program = std::env::current_exe().map_err(failed)?;
        let mut host = Command::new(program);
        host.args(["mcp", "host"]).args(words);
        start_apart(&mut host)
    };
    let (stream, answered, answer) = reach(&socket, &first, start)?;
    let mut out = std::io::stdout();
    out.write_all(answer.as_bytes()).map_err(failed)?;
    out.flush().map_err(failed)?;
    let mut to_host = stream;
    let ending = to_host.try_clone().map_err(failed)?;
    thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to_host);
        let _ = ending.shutdown(std::net::Shutdown::Write);
    });
    let mut from_host = answered;
    let mut line = String::new();
    while from_host.read_line(&mut line).map_err(failed)? > 0 {
        out.write_all(line.as_bytes()).map_err(failed)?;
        out.flush().map_err(failed)?;
        line.clear();
    }
    Ok(())
}

fn failed(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Send `first` to the host at `socket`, started with `start` when none listens, and read its answer. A host that
/// stopped before it answered gets one more try, with a new one.
fn reach(
    socket: &Path,
    first: &str,
    start: impl Fn() -> Result<(), String>,
) -> Result<(UnixStream, BufReader<UnixStream>, String), String> {
    for _ in 0..2 {
        let stream = if let Ok(stream) = UnixStream::connect(socket) {
            stream
        } else {
            start()?;
            let until = Instant::now() + LISTEN_TIMEOUT;
            loop {
                match UnixStream::connect(socket) {
                    Ok(stream) => break stream,
                    Err(error) if Instant::now() > until => return Err(failed(error)),
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            }
        };
        let mut to_host = stream.try_clone().map_err(failed)?;
        let mut from_host = BufReader::new(stream.try_clone().map_err(failed)?);
        let mut answer = String::new();
        let sent = to_host.write_all(first.as_bytes());
        if sent.is_ok() && from_host.read_line(&mut answer).is_ok_and(|read| read > 0) {
            return Ok((stream, from_host, answer));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("the shared MCP server stopped".to_owned())
}

/// Start a host that outlives the agent, with none of what says who that agent is.
fn start_apart(host: &mut Command) -> Result<(), String> {
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        let own = name.starts_with("ORCXIDE_") && name != "ORCXIDE_PROFILE";
        if own || name == "CLAUDECODE" || name == "CLAUDE_CODE_ENTRYPOINT" {
            host.env_remove(name.as_ref());
        }
    }
    host.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(failed)
}

/// The host: run the server, and serve every agent that connects until the last one is gone.
pub fn host(words: &[String]) -> Result<(), String> {
    let server = Server::of(words)?;
    let socket = server.socket()?;
    let values = bot_tools::values(&server.home, server.name)?;
    let mut command = Command::new(server.command);
    command.args(server.args).envs(values);
    if let Some(home) = std::env::var_os("HOME") {
        command.current_dir(home);
    }
    serve(&socket, command, UNUSED_TIMEOUT)
}

enum Event {
    Joined(u64, UnixStream),
    Said(u64, Value),
    Left(u64),
    Child(Value),
    ChildEnded,
}

/// Read the lines of `from` as messages; a line with several is several.
fn messages(from: impl std::io::Read, mut told: impl FnMut(Value) -> bool) {
    for line in BufReader::new(from).lines() {
        let Ok(line) = line else {
            return;
        };
        let all = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(all)) => all,
            Ok(one) => vec![one],
            // A server that writes what is no message to its output is not stopped for it.
            Err(_) => continue,
        };
        if !all.into_iter().all(&mut told) {
            return;
        }
    }
}

/// A thread that writes the messages it is given, so that one that does not read holds nobody up.
fn writer(mut to: impl std::io::Write + Send + 'static) -> (Sender<Value>, thread::JoinHandle<()>) {
    let (sender, receiver) = channel::<Value>();
    let thread = thread::spawn(move || {
        for message in receiver {
            if writeln!(to, "{message}").and_then(|()| to.flush()).is_err() {
                return;
            }
        }
    });
    (sender, thread)
}

/// The socket to serve at, and the lock that says who does; nothing when another process serves there.
fn listen(socket: &Path) -> Result<Option<(std::fs::File, UnixListener)>, String> {
    let directory = socket.parent().ok_or("no directory")?;
    std::fs::create_dir_all(directory).map_err(failed)?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).map_err(failed)?;
    let lock = std::fs::File::create(socket.with_extension("lock")).map_err(failed)?;
    if flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
        return Ok(None);
    }
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket).map_err(failed)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)).map_err(failed)?;
    Ok(Some((lock, listener)))
}

/// Start the server; what it says is told as events, and it is told through what is returned.
fn start(command: &mut Command, events: &Sender<Event>) -> Result<(Child, Sender<Value>), String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(failed)?;
    let from = child.stdout.take().ok_or("no output")?;
    let to = child.stdin.take().ok_or("no input")?;
    let told = events.clone();
    thread::spawn(move || {
        messages(from, |message| told.send(Event::Child(message)).is_ok());
        let _ = told.send(Event::ChildEnded);
    });
    Ok((child, writer(to).0))
}

/// Tell of every agent that connects, what it says and that it is gone.
fn accept(listener: UnixListener, events: Sender<Event>) {
    thread::spawn(move || {
        for (id, stream) in (1..).zip(listener.incoming()) {
            let Ok(stream) = stream else {
                return;
            };
            let Ok(reading) = stream.try_clone() else {
                continue;
            };
            if events.send(Event::Joined(id, stream)).is_err() {
                return;
            }
            let told = events.clone();
            thread::spawn(move || {
                messages(reading, |message| {
                    told.send(Event::Said(id, message)).is_ok()
                });
                let _ = told.send(Event::Left(id));
            });
        }
    });
}

/// Run `command` and serve it at `socket`. Nothing is done when another process serves there.
fn serve(socket: &Path, mut command: Command, unused: Duration) -> Result<(), String> {
    let Some((lock, listener)) = listen(socket)? else {
        return Ok(());
    };
    let (events, heard) = channel::<Event>();
    let started = start(&mut command, &events);
    accept(listener, events);
    let mut hub = Hub::default();
    let (mut child, to_child, mut out) = match started {
        Ok((child, to_child)) => (Some(child), Some(to_child), hub.start()),
        Err(error) => (None, None, hub.stop(&error)),
    };
    let mut agents = std::collections::BTreeMap::new();
    let mut threads = Vec::new();
    let (began, mut joined) = (Instant::now(), false);
    loop {
        for (to, message) in std::mem::take(&mut out) {
            let sent = match to {
                To::Child => to_child.as_ref().map(|to| to.send(message).is_ok()),
                To::Agent(id) => agents
                    .get(&id)
                    .map(|to: &Sender<Value>| to.send(message).is_ok()),
            };
            let _ = sent;
        }
        if hub.stopped() && (joined || began.elapsed() > unused) {
            break;
        }
        let event = match heard.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        out = match event {
            Some(Event::Joined(id, stream)) => {
                joined = true;
                let (sender, thread) = writer(stream);
                agents.insert(id, sender);
                threads.push(thread);
                hub.joined(id)
            }
            Some(Event::Said(id, message)) => hub.heard_agent(id, message),
            Some(Event::Left(id)) => {
                agents.remove(&id);
                hub.left(id)
            }
            Some(Event::Child(message)) => hub.heard_child(message),
            Some(Event::ChildEnded) => hub.stop("The shared MCP server stopped."),
            None if !hub.ready() && began.elapsed() > START_TIMEOUT => {
                hub.stop("The shared MCP server did not start in time.")
            }
            None => Vec::new(),
        };
        // The last agent is gone, or none ever came: nothing else uses the server.
        if agents.is_empty() && (joined || began.elapsed() > unused) {
            break;
        }
    }
    // Whoever connects from here on starts another.
    let _ = std::fs::remove_file(socket);
    drop(lock);
    drop(agents);
    for thread in threads {
        let _ = thread.join();
    }
    drop(to_child);
    if let Some(child) = &mut child {
        end(child);
    }
    Ok(())
}

/// End the server and what it started: a wrapper such as `npx` can leave its server behind.
fn end(child: &mut Child) {
    let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    let Some(group) = group else {
        return;
    };
    let _ = kill_process_group(group, Signal::TERM);
    let until = Instant::now() + STOP_GRACE;
    while Instant::now() < until && !matches!(child.try_wait(), Ok(Some(_))) {
        thread::sleep(Duration::from_millis(20));
    }
    let _ = kill_process_group(group, Signal::KILL);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Answers `initialize`, and every other request with its own process id.
    const SERVER: &str = r#"while read -r line; do
case "$line" in
*'"method":"initialize"'*) echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"s"}}}';;
*'"method":"tools/list"'*) id=${line#*'"id":'}; id=${id%%[!0-9]*}; echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"pid\":$$}}";;
esac
done"#;

    #[test]
    fn two_agents_share_one_process_which_ends_with_the_last_of_them() {
        let root = std::env::temp_dir().join(format!("orcxide-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let socket = root.join("a.sock");
        let (hosts, hosted) = channel();
        let start = || {
            let (socket, hosts) = (socket.clone(), hosts.clone());
            let host = thread::spawn(move || {
                let mut command = Command::new("sh");
                command.args(["-c", SERVER]);
                serve(&socket, command, Duration::from_secs(20))
            });
            hosts.send(host).map_err(failed)
        };
        let first = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let mut pids = Vec::new();
        let mut agents = Vec::new();
        for _ in 0..2 {
            let (mut to, mut from, answer) = reach(&socket, first, start).expect("reached");
            let answer: Value = serde_json::from_str(&answer).expect("json");
            assert_eq!(answer["result"]["serverInfo"]["name"], "s");
            let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
            writeln!(to, "{list}").expect("sent");
            let mut line = String::new();
            from.read_line(&mut line).expect("read");
            let listed: Value = serde_json::from_str(&line).expect("json");
            assert_eq!(listed["id"], 2);
            pids.push(listed["result"]["pid"].clone());
            agents.push((to, from));
        }
        assert!(pids[0].is_number() && pids[0] == pids[1], "{pids:?}");
        // The second found the first's host.
        let host = hosted.try_recv().expect("one host");
        assert!(hosted.try_recv().is_err());
        for (to, _) in &agents {
            to.shutdown(std::net::Shutdown::Both).expect("closed");
        }
        host.join().expect("joined").expect("served");
        assert!(!socket.exists());
        std::fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn a_shared_server_is_started_through_orcxide_and_told_apart_by_what_it_is_given() {
        let root = std::env::temp_dir().join(format!("orcxide-sharedwords-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let server = crate::mcp::McpServer {
            name: "tool".to_owned(),
            command: Some("serve".to_owned()),
            args: vec!["--json".to_owned()],
            shared_process: true,
            ..crate::mcp::McpServer::default()
        };
        let handed = bot_tools::handed(&root, server.clone(), "orcxide");
        assert_eq!(handed.command.as_deref(), Some("orcxide"));
        assert_eq!(handed.args[..2], ["mcp", "shared"]);
        assert_eq!(handed.args[4..], ["tool", "", "--", "serve", "--json"]);
        let before = Server::of(&handed.args[2..])
            .expect("words")
            .socket()
            .expect("socket");
        let values = [("TOKEN".to_owned(), "secret".to_owned())].into();
        bot_tools::add_all(&root, vec![(server.clone(), true, values)], &[]).expect("kept");
        let handed = bot_tools::handed(&root, server, "orcxide");
        assert!(!handed.args.join(" ").contains("secret"), "{handed:?}");
        let after = Server::of(&handed.args[2..])
            .expect("words")
            .socket()
            .expect("socket");
        assert_ne!(before, after);
        std::fs::remove_dir_all(&root).expect("remove");
    }
}
