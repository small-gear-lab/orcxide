// Keeping the terminals of a host in a relay on it, and ending them, follow Orca
// (https://github.com/stablyai/orca), commit 482c3f76: src/relay and src/main/ssh.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The relay on an SSH host: the daemon, run there, and a client for the terminal of one `ssh`.
//!
//! `attach` joins the terminal it runs in to a session of the server, which it makes the first time, under a key that
//! the caller chooses. When the connection drops, the client dies with its terminal and the session lives on; the same
//! key brings it back, with its recent output. Nothing that a session wrote is put on disk.

mod replay;
pub mod tunnel;

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use orcxide_core::Places;
use orcxide_protocol::{
    ClientMessage, ConnectError, ENDED, Frame, RuntimeDirectory, ServerMessage, SessionId,
    SessionInfo, TerminalSize, VERSION, connect, read_frame, write_frame,
};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};
use serde::{Deserialize, Serialize};

/// Under the home directory of the host.
pub const DIRECTORY: &str = ".orcxide-remote";

/// Run in the session, so that hooks of agents can write to its terminal: `ssh` sets this variable for its own.
const WITH_TTY: &str = r#"SSH_TTY=$(tty) && export SSH_TTY; exec "$@""#;

/// What is known of a session, beside the server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub key: String,
    /// What the terminal was called when it was started.
    pub label: String,
    /// When it was started, in seconds since 1970.
    pub started: u64,
    /// Whether a terminal shows it now.
    #[serde(default)]
    pub shown: bool,
    session: SessionId,
    /// Its first process. A server that was started again numbers from the start, so the number alone could name
    /// another session.
    process: Option<u32>,
}

/// Where the relay keeps its things.
#[derive(Debug, Clone)]
struct Home(PathBuf);

impl Home {
    fn of_user() -> Result<Self, String> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| Self(home.join(DIRECTORY)))
            .ok_or_else(|| "there is no home directory".to_owned())
    }

    /// A server of another protocol has a socket of its own.
    fn runtime(&self) -> RuntimeDirectory {
        RuntimeDirectory::new(self.0.join(format!("run-{VERSION}")))
    }

    fn sessions(&self) -> PathBuf {
        self.0.join(format!("sessions-{VERSION}"))
    }
}

/// A key names a file.
fn is_key(key: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    !key.is_empty() && key.len() <= 64 && key.chars().all(plain)
}

/// What a run of `orcxide-relay` with `arguments` does.
pub fn command(arguments: Vec<String>) -> ExitCode {
    let mut arguments = arguments.into_iter();
    let action = arguments.next().unwrap_or_default();
    let rest: Vec<String> = arguments.collect();
    let done = match action.as_str() {
        "--version" => {
            let line = format!("orcxide-relay {} {VERSION}", env!("CARGO_PKG_VERSION"));
            writeln!(io::stdout(), "{line}").map_err(|error| error.to_string())
        }
        "serve" => Home::of_user().and_then(|home| serve(&home)),
        "attach" => Home::of_user().and_then(|home| attach(&home, rest)),
        "list" => Home::of_user().and_then(|home| print_list(&home)),
        "end" => Home::of_user().and_then(|home| end(&home, &rest)),
        "front" => Home::of_user().and_then(|home| print_front(&home, &rest)),
        "tunnel" => tunnel::serve(io::stdin(), io::stdout()).map_err(|error| error.to_string()),
        _ => Err("expected attach, list, front, end, tunnel or --version".to_owned()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Nothing can be done when standard error is gone.
            let _ = writeln!(io::stderr(), "orcxide-relay: {error}");
            ExitCode::FAILURE
        }
    }
}

