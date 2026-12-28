//! The SOCKS5 proxy that the browser of an SSH workspace is given. Each connection of the browser is carried by an
//! `ssh -W` of its own to the host, which resolves the name and dials it: nothing is ever dialed from this computer
//! for a page, so with the connection to the host gone, pages fail.
//!
//! A host that refuses to forward has them carried by `orcxide-relay tunnel` there instead, over one `ssh`.
//!
//! It takes the place of the SOCKS server of Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7:
//! `src/main/browser/routing/local-host-partitions/local-ssh-browser-route.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use orcxide_daemon::relay::tunnel::Tunnel;

use super::route::{PROBE_HOST, PROBE_SAID, Route};

/// How long the host is given to open a connection.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long the other side is given to end after the browser has.
const LINGER: Duration = Duration::from_secs(5);

/// The replies of SOCKS5.
const DONE: u8 = 0;
const FAILED: u8 = 1;
const NOT_ALLOWED: u8 = 2;
const COMMAND_NOT_SUPPORTED: u8 = 7;
const ADDRESS_NOT_SUPPORTED: u8 = 8;

/// Where the browser asks to go.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
}

impl Target {
    /// As `ssh -W` takes it.
    fn forward(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Listen on the loopback of this computer, for as long as the process runs, for the browser of `profile`. Gives the
/// port.
///
/// # Errors
///
/// When no port can be listened on.
pub fn serve(route: Route, profile: PathBuf) -> io::Result<u16> {
    // Only this computer reaches it.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let user = fs::metadata("/proc/self")?.uid();
    let relay = Arc::new(Mutex::new(None));
    thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else {
                // Out of files: the next is waited for.
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            if !of_user(&client, user) {
                continue;
            }
            let (route, profile, relay) = (route.clone(), profile.clone(), relay.clone());
            // A connection that fails is one the browser is told of or finds closed.
            thread::spawn(move || answer(client, &route, &relay, &profile, port));
        }
    });
    Ok(port)
}

/// Whether the other end of `client` is a socket of `user`: the proxy leads into the host, where no other user of
/// this computer is to get to.
fn of_user(client: &TcpStream, user: u32) -> bool {
    let (Ok(peer), Ok(own)) = (client.peer_addr(), client.local_addr()) else {
        return false;
    };
    // Addresses are written as the number in the order of this computer.
    let loopback = u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets());
    let from = format!("{loopback:08X}:{:04X}", peer.port());
    let to = format!("{loopback:08X}:{:04X}", own.port());
    let table = fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    table.lines().any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields.get(1) == Some(&from.as_str())
            && fields.get(2) == Some(&to.as_str())
            && fields.get(7).and_then(|uid| uid.parse().ok()) == Some(user)
    })
}

fn byte(from: &mut impl Read) -> io::Result<u8> {
    let mut one = [0];
    from.read_exact(&mut one)?;
    Ok(one[0])
}

fn reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0])
}

/// The greeting and the request of SOCKS5: where the browser asks to go, or what to say no with.
fn asked(client: &mut TcpStream) -> io::Result<Result<Target, u8>> {
    if byte(client)? != 5 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut methods = vec![0; usize::from(byte(client)?)];
    client.read_exact(&mut methods)?;
    // Chromium takes no name and password for SOCKS.
    if !methods.contains(&0) {
        client.write_all(&[5, 0xff])?;
        return Err(io::ErrorKind::Unsupported.into());
    }
    client.write_all(&[5, 0])?;
    let mut head = [0; 4];
    client.read_exact(&mut head)?;
    let [version, command, _, kind] = head;
    if version != 5 || command != 1 {
        return Ok(Err(COMMAND_NOT_SUPPORTED));
    }
    let host = match kind {
        1 => {
            let mut address = [0; 4];
            client.read_exact(&mut address)?;
            Ipv4Addr::from(address).to_string()
        }
        3 => {
            let mut name = vec![0; usize::from(byte(client)?)];
            client.read_exact(&mut name)?;
            String::from_utf8(name).unwrap_or_default()
        }
        4 => {
            let mut address = [0; 16];
            client.read_exact(&mut address)?;
            Ipv6Addr::from(address).to_string()
        }
        _ => return Ok(Err(ADDRESS_NOT_SUPPORTED)),
    };
    let mut port = [0; 2];
    client.read_exact(&mut port)?;
    let port = u16::from_be_bytes(port);
    if port == 0 || !plain(&host) {
        return Ok(Err(ADDRESS_NOT_SUPPORTED));
    }
    Ok(Ok(Target { host, port }))
}

