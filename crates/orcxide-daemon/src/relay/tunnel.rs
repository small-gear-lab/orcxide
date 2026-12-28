// Carrying the connections of a browser through a program on a host that refuses to forward them follows Orca
// (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/main/browser/network/execution-routes/ssh-browser-network-host-relay.ts
//   src/main/browser/network/execution-routes/browser-network-relay-tunnel.ts (the credit of each connection)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide-relay tunnel`: many TCP connections over the input and output of one `ssh` command. The host dials them as
//! the user of the `ssh`, as any command of a terminal there does, and listens on nothing.
//!
//! A frame is a kind, the number of a connection and a length, and then that many bytes. Each direction of each
//! connection has a window: no more is sent than the other side has said it passed on, so that one connection that is
//! not read holds back neither the others nor the memory of either side.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs as _};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// What the host says first, so that what a profile of the host prints is not taken for frames.
pub const HELLO: &str = "orcxide-tunnel 1";

/// How much of one direction of a connection may be on its way.
const WINDOW: usize = 256 * 1024;
/// The most that one frame carries.
const PIECE: usize = 32 * 1024;
/// How long the host waits for one address of a destination.
const DIAL: Duration = Duration::from_secs(10);
/// The most connections that the host holds at once.
const MOST: usize = 512;

const OPEN: u8 = 1;
const OPENED: u8 = 2;
const DATA: u8 = 3;
const END: u8 = 4;
const CREDIT: u8 = 5;
const CLOSE: u8 = 6;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What one connection has of the two windows.
#[derive(Debug, Default)]
struct Flow {
    /// What may still be sent.
    credit: usize,
    /// What arrived and is not yet passed on; `None` among them is the end.
    arrived: VecDeque<Option<Vec<u8>>>,
    /// The bytes of those.
    held: usize,
    closed: bool,
}

#[derive(Debug)]
struct Line {
    flow: Mutex<Flow>,
    changed: Condvar,
    socket: Mutex<Option<TcpStream>>,
}

impl Line {
    fn new() -> Self {
        Self {
            flow: Mutex::new(Flow {
                credit: WINDOW,
                ..Flow::default()
            }),
            changed: Condvar::new(),
            socket: Mutex::new(None),
        }
    }

