//! A length (`u32`, big endian) of what follows, a kind (one byte), then the payload.

use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::message::SessionId;

/// Longer than any replay of a screen and its history.
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

const MESSAGE: u8 = 0;
const OUTPUT: u8 = 1;
const INPUT: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A control message, as JSON.
    Message(Vec<u8>),
    /// What a PTY wrote.
    Output(SessionId, Vec<u8>),
    /// What is to be written to a PTY.
    Input(SessionId, Vec<u8>),
}

impl Frame {
    /// # Panics
    ///
    /// Never: the messages of this crate can always be written as JSON.
    pub fn message(message: &impl Serialize) -> Self {
        Self::Message(serde_json::to_vec(message).expect("a message of plain data"))
    }

    /// # Errors
    ///
    /// When the frame is not a control message of the expected kind.
    pub fn parse<T: DeserializeOwned>(payload: &[u8]) -> io::Result<T> {
        serde_json::from_slice(payload).map_err(|error| invalid(&error.to_string()))
    }
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_owned())
}

/// # Errors
///
/// When writing fails, or the frame is longer than [`MAX_FRAME`].
pub fn write_frame(writer: &mut impl Write, frame: &Frame) -> io::Result<()> {
    let (kind, session, payload) = match frame {
        Frame::Message(payload) => (MESSAGE, None, payload),
        Frame::Output(session, payload) => (OUTPUT, Some(*session), payload),
        Frame::Input(session, payload) => (INPUT, Some(*session), payload),
    };
    let length = 1 + session.map_or(0, |_| 8) + payload.len();
    if length > MAX_FRAME {
        return Err(invalid("frame too long"));
    }
    let mut head = Vec::with_capacity(13);
    head.extend_from_slice(
        &u32::try_from(length)
            .map_err(|_| invalid("frame too long"))?
            .to_be_bytes(),
    );
    head.push(kind);
    if let Some(session) = session {
        head.extend_from_slice(&session.to_be_bytes());
    }
    writer.write_all(&head)?;
    writer.write_all(payload)?;
    writer.flush()
}

/// The next frame, or `None` when the other side has closed.
///
/// # Errors
///
/// When reading fails or what arrives is not a frame.
pub fn read_frame(reader: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut length = [0; 4];
    match reader.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length =
        usize::try_from(u32::from_be_bytes(length)).map_err(|_| invalid("frame too long"))?;
    if length == 0 || length > MAX_FRAME {
        return Err(invalid("bad frame length"));
    }
    let mut kind = [0; 1];
    reader.read_exact(&mut kind)?;
    let mut rest = length - 1;
    let mut session = [0; 8];
    if kind[0] != MESSAGE {
        rest = rest
            .checked_sub(8)
            .ok_or_else(|| invalid("frame too short"))?;
        reader.read_exact(&mut session)?;
    }
    let session = SessionId::from_be_bytes(session);
    let mut payload = vec![0; rest];
    reader.read_exact(&mut payload)?;
    match kind[0] {
        MESSAGE => Ok(Some(Frame::Message(payload))),
        OUTPUT => Ok(Some(Frame::Output(session, payload))),
        INPUT => Ok(Some(Frame::Input(session, payload))),
        _ => Err(invalid("unknown kind of frame")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_back_as_they_were_written() {
        let frames = [
            Frame::Message(b"{}".to_vec()),
            Frame::Output(7, b"out".to_vec()),
            Frame::Input(u64::MAX, Vec::new()),
        ];
        let mut wire = Vec::new();
        for frame in &frames {
            write_frame(&mut wire, frame).expect("write");
        }
        let mut reader = wire.as_slice();
        for frame in frames {
            assert_eq!(read_frame(&mut reader).expect("read"), Some(frame));
        }
        assert_eq!(read_frame(&mut reader).expect("read"), None);
    }

    #[test]
    fn a_bad_length_is_refused_before_anything_is_allocated() {
        for wire in [[0xff; 8].as_slice(), &[0, 0, 0, 0], &[0, 0, 0, 2, 1, 0]] {
            assert!(read_frame(&mut &*wire).is_err(), "{wire:?}");
        }
    }
}