/// Whether `host` is a name or an address and nothing that `ssh` would read as something else.
fn plain(host: &str) -> bool {
    let of_a_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
    !host.is_empty() && host.len() <= 253 && !host.starts_with('-') && host.chars().all(of_a_name)
}

/// The port of the protocol of the browser of `profile`.
fn protocol_port(profile: &Path) -> Option<u16> {
    let said = fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    said.lines().next()?.parse().ok()
}

/// The one program on the host that carries the connections of a route through a relay.
type Relayed = Mutex<Option<(Arc<Tunnel>, Child)>>;

/// The tunnel of `route` through `relay`, a new one when there is none or the last has ended.
fn tunnel(route: &Route, relay: &str, kept: &Relayed) -> io::Result<Arc<Tunnel>> {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((tunnel, _)) = &*kept
        && !tunnel.is_gone()
    {
        return Ok(tunnel.clone());
    }
    if let Some((_, mut child)) = kept.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let mut ssh = Command::new(&route.ssh)
        .args(["-o", "BatchMode=yes", "-o", "ControlMaster=no"])
        .args(["-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15"])
        .args(&route.options)
        .args(["--", &route.destination, relay])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (Some(into), Some(from)) = (ssh.stdin.take(), ssh.stdout.take()) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    let made = match Tunnel::new(from, into) {
        Ok(made) => Arc::new(made),
        Err(error) => {
            let _ = ssh.kill();
            let _ = ssh.wait();
            return Err(error);
        }
    };
    *kept = Some((made.clone(), ssh));
    drop(kept);
    Ok(made)
}

fn answer(
    mut client: TcpStream,
    route: &Route,
    relayed: &Relayed,
    profile: &Path,
    own: u16,
) -> io::Result<()> {
    client.set_read_timeout(Some(PATIENCE))?;
    let target = match asked(&mut client)? {
        Ok(target) => target,
        Err(code) => return reply(&mut client, code),
    };
    client.set_read_timeout(None)?;
    let here = target.host == "127.0.0.1";
    // What the browser asks of this proxy itself shows that it goes through it.
    if target.host == PROBE_HOST || (here && target.port == own) {
        return probe(client);
    }
    // The developer tools of a page are served by the browser itself, on this computer.
    if here && protocol_port(profile) == Some(target.port) {
        let to = TcpStream::connect((Ipv4Addr::LOCALHOST, target.port))?;
        reply(&mut client, DONE)?;
        let (from, into) = (to.try_clone()?, to);
        return carry(client, into, from, |_| {});
    }
    if let Some(relay) = &route.relay {
        let opened = tunnel(route, relay, relayed)
            .and_then(|tunnel| tunnel.open(&target.forward(), PATIENCE));
        return match opened {
            Ok(opened) => {
                reply(&mut client, DONE)?;
                opened.carry(&client)
            }
            Err(_) => reply(&mut client, FAILED),
        };
    }
    match open(route, &target) {
        Ok(mut ssh) => {
            reply(&mut client, DONE)?;
            let (Some(into), Some(from)) = (ssh.stdin.take(), ssh.stdout.take()) else {
                return Err(io::ErrorKind::BrokenPipe.into());
            };
            let id = ssh.id();
            let ended = carry(client, into, from, move |how| match how {
                Ended::Browser => stop_after(id, LINGER),
                Ended::Host => {}
            });
            let _ = ssh.kill();
            let _ = ssh.wait();
            ended
        }
        Err(code) => reply(&mut client, code),
    }
}

fn probe(mut client: TcpStream) -> io::Result<()> {
    reply(&mut client, DONE)?;
    let mut lines = BufReader::new(client.try_clone()?);
    let mut line = String::new();
    while lines.read_line(&mut line)? > 2 {
        line.clear();
    }
    write!(
        client,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{PROBE_SAID}",
        PROBE_SAID.len()
    )
}