    fn close(&self) {
        locked(&self.flow).closed = true;
        self.changed.notify_all();
        if let Some(socket) = &*locked(&self.socket) {
            // It may be closed already.
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

/// One side of the pipe.
struct Mux {
    out: Mutex<Box<dyn Write + Send>>,
    lines: Mutex<HashMap<u32, Arc<Line>>>,
}

impl Mux {
    fn new(out: Box<dyn Write + Send>) -> Self {
        Self {
            out: Mutex::new(out),
            lines: Mutex::new(HashMap::new()),
        }
    }

    fn send(&self, kind: u8, id: u32, payload: &[u8]) -> io::Result<()> {
        let length = u32::try_from(payload.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let mut frame = Vec::with_capacity(9 + payload.len());
        frame.push(kind);
        frame.extend(id.to_be_bytes());
        frame.extend(length.to_be_bytes());
        frame.extend(payload);
        let mut out = locked(&self.out);
        out.write_all(&frame)?;
        out.flush()
    }

    fn line(&self, id: u32) -> Option<Arc<Line>> {
        locked(&self.lines).get(&id).cloned()
    }

    fn drop_line(&self, id: u32) {
        let removed = locked(&self.lines).remove(&id);
        if let Some(line) = removed {
            line.close();
        }
    }

    fn drop_all(&self) {
        let lines = std::mem::take(&mut *locked(&self.lines));
        for line in lines.values() {
            line.close();
        }
    }

    /// Take a frame that is of a connection that is open.
    fn take(&self, kind: u8, id: u32, payload: Vec<u8>) {
        let Some(line) = self.line(id) else {
            return;
        };
        match kind {
            DATA | END => {
                let mut flow = locked(&line.flow);
                flow.held += payload.len();
                // More than the window is not what this program sends.
                let over = flow.held > WINDOW;
                flow.arrived.push_back((kind == DATA).then_some(payload));
                drop(flow);
                line.changed.notify_all();
                if over {
                    self.drop_line(id);
                }
            }
            CREDIT => {
                if let Ok(bytes) = <[u8; 4]>::try_from(payload) {
                    let mut flow = locked(&line.flow);
                    let more = usize::try_from(u32::from_be_bytes(bytes)).unwrap_or(0);
                    flow.credit = flow.credit.saturating_add(more).min(WINDOW);
                    drop(flow);
                    line.changed.notify_all();
                }
            }
            CLOSE => self.drop_line(id),
            _ => {}
        }
    }

    /// Carry `socket` as the connection `id`, until both directions have ended or it is closed.
    fn carry(self: &Arc<Self>, id: u32, line: &Arc<Line>, socket: &TcpStream) -> io::Result<()> {
        *locked(&line.socket) = Some(socket.try_clone()?);
        if locked(&line.flow).closed {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let (mux, from, sent) = (self.clone(), socket.try_clone()?, line.clone());
        let reading = thread::spawn(move || mux.pass_out(id, &sent, from));
        let ended = self.pass_in(id, line, socket.try_clone()?);
        if ended.is_err() {
            // What cannot be written to is over in both directions.
            let _ = self.send(CLOSE, id, &[]);
            line.close();
        }
        let _ = reading.join();
        self.drop_line(id);
        ended
    }

    /// Send what `from` says, as far as the window lets it.
    fn pass_out(&self, id: u32, line: &Line, mut from: TcpStream) {
        let mut held = vec![0; PIECE];
        loop {
            let room = {
                let mut flow = locked(&line.flow);
                while flow.credit == 0 && !flow.closed {
                    flow = line
                        .changed
                        .wait(flow)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                if flow.closed {
                    return;
                }
                flow.credit.min(PIECE)
            };
            match from.read(&mut held[..room]) {
                Ok(0) => break,
                Ok(count) => {
                    {
                        let mut flow = locked(&line.flow);
                        flow.credit = flow.credit.saturating_sub(count);
                    }
                    if self.send(DATA, id, &held[..count]).is_err() {
                        return;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        // A pipe that is gone ends every connection by itself.
        let _ = self.send(END, id, &[]);
    }

    /// Write what arrives to `into`, and say that it was passed on.
    fn pass_in(&self, id: u32, line: &Line, mut into: TcpStream) -> io::Result<()> {
        loop {
            let piece = {
                let mut flow = locked(&line.flow);
                loop {
                    if let Some(piece) = flow.arrived.pop_front() {
                        break piece;
                    }
                    if flow.closed {
                        return Ok(());
                    }
                    flow = line
                        .changed
                        .wait(flow)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            let Some(piece) = piece else {
                // The other side said all it had; this one may still be sending.
                let _ = into.shutdown(Shutdown::Write);
                return Ok(());
            };
            into.write_all(&piece)?;
            locked(&line.flow).held -= piece.len();
            let count = u32::try_from(piece.len()).map_err(|_| io::ErrorKind::InvalidData)?;
            self.send(CREDIT, id, &count.to_be_bytes())?;
        }
    }
}

/// The next frame, `None` at the end of the input.
fn frame(from: &mut impl Read) -> io::Result<Option<(u8, u32, Vec<u8>)>> {
    let mut head = [0; 9];
    let first = from.read(&mut head[..1])?;
    if first == 0 {
        return Ok(None);
    }
    from.read_exact(&mut head[1..])?;
    let number = |at: usize| {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(&head[at..at + 4]);
        u32::from_be_bytes(bytes)
    };
    let (kind, id) = (head[0], number(1));
    let length = usize::try_from(number(5)).unwrap_or(usize::MAX);
    if length > PIECE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut payload = vec![0; length];
    from.read_exact(&mut payload)?;
    Ok(Some((kind, id, payload)))
}

/// The connection to `to`, as `host:port` with an address of version 6 in brackets.
fn dial(to: &str) -> io::Result<TcpStream> {
    let mut failed = io::Error::from(io::ErrorKind::NotFound);
    for address in to.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, DIAL) {
            Ok(stream) => return Ok(stream),
            Err(error) => failed = error,
        }
    }
    Err(failed)
}

/// Run on the host: dial what `input` asks for and carry it, until the input ends.
///
/// # Errors
///
/// When the input cannot be read or the output not written.
pub fn serve(input: impl Read, mut output: impl Write + Send + 'static) -> io::Result<()> {
    writeln!(output, "{HELLO}")?;
    output.flush()?;
    let mux = Arc::new(Mux::new(Box::new(output)));
    let mut input = BufReader::new(input);
    let ended = loop {
        match frame(&mut input) {
            Ok(Some((OPEN, id, to))) => {
                let line = Arc::new(Line::new());
                {
                    let mut lines = locked(&mux.lines);
                    if lines.len() >= MOST || lines.contains_key(&id) {
                        drop(lines);
                        mux.send(OPENED, id, &[1])?;
                        continue;
                    }
                    lines.insert(id, line.clone());
                }
                let mux = mux.clone();
                thread::spawn(move || {
                    let to = String::from_utf8_lossy(&to).into_owned();
                    let dialed = dial(&to);
                    let code = u8::from(dialed.is_err());
                    if mux.send(OPENED, id, &[code]).is_err() {
                        return;
                    }
                    match dialed {
                        // It fails for itself; the others go on.
                        Ok(socket) => drop(mux.carry(id, &line, &socket)),
                        Err(_) => mux.drop_line(id),
                    }
                });
            }
            Ok(Some((kind, id, payload))) => mux.take(kind, id, payload),
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    mux.drop_all();
    ended
}

/// The side of this computer.
pub struct Tunnel {
    mux: Arc<Mux>,
    waiting: Arc<Mutex<HashMap<u32, mpsc::Sender<bool>>>>,
    gone: Arc<AtomicBool>,
    next: AtomicU32,
}

/// A connection that the host has made and that is not carried yet.
pub struct Opened {
    mux: Arc<Mux>,
    id: u32,
    line: Arc<Line>,
}

impl Opened {
    /// Carry `socket` over it, until both directions have ended.
    ///
    /// # Errors
    ///
    /// When the socket cannot be written.
    pub fn carry(self, socket: &TcpStream) -> io::Result<()> {
        self.mux.carry(self.id, &self.line, socket)
    }
}

impl Tunnel {
    /// Take the pipe to a program that runs [`serve`]: `from` is its output and `into` its input.
    ///
    /// # Errors
    ///
    /// When it does not say that it is one.
    pub fn new(
        from: impl Read + Send + 'static,
        into: impl Write + Send + 'static,
    ) -> io::Result<Self> {
        let mut from = BufReader::new(from);
        let mut line = String::new();
        loop {
            line.clear();
            if from.read_line(&mut line)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if line.trim_end() == HELLO {
                break;
            }
        }
        let mux = Arc::new(Mux::new(Box::new(into)));
        let waiting = Arc::new(Mutex::new(HashMap::<u32, mpsc::Sender<bool>>::new()));
        let gone = Arc::new(AtomicBool::new(false));
        let (read, asked, over) = (mux.clone(), waiting.clone(), gone.clone());
        thread::spawn(move || {
            while let Ok(Some((kind, id, payload))) = frame(&mut from) {
                if kind == OPENED {
                    let waiter = locked(&asked).remove(&id);
                    if let Some(tell) = waiter {
                        let _ = tell.send(payload == [0]);
                    }
                } else {
                    read.take(kind, id, payload);
                }
            }
            over.store(true, Ordering::Release);
            locked(&asked).clear();
            read.drop_all();
        });
        Ok(Self {
            mux,
            waiting,
            gone,
            next: AtomicU32::new(1),
        })
    }

    /// Whether the program at the other end has ended.
    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    /// Have the host connect to `to`, waiting at most `patience`.
    ///
    /// # Errors
    ///
    /// When it cannot, or does not say in time.
    pub fn open(&self, to: &str, patience: Duration) -> io::Result<Opened> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let line = Arc::new(Line::new());
        let (tell, told) = mpsc::channel();
        locked(&self.mux.lines).insert(id, line.clone());
        locked(&self.waiting).insert(id, tell);
        let made = if self.is_gone() {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            self.mux.send(OPEN, id, to.as_bytes()).and_then(|()| {
                match told.recv_timeout(patience) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(io::ErrorKind::ConnectionRefused.into()),
                    Err(_) => Err(io::ErrorKind::TimedOut.into()),
                }
            })
        };
        if let Err(error) = made {
            locked(&self.waiting).remove(&id);
            let _ = self.mux.send(CLOSE, id, &[]);
            self.mux.drop_line(id);
            return Err(error);
        }
        Ok(Opened {
            mux: self.mux.clone(),
            id,
            line,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::os::unix::net::UnixStream;

    use super::*;

    /// A tunnel whose other end is a thread of this test.
    fn tunnel() -> Tunnel {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let theirs_out = theirs.try_clone().expect("clone");
        thread::spawn(move || serve(theirs, theirs_out));
        Tunnel::new(ours.try_clone().expect("clone"), ours).expect("tunnel")
    }

    /// A server that sends back what it reads, each connection by itself.
    fn echo() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let at = listener.local_addr().expect("address").to_string();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || {
                    let mut from = stream.try_clone().expect("clone");
                    let mut into = stream;
                    let _ = io::copy(&mut from, &mut into);
                    let _ = into.shutdown(Shutdown::Write);
                });
            }
        });
        at
    }

    /// The two ends of a connection of this computer.
    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let near = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
        (near, listener.accept().expect("accept").0)
    }

    #[test]
    fn connections_are_carried_side_by_side_past_their_windows() {
        let tunnel = Arc::new(tunnel());
        let at = echo();
        // One that is opened and never read does not hold back the others.
        let stuck = tunnel.open(&at, DIAL).expect("open");
        let (mut silent, far) = pair();
        thread::spawn(move || stuck.carry(&far));
        let mut into = silent.try_clone().expect("clone");
        thread::spawn(move || into.write_all(&vec![1; 8 * WINDOW]));

        let asked: Vec<_> = (0..4_u8)
            .map(|which| {
                let (tunnel, at) = (tunnel.clone(), at.clone());
                thread::spawn(move || {
                    let opened = tunnel.open(&at, DIAL).expect("open");
                    let (mut near, far) = pair();
                    let carried = thread::spawn(move || opened.carry(&far));
                    let sent = vec![which; 3 * WINDOW + 17];
                    let mut into = near.try_clone().expect("clone");
                    let copy = sent.clone();
                    let writing = thread::spawn(move || {
                        into.write_all(&copy).expect("written");
                        into.shutdown(Shutdown::Write).expect("ended");
                    });
                    let mut back = Vec::new();
                    near.read_to_end(&mut back).expect("read");
                    assert_eq!(back.len(), sent.len());
                    assert!(back == sent);
                    writing.join().expect("writing");
                    carried.join().expect("carried").expect("fine");
                })
            })
            .collect();
        for one in asked {
            one.join().expect("one");
        }
        let mut first = [0; 1];
        silent.read_exact(&mut first).expect("still there");
        assert_eq!(first, [1]);
    }

    #[test]
    fn what_cannot_be_dialed_is_said() {
        let tunnel = tunnel();
        let closed = TcpListener::bind("127.0.0.1:0").expect("listen");
        let at = closed.local_addr().expect("address").to_string();
        drop(closed);
        let error = tunnel.open(&at, DIAL).map(drop).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
        assert!(!tunnel.is_gone());
    }
}
