//! A webhook that starts an automation: `POST /hooks/NAME` with `Authorization: Bearer TOKEN`.
//!
//! Only this machine can reach it. What is sent along is not read: it would end up in the prompt of an agent.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// How long a sender may take.
const PATIENCE: Duration = Duration::from_secs(5);
/// How much of a request is read: the first line and the headers.
const HEAD: u64 = 16 * 1024;

/// The port when `ORCXIDE_WEBHOOK_PORT` does not give another.
pub const PORT: u16 = 47_815;

pub fn port() -> u16 {
    std::env::var("ORCXIDE_WEBHOOK_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(PORT)
}

/// A new secret that a sender has to show.
pub fn token() -> io::Result<String> {
    let mut random = File::open("/dev/urandom")?;
    let (mut first, mut rest) = ([0_u8; 16], [0_u8; 8]);
    random.read_exact(&mut first)?;
    random.read_exact(&mut rest)?;
    Ok(format!(
        "{:032x}{:016x}",
        u128::from_be_bytes(first),
        u64::from_be_bytes(rest)
    ))
}

/// Whether two secrets are the same, in a time that does not tell where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |all, (a, b)| all | (a ^ b))
            == 0
}

/// The name of the automation and the secret that a request gives.
fn asked(request: &mut impl BufRead) -> Option<(String, String)> {
    let mut line = String::new();
    request.read_line(&mut line).ok()?;
    let name = line
        .strip_prefix("POST /hooks/")?
        .split_once(' ')?
        .0
        .to_owned();
    loop {
        line.clear();
        if request.read_line(&mut line).ok()? == 0 || line.trim().is_empty() {
            return None;
        }
        let Some((header, value)) = line.split_once(':') else {
            continue;
        };
        if header.eq_ignore_ascii_case("authorization") {
            let token = value.trim().strip_prefix("Bearer ")?;
            return Some((name, token.to_owned()));
        }
    }
}

/// Answer one connection. `start` is called with the name when `token_of` it is what was shown.
fn answer(
    stream: &TcpStream,
    token_of: &dyn Fn(&str) -> Option<String>,
    start: &mut dyn FnMut(&str),
) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let allowed = asked(&mut BufReader::new(stream.take(HEAD)))
        .filter(|(name, shown)| token_of(name).is_some_and(|token| same(&token, shown)));
    // The same answer whether the name or the secret is wrong.
    let status = if allowed.is_some() {
        "202 Accepted"
    } else {
        "404 Not Found"
    };
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    if let Some((name, _)) = allowed {
        start(&name);
    }
    Ok(())
}

/// Answer requests one after another, for as long as the listener lives.
pub fn serve(
    listener: &TcpListener,
    token_of: &dyn Fn(&str) -> Option<String>,
    start: &mut dyn FnMut(&str),
) {
    for stream in listener.incoming().flatten() {
        // A sender that goes away is its own concern.
        drop(answer(&stream, token_of, start));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn only_a_request_with_the_secret_starts_something() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let address = listener.local_addr().expect("address");
        let (started, names) = mpsc::channel();
        thread::spawn(move || {
            let token_of = |name: &str| (name == "build").then(|| "secret".to_owned());
            serve(&listener, &token_of, &mut |name| {
                started.send(name.to_owned()).expect("send");
            });
        });
        let send = |request: &str| {
            let mut stream = TcpStream::connect(address).expect("connect");
            stream.write_all(request.as_bytes()).expect("write");
            let mut said = String::new();
            stream.read_to_string(&mut said).expect("read");
            said
        };
        let request = |name: &str, token: &str| {
            format!(
                "POST /hooks/{name} HTTP/1.1\r\nHost: x\r\nauthorization: Bearer {token}\r\n\r\n"
            )
        };
        assert!(send(&request("build", "wrong!")).starts_with("HTTP/1.1 404"));
        assert!(send(&request("other", "secret")).starts_with("HTTP/1.1 404"));
        assert!(send("GET /hooks/build HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
        assert!(send(&request("build", "secret")).starts_with("HTTP/1.1 202"));
        assert_eq!(names.recv_timeout(PATIENCE).expect("started"), "build");
        assert!(names.try_recv().is_err());
        assert_eq!(token().expect("random").len(), 48);
    }
}