/// The command of `ssh` that carries one connection to `target` of the host.
fn command(route: &Route, target: &Target) -> Command {
    let mut command = Command::new(&route.ssh);
    command
        // Twice, so that it says when the connection is open. The first value given of an option counts.
        .args(["-vv", "-o", "BatchMode=yes", "-o", "ControlMaster=no"])
        .args(["-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15"])
        .args(&route.options)
        .args(["-W", &target.forward(), "--", &route.destination])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// An `ssh` whose connection to `target` is open, or what to say no with.
fn open(route: &Route, target: &Target) -> Result<Child, u8> {
    let mut ssh = command(route, target).spawn().map_err(|_| FAILED)?;
    let errors = ssh.stderr.take().ok_or(FAILED)?;
    let (tell, told) = mpsc::channel();
    let asked = format!("channel_connect_stdio_fwd: {}:", target.host);
    // Read to its end, so that `ssh` is never held by what it says.
    thread::spawn(move || {
        let mut ours = false;
        let mut code = FAILED;
        for line in BufReader::new(errors).split(b'\n') {
            let Ok(line) = line else {
                break;
            };
            let line = String::from_utf8_lossy(&line);
            ours |= line.contains(&asked);
            // Over a shared connection the first is said, on one of its own the second.
            if line.contains("mux_client_request_stdio_fwd: master session id")
                || (ours && line.contains("open confirm"))
            {
                let _ = tell.send(Ok(()));
            }
            if line.contains("administratively prohibited") {
                code = NOT_ALLOWED;
            }
        }
        let _ = tell.send(Err(code));
    });
    match told.recv_timeout(PATIENCE) {
        Ok(Ok(())) => Ok(ssh),
        failed => {
            let _ = ssh.kill();
            let _ = ssh.wait();
            Err(failed.ok().and_then(Result::err).unwrap_or(FAILED))
        }
    }
}

/// Stop the process `id`, a child that is not waited for before, when it has not ended by itself.
fn stop_after(id: u32, time: Duration) {
    let started = || fs::read_to_string(format!("/proc/{id}/stat")).ok();
    // With the time it started, so that a later process of the number is left alone.
    let began = |stat: Option<String>| {
        stat?
            .rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(19)
            .map(str::to_owned)
    };
    let was = began(started());
    thread::sleep(time);
    if was.is_some()
        && began(started()) == was
        && let Some(id) = i32::try_from(id)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
    {
        // It may have ended just now.
        let _ = rustix::process::kill_process(id, rustix::process::Signal::KILL);
    }
}

/// Which side ended what it sends first.
#[derive(Debug, Clone, Copy)]
enum Ended {
    Browser,
    Host,
}

/// Carry what the browser says `into` the other side and what comes `from` it back, until that side ends. `ended` is
/// told who was first to end.
fn carry(
    mut client: TcpStream,
    mut into: impl Write + Send + 'static,
    mut from: impl Read,
    ended: impl Fn(Ended) + Send + Sync + 'static,
) -> io::Result<()> {
    let mut said = client.try_clone()?;
    let ended = Arc::new(ended);
    let of_browser = ended.clone();
    thread::spawn(move || {
        // Either way it is over: the pipe is dropped, which the other side reads as the end.
        let _ = pass(&mut said, &mut into);
        drop(into);
        of_browser(Ended::Browser);
    });
    let copied = pass(&mut from, &mut client);
    ended(Ended::Host);
    // It may be closed already.
    let _ = client.shutdown(Shutdown::Both);
    copied
}

/// Pass on what is read as it comes, until the end. Not [`io::copy`]: from a socket to a pipe it splices, and the
/// reader of the pipe is not woken while the splice waits for more.
fn pass(from: &mut impl Read, into: &mut impl Write) -> io::Result<()> {
    let mut held = vec![0; 32 * 1024];
    loop {
        match from.read(&mut held) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                into.write_all(&held[..count])?;
                into.flush()?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    /// Stands in for `ssh`: it notes what it is run with and, by the name it is asked for, says that the connection
    /// is open and sends back what it is sent, or says no.
    const SSH: &str = r#"#!/bin/sh
said="$*"
while [ "$1" != -W ]; do shift; done
echo "$said" >> "$0.asked"
case $2 in
    down.example:*) echo "ssh: connect to host h port 22: Connection refused" >&2; exit 255 ;;
    blocked.example:*) echo "debug1: channel_connect_stdio_fwd: $2" >&2
        echo "channel 0: open failed: administratively prohibited: open failed" >&2; exit 255 ;;
    shared.example:*) echo "debug1: mux_client_request_stdio_fwd: master session id: 2" >&2 ;;
    # What a jump host says of its own connection is not taken for this one.
    *) echo "debug2: channel 0: open confirm rwindow 1" >&2
       # As `ssh` writes it: an IPv6 address without its brackets.
       echo "debug1: channel_connect_stdio_fwd: $(printf %s "$2" | tr -d '[]')" >&2
       echo "debug2: channel 0: open confirm rwindow 1" >&2 ;;
