//! A server at a URL, offered to an agent as a program it starts: what the agent writes is sent over HTTP with the
//! headers of the tool, and what the server answers is written back. So no agent is handed what signs in, and none
//! finds it on a command line.
//!
//! It speaks the streamable HTTP transport of MCP. What a server says on its own, outside the answer to a request, is
//! not listened for.
//!
//! In the place of Orca's `src/main/bots/tool-relay` at commit f1b33602821c, which is an HTTP server of the app;
//! orcxide has no process that always runs, so it is one of the agent's own. Copyright (c) 2026 Lovecast Inc. MIT
//! License: see licenses/orca-MIT.txt.

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};

use crate::http::{self, Request, Response};

/// The most that one answer that is not a stream may be.
const ANSWER: u64 = 32 * 1024 * 1024;
/// How long an answer is waited for after the agent has closed its end.
const AFTER_THE_AGENT: Duration = Duration::from_secs(2);

/// What signs in, for a server that wants it.
pub trait SignIn: Send + Sync {
    /// The token to send now.
    fn token(&self) -> Option<String>;
    /// A newer one, after the server refused `token`.
    fn refused(&self, token: &str) -> Option<String>;
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    protocol: Option<String>,
    /// What the agent said first, to say again to a server that forgot the session.
    hello: Option<Value>,
}

pub struct Bridge<W> {
    url: String,
    headers: Vec<(String, String)>,
    sign_in: Option<Box<dyn SignIn>>,
    curl: Vec<String>,
    session: Mutex<Session>,
    output: Mutex<W>,
    /// The `curl` that still read.
    reading: Mutex<HashSet<u32>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The id of a message that asks for an answer.
fn asked(message: &Value) -> Option<&Value> {
    message.get("method")?;
    message.get("id")
}

/// Whether `message` is the answer to the request `id`.
fn answers(message: &Value, id: Option<&Value>) -> bool {
    id.is_some() && message.get("method").is_none() && message.get("id") == id
}

impl<W: Write + Send + 'static> Bridge<W> {
    pub fn new(
        url: String,
        headers: Vec<(String, String)>,
        sign_in: Option<Box<dyn SignIn>>,
        curl: &[&str],
        output: W,
    ) -> Arc<Self> {
        Arc::new(Self {
            url,
            headers,
            sign_in,
            curl: curl.iter().map(|&word| word.to_owned()).collect(),
            session: Mutex::default(),
            output: Mutex::new(output),
            reading: Mutex::default(),
        })
    }

    /// Carry what `input` says until it ends.
    pub fn serve(self: &Arc<Self>, input: impl BufRead) {
        let mut waiting = Vec::new();
        for line in input.lines().map_while(Result::ok) {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            // The first words and what is only said go in their order; requests can take long and go side by side.
            if asked(&message).is_some() && message["method"] != "initialize" {
                let bridge = Arc::clone(self);
                waiting.push(thread::spawn(move || bridge.carry(&message, true)));
            } else {
                self.carry(&message, true);
            }
        }
        let until = Instant::now() + AFTER_THE_AGENT;
        while waiting.iter().any(|one| !one.is_finished()) && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        for id in lock(&self.reading).iter() {
            if let Some(pid) = i32::try_from(*id).ok().and_then(Pid::from_raw) {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
        self.end();
    }

    fn headers(&self, token: Option<&str>) -> Vec<(String, String)> {
        let mut headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            (
                "Accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
        ];
        let session = lock(&self.session);
        if let Some(id) = &session.id {
            headers.push(("Mcp-Session-Id".to_owned(), id.clone()));
        }
        if let Some(protocol) = &session.protocol {
            headers.push(("MCP-Protocol-Version".to_owned(), protocol.clone()));
        }
        drop(session);
        // What signs in takes the place of a header that was typed for it.
        headers.extend(
            self.headers
                .iter()
                .filter(|(name, _)| token.is_none() || !name.eq_ignore_ascii_case("authorization"))
                .cloned(),
        );
        if let Some(token) = token {
            headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        headers
    }

    fn send(
        &self,
        method: &'static str,
        body: Option<String>,
        token: Option<&str>,
        seconds: Option<u32>,
    ) -> std::io::Result<Response> {
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        let request = Request {
            method,
            url: self.url.clone(),
            headers: self.headers(token),
            body,
            seconds,
            resolve: None,
        };
        http::send(&curl, &request)
    }

    fn say(&self, message: &Value) {
        let mut output = lock(&self.output);
        let _ = writeln!(output, "{message}");
        let _ = output.flush();
    }

    fn fail(&self, message: &Value, said: &str) {
        if let Some(id) = asked(message) {
            self.say(&json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32000, "message": said}}));
        }
    }

