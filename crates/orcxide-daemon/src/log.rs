//! What a session wrote, kept for those who attach later, and passed on to those attached.

use crate::tail::Tail;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, MutexGuard, PoisonError};

use orcxide_protocol::{Frame, SessionId, TailPage, TerminalSize};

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
    /// How many bytes were dropped from the front.
    dropped: usize,
    /// The sizes the terminal had, each with the place in the whole output where it began. The first is that of what
    /// is kept.
    sizes: VecDeque<(usize, TerminalSize)>,
    clients: HashMap<ClientId, Outbox>,
    /// The lines that the program wrote, by their numbers.
    tail: Tail,
}

impl Log {
    /// How many bytes were written since the beginning.
    pub fn written(&self) -> usize {
        self.dropped + self.bytes.len()
    }

    /// See [`Tail::page`].
    pub fn page(&self, cursor: Option<u64>, limit: usize) -> TailPage {
        self.tail.page(cursor, limit)
    }

    pub fn output(&mut self, session: SessionId, output: &[u8]) {
        self.tail.write(output);
        self.keep(output);
        self.send(&Frame::Output(session, output.to_vec()));
    }

    /// The client `by` cleared or reset its screen: keep the sequences that do it, and pass them to the others.
    pub fn wiped(&mut self, session: SessionId, sequences: &[u8], by: ClientId) {
        self.keep(sequences);
        let frame = Frame::Output(session, sequences.to_vec());
        self.clients
            .retain(|client, outbox| *client == by || outbox.try_send(frame.clone()).is_ok());
    }

    fn keep(&mut self, output: &[u8]) {
        self.bytes.extend(output);
        if self.bytes.len() > CAPACITY {
            let over = self.bytes.len() - CAPACITY;
            self.bytes.drain(..over);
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
                })
                .unwrap_or(0);
            self.bytes.drain(..start);
            self.dropped += over + start;
            self.cut = true;
            // Of the sizes that began in what is gone, the last one still counts.
            while self.sizes.get(1).is_some_and(|(at, _)| *at <= self.dropped) {
                self.sizes.pop_front();
            }
        }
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

    /// Whether anyone receives the output.
    pub fn watched(&self) -> bool {
        !self.clients.is_empty()
    }

    /// What is written from here on is for `size`.
    pub fn resized(&mut self, size: TerminalSize) {
        let at = self.dropped + self.bytes.len();
        if self.sizes.back().is_some_and(|(before, _)| *before == at) {
            // Nothing was written for the size before this one.
            self.sizes.pop_back();
        }
        if self.sizes.back().is_none_or(|(_, last)| *last != size) {
            self.sizes.push_back((at, size));
        }
    }

    /// The size of the start of what is kept, and where in it the later sizes begin.
    pub fn sizes(&self) -> (Option<TerminalSize>, Vec<(usize, TerminalSize)>) {
        let mut sizes = self.sizes.iter();
        let first = sizes.next().map(|(_, size)| *size);
        let later = sizes.map(|(at, size)| (at.saturating_sub(self.dropped), *size));
        (first, later.collect())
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