esac
exec cat
"#;

    struct Proxy {
        directory: PathBuf,
        port: u16,
    }

    impl Proxy {
        fn new(name: &str) -> Self {
            let directory =
                std::env::temp_dir().join(format!("orcxide-socks-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(&directory).expect("directory");
            let ssh = directory.join("ssh");
            fs::write(&ssh, SSH).expect("write");
            fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).expect("mode");
            let route = Route {
                relay: None,
                host: "h".to_owned(),
                ssh,
                options: vec!["-p".to_owned(), "2200".to_owned()],
                destination: "me@h".to_owned(),
            };
            let port = serve(route, directory.clone()).expect("listen");
            Self { directory, port }
        }

        /// Ask for `host`, by name, and give the connection with the code of the answer.
        fn ask(&self, host: &str, port: u16) -> (TcpStream, u8) {
            let mut socket = TcpStream::connect(("127.0.0.1", self.port)).expect("connect");
            socket
                .set_read_timeout(Some(Duration::from_secs(20)))
                .expect("timeout");
            socket.write_all(&[5, 1, 0]).expect("greet");
            let mut chosen = [0; 2];
            socket.read_exact(&mut chosen).expect("chosen");
            assert_eq!(chosen, [5, 0]);
            let mut request = vec![5, 1, 0, 3, u8::try_from(host.len()).expect("short")];
            request.extend_from_slice(host.as_bytes());
            request.extend_from_slice(&port.to_be_bytes());
            socket.write_all(&request).expect("request");
            let mut answer = [0; 10];
            socket.read_exact(&mut answer).expect("answer");
            (socket, answer[1])
        }

        fn asked(&self) -> String {
            fs::read_to_string(self.directory.join("ssh.asked")).unwrap_or_default()
        }
    }

    impl Drop for Proxy {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    /// The program of the host, for the test below: this test binary, run for this function only.
    #[test]
    #[ignore = "run by a_host_that_refuses_to_forward_dials_through_the_relay"]
    fn tunnel_host() {
        orcxide_daemon::relay::tunnel::serve(io::stdin(), io::stdout()).expect("served");
    }

    #[test]
    fn a_host_that_refuses_to_forward_dials_through_the_relay() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-socks-relay-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let ssh = directory.join("ssh");
        // A host that runs the command it is given, and notes each time it is asked.
        crate::stand_in::write(
            &ssh,
            "#!/bin/sh\nfor last; do :; done\necho \"$last\" >> \"$0.asked\"\nexec sh -c \"$last\"\n",
        );
        let program = std::env::current_exe().expect("this program");
        let route = Route {
            relay: Some(format!(
                "'{}' -q --exact browser::socks::tests::tunnel_host --include-ignored --nocapture",
                program.display()
            )),
            host: "h".to_owned(),
            ssh,
            options: Vec::new(),
            destination: "me@h".to_owned(),
        };
        let port = serve(route, directory.clone()).expect("listen");
        let proxy = Proxy { directory, port };
        let (there, listener) = here();
        listener.set_nonblocking(false).expect("blocking");
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || {
                    let mut from = stream.try_clone().expect("clone");
                    let _ = io::copy(&mut from, &mut &stream);
                });
            }
        });
        for _ in 0..2 {
            let (mut socket, code) = proxy.ask("127.0.0.1", there);
            assert_eq!(code, DONE);
            assert!(echoed(&mut socket));
        }
        // One program on the host carries them all.
        assert_eq!(proxy.asked().lines().count(), 1);
    }

    fn echoed(socket: &mut TcpStream) -> bool {
        let mut back = [0; 5];
        socket.write_all(b"hello").is_ok()
            && socket.read_exact(&mut back).is_ok()
            && &back == b"hello"
    }

    /// A server of this computer that a page is not to get to, and whether anything did.
    fn here() -> (u16, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        listener.set_nonblocking(true).expect("nonblocking");
        (listener.local_addr().expect("address").port(), listener)
    }

    #[test]
    fn a_name_is_given_to_the_host_as_it_is_and_what_is_sent_comes_back() {
        let proxy = Proxy::new("name");
        for name in ["site.example", "shared.example"] {
            let (mut socket, code) = proxy.ask(name, 80);
            assert_eq!(code, DONE, "{name}");
            assert!(echoed(&mut socket), "{name}");
        }
        let asked = proxy.asked();
        assert!(
            asked.contains("-p 2200 -W site.example:80 -- me@h"),
            "{asked}"
        );
        // It never makes a connection that would stay, and never asks.
        assert!(
            asked.contains("-o BatchMode=yes -o ControlMaster=no"),
            "{asked}"
        );
    }

    #[test]
    fn localhost_is_that_of_the_host_not_of_this_computer() {
        let proxy = Proxy::new("loopback");
        let (port, listener) = here();
        for name in ["localhost", "127.0.0.1", "::1"] {
            let (mut socket, code) = proxy.ask(name, port);
            assert_eq!(code, DONE);
            assert!(echoed(&mut socket));
        }
        let asked = proxy.asked();
        assert!(
            asked.contains(&format!("-W 127.0.0.1:{port} --")),
            "{asked}"
        );
        assert!(asked.contains(&format!("-W [::1]:{port} --")), "{asked}");
        assert!(listener.accept().is_err(), "nothing came to this computer");
    }

    #[test]
    fn with_no_way_to_the_host_nothing_is_dialed_here() {
        let proxy = Proxy::new("down");
        let (port, listener) = here();
        let (_, code) = proxy.ask("down.example", port);
        assert_eq!(code, FAILED);
        assert_eq!(proxy.ask("blocked.example", port).1, NOT_ALLOWED);
        // And with no `ssh` at all, `localhost` too is refused rather than dialed.
        fs::remove_file(proxy.directory.join("ssh")).expect("remove");
        assert_eq!(proxy.ask("localhost", port).1, FAILED);
        assert_eq!(proxy.ask("127.0.0.1", port).1, FAILED);
        assert!(listener.accept().is_err(), "nothing came to this computer");
    }

    #[test]
    fn the_proxy_proves_itself_without_the_host() {
        let proxy = Proxy::new("probe");
        for (name, port) in [(PROBE_HOST, 80), ("127.0.0.1", proxy.port)] {
            let (mut socket, code) = proxy.ask(name, port);
            assert_eq!(code, DONE);
            socket
                .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
                .expect("request");
            let mut said = String::new();
            socket.read_to_string(&mut said).expect("answer");
            assert!(said.ends_with(PROBE_SAID), "{said}");
        }
        assert_eq!(proxy.asked(), "");
    }

    #[test]
    fn the_developer_tools_are_those_of_the_browser_itself() {
        let proxy = Proxy::new("tools");
        let (port, listener) = here();
        listener.set_nonblocking(false).expect("blocking");
        fs::write(
            proxy.directory.join("DevToolsActivePort"),
            format!("{port}\n/x\n"),
        )
        .expect("write");
        let (_socket, code) = proxy.ask("127.0.0.1", port);
        assert_eq!(code, DONE);
        listener.accept().expect("the browser");
        assert_eq!(proxy.asked(), "");
    }

    #[test]
    fn what_is_no_name_is_not_given_to_ssh() {
        let proxy = Proxy::new("names");
        for name in ["-oProxyCommand=x", "a b", "a;b", "a/b", ""] {
            assert_eq!(proxy.ask(name, 80).1, ADDRESS_NOT_SUPPORTED, "{name}");
        }
        assert_eq!(proxy.ask("site.example", 0).1, ADDRESS_NOT_SUPPORTED);
        assert_eq!(proxy.asked(), "");
    }

    #[test]
    fn only_the_user_of_this_process_is_answered() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let _client = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
        let (accepted, _) = listener.accept().expect("accept");
        let user = fs::metadata("/proc/self").expect("self").uid();
        assert!(of_user(&accepted, user));
        assert!(!of_user(&accepted, user + 1));
    }
}
