//! The daemon as a service of this computer: starting it, asking what it runs whatever its version, and ending it.

use std::io;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use orcxide_protocol::{
    ClientMessage, ConnectError, Frame, RuntimeDirectory, ServerMessage, SessionInfo, connect_any,
    read_frame, runtime_directory, write_frame,
};

use crate::backend::Client;
use crate::i18n::{tr, trf};

/// How long a daemon that was just started may take to answer, and one that was told to stop to be gone.
const PATIENCE: Duration = Duration::from_secs(5);

/// What starts the daemon of a directory.
pub type Start = Arc<dyn Fn(&RuntimeDirectory) -> io::Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct Service {
    pub directory: RuntimeDirectory,
    pub start: Start,
}

impl Service {
    /// The daemon of this profile.
    pub fn of_user() -> Option<Self> {
        Some(Self {
            directory: runtime_directory()?,
            start: Arc::new(start),
        })
    }

    /// Connect to it, after starting it when none runs.
    pub fn connect(&self) -> Result<Client, String> {
        match Client::connect(&self.directory) {
            Err(ConnectError::Absent(_)) => {}
            other => return other.map_err(|error| error.to_string()),
        }
        (self.start)(&self.directory)
            .map_err(|error| trf("the daemon could not be started: {}", &[&error.to_string()]))?;
        let deadline = Instant::now() + PATIENCE;
        loop {
            match Client::connect(&self.directory) {
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                other => return other.map_err(|error| error.to_string()),
            }
        }
    }

    /// The process of the daemon that listens, as the kernel names it.
    #[cfg(target_os = "linux")]
    pub fn pid(&self) -> Option<i32> {
        let listening = UnixStream::connect(self.directory.socket()).ok()?;
        let peer = rustix::net::sockopt::socket_peercred(&listening).ok()?;
        Some(peer.pid.as_raw_nonzero().get())
    }

    #[cfg(not(target_os = "linux"))]
    pub fn pid(&self) -> Option<i32> {
        None
    }

    /// What the daemon that runs has in it, also one of another version. Nothing when none runs.
    pub fn terminals(&self) -> io::Result<Vec<SessionInfo>> {
        let mut stream = match connect_any(&self.directory) {
            Ok(stream) => stream,
            Err(ConnectError::Absent(_)) => return Ok(Vec::new()),
            Err(error) => return Err(io::Error::other(error)),
        };
        write_frame(
            &mut stream,
            &Frame::message(&ClientMessage::List { request: 1 }),
        )?;
        loop {
            match read_frame(&mut stream)? {
                Some(Frame::Message(payload)) => {
                    if let ServerMessage::Sessions { sessions, .. } = Frame::parse(&payload)? {
                        return Ok(sessions);
                    }
                }
                Some(_) => {}
                None => return Err(io::ErrorKind::UnexpectedEof.into()),
            }
        }
    }

    /// End the daemon that runs, of whatever version, and every session with it. One that does not end when it is
    /// told to is killed: it is the process that listens on the socket.
    pub fn stop(&self) -> Result<(), String> {
        let socket = self.directory.socket();
        let Ok(listening) = UnixStream::connect(&socket) else {
            return Ok(());
        };
        let told = connect_any(&self.directory)
            .map_err(|error| error.to_string())
            .and_then(|mut stream| {
                write_frame(&mut stream, &Frame::message(&ClientMessage::Stop))
                    .map_err(|error| error.to_string())
            });
        let gone = || {
            let deadline = Instant::now() + PATIENCE;
            while UnixStream::connect(&socket).is_ok() {
                if Instant::now() > deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(10));
            }
            true
        };
        if told.is_ok() && gone() {
            return Ok(());
        }
        if kill(&listening) && gone() {
            return Ok(());
        }
        Err(told
            .err()
            .unwrap_or_else(|| tr("the daemon did not stop").to_owned()))
    }
}

/// Kill the process at the other end of the socket, which the kernel names; never this one.
#[cfg(target_os = "linux")]
fn kill(listening: &UnixStream) -> bool {
    use rustix::process::{Signal, getpid, kill_process};
    rustix::net::sockopt::socket_peercred(listening)
        .is_ok_and(|peer| peer.pid != getpid() && kill_process(peer.pid, Signal::KILL).is_ok())
}

#[cfg(not(target_os = "linux"))]
const fn kill(_listening: &UnixStream) -> bool {
    false
}

/// Run `orcxide daemon` apart from this process, so that it stays when the window is closed.
fn start(directory: &RuntimeDirectory) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::process::CommandExt as _;

    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory.path())?;
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(directory.path().join("daemon.log"))?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("daemon")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        // Signals for the terminal this window was started from do not reach it.
        .process_group(0)
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}
