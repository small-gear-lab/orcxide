// The senders whose signatures are checked, and what a call is filtered by, follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3:
//   cloud/packages/connector-contract/src/webhook-names.ts
//   cloud/packages/connector-contract/src/webhook-matcher.ts
//   src/cli/webhooks/webhook-trigger-spec.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A webhook that starts an automation: `POST /hooks/NAME` with the key of the hook, as `Authorization: Bearer KEY`
//! or `?key=KEY`, and with a sender's signature when the hook asks for one.
//!
//! Only this machine can reach it. What is sent along is read to check the signature and the filters, and is never
//! put into the prompt of an agent.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

/// How long a sender may take.
const PATIENCE: Duration = Duration::from_secs(5);
/// How much of the first line and the headers is read.
const HEAD: u64 = 16 * 1024;
/// How large a body may be.
const BODY: usize = 1024 * 1024;
/// How far from now the time of a signature may be, in seconds.
const TOLERANCE: i64 = 300;
/// The most `where=` clauses of a hook, and the longest value of one.
pub const MOST_WHERE: usize = 8;
const MOST_VALUES: usize = 10;
const LONGEST: usize = 200;

/// The port when `ORCXIDE_WEBHOOK_PORT` does not give another.
pub const PORT: u16 = 47_815;

pub fn port() -> u16 {
    std::env::var("ORCXIDE_WEBHOOK_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(PORT)
}

/// The address of a hook, with `key` in it.
pub fn url(name: &str, key: &str) -> String {
    format!("http://127.0.0.1:{}/hooks/{name}?key={key}", port())
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// A new secret that a sender has to show.
pub fn token() -> io::Result<String> {
    Ok(hex(&random::<24>()?))
}

/// Who signs the calls of a hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sender {
    Standard,
    GitHub,
    Sentry,
    Linear,
    PagerDuty,
    Stripe,
}

impl Sender {
    pub const ALL: [Self; 6] = [
        Self::GitHub,
        Self::Standard,
        Self::Sentry,
        Self::Linear,
        Self::PagerDuty,
        Self::Stripe,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "Standard Webhooks",
            Self::GitHub => "GitHub",
            Self::Sentry => "Sentry",
            Self::Linear => "Linear",
            Self::PagerDuty => "PagerDuty",
            Self::Stripe => "Stripe",
        }
    }

    /// Whether orcxide can make the secret: the others give their own.
    pub const fn takes_ours(self) -> bool {
        matches!(self, Self::GitHub | Self::Standard)
    }

    /// A secret for this sender.
    pub fn secret(self) -> io::Result<String> {
        Ok(match self {
            Self::Standard => format!("whsec_{}", BASE64.encode(random::<24>()?)),
            _ => token()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub sender: Sender,
    pub secret: String,
}

/// What came in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    /// The key that was shown.
    pub key: String,
    /// The names in lower case.
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Call {
    /// What tells a delivery from another, when its sender says.
    pub fn delivery(&self) -> Option<&str> {
        ["webhook-id", "x-github-delivery", "linear-delivery"]
            .iter()
            .find_map(|name| self.headers.get(*name))
            .map(String::as_str)
    }
}

/// Whether two secrets are the same, in a time that does not tell where they differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |all, (a, b)| all | (a ^ b))
            == 0
}

fn hmac(secret: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret) else {
        // Any length is a key of HMAC.
        return Vec::new();
    };
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    let mut said = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(said, "{byte:02x}");
    }
    said
}

fn recent(time: &str, now: i64) -> bool {
    time.parse::<i64>()
        .is_ok_and(|at| (now - at).abs() <= TOLERANCE)
}

/// Whether the call is signed as `signature` asks.
pub fn signed(signature: &Signature, call: &Call, now: i64) -> bool {
    let header = |name: &str| call.headers.get(name).map(String::as_str);
    let secret = signature.secret.as_bytes();
    let of_body = || hex(&hmac(secret, &[&call.body]));
    let shown = |found: Option<&str>| found.is_some_and(|found| same(found, &of_body()));
    match signature.sender {
        Sender::GitHub => {
            shown(header("x-hub-signature-256").and_then(|v| v.strip_prefix("sha256=")))
        }
        Sender::Sentry => shown(header("sentry-hook-signature")),
        Sender::Linear => shown(header("linear-signature")),
        Sender::PagerDuty => header("x-pagerduty-signature").is_some_and(|all| {
            all.split(',')
                .any(|one| shown(one.trim().strip_prefix("v1=")))
        }),
        Sender::Stripe => {
            let Some(all) = header("stripe-signature") else {
                return false;
            };
            let parts = || all.split(',').filter_map(|one| one.trim().split_once('='));
            let Some((_, time)) = parts().find(|(name, _)| *name == "t") else {
                return false;
            };
            let expected = hex(&hmac(secret, &[time.as_bytes(), b".", &call.body]));
            recent(time, now) && parts().any(|(name, v)| name == "v1" && same(v, &expected))
        }
        Sender::Standard => {
            let (Some(id), Some(time), Some(all)) = (
                header("webhook-id"),
                header("webhook-timestamp"),
                header("webhook-signature"),
            ) else {
                return false;
            };
            let coded = signature.secret.strip_prefix("whsec_");
            let Ok(secret) = BASE64.decode(coded.unwrap_or(&signature.secret)) else {
                return false;
            };
            let expected = BASE64.encode(hmac(
                &secret,
                &[id.as_bytes(), b".", time.as_bytes(), b".", &call.body],
            ));
            recent(time, now)
                && all
                    .split(' ')
                    .any(|one| one.strip_prefix("v1,").is_some_and(|v| same(v, &expected)))
        }
    }
}

