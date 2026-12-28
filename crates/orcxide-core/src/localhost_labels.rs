// The labels of worktrees in localhost addresses, and the proxy that serves them, are ported from Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/workspace/ports/localhost-worktree-labels.ts
//   src/main/ports/workspace-labels/localhost-worktree-label-proxy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `http://fix-parser.orcxide.localhost:PORT/` in place of `http://localhost:3000/`, so that the tabs of worktrees
//! are told apart. A proxy on this machine passes the requests on to the server that the label stands for.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use url::Url;

const SUFFIX: &str = ".orcxide.localhost";
/// The longest label of a host name that is made.
const LONGEST: usize = 48;
/// The most that the head of a request may be.
const HEAD: usize = 64 * 1024;

/// `value` as a label of a host name.
fn slug(value: &str) -> String {
    let mut made = String::new();
    for c in value.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            made.push(c);
        } else if !matches!(c, '\'' | '"') && !made.is_empty() && !made.ends_with('-') {
            made.push('-');
        }
    }
    made.truncate(LONGEST);
    let made = made.trim_end_matches('-');
    if made.is_empty() {
        "workspace".to_owned()
    } else {
        made.to_owned()
    }
}

/// The label of a worktree: its directory's name; the primary ones keep the project's, not all to be "main".
pub fn label_of(project: &str, worktree: &str, directory: &str) -> String {
    let short = directory
        .split(['/', '\\'])
        .map(str::trim)
        .rfind(|part| !part.is_empty())
        .unwrap_or(worktree);
    let short = slug(short);
    let lower = worktree.to_lowercase();
    let main = lower == "main"
        || lower
            .strip_suffix("main")
            .is_some_and(|rest| rest.ends_with(['-', '_', ' ', '/']));
    if short == "main" || main {
        slug(&format!("{}-main", slug(project)))
    } else {
        short
    }
}

/// Where the requests of a label go.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
    /// What tells one route from another: the worktree and the address.
    key: String,
}

type Routes = Arc<Mutex<HashMap<String, Target>>>;

/// The proxy, which listens from the first label on.
#[derive(Default)]
pub struct Proxy {
    /// Whether links are to be given such addresses.
    pub wanted: bool,
    port: Option<u16>,
    routes: Routes,
}

impl Proxy {
    /// The address of `target`, which must be `http` of this machine with a port, under the label `wanted` of the
    /// worktree `worktree`.
    pub fn labelled(&mut self, target: &str, wanted: &str, worktree: &str) -> Option<String> {
        let mut address = Url::parse(target).ok()?;
        if address.scheme() != "http" {
            return None;
        }
        // Names of this machine only; a wildcard address cannot be connected to everywhere.
        let host = match address.host_str()?.trim_matches(['[', ']']) {
            "localhost" => "localhost",
            "127.0.0.1" | "0.0.0.0" => "127.0.0.1",
            "::1" | "::" => "::1",
            _ => return None,
        }
        .to_owned();
        let port = address.port()?;
        let listening = match self.port {
            Some(listening) => listening,
            None => self.listen()?,
        };
        let key = format!("{worktree}\n{host}:{port}");
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        let known = routes.iter().find(|(_, t)| t.key == key);
        let label = match known.map(|(label, _)| label.clone()) {
            Some(label) => label,
            None => (1..1000)
                .map(|n| match n {
                    1 => wanted.to_owned(),
                    n => format!("{wanted}-{n}"),
                })
                .find(|label| !routes.contains_key(label))?,
        };
        routes.insert(label.clone(), Target { host, port, key });
        drop(routes);
        address.set_host(Some(&format!("{label}{SUFFIX}"))).ok()?;
        address.set_port(Some(listening)).ok()?;
        Some(address.into())
    }

    fn listen(&mut self) -> Option<u16> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        let routes = Arc::clone(&self.routes);
        thread::Builder::new()
            .name("localhost-labels".to_owned())
            .spawn(move || {
                for client in listener.incoming().flatten() {
                    let routes = Arc::clone(&routes);
                    thread::spawn(move || serve(client, &routes));
                }
            })
            .ok()?;
        self.port = Some(port);
        Some(port)
    }
}

/// The head of a request, and what was read after it.
fn head(client: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut read = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        if let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = read.split_off(end + 4);
            read.truncate(end);
            return Some((String::from_utf8(read).ok()?, rest));
        }
        let got = client.read(&mut chunk).ok().filter(|&got| got > 0)?;
        read.extend_from_slice(&chunk[..got]);
        if read.len() > HEAD {
            return None;
        }
    }
}