    /// Send one message and say what comes back. With `again`, a session that the server forgot is made anew.
    fn carry(&self, message: &Value, again: bool) {
        if message["method"] == "initialize" {
            let mut session = lock(&self.session);
            session.id = None;
            session.protocol = None;
            session.hello = Some(message.clone());
        }
        let body = message.to_string();
        let token = self.sign_in.as_ref().and_then(|sign_in| sign_in.token());
        let mut response = self.send("POST", Some(body.clone()), token.as_deref(), None);
        let refused = matches!(&response, Ok(answer) if answer.status == 401);
        if refused
            && let (Some(sign_in), Some(token)) = (&self.sign_in, &token)
            && let Some(newer) = sign_in.refused(token)
        {
            response = self.send("POST", Some(body), Some(&newer), None);
        }
        let Ok(mut response) = response else {
            return self.fail(message, "The server of this tool could not be reached.");
        };
        match response.status {
            200..=299 => self.answer(message, &mut response),
            401 | 403 => self.fail(
                message,
                "The server of this tool refused the sign-in. Its owner signs in, or changes its headers, in the \
                 settings of the bot.",
            ),
            404 if again
                && message["method"] != "initialize"
                && lock(&self.session).id.is_some() =>
            {
                drop(response);
                self.renew();
                self.carry(message, false);
            }
            status => {
                let text = response.text(ANSWER).unwrap_or_default();
                let said: Value = serde_json::from_str(&text).unwrap_or_default();
                if answers(&said, asked(message)) {
                    self.say(&said);
                } else {
                    self.fail(message, &format!("The server of this tool answered {status}."));
                }
            }
        }
    }

    fn answer(&self, message: &Value, response: &mut Response) {
        if let Some(id) = response.header("mcp-session-id") {
            lock(&self.session).id = Some(id.to_owned());
        }
        let id = asked(message);
        let stream = response
            .header("content-type")
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        let mut answered = false;
        let mut pass = |said: Value| {
            let done = answers(&said, id);
            if done && message["method"] == "initialize" {
                lock(&self.session).protocol = said["result"]["protocolVersion"]
                    .as_str()
                    .map(str::to_owned);
            }
            answered |= done;
            self.say(&said);
            done
        };
        if stream {
            let reading = response.id();
            lock(&self.reading).insert(reading);
            events(&mut response.body, |data| {
                serde_json::from_str(data).is_ok_and(&mut pass)
            });
            lock(&self.reading).remove(&reading);
        } else if let Ok(said) =
            serde_json::from_str::<Value>(&response.text(ANSWER).unwrap_or_default())
        {
            match said {
                Value::Array(all) => {
                    for one in all {
                        pass(one);
                    }
                }
                one => {
                    pass(one);
                }
            }
        }
        if !answered {
            self.fail(message, "The server of this tool did not answer.");
        }
    }

    /// Greet the server again, without the agent hearing of it.
    fn renew(&self) {
        let hello = {
            let mut session = lock(&self.session);
            session.id = None;
            session.hello.clone()
        };
        let Some(hello) = hello else {
            return;
        };
        let token = self.sign_in.as_ref().and_then(|sign_in| sign_in.token());
        let Ok(mut response) =
            self.send("POST", Some(hello.to_string()), token.as_deref(), Some(60))
        else {
            return;
        };
        if let Some(id) = response.header("mcp-session-id") {
            lock(&self.session).id = Some(id.to_owned());
        }
        let _ = response.text(ANSWER);
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let _ = self.send("POST", Some(ready.to_string()), token.as_deref(), Some(60));
    }

    /// Tell the server that the session is over.
    fn end(&self) {
        if lock(&self.session).id.is_none() {
            return;
        }
        let token = self.sign_in.as_ref().and_then(|sign_in| sign_in.token());
        let _ = self.send("DELETE", None, token.as_deref(), Some(5));
    }
}