/// One `where=` clause: `path op values`. Clauses are all to hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Where {
    pub path: String,
    pub op: String,
    #[serde(default)]
    pub values: Vec<String>,
}

impl std::fmt::Display for Where {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {}", self.path, self.op)?;
        if !self.values.is_empty() {
            write!(f, " {}", self.values.join(","))?;
        }
        Ok(())
    }
}

/// The keys and indexes of a path such as `body.data.items[0].id`; none when it is not one.
fn steps(path: &str) -> Option<Vec<(&str, Vec<usize>)>> {
    let steps = path
        .split('.')
        .map(|part| {
            let (key, mut rest) = part.split_at(part.find('[').unwrap_or(part.len()));
            let mut indexes = Vec::new();
            while !rest.is_empty() {
                let (index, after) = rest.strip_prefix('[')?.split_once(']')?;
                indexes.push(index.parse().ok()?);
                rest = after;
            }
            let fits = !key.is_empty() && !key.contains([']', ' ']);
            fits.then_some((key, indexes))
        })
        .collect::<Option<Vec<_>>>()?;
    let rooted = matches!(steps.first(), Some(("body" | "headers", _)));
    (path.len() <= LONGEST && rooted).then_some(steps)
}

impl Where {
    /// As `where=` of `--on` writes it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || {
            format!(
                "where= takes \"<path> <op> <value>\", with op one of =, !=, in, contains, exists, !exists: {text:?}"
            )
        };
        let mut words = text.trim().splitn(3, char::is_whitespace);
        let (Some(path), Some(op)) = (words.next(), words.next()) else {
            return Err(bad());
        };
        let value = words.next().unwrap_or_default().trim();
        let values: Vec<String> = match op {
            "exists" | "!exists" if value.is_empty() => Vec::new(),
            "=" | "!=" | "contains" => vec![value.to_owned()],
            "in" => value.split(',').map(|v| v.trim().to_owned()).collect(),
            _ => return Err(bad()),
        };
        if values.len() > MOST_VALUES || values.iter().any(|v| v.is_empty() || v.len() > LONGEST) {
            return Err(bad());
        }
        if steps(path).is_none() {
            return Err(format!(
                "{path:?} isn't a path. Start at body or headers, join keys with dots and write array items as [0]."
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            op: op.to_owned(),
            values,
        })
    }

    fn holds(&self, call: &Value) -> bool {
        let value = steps(&self.path).and_then(|steps| {
            let mut at = call;
            for (depth, (key, indexes)) in steps.iter().enumerate() {
                // Header names match in any case, as in HTTP.
                let lower;
                let key = if depth == 1 && steps[0].0 == "headers" {
                    lower = key.to_ascii_lowercase();
                    &lower
                } else {
                    *key
                };
                at = at.as_object()?.get(key)?;
                for &index in indexes {
                    at = at.as_array()?.get(index)?;
                }
            }
            (!at.is_null()).then_some(at)
        });
        let items: Vec<&Value> = match value {
            Some(Value::Array(items)) => items.iter().collect(),
            other => other.into_iter().collect(),
        };
        let text = |item: &Value| match item {
            Value::String(text) => Some(text.clone()),
            Value::Bool(_) | Value::Number(_) => Some(item.to_string()),
            _ => None,
        };
        let equal = || {
            items.iter().any(|item| {
                self.values
                    .iter()
                    .any(|expected| text(item).as_ref() == Some(expected))
            })
        };
        match self.op.as_str() {
            "exists" => value.is_some(),
            "!exists" => value.is_none(),
            "=" | "in" => equal(),
            "!=" => !equal(),
            "contains" => items.iter().any(|item| {
                text(item).is_some_and(|text| {
                    let text = text.to_lowercase();
                    self.values.iter().any(|v| text.contains(&v.to_lowercase()))
                })
            }),
            _ => false,
        }
    }
}