/// The head as the server is given it, with the host it expects, and the label that was asked for. A request that
/// does not change the protocol ends its connection, so that each one is routed by its own head.
fn rewritten(head: &str, routes: &Routes) -> Option<(Target, String)> {
    let mut lines = head.split("\r\n");
    let request = lines.next()?;
    let headers: Vec<(&str, &str)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name, value.trim()))
        .collect();
    let named = |wanted: &str| {
        let found = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(wanted));
        found.map(|&(_, value)| value)
    };
    let asked = named("host")?;
    let name = asked.split(':').next()?.to_lowercase();
    let label = name.strip_suffix(SUFFIX)?;
    let target = routes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(label)?
        .clone();
    let upgrade = named("upgrade").is_some();
    let host = if target.host.contains(':') {
        format!("[{}]", target.host)
    } else {
        target.host.clone()
    };
    let mut made = format!("{request}\r\nHost: {host}:{}\r\n", target.port);
    let _ = write!(made, "X-Forwarded-Host: {asked}\r\n");
    for (name, value) in headers {
        let replaced = ["host", "x-forwarded-host"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
            || !upgrade
                && ["connection", "keep-alive"]
                    .iter()
                    .any(|n| name.eq_ignore_ascii_case(n));
        if !replaced {
            let _ = write!(made, "{name}: {value}\r\n");
        }
    }
    if !upgrade {
        made.push_str("Connection: close\r\n");
    }
    made.push_str("\r\n");
    Some((target, made))
}

fn answer(client: &mut TcpStream, status: &str, said: &str) {
    let _ = write!(
        client,
        "HTTP/1.1 {status}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{said}",
        said.len()
    );
}

fn serve(mut client: TcpStream, routes: &Routes) {
    let Some((head, rest)) = head(&mut client) else {
        return;
    };
    let Some((target, head)) = rewritten(&head, routes) else {
        return answer(
            &mut client,
            "404 Not Found",
            "Unknown orcxide localhost label.",
        );
    };
    let server = TcpStream::connect((target.host.as_str(), target.port)).and_then(|mut server| {
        server.write_all(head.as_bytes())?;
        server.write_all(&rest)?;
        Ok(server)
    });
    let Ok(mut server) = server else {
        return answer(
            &mut client,
            "502 Bad Gateway",
            "Proxy failed: the server does not answer.",
        );
    };
    let (Ok(mut from_client), Ok(mut to_server)) = (client.try_clone(), server.try_clone()) else {
        return;
    };
    let up = thread::spawn(move || {
        let _ = std::io::copy(&mut from_client, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut server, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    let _ = up.join();
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};

    use super::{Proxy, label_of};

    #[test]
    fn a_worktree_is_labelled_by_its_directory() {
        assert_eq!(
            label_of("Orca", "Fix the parser", "/w/Fix_The Parser"),
            "fix-the-parser"
        );
        assert_eq!(label_of("My App", "main", "/code/my-app"), "my-app-main");
        assert_eq!(label_of("x", "y", "/"), "y");
    }

    #[test]
    fn a_request_of_a_label_reaches_its_server_as_one_of_localhost() {
        let server = TcpListener::bind(("127.0.0.1", 0)).expect("bound");
        let port = server.local_addr().expect("address").port();
        let answering = std::thread::spawn(move || {
            let (mut client, _) = server.accept().expect("accepted");
            let mut read = [0; 1024];
            let got = client.read(&mut read).expect("read");
            client
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
                .expect("written");
            String::from_utf8_lossy(&read[..got]).into_owned()
        });
        let mut proxy = Proxy::default();
        let target = format!("http://127.0.0.1:{port}/a?b=1");
        let address = proxy.labelled(&target, "fix", "w1").expect("labelled");
        assert!(
            address.starts_with("http://fix.orcxide.localhost:") && address.ends_with("/a?b=1")
        );
        // The same route keeps its label; another worktree gets its own.
        assert_eq!(
            proxy.labelled(&target, "fix", "w1").as_deref(),
            Some(address.as_str())
        );
        let other = proxy.labelled(&target, "fix", "w2").expect("labelled");
        assert!(other.starts_with("http://fix-2.orcxide.localhost:"));
        assert_eq!(proxy.labelled("https://localhost:1/", "fix", "w"), None);
        assert_eq!(proxy.labelled("http://example.com:1/", "fix", "w"), None);

        let listening = proxy.port.expect("listening");
        let ask = |host: &str| {
            let mut client = TcpStream::connect(("127.0.0.1", listening)).expect("connected");
            write!(
                client,
                "GET /a HTTP/1.1\r\nHost: {host}:{listening}\r\nConnection: keep-alive\r\n\r\n"
            )
            .expect("asked");
            let mut answered = String::new();
            client.read_to_string(&mut answered).expect("answered");
            answered
        };
        assert!(ask("nothing.orcxide.localhost").starts_with("HTTP/1.1 404"));
        assert!(ask("fix.orcxide.localhost").ends_with("ok"));
        let seen = answering.join().expect("answered");
        assert!(seen.contains(&format!("Host: 127.0.0.1:{port}\r\n")));
        assert!(seen.contains("X-Forwarded-Host: fix.orcxide.localhost:"));
        assert!(seen.contains("Connection: close") && !seen.contains("keep-alive"));
    }
}
