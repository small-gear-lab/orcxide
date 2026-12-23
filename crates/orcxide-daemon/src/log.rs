//! What a session wrote, kept for those who attach later, and passed on to those attached.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, MutexGuard, PoisonError};

use orcxide_protocol::{Frame, SessionId};

/// How much output of a session is kept.
const CAPACITY: usize = 4 * 1024 * 1024;
/// How far a safe place to start is looked for.
const BOUNDARY_SEARCH: usize = 64 * 1024;

pub type ClientId = u64;

/// Where the frames for one client go.
pub type Outbox = SyncSender<Frame>;

#[derive(Default)]
pub struct Log {
    bytes: VecDeque<u8>,
    /// The beginning is lost.
    cut: bool,
    clients: HashMap<ClientId, Outbox>,
}

impl Log {
    pub fn output(&mut self, session: SessionId, output: &[u8]) {
        self.bytes.extend(output);
        if self.bytes.len() > CAPACITY {
            self.bytes.drain(..self.bytes.len() - CAPACITY);
            // Start at the beginning of a line or of an escape sequence, not inside one. Full-screen programs write
            // few newlines.
            let start = self
                .bytes
                .iter()
                .take(BOUNDARY_SEARCH)
                .enumerate()
                .find_map(|(index, byte)| match byte {
                    b'\n' => Some(index + 1),
                    0x1b => Some(index),
                    _ => None,
                });
            self.bytes.drain(..start.unwrap_or(0));
            self.cut = true;
        }
        self.send(&Frame::Output(session, output.to_vec()));
    }

    /// A client that does not keep up is left behind; it can attach again.
    pub fn send(&mut self, frame: &Frame) {
        self.clients
            .retain(|_, outbox| outbox.try_send(frame.clone()).is_ok());
    }

    pub fn subscribe(&mut self, client: ClientId, outbox: Outbox) {
        self.clients.insert(client, outbox);
    }

    pub fn unsubscribe(&mut self, client: ClientId) {
        self.clients.remove(&client);
    }

    /// The kept output, and whether its beginning is lost.
    pub fn kept(&self) -> (Vec<u8>, bool) {
        (self.bytes.iter().copied().collect(), self.cut)
    }
}

pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A thread that panicked must not take every session with it.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept_after(beginning: &[u8], filling: usize) -> Vec<u8> {
        let mut log = Log::default();
        log.output(1, beginning);
        log.output(1, &b"y".repeat(filling));
        let (kept, cut) = log.kept();
        assert!(cut);
        kept
    }

    #[test]
    fn what_is_left_starts_at_a_line_or_an_escape_sequence() {
        // Four bytes too many: the cut falls before the newline.
        let kept = kept_after(b"0123\nab\x1b[1m", CAPACITY - 7);
        assert!(kept.starts_with(b"ab\x1b[1m"));
        // Six too many: it falls before an escape sequence.
        let kept = kept_after(b"xxxxxxxxxx\x1b[2J", CAPACITY - 8);
        assert!(kept.starts_with(b"\x1b[2J"));
    }
}