fn serve(home: &Home) -> Result<(), String> {
    // Away from the session of `sshd`, so that what ends with the connection does not end this.
    let _ = rustix::process::setsid();
    let places = Places {
        registry: home.0.join("repositories.toml"),
        worktrees: home.0.join("worktrees"),
    };
    crate::server::run(&home.runtime(), places, false)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Connect to the server, which is started when none runs.
fn server(home: &Home) -> Result<UnixStream, String> {
    let directory = home.runtime();
    match connect(&directory) {
        Ok(stream) => return Ok(stream),
        Err(ConnectError::Absent(_)) => {}
        Err(error) => return Err(error.to_string()),
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&home.0)
        .map_err(|error| error.to_string())?;
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut child = Command::new(program)
        .arg("serve")
        .current_dir(&home.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    // Waited for, should it end at once because another one was faster.
    thread::spawn(move || child.wait());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match connect(&directory) {
            Ok(stream) => return Ok(stream),
            Err(error) if Instant::now() > deadline => return Err(error.to_string()),
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn send(stream: &mut UnixStream, message: &ClientMessage) -> Result<(), String> {
    write_frame(stream, &Frame::message(message)).map_err(|error| error.to_string())
}

/// The next message, passing over output.
fn answered(stream: &mut UnixStream) -> Result<ServerMessage, String> {
    loop {
        match read_frame(stream).map_err(|error| error.to_string())? {
            Some(Frame::Message(payload)) => {
                return Frame::parse(&payload).map_err(|error| error.to_string());
            }
            Some(_) => {}
            None => return Err("the server closed the connection".to_owned()),
        }
    }
}

fn running(stream: &mut UnixStream) -> Result<Vec<SessionInfo>, String> {
    send(stream, &ClientMessage::List { request: 0 })?;
    match answered(stream)? {
        ServerMessage::Sessions { sessions, .. } => Ok(sessions),
        _ => Err("the server did not list its sessions".to_owned()),
    }
}

/// The records of the sessions that still run; those of sessions that ended are removed.
fn records(home: &Home, running: &[SessionInfo]) -> Vec<Left> {
    let Ok(entries) = fs::read_dir(home.sessions()) else {
        return Vec::new();
    };
    let mut left: Vec<Left> = entries
        .flatten()
        .filter_map(|entry| {
            let text = fs::read_to_string(entry.path()).ok()?;
            let mut kept: Left = serde_json::from_str(&text).ok()?;
            let found = running
                .iter()
                .find(|s| s.session == kept.session && s.process == kept.process);
            let Some(found) = found else {
                let _ = fs::remove_file(entry.path());
                return None;
            };
            kept.shown = found.shown == Some(true);
            Some(kept)
        })
        .collect();
    left.sort_by(|a, b| (a.started, &a.key).cmp(&(b.started, &b.key)));
    left
}

fn record(home: &Home, kept: &Left) -> Result<(), String> {
    let directory = home.sessions();
    let failed = |error: io::Error| format!("{}: {error}", directory.display());
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(failed)?;
    let text = serde_json::to_vec(kept).map_err(|error| error.to_string())?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(directory.join(&kept.key))
        .map_err(failed)?;
    file.write_all(&text).map_err(failed)
}

fn print_list(home: &Home) -> Result<(), String> {
    let left = match connect(&home.runtime()) {
        Ok(mut stream) => records(home, &running(&mut stream)?),
        Err(ConnectError::Absent(_)) => Vec::new(),
        Err(error) => return Err(error.to_string()),
    };
    let text = serde_json::to_string(&left).map_err(|error| error.to_string())?;
    writeln!(io::stdout(), "{text}").map_err(|error| error.to_string())
}

/// Print the arguments of each program in front on the terminal of the session of the key, as the window reads them
/// for the terminals of its own machine. None are told when there is no such session, or the system does not say.
fn print_front(home: &Home, keys: &[String]) -> Result<(), String> {
    let mut stream = match connect(&home.runtime()) {
        Ok(stream) => stream,
        Err(error) => return Err(error.to_string()),
    };
    let left = records(home, &running(&mut stream)?);
    let process = keys
        .first()
        .and_then(|key| left.iter().find(|kept| &kept.key == key)?.process);
    let programs = process.map_or_else(Vec::new, orcxide_terminal::foreground_programs);
    let text = serde_json::to_string(&programs).map_err(|error| error.to_string())?;
    writeln!(io::stdout(), "{text}").map_err(|error| error.to_string())
}

/// End the sessions of the keys; the server ends with the last one.
fn end(home: &Home, keys: &[String]) -> Result<(), String> {
    let mut stream = match connect(&home.runtime()) {
        Ok(stream) => stream,
        Err(ConnectError::Absent(_)) => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    for kept in records(home, &running(&mut stream)?) {
        if keys.contains(&kept.key) {
            let session = kept.session;
            send(&mut stream, &ClientMessage::Close { session })?;
            let _ = fs::remove_file(home.sessions().join(&kept.key));
        }
    }
    if running(&mut stream)?.is_empty() {
        // The terminals that show an ended session are told before the server goes.
        thread::sleep(Duration::from_millis(500));
        send(&mut stream, &ClientMessage::Stop)?;
    }
    Ok(())
}

/// What `attach` was asked for.
struct Wanted {
    key: String,
    label: String,
    command: Vec<String>,
}

fn wanted(arguments: Vec<String>) -> Result<Wanted, String> {
    let mut arguments = arguments.into_iter();
    let (mut key, mut label) = (String::new(), String::new());
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--key" => key = arguments.next().unwrap_or_default(),
            "--label" => label = arguments.next().unwrap_or_default(),
            "--" => break,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let command: Vec<String> = arguments.collect();
    if !is_key(&key) {
        return Err(format!("{key:?} is not a key"));
    }
    if command.is_empty() {
        return Err("there is no command after `--`".to_owned());
    }
    Ok(Wanted {
        key,
        label,
        command,
    })
}

fn size() -> TerminalSize {
    let found = tcgetwinsize(io::stdin()).ok();
    let found = found.filter(|size| size.ws_col > 0 && size.ws_row > 0);
    found.map_or(
        TerminalSize {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        },
        |size| TerminalSize {
            columns: size.ws_col,
            rows: size.ws_row,
            cell_width: size.ws_xpixel / size.ws_col,
            cell_height: size.ws_ypixel / size.ws_row,
        },
    )
}

/// Find the session of the key, or start it.
fn session_of(
    home: &Home,
    stream: &mut UnixStream,
    wanted: &Wanted,
) -> Result<(SessionId, bool), String> {
    let found = records(home, &running(stream)?);
    if let Some(kept) = found.iter().find(|kept| kept.key == wanted.key) {
        return Ok((kept.session, true));
    }
    let mut command = vec![
        "-c".to_owned(),
        WITH_TTY.to_owned(),
        "orcxide-relay".to_owned(),
    ];
    command.extend(wanted.command.iter().cloned());
    // Those of this connection, not those the server was started with.
    let text = |value: OsString| value.into_string().ok();
    let environment = std::env::vars_os()
        .filter_map(|(name, value)| Some((text(name)?, text(value)?)))
        .collect();
    let spawn = ClientMessage::Spawn {
        request: 1,
        command: Some(("sh".to_owned(), command)),
        working_directory: std::env::current_dir().ok(),
        environment,
        beside: None,
        size: size(),
        restores: None,
    };
    send(stream, &spawn)?;
    let (session, process) = match answered(stream)? {
        ServerMessage::Spawned {
            session, process, ..
        } => (session, process),
        ServerMessage::Refused { reason, .. } => return Err(reason),
        _ => return Err("the server did not start the program".to_owned()),
    };
    let started = SystemTime::now().duration_since(UNIX_EPOCH);
    record(
        home,
        &Left {
            key: wanted.key.clone(),
            label: wanted.label.clone(),
            started: started.map_or(0, |since| since.as_secs()),
            shown: false,
            session,
            process,
        },
    )?;
    Ok((session, false))
}

/// The terminal in raw mode, until this is dropped.
struct Raw(Option<Termios>);

impl Raw {
    fn enter() -> Self {
        let Ok(before) = tcgetattr(io::stdin()) else {
            return Self(None);
        };
        let mut raw = before.clone();
        raw.make_raw();
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &raw);
        Self(Some(before))
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        if let Some(before) = &self.0 {
            let _ = tcsetattr(io::stdin(), OptionalActions::Now, before);
        }
    }
}

type Writer = Arc<Mutex<UnixStream>>;

fn write_to(writer: &Writer, frame: &Frame) -> bool {
    let mut stream = writer.lock().unwrap_or_else(PoisonError::into_inner);
    write_frame(&mut *stream, frame).is_ok()
}

/// What is typed goes to the session, and the size of the terminal with it.
fn forward(writer: &Writer, session: SessionId) {
    let typed = writer.clone();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        let mut input = io::stdin().lock();
        while let Ok(read @ 1..) = input.read(&mut buffer) {
            if !write_to(&typed, &Frame::Input(session, buffer[..read].to_vec())) {
                return;
            }
        }
        // The terminal is gone: leave the session as it is.
        let stream = typed.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = stream.shutdown(std::net::Shutdown::Both);
    });
    let resized = writer.clone();
    thread::spawn(move || {
        let mut told = None;
        loop {
            let size = size();
            if told != Some(size) {
                told = Some(size);
                let message = ClientMessage::Resize {
                    session,
                    size,
                    wipe: None,
                };
                if !write_to(&resized, &Frame::message(&message)) {
                    return;
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
}

fn attach(home: &Home, arguments: Vec<String>) -> Result<(), String> {
    let wanted = wanted(arguments)?;
    let mut stream = server(home)?;
    let (session, again) = session_of(home, &mut stream, &wanted)?;
    if again {
        let attach = ClientMessage::Attach {
            request: 2,
            session,
        };
        send(&mut stream, &attach)?;
    }
    let _raw = Raw::enter();
    let writer = Arc::new(Mutex::new(
        stream.try_clone().map_err(|error| error.to_string())?,
    ));
    forward(&writer, session);
    show(home, &wanted.key, stream)
}

/// Write what the session writes, until it ends.
fn show(home: &Home, key: &str, mut stream: UnixStream) -> Result<(), String> {
    let mut out = io::stdout().lock();
    let mut replayed: Option<Vec<u8>> = None;
    let written = |out: &mut io::StdoutLock<'_>, bytes: &[u8]| {
        out.write_all(bytes)
            .and_then(|()| out.flush())
            .map_err(|error| error.to_string())
    };
    loop {
        let frame = read_frame(&mut stream).map_err(|error| error.to_string())?;
        match frame {
            None => return Err("the server closed the connection".to_owned()),
            Some(Frame::Output(_, bytes)) => match &mut replayed {
                Some(replayed) => replayed.extend(bytes),
                None => written(&mut out, &bytes)?,
            },
            Some(Frame::Input(..)) => {}
            Some(Frame::Message(payload)) => {
                match Frame::parse(&payload).map_err(|error| error.to_string())? {
                    ServerMessage::Attached { .. } => replayed = Some(Vec::new()),
                    ServerMessage::Replayed { .. } => {
                        // From a clean screen: what the terminal held is in the replay.
                        written(&mut out, b"\x1bc")?;
                        let kept = replayed.take().unwrap_or_default();
                        written(&mut out, &replay::quiet(&kept))?;
                    }
                    ServerMessage::Exited { .. } => break,
                    ServerMessage::Refused { reason, .. } if reason == ENDED => break,
                    ServerMessage::Refused { reason, .. } => return Err(reason),
                    _ => {}
                }
            }
        }
    }
    let _ = fs::remove_file(Path::new(&home.sessions()).join(key));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_a_plain_name_and_a_command_is_wanted() {
        let asked =
            |arguments: &[&str]| wanted(arguments.iter().map(ToString::to_string).collect());
        let found = asked(&["--key", "a-1", "--label", "x y", "--", "sh", "-l"]).expect("wanted");
        assert_eq!((found.key.as_str(), found.label.as_str()), ("a-1", "x y"));
        assert_eq!(found.command, ["sh", "-l"]);
        for bad in [
            &["--key", "../x", "--", "sh"][..],
            &["--key", "", "--", "sh"],
            &["--key", "a"],
            &["--what"],
        ] {
            assert!(asked(bad).is_err(), "{bad:?}");
        }
    }
}
