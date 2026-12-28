//! The start of a connection, on the side of the client.

use std::fmt;
use std::io;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::VERSION;
use crate::frame::{Frame, read_frame, write_frame};
use crate::message::{ClientMessage, ServerMessage};
use crate::paths::RuntimeDirectory;

#[derive(Debug)]
pub enum ConnectError {
    /// No daemon answers.
    Absent(io::Error),
    /// A daemon of another version: it has to be stopped before this one can be used.
    Version(u32),
    Broken(io::Error),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent(error) => write!(out, "no daemon answers: {error}"),
            Self::Version(theirs) => write!(
                out,
                "the daemon speaks version {theirs} of the protocol and this program version {VERSION}; \
                 `orcxide daemon stop` ends the daemon and its sessions"
            ),
            Self::Broken(error) => write!(out, "the daemon did not answer as expected: {error}"),
        }
    }
}

impl std::error::Error for ConnectError {}

/// How long a daemon may take to say which version it speaks, when it is only asked what runs or to stop.
const HELLO: Duration = Duration::from_secs(5);

/// Connect and agree on the version.
///
/// # Errors
///
/// When no daemon answers, or it speaks something else.
pub fn connect(directory: &RuntimeDirectory) -> Result<UnixStream, ConnectError> {
    let stream = UnixStream::connect(directory.socket()).map_err(ConnectError::Absent)?;
    greet(stream, VERSION)
}

/// Connect to a daemon of whatever version it is, in that version: enough to ask it what runs and to stop it, which
/// every version understands. The answers are waited for no longer than a moment.
///
/// # Errors
///
/// When no daemon answers, or what answers is no daemon.
pub fn connect_any(directory: &RuntimeDirectory) -> Result<UnixStream, ConnectError> {
    let open = || {
        let stream = UnixStream::connect(directory.socket()).map_err(ConnectError::Absent)?;
        stream
            .set_read_timeout(Some(HELLO))
            .map_err(ConnectError::Broken)?;
        Ok(stream)
    };
    match greet(open()?, VERSION) {
        Err(ConnectError::Version(theirs)) => greet(open()?, theirs),
        answered => answered,
    }
}

fn greet(mut stream: UnixStream, version: u32) -> Result<UnixStream, ConnectError> {
    let hello = Frame::message(&ClientMessage::Hello { version });
    write_frame(&mut stream, &hello).map_err(ConnectError::Broken)?;
    let answer = read_frame(&mut stream).map_err(ConnectError::Broken)?;
    let Some(Frame::Message(payload)) = answer else {
        return Err(ConnectError::Broken(io::ErrorKind::UnexpectedEof.into()));
    };
    match Frame::parse(&payload).map_err(ConnectError::Broken)? {
        ServerMessage::Hello { version: theirs } if theirs == version => Ok(stream),
        ServerMessage::Hello { version } => Err(ConnectError::Version(version)),
        _ => Err(ConnectError::Broken(io::ErrorKind::InvalidData.into())),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::thread;

    use super::*;

    #[test]
    fn a_daemon_of_another_version_is_reached_in_its_own() {
        let path = std::env::temp_dir().join(format!("orcxide-older-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("directory");
        let directory = RuntimeDirectory::new(path.clone());
        let listener = UnixListener::bind(directory.socket()).expect("bind");
        let older = thread::spawn(move || {
            // Once for the version of this program, then in its own.
            (0..3)
                .map(|_| {
                    let (mut stream, _) = listener.accept().expect("accept");
                    let Some(Frame::Message(payload)) = read_frame(&mut stream).expect("hello")
                    else {
                        panic!("no hello");
                    };
                    let answer = Frame::message(&ServerMessage::Hello {
                        version: VERSION - 1,
                    });
                    write_frame(&mut stream, &answer).expect("answer");
                    Frame::parse::<ClientMessage>(&payload).expect("parse")
                })
                .collect::<Vec<_>>()
        });
        assert!(matches!(connect(&directory), Err(ConnectError::Version(v)) if v == VERSION - 1));
        connect_any(&directory).expect("reached");
        let said = older.join().expect("join");
        assert_eq!(
            said[2],
            ClientMessage::Hello {
                version: VERSION - 1
            }
        );
        let _ = std::fs::remove_dir_all(path);
    }
}
