//! One connection.

use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;

use orcxide_protocol::{ClientMessage, Frame, ServerMessage, VERSION, read_frame, write_frame};

use crate::log::ClientId;
use crate::server::State;

/// How many frames wait for a client before it is left behind.
const OUTBOX: usize = 4096;

pub fn run(stream: UnixStream, client: ClientId, state: &State) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;

    let Some(Frame::Message(payload)) = read_frame(&mut reader)? else {
        return Ok(());
    };
    let hello: ClientMessage = Frame::parse(&payload)?;
    let answer = Frame::message(&ServerMessage::Hello { version: VERSION });
    write_frame(&mut writer, &answer)?;
    if hello != (ClientMessage::Hello { version: VERSION }) {
        return Ok(());
    }

    let (outbox, frames) = mpsc::sync_channel(OUTBOX);
    let writing = thread::spawn(move || {
        while let Ok(frame) = frames.recv() {
            if write_frame(&mut writer, &frame).is_err() {
                break;
            }
        }
        // Also ends the reading, when the writing is what failed.
        let _ = writer.shutdown(std::net::Shutdown::Both);
    });

    let result = loop {
        match read_frame(&mut reader) {
            Ok(Some(Frame::Input(session, bytes))) => state.input(session, bytes),
            Ok(Some(Frame::Message(payload))) => match Frame::parse(&payload) {
                Ok(message) => state.handle(message, client, &outbox),
                Err(error) => break Err(error),
            },
            // Only the daemon sends output.
            Ok(Some(Frame::Output(..))) => break Err(io::ErrorKind::InvalidData.into()),
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    state.forget(client);
    drop(outbox);
    let _ = writing.join();
    result
}