/// Whether any string of `value` has `needle`, which is in lower case.
fn has(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text.to_lowercase().contains(needle),
        Value::Array(items) => items.iter().any(|item| has(item, needle)),
        Value::Object(map) => map.values().any(|item| has(item, needle)),
        _ => false,
    }
}

/// Whether a call passes the hook's "Only when".
pub fn passes(filters: &[Where], contains: Option<&str>, call: &Call) -> bool {
    let parsed: Option<Value> = serde_json::from_slice(&call.body).ok();
    let body =
        parsed.unwrap_or_else(|| Value::String(String::from_utf8_lossy(&call.body).into_owned()));
    let headers: serde_json::Map<String, Value> = call
        .headers
        .iter()
        // What proves who sends is not something to filter by.
        .filter(|(name, _)| {
            !name.contains("signature") && !["authorization", "cookie"].contains(&name.as_str())
        })
        .map(|(name, value)| (name.clone(), Value::String(value.clone())))
        .collect();
    let seen = serde_json::json!({ "body": body, "headers": headers });
    filters.iter().all(|one| one.holds(&seen))
        && contains.is_none_or(|needle| {
            let needle = needle.to_lowercase();
            has(&body, &needle)
                || String::from_utf8_lossy(&call.body)
                    .to_lowercase()
                    .contains(&needle)
        })
}