/// Give the data of each event of a stream to `take`, until it says that it has what it waited for.
fn events(stream: &mut impl BufRead, mut take: impl FnMut(&str) -> bool) {
    let mut data = String::new();
    for line in stream.lines().map_while(Result::ok) {
        if let Some(part) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(part.strip_prefix(' ').unwrap_or(part));
        } else if line.is_empty() && !data.is_empty() {
            if take(&data) {
                return;
            }
            data.clear();
        }
    }
    if !data.is_empty() {
        take(&data);
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::{BufReader, Read as _};
    use std::net::TcpListener;

    use super::*;

    /// One request that came to a stand-in server.
    #[derive(Debug, Clone, Default)]
    pub struct Asked {
        pub line: String,
        pub headers: String,
        pub body: String,
    }

    /// A server on this computer that answers each request with what `answer` gives: a status line, headers and a
    /// body. It gives its address and what it was asked.
    pub fn stand_in(
        answer: impl Fn(&Asked) -> (String, String, String) + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<Asked>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
        let seen = Arc::clone(&asked);
        thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let mut reader = BufReader::new(stream);
                let mut request = Asked::default();
                let mut length = 0;
                let _ = reader.read_line(&mut request.line);
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    let header = header.to_ascii_lowercase();
                    if let Some(value) = header.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    request.headers.push_str(&header);
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                request.body = String::from_utf8_lossy(&body).into_owned();
                lock(&seen).push(request.clone());
                let (status, headers, body) = answer(&request);
                let _ = write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (address, asked)
    }

    /// An MCP server that knows one session, forgets it once and answers with a stream.
    fn server(request: &Asked, forgot: &Mutex<bool>) -> (String, String, String) {
        let said: Value = serde_json::from_str(&request.body).unwrap_or_default();
        let answer = |result: Value| json!({"jsonrpc": "2.0", "id": said["id"], "result": result});
        let json = "Content-Type: application/json\r\n".to_owned();
        if !request.headers.contains("x-key: hunter2") {
            return ("401 Unauthorized".into(), json, String::new());
        }
        match said["method"].as_str() {
            Some("initialize") => (
                "200 OK".into(),
                format!("{json}Mcp-Session-Id: s1\r\n"),
                answer(json!({"protocolVersion": "2025-06-18"})).to_string(),
            ),
            Some("tools/list") => {
                if !std::mem::replace(&mut *lock(forgot), true) {
                    return ("404 Not Found".into(), json, String::new());
                }
                (
                    "200 OK".into(),
                    "Content-Type: text/event-stream\r\n".into(),
                    format!(
                        "event: message\ndata: {}\n\ndata: {}\n\n",
                        json!({"jsonrpc": "2.0", "method": "notifications/progress"}),
                        answer(json!({"tools": []}))
                    ),
                )
            }
            _ => ("202 Accepted".into(), json, String::new()),
        }
    }

    #[derive(Clone, Default)]
    struct Said(Arc<Mutex<Vec<u8>>>);

    impl Write for Said {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            lock(&self.0).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn carried(address: &str, headers: &[(&str, &str)], messages: &[Value]) -> Vec<Value> {
        let said = Said::default();
        let headers = headers
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect();
        let bridge = Bridge::new(
            format!("{address}/mcp"),
            headers,
            None,
            &["curl", "--noproxy", "*"],
            said.clone(),
        );
        let input: String = messages.iter().map(|m| m.to_string() + "\n").collect();
        bridge.serve(input.as_bytes());
        let said = String::from_utf8(lock(&said.0).clone()).expect("text");
        said.lines()
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect()
    }

    #[test]
    fn what_an_agent_says_reaches_the_url_with_the_headers_and_the_answers_come_back() {
        let forgot = Mutex::new(false);
        let (address, asked) = stand_in(move |request| server(request, &forgot));
        let messages = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        ];
        let said = carried(&address, &[("X-Key", "hunter2")], &messages);
        assert_eq!(said.len(), 3, "{said:?}");
        assert_eq!(said[0]["id"], 1);
        assert_eq!(said[1]["method"], "notifications/progress");
        assert_eq!(said[2]["result"]["tools"], json!([]));
        let asked = lock(&asked).clone();
        // The forgotten session is made again, unseen, and the request is sent once more.
        let methods: Vec<&str> = asked
            .iter()
            .map(|one| one.line.split(' ').next().unwrap_or_default())
            .collect();
        assert_eq!(
            methods,
            ["POST", "POST", "POST", "POST", "POST", "POST", "DELETE"]
        );
        assert!(asked[2].headers.contains("mcp-session-id: s1"));
        assert!(
            asked[2]
                .headers
                .contains("mcp-protocol-version: 2025-06-18")
        );
        assert!(asked.iter().all(|one| !one.line.contains("hunter2")));

        let refused = carried(&address, &[("X-Key", "other")], &messages[..1]);
        assert!(
            refused[0]["error"]["message"]
                .as_str()
                .expect("said")
                .contains("refused")
        );
    }
}
