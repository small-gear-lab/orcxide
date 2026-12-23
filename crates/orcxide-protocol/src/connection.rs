//! The start of a connection, on the side of the client.

use std::fmt;
use std::io;
use std::os::unix::net::UnixStream;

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

/// Connect and agree on the version.
///
/// # Errors
///
/// When no daemon answers, or it speaks something else.
pub fn connect(directory: &RuntimeDirectory) -> Result<UnixStream, ConnectError> {
    let mut stream = UnixStream::connect(directory.socket()).map_err(ConnectError::Absent)?;
    let hello = Frame::message(&ClientMessage::Hello { version: VERSION });
    write_frame(&mut stream, &hello).map_err(ConnectError::Broken)?;
    let answer = read_frame(&mut stream).map_err(ConnectError::Broken)?;
    let Some(Frame::Message(payload)) = answer else {
        return Err(ConnectError::Broken(io::ErrorKind::UnexpectedEof.into()));
    };
    match Frame::parse(&payload).map_err(ConnectError::Broken)? {
        ServerMessage::Hello { version } if version == VERSION => Ok(stream),
        ServerMessage::Hello { version } => Err(ConnectError::Version(version)),
        _ => Err(ConnectError::Broken(io::ErrorKind::InvalidData.into())),
    }
}