/// The call that a connection makes; none for anything else.
fn read(stream: &TcpStream) -> Option<Call> {
    let until = Instant::now() + PATIENCE;
    let mut reader = BufReader::new(stream.take(HEAD + BODY as u64));
    let mut head = 0;
    let mut line = String::new();
    let mut next = |reader: &mut BufReader<_>, line: &mut String| {
        line.clear();
        let read = reader.read_line(line).ok()?;
        head += read as u64;
        (read > 0 && head <= HEAD && Instant::now() < until).then_some(())
    };
    next(&mut reader, &mut line)?;
    let target = line.strip_prefix("POST /hooks/")?.split_once(' ')?.0;
    let (name, query) = target.split_once('?').unwrap_or((target, ""));
    let mut call = Call {
        name: name.to_owned(),
        key: query
            .split('&')
            .find_map(|part| part.strip_prefix("key="))
            .unwrap_or_default()
            .to_owned(),
        ..Call::default()
    };
    loop {
        next(&mut reader, &mut line)?;
        if line.trim().is_empty() {
            break;
        }
        let Some((header, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().to_owned();
        call.headers.insert(header.to_ascii_lowercase(), value);
    }
    if let Some(shown) = call.headers.get("authorization") {
        shown.strip_prefix("Bearer ")?.clone_into(&mut call.key);
    }
    // A body in pieces is not taken: its length has to be said.
    if call.headers.contains_key("transfer-encoding") {
        return None;
    }
    let length: usize = match call.headers.get("content-length") {
        Some(length) => length.parse().ok().filter(|&n| n <= BODY)?,
        None => 0,
    };
    call.body = vec![0; length];
    let mut filled = 0;
    while filled < length {
        let read = reader.read(&mut call.body[filled..]).ok()?;
        if read == 0 || Instant::now() > until {
            return None;
        }
        filled += read;
    }
    Some(call)
}

/// Answer one connection: the call is taken when `admit` says so, and then given to `start`.
fn answer(
    stream: &TcpStream,
    admit: &dyn Fn(&Call) -> bool,
    start: &mut dyn FnMut(Call),
) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let allowed = read(stream).filter(admit);
    // The same answer whether the name, the key or the signature is wrong.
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
    if let Some(call) = allowed {
        start(call);
    }
    Ok(())
}

/// Answer requests one after another, for as long as the listener lives.
pub fn serve(listener: &TcpListener, admit: &dyn Fn(&Call) -> bool, start: &mut dyn FnMut(Call)) {
    for stream in listener.incoming().flatten() {
        // A sender that goes away is its own concern.
        drop(answer(&stream, admit, start));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn only_a_request_with_the_key_starts_something() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let address = listener.local_addr().expect("address");
        let (started, calls) = mpsc::channel();
        thread::spawn(move || {
            let admit = |call: &Call| call.name == "build" && same(&call.key, "secret");
            serve(&listener, &admit, &mut |call| {
                started.send(call).expect("send");
            });
        });
        let send = |request: &str| {
            let mut stream = TcpStream::connect(address).expect("connect");
            stream.write_all(request.as_bytes()).expect("write");
            let mut said = String::new();
            stream.read_to_string(&mut said).expect("read");
            said
        };
        let request = |name: &str, key: &str| {
            format!("POST /hooks/{name} HTTP/1.1\r\nHost: x\r\nauthorization: Bearer {key}\r\n\r\n")
        };
        assert!(send(&request("build", "wrong!")).starts_with("HTTP/1.1 404"));
        assert!(send(&request("other", "secret")).starts_with("HTTP/1.1 404"));
        assert!(send("GET /hooks/build?key=secret HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
        assert!(send(&request("build", "secret")).starts_with("HTTP/1.1 202"));
        assert_eq!(calls.recv_timeout(PATIENCE).expect("started").name, "build");
        let posted = "POST /hooks/build?key=secret HTTP/1.1\r\nContent-Length: 4\r\n\r\nbody";
        assert!(send(posted).starts_with("HTTP/1.1 202"));
        assert_eq!(calls.recv_timeout(PATIENCE).expect("started").body, b"body");
        let huge = "POST /hooks/build?key=secret HTTP/1.1\r\nContent-Length: 2000000\r\n\r\n";
        assert!(send(huge).starts_with("HTTP/1.1 404"));
        assert!(calls.try_recv().is_err());
        assert_eq!(token().expect("random").len(), 48);
    }

    fn call(body: &str, headers: &[(&str, String)]) -> Call {
        Call {
            body: body.as_bytes().to_vec(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
            ..Call::default()
        }
    }

    #[test]
    fn each_sender_is_checked_by_its_own_signature() {
        let body = "{\"a\":1}";
        let sign = |parts: &[&[u8]]| hmac(b"s3cret", parts);
        let plain = hex(&sign(&[body.as_bytes()]));
        let timed = hex(&sign(&[b"1000", b".", body.as_bytes()]));
        let standard = BASE64.encode(sign(&[b"m1", b".", b"1000", b".", body.as_bytes()]));
        let cases: [(Sender, Vec<(&str, String)>); 6] = [
            (
                Sender::GitHub,
                vec![("x-hub-signature-256", format!("sha256={plain}"))],
            ),
            (
                Sender::Sentry,
                vec![("sentry-hook-signature", plain.clone())],
            ),
            (Sender::Linear, vec![("linear-signature", plain.clone())]),
            (
                Sender::PagerDuty,
                vec![("x-pagerduty-signature", format!("v1=00,v1={plain}"))],
            ),
            (
                Sender::Stripe,
                vec![("stripe-signature", format!("t=1000,v1={timed}"))],
            ),
            (
                Sender::Standard,
                vec![
                    ("webhook-id", "m1".to_owned()),
                    ("webhook-timestamp", "1000".to_owned()),
                    ("webhook-signature", format!("v1,{standard}")),
                ],
            ),
        ];
        for (sender, headers) in cases {
            let secret = if sender == Sender::Standard {
                format!("whsec_{}", BASE64.encode("s3cret"))
            } else {
                "s3cret".to_owned()
            };
            let signature = Signature { sender, secret };
            assert!(
                signed(&signature, &call(body, &headers), 1100),
                "{sender:?}"
            );
            assert!(
                !signed(&signature, &call("{}", &headers), 1100),
                "{sender:?}"
            );
            assert!(!signed(&signature, &call(body, &[]), 1100), "{sender:?}");
            // A signature with its time goes out of date.
            let timed = matches!(sender, Sender::Stripe | Sender::Standard);
            assert_eq!(
                signed(&signature, &call(body, &headers), 9000),
                !timed,
                "{sender:?}"
            );
        }
    }

    #[test]
    fn only_when_reads_the_body_and_the_headers() {
        let sent = call(
            r#"{"action":"opened","number":7,"labels":["bug"],"items":[{"id":"x"}],"gone":null}"#,
            &[
                ("x-github-event", "issues".to_owned()),
                ("authorization", "Bearer k".to_owned()),
            ],
        );
        let holds = |text: &str| passes(&[Where::parse(text).expect("clause")], None, &sent);
        for yes in [
            "body.action = opened",
            "body.number = 7",
            "body.action in closed, opened",
            "body.labels = bug",
            "body.items[0].id exists",
            "body.gone !exists",
            "body.action != closed",
            "headers.X-GitHub-Event = issues",
            "headers.authorization !exists",
            "body.action contains PEN",
        ] {
            assert!(holds(yes), "{yes}");
        }
        for no in [
            "body.action = closed",
            "body.missing exists",
            "body.gone = null",
        ] {
            assert!(!holds(no), "{no}");
        }
        assert!(passes(&[], Some("OPENED"), &sent));
        assert!(!passes(&[], Some("deploy"), &sent));
        assert!(passes(&[], Some("boom"), &call("boom!", &[])));
        for bad in [
            "body.a",
            "body.a ~ 1",
            "a = 1",
            "body..a = 1",
            "body.a exists 1",
            "body.a[x] = 1",
        ] {
            assert!(Where::parse(bad).is_err(), "{bad}");
        }
    }
}
