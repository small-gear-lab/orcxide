//! orcxide as the OAuth client of a bot's tool: one sign-in per bot and tool, kept in the keyring, renewed and ended
//! here, so that no agent holds a token. OAuth 2.1 with PKCE, registration of the client (RFC 7591), resource
//! indicators (RFC 8707), the check of the issuer (RFC 9207) and revocation (RFC 7009), as the authorization part of
//! MCP asks. Orca also names itself by a metadata document on its site; orcxide has none, so an app has to register
//! it.
//!
//! Ported from Orca's `src/main/bots/tool-oauth/` (`bot-tool-oauth-discovery.ts`, `-sign-in.ts`, `-tokens.ts`,
//! `-revoke.ts`, `secure-oauth-fetch.ts`) and `src/shared/bot-tool-sign-in.ts` at commit f1b33602821c.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener, TcpStream, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use orcxide_core::SecretTools;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::http::{self, Request};
use crate::i18n::{tr, trf};
use crate::mcp_bridge::SignIn;

const ATTEMPT: Duration = Duration::from_mins(5);
/// Renewed this long before it ends, so that a call that starts now does not carry a dying token.
const MARGIN: u64 = 60;
/// Metadata, a registration and a set of tokens are a few kilobytes; nothing larger is one of them.
const BODY: u64 = 1024 * 1024;

/// How a sign-in failed. None carries what the provider said, an address with a query or a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    NoTool,
    Unsupported,
    Unavailable,
    /// The server that signs in is on a private address while the app is public.
    PrivateServer(String),
    Expired,
    Cancelled,
    Denied,
    Refused,
    NoKeyring,
}

impl Failure {
    /// The failure in the reader's words.
    pub fn words(&self) -> String {
        match self {
            Self::NoTool => tr("This bot no longer has that tool.").to_owned(),
            Self::Unsupported => tr("This app isn’t supported yet.").to_owned(),
            Self::Unavailable => {
                tr("Can’t reach this app. Check the address, then try again.").to_owned()
            }
            Self::PrivateServer(origin) => trf(
                "This app’s sign-in server, {}, is on a private address. orcxide blocks that for an app on a public address.",
                &[origin],
            ),
            Self::Expired => tr("The sign-in expired. Try again.").to_owned(),
            Self::Cancelled | Self::Refused => tr("Couldn’t sign in. Try again.").to_owned(),
            Self::Denied => tr("Access wasn’t allowed.").to_owned(),
            Self::NoKeyring => {
                tr("This computer has no system keyring, so orcxide can’t save a sign-in here.")
                    .to_owned()
            }
        }
    }
}

/// The parts of an address that say where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

impl Address {
    fn read(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let authority = rest.split(['/', '?', '#']).next()?;
        if authority.contains('@') || url.contains(char::is_whitespace) {
            return None;
        }
        let path = rest[authority.len()..].split(['?', '#']).next()?.to_owned();
        let default = if secure { 443 } else { 80 };
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
            _ => (authority, default),
        };
        let host = host.to_ascii_lowercase();
        (!host.is_empty()).then_some(Self {
            secure,
            host,
            port,
            path,
        })
    }

    fn bare_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }

    fn origin(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        if self.port == if self.secure { 443 } else { 80 } {
            format!("{scheme}://{}", self.host)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }

    /// HTTPS, or HTTP to this computer; anything else would put a credential on the wire.
    fn may_carry_a_credential(&self) -> bool {
        self.secure || ["localhost", "127.0.0.1", "[::1]"].contains(&self.host.as_str())
    }
}

/// Whether an address is one of the public internet.
fn public(address: IpAddr) -> bool {
    fn four(a: Ipv4Addr) -> bool {
        let [first, second, third, _] = a.octets();
        !(a.is_loopback()
            || a.is_private()
            || a.is_link_local()
            || a.is_unspecified()
            || a.is_multicast()
            || a.is_broadcast()
            || a.is_documentation()
            || first == 0
            || first >= 240
            || (first == 100 && (64..128).contains(&second))
            || (first == 192 && second == 0 && third == 0)
            || (first == 198 && (18..20).contains(&second)))
    }
    const fn six(a: Ipv6Addr) -> bool {
        let [first, second, ..] = a.segments();
        !(a.is_loopback()
            || a.is_unspecified()
            || a.is_multicast()
            || (first & 0xfe00) == 0xfc00
            || (first & 0xffc0) == 0xfe80
            || (first == 0x2001 && second == 0x0db8))
    }
    match address {
        IpAddr::V4(a) => four(a),
        IpAddr::V6(a) => a.to_ipv4_mapped().map_or_else(|| six(a), four),
    }
}

fn proxied() -> bool {
    ["HTTPS_PROXY", "https_proxy"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Whether the host of `address` is public; `None` when it cannot be looked up.
fn public_host(address: &Address) -> Option<bool> {
    let host = address.bare_host();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(public(ip));
    }
    if host == "localhost" || host.ends_with(".localhost") {
        return Some(false);
    }
    // A proxy looks the name up itself.
    if proxied() {
        return Some(true);
    }
    let found: Vec<IpAddr> = (host, address.port)
        .to_socket_addrs()
        .ok()?
        .map(|one| one.ip())
        .collect();
    (!found.is_empty()).then(|| found.into_iter().all(public))
}

/// An answer that was read whole.
struct Got {
    status: u16,
    body: String,
}

/// The way to the servers of one app: every address is checked, as the app's own metadata names them.
struct Net<'a> {
    curl: &'a [&'a str],
    resource: Address,
}

impl Net<'_> {
    fn check(&self, address: &Address) -> Result<(), Failure> {
        if !address.may_carry_a_credential() {
            return Err(Failure::Unsupported);
        }
        // An app the user runs on a private address commonly signs in on that network too.
        if !public_host(&self.resource).ok_or(Failure::Unavailable)? {
            return Ok(());
        }
        if public_host(address).ok_or(Failure::Unavailable)? {
            Ok(())
        } else {
            Err(Failure::PrivateServer(address.origin()))
        }
    }

    fn ask(
        &self,
        method: &'static str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<String>,
    ) -> Result<Got, Failure> {
        let address = Address::read(url).ok_or(Failure::Unsupported)?;
        self.check(&address)?;
        let request = Request {
            method,
            url: url.to_owned(),
            headers,
            body,
            seconds: Some(15),
            resolve: None,
        };
        let mut answer = http::send(self.curl, &request).map_err(|_| Failure::Unavailable)?;
        let body = answer.text(BODY).map_err(|_| Failure::Unavailable)?;
        Ok(Got {
            status: answer.status,
            body,
        })
    }

    /// The JSON object at `url`, `None` when the server says that it has none there.
    fn document(&self, url: &str) -> Result<Option<Value>, Failure> {
        let accept = vec![("Accept".to_owned(), "application/json".to_owned())];
        let got = self.ask("GET", url, accept, None)?;
        match got.status {
            200 => Ok(serde_json::from_str::<Value>(&got.body)
                .ok()
                .filter(Value::is_object)),
            status if transient(status) => Err(Failure::Unavailable),
            _ => Ok(None),
        }
    }

    fn form(
        &self,
        url: &str,
        fields: &[(&str, &str)],
        basic: Option<&str>,
    ) -> Result<Got, Failure> {
        let mut headers = vec![
            (
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            ),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        if let Some(basic) = basic {
            headers.push(("Authorization".to_owned(), format!("Basic {basic}")));
        }
        self.ask("POST", url, headers, Some(query(fields)))
    }
}

const fn transient(status: u16) -> bool {
    status >= 500 || status == 408 || status == 429
}

pub fn encoded(value: &str) -> String {
    value.bytes().fold(String::new(), |mut all, byte| {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            all.push(char::from(byte));
        } else {
            let _ = write!(all, "%{byte:02X}");
        }
        all
    })
}

fn decoded(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut all = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = value.get(at + 1..at + 3);
        match (bytes[at], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                all.push(byte);
                at += 2;
            }
            (b'+', _) => all.push(b' '),
            (byte, _) => all.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&all).into_owned()
}

fn query(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(name, value)| format!("{name}={}", encoded(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// What a tool needs before a bot can use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// The app answered without a sign-in and names no server to sign in at.
    None,
    OAuth(Box<Server>),
    Unsupported,
}

/// Where an app signs orcxide in, as it says itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    issuer: String,
    metadata: Value,
    /// The resource indicator to send, as it is.
    resource: String,
    scope: Option<String>,
}

/// The value of `name="…"` in a challenge of `WWW-Authenticate`.
fn challenged(challenge: &str, name: &str) -> Option<String> {
    let at = challenge.find(&format!("{name}=\""))? + name.len() + 2;
    let rest = &challenge[at..];
    Some(rest[..rest.find('"')?].to_owned())
}

/// Whether the body is the answer to `initialize`, as JSON or as an event.
fn initialized(body: &str) -> bool {
    let answer = |text: &str| {
        serde_json::from_str::<Value>(text.trim())
            .is_ok_and(|value| value["id"] == 1 && value["result"]["protocolVersion"].is_string())
    };
    answer(body)
        || body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .any(answer)
}

/// Where the documents of `issuer` can be.
fn metadata_addresses(issuer: &Address) -> Vec<String> {
    let origin = issuer.origin();
    let path = issuer.path.trim_end_matches('/');
    let mut all = vec![
        format!("{origin}/.well-known/oauth-authorization-server{path}"),
        format!("{origin}/.well-known/openid-configuration{path}"),
    ];
    if !path.is_empty() {
        all.push(format!("{origin}{path}/.well-known/openid-configuration"));
    }
    all
}

/// The metadata of `issuer`, only when it names that issuer: a document that names another server must not lend it
/// its endpoints.
fn issuer_metadata(net: &Net, issuer: &str) -> Result<Option<Value>, Failure> {
    let Some(address) = Address::read(issuer) else {
        return Ok(None);
    };
    for url in metadata_addresses(&address) {
        if let Some(metadata) = net.document(&url)? {
            return Ok((metadata["issuer"].as_str() == Some(issuer)).then_some(metadata));
        }
    }
    Ok(None)
}

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn find_server(net: &Net, url: &str, challenge: &str, required: bool) -> Result<Need, Failure> {
    let resource = &net.resource;
    let origin = resource.origin();
    let path = resource.path.trim_end_matches('/');
    let mut candidates: Vec<String> = challenged(challenge, "resource_metadata")
        .into_iter()
        .collect();
    if candidates.is_empty() {
        candidates.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
        candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));
    }
    let mut protected = None;
    for candidate in candidates {
        protected = net.document(&candidate)?;
        if protected.is_some() {
            break;
        }
    }
    let named = protected
        .as_ref()
        .and_then(|p| p["authorization_servers"][0].as_str())
        .map(str::to_owned);
    if named.is_none() && !required {
        return Ok(Need::None);
    }
    let configured = protected.as_ref().and_then(|p| p["resource"].as_str());
    // Metadata for another resource: a token for it must never be spent here.
    if let Some(configured) = configured {
        let allowed = Address::read(configured).is_some_and(|c| {
            let within = format!("{}/", c.path.trim_end_matches('/'));
            c.origin() == origin && format!("{path}/").starts_with(&within)
        });
        if !allowed {
            return Ok(Need::Unsupported);
        }
    }
    let issuer = named.unwrap_or_else(|| origin.clone());
    let Some(metadata) = issuer_metadata(net, &issuer)? else {
        return Ok(Need::Unsupported);
    };
    // OAuth 2.1 requires both a code and S256.
    let without = |key: &str, needed: &str| {
        metadata[key].is_array() && !strings(&metadata[key]).contains(&needed)
    };
    if without("response_types_supported", "code")
        || without("code_challenge_methods_supported", "S256")
        || !metadata["registration_endpoint"].is_string()
    {
        return Ok(Need::Unsupported);
    }
    let supported = protected
        .as_ref()
        .map(|p| strings(&p["scopes_supported"]).join(" "));
    let scope = challenged(challenge, "scope")
        .or(supported)
        .filter(|scope| !scope.trim().is_empty());
    let resource = configured.map_or_else(
        || url.split(['?', '#']).next().unwrap_or(url).to_owned(),
        str::to_owned,
    );
    Ok(Need::OAuth(Box::new(Server {
        issuer,
        metadata,
        resource,
        scope,
    })))
}

/// Sort the address of an app into what it needs. It registers nothing and sends no credential.
pub fn discover(url: &str, curl: &[&str]) -> Result<Need, Failure> {
    let resource = Address::read(url).ok_or(Failure::Unsupported)?;
    let secure = resource.may_carry_a_credential();
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "orcxide", "version": env!("CARGO_PKG_VERSION")}}});
    let request = Request {
        method: "POST",
        url: url.to_owned(),
        headers: vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            (
                "Accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
        ],
        body: Some(hello.to_string()),
        seconds: Some(15),
        resolve: None,
    };
    let mut answer = http::send(curl, &request).map_err(|_| Failure::Unavailable)?;
    let status = answer.status;
    if transient(status) {
        return Err(Failure::Unavailable);
    }
    let challenge = answer
        .header("www-authenticate")
        .unwrap_or_default()
        .to_owned();
    let ok = (200..300).contains(&status);
    // A stream may stay open, so only the first of it is read.
    let open = ok && {
        let mut body = String::new();
        let mut lines = (&mut answer.body).take(64 * 1024);
        while !initialized(&body) && lines.read_line(&mut body).is_ok_and(|read| read > 0) {}
        initialized(&body)
    };
    drop(answer);
    if !secure {
        return match status {
            _ if open => Ok(Need::None),
            401 | 403 => Ok(Need::Unsupported),
            _ => Err(Failure::Unavailable),
        };
    }
    if !open && status != 401 {
        return Err(Failure::Unavailable);
    }
    let net = Net { curl, resource };
    // Some apps list tools to anyone and ask for a sign-in only when one runs: the metadata decides.
    match find_server(&net, url, &challenge, status == 401)? {
        Need::None if !open => Ok(Need::Unsupported),
        need => Ok(need),
    }
}

/// The client that an app registered orcxide as.
#[derive(Clone, Serialize, Deserialize)]
struct Client {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
    /// How it shows that it is that client.
    method: String,
    redirect_uri: String,
}

/// What is kept in the keyring of one sign-in. It is not `Debug`, so that it is never written to a log.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    url: String,
    resource: String,
    issuer: String,
    client: Client,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    /// When the access token ends, in seconds since 1970; none when the app says no lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ends: Option<u64>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Where the sign-ins of one bot are kept and what is said of them.
#[derive(Clone)]
pub struct Store {
    pub home: PathBuf,
    pub secrets: SecretTools,
    pub curl: Vec<String>,
}

/// What a row shows of a sign-in; the tokens are not read for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    SignedOut,
    SignedIn,
    /// The app gave nothing to renew with, so it works until its token ends.
    Limited,
    /// The app refused what is kept.
    Lost,
}

/// One change of a sign-in at a time, in this process; other processes are held off by a lock on a file.
static CHANGING: Mutex<()> = Mutex::new(());

impl Store {
    pub fn of_user(home: &Path) -> Self {
        Self {
            home: home.to_owned(),
            secrets: SecretTools::default(),
            curl: vec!["curl".to_owned()],
        }
    }

    fn curl(&self) -> Vec<&str> {
        self.curl.iter().map(String::as_str).collect()
    }

    /// Run `work` while no other sign-in of this bot is changed.
    fn alone<T>(&self, work: impl FnOnce() -> T) -> io::Result<T> {
        let _alone = CHANGING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = self.home.join(".orcxide");
        fs::create_dir_all(&directory)?;
        let lock = File::create(directory.join("sign-in.lock"))?;
        lock.lock()?;
        Ok(work())
    }

    fn attributes<'a>(&'a self, name: &'a str) -> [(&'static str, &'a OsStr); 2] {
        [
            ("bot-home", self.home.as_os_str()),
            ("tool", OsStr::new(name)),
        ]
    }

    fn record(&self, name: &str) -> Option<Record> {
        let text = self.secrets.lookup_entry(&self.attributes(name)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn keep(&self, name: &str, record: &Record) -> Result<(), Failure> {
        let text = serde_json::to_string(record).map_err(|_| Failure::NoKeyring)?;
        let attributes = self.attributes(name);
        let kept = self
            .secrets
            .store_entry("orcxide bot tool sign-in", &attributes, &text)
            .and_then(|()| self.secrets.lookup_entry(&attributes));
        match kept {
            Ok(back) if back == text => Ok(()),
            _ => Err(Failure::NoKeyring),
        }
    }

    /// Forget the sign-in of the tool `name` and ask the app to end it.
    pub fn forget(&self, name: &str) -> Result<(), String> {
        let record = self.record(name);
        self.alone(|| self.secrets.clear_entry(&self.attributes(name)))
            .map_err(|error| error.to_string())??;
        if let Some(record) = record {
            self.revoke(&record);
        }
        Ok(())
    }

    /// Sign the tool out: the tokens are gone from this computer before the app is asked to end them. The
    /// registration stays.
    pub fn sign_out(&self, name: &str) -> Result<(), String> {
        let Some(record) = self.record(name) else {
            return Ok(());
        };
        let left = Record {
            access_token: None,
            refresh_token: None,
            ends: None,
            ..record.clone()
        };
        self.alone(|| self.keep(name, &left))
            .map_err(|error| error.to_string())?
            .map_err(|failure| failure.words())?;
        self.revoke(&record);
        Ok(())
    }

    /// Move what is kept for a tool to its new name.
    pub fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        let Some(record) = self.record(from) else {
            return Ok(());
        };
        self.alone(|| {
            self.keep(to, &record).map_err(|failure| failure.words())?;
            self.secrets.clear_entry(&self.attributes(from))
        })
        .map_err(|error| error.to_string())?
    }

    /// Ask the app to end what was signed in (RFC 7009); an app that offers none lets the tokens run out.
    fn revoke(&self, record: &Record) {
        let curl = self.curl();
        let Some(resource) = Address::read(&record.url) else {
            return;
        };
        let net = Net {
            curl: &curl,
            resource,
        };
        let Ok(Some(metadata)) = issuer_metadata(&net, &record.issuer) else {
            return;
        };
        let Some(endpoint) = metadata["revocation_endpoint"].as_str() else {
            return;
        };
        let tokens = [
            (&record.refresh_token, "refresh_token"),
            (&record.access_token, "access_token"),
        ];
        for (token, hint) in tokens {
            let Some(token) = token else {
                continue;
            };
            let fields = [("token", token.as_str()), ("token_type_hint", hint)];
            let _ = token_request(&net, endpoint, &record.client, &fields);
        }
    }

    /// The token to send now, renewed first when it is about to end. `refused` is one that the app did not take.
    /// It never opens a browser.
    fn access_token(&self, name: &str, refused: Option<&str>) -> Option<String> {
        let record = self.record(name)?;
        let token = record.access_token.clone()?;
        let ending = record.ends.is_some_and(|ends| ends <= now() + MARGIN);
        if refused != Some(token.as_str()) && !ending {
            return Some(token);
        }
        // Read again under the lock: another chat may have renewed it, and a refresh token is spent once.
        let renewed = self.alone(|| {
            let record = self.record(name)?;
            if record.access_token.as_deref() != Some(token.as_str()) {
                return record.access_token;
            }
            self.renew(name, record, refused == Some(token.as_str()))
        });
        renewed
            .ok()
            .flatten()
            .filter(|new| refused != Some(new.as_str()))
    }

    fn renew(&self, name: &str, record: Record, refused: bool) -> Option<String> {
        let still = record.access_token.clone();
        let lost = |mut record: Record| {
            record.access_token = None;
            record.refresh_token = None;
            record.ends = None;
            let _ = self.keep(name, &record);
            let _ = crate::bot_tools::set_sign_in(&self.home, name, Some(Status::Lost));
        };
        let Some(refresh) = record.refresh_token.clone() else {
            // Nothing to renew it with: only the app's refusal says that it is over.
            if refused {
                lost(record);
                return None;
            }
            return still;
        };
        let curl = self.curl();
        let net = Net {
            curl: &curl,
            resource: Address::read(&record.url)?,
        };
        // Without metadata that names this issuer, its endpoints are not given the refresh token.
        let Ok(Some(metadata)) = issuer_metadata(&net, &record.issuer) else {
            return still;
        };
        let endpoint = metadata["token_endpoint"].as_str()?;
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("resource", record.resource.as_str()),
        ];
        match token_request(&net, endpoint, &record.client, &fields) {
            Ok(tokens) => {
                let mut record = record;
                record.take(&tokens);
                // A refresh token that is not rotated stays.
                record.refresh_token.get_or_insert(refresh);
                let token = record.access_token.clone();
                self.keep(name, &record).ok()?;
                let _ = crate::bot_tools::set_sign_in(&self.home, name, Some(Status::SignedIn));
                token
            }
            Err(Refusal::Lost) => {
                lost(record);
                None
            }
            // A network failure or an error of the server keeps the sign-in for the next try.
            Err(Refusal::Later) => still,
        }
    }

    /// Begin a sign-in: register, listen for the browser and give the address to open. Nothing is kept yet but the
    /// registration.
    pub fn begin(&self, name: &str, url: &str) -> Result<Attempt, Failure> {
        let curl = self.curl();
        let server = match discover(url, &curl)? {
            Need::OAuth(server) => server,
            Need::None | Need::Unsupported => return Err(Failure::Unsupported),
        };
        let net = Net {
            curl: &curl,
            resource: Address::read(url).ok_or(Failure::Unsupported)?,
        };
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| Failure::Unavailable)?;
        let port = listener
            .local_addr()
            .map_err(|_| Failure::Unavailable)?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let scope = requested_scope(&server);
        let client = register(&net, &server, &redirect_uri, scope.as_deref())?;
        let record = Record {
            url: url.to_owned(),
            resource: server.resource.clone(),
            issuer: server.issuer.clone(),
            client,
            access_token: None,
            refresh_token: None,
            ends: None,
        };
        // Before the browser opens: without a keyring the app's grant would be of no use.
        let old = self.record(name).filter(|old| old.access_token.is_some());
        if old.is_none() {
            self.keep(name, &record)?;
        }
        let verifier = random().map_err(|_| Failure::Unsupported)?;
        let state = random().map_err(|_| Failure::Unsupported)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let endpoint = server.metadata["authorization_endpoint"]
            .as_str()
            .ok_or(Failure::Unsupported)?;
        // The address comes from the app's own metadata; only a web page, or this computer, may open.
        let address = Address::read(endpoint).ok_or(Failure::Unsupported)?;
        net.check(&address)?;
        let mut fields = vec![
            ("response_type", "code"),
            ("client_id", record.client.id.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("resource", server.resource.as_str()),
        ];
        if let Some(scope) = &scope {
            fields.push(("scope", scope));
        }
        // Google gives a refresh token only for an offline request with consent.
        if address.host == "accounts.google.com" && !endpoint.contains("access_type") {
            fields.extend([("access_type", "offline"), ("prompt", "consent")]);
        }
        let joined = if endpoint.contains('?') { '&' } else { '?' };
        let authorization = format!("{endpoint}{joined}{}", query(&fields));
        Ok(Attempt {
            store: self.clone(),
            name: name.to_owned(),
            authorization,
            server,
            record,
            verifier,
            state,
            listener,
            until: Instant::now() + ATTEMPT,
        })
    }
}

/// The token of one tool, for the bridge that carries what its agent says.
pub struct Grant {
    pub store: Store,
    pub name: String,
}

impl SignIn for Grant {
    fn token(&self) -> Option<String> {
        self.store.access_token(&self.name, None)
    }

    fn refused(&self, token: &str) -> Option<String> {
        self.store.access_token(&self.name, Some(token))
    }
}

impl Record {
    fn take(&mut self, tokens: &Map<String, Value>) {
        let text = |key: &str| tokens.get(key).and_then(Value::as_str).map(str::to_owned);
        self.access_token = text("access_token");
        self.refresh_token = text("refresh_token");
        let lifetime = tokens.get("expires_in").and_then(Value::as_u64);
        self.ends = lifetime.map(|seconds| now().saturating_add(seconds));
    }
}

enum Refusal {
    /// The app no longer takes the grant or the client.
    Lost,
    Later,
}

/// Ask an endpoint of the authorization server as the registered client.
fn token_request(
    net: &Net,
    endpoint: &str,
    client: &Client,
    fields: &[(&str, &str)],
) -> Result<Map<String, Value>, Refusal> {
    let mut fields = fields.to_vec();
    let mut basic = None;
    match (client.method.as_str(), &client.secret) {
        ("client_secret_basic", Some(secret)) => {
            let pair = format!("{}:{}", encoded(&client.id), encoded(secret));
            basic = Some(base64::engine::general_purpose::STANDARD.encode(pair));
        }
        (method, secret) => {
            fields.push(("client_id", &client.id));
            if let Some(secret) = secret.as_ref().filter(|_| method == "client_secret_post") {
                fields.push(("client_secret", secret));
            }
        }
    }
    let got = net
        .form(endpoint, &fields, basic.as_deref())
        .map_err(|_| Refusal::Later)?;
    let body: Map<String, Value> = serde_json::from_str(&got.body).unwrap_or_default();
    if (200..300).contains(&got.status) {
        return Ok(body);
    }
    match body.get("error").and_then(Value::as_str) {
        Some("invalid_grant" | "invalid_client" | "unauthorized_client") => Err(Refusal::Lost),
        _ => Err(Refusal::Later),
    }
}

/// The scope to ask for, with `offline_access` added only where the server offers it.
fn requested_scope(server: &Server) -> Option<String> {
    let scope = server.scope.as_deref()?.trim();
    let offered = strings(&server.metadata["scopes_supported"]).contains(&"offline_access");
    if offered && !scope.split_whitespace().any(|one| one == "offline_access") {
        Some(format!("{scope} offline_access"))
    } else {
        Some(scope.to_owned())
    }
}

/// Register orcxide for `scope`: a public client for one exact redirect. After an OAuth error it asks again without
/// `refresh_token`, where the server's list omits it, then without a scope.
fn register(
    net: &Net,
    server: &Server,
    redirect_uri: &str,
    scope: Option<&str>,
) -> Result<Client, Failure> {
    let endpoint = server.metadata["registration_endpoint"]
        .as_str()
        .ok_or(Failure::Unsupported)?;
    let methods = strings(&server.metadata["token_endpoint_auth_methods_supported"]);
    let method = if methods.contains(&"none") {
        Some("none")
    } else if methods.contains(&"client_secret_post") && !methods.contains(&"client_secret_basic") {
        Some("client_secret_post")
    } else {
        None
    };
    let mut grants = vec![vec!["authorization_code", "refresh_token"]];
    let listed = &server.metadata["grant_types_supported"];
    if listed.is_array() && !strings(listed).contains(&"refresh_token") {
        grants.push(vec!["authorization_code"]);
    }
    let scopes = scope.map_or_else(|| vec![None], |scope| vec![Some(scope), None]);
    for scope in scopes {
        for grant in &grants {
            let mut client = json!({
                "client_name": "orcxide",
                "redirect_uris": [redirect_uri],
                "response_types": ["code"],
                "grant_types": grant,
            });
            if let Some(method) = method {
                client["token_endpoint_auth_method"] = json!(method);
            }
            if let Some(scope) = scope {
                client["scope"] = json!(scope);
            }
            let headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
            let got = net.ask("POST", endpoint, headers, Some(client.to_string()))?;
            let body: Value = serde_json::from_str(&got.body).unwrap_or_default();
            if let Some(id) = body["client_id"].as_str().filter(|_| got.status < 300) {
                let secret = body["client_secret"].as_str().map(str::to_owned);
                let given = body["token_endpoint_auth_method"].as_str().or(method);
                // The default of RFC 7591 for a client with a secret.
                let method = given.unwrap_or_else(|| {
                    if secret.is_some() {
                        "client_secret_basic"
                    } else {
                        "none"
                    }
                });
                return Ok(Client {
                    id: id.to_owned(),
                    method: method.to_owned(),
                    secret,
                    redirect_uri: redirect_uri.to_owned(),
                });
            }
            if !body["error"].is_string() {
                return Err(Failure::Unsupported);
            }
        }
    }
    Err(Failure::Unsupported)
}

/// 32 random bytes as text.
pub fn random() -> io::Result<String> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// One sign-in that waits for the browser. It is spent once and expires.
pub struct Attempt {
    store: Store,
    name: String,
    /// The page to open.
    pub authorization: String,
    server: Box<Server>,
    record: Record,
    verifier: String,
    state: String,
    listener: TcpListener,
    until: Instant,
}

/// The parameters of a return, when it is this attempt's well formed one: each once, a code or an error, and its
/// own state. Anything else spends nothing.
pub fn returned(request_line: &str, state: &str) -> Option<Vec<(String, String)>> {
    let target = request_line.strip_prefix("GET ")?.split(' ').next()?;
    let (path, parameters) = target.split_once('?')?;
    let parameters: Vec<(String, String)> = parameters
        .split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decoded(name), decoded(value))
        })
        .collect();
    let mut names: Vec<&str> = parameters.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    let count = names.len();
    names.dedup();
    let has = |wanted: &str| names.contains(&wanted);
    let own = parameters
        .iter()
        .any(|(name, value)| name == "state" && value == state);
    (path == "/callback" && count == names.len() && has("code") != has("error") && own)
        .then_some(parameters)
}

/// The page that the browser ends on.
fn page(stream: &mut TcpStream, failure: Option<&Failure>) {
    let (heading, line) = match failure {
        None => (
            tr("Signed in"),
            tr("You can close this tab and return to orcxide."),
        ),
        Some(Failure::Denied) => (
            tr("Couldn’t sign in"),
            tr("Access wasn’t allowed. You can close this tab."),
        ),
        Some(Failure::Expired) => (
            tr("Couldn’t sign in"),
            tr("This sign-in expired. Start again in orcxide."),
        ),
        Some(_) => (
            tr("Couldn’t sign in"),
            tr("Return to orcxide and try again."),
        ),
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>{heading}</title><h1>{heading}</h1><p>{line}</p>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

impl Attempt {
    /// Wait for the browser to come back, then exchange the code and keep the tokens. `cancelled` ends it.
    pub fn wait(self, cancelled: &AtomicBool) -> Result<(), Failure> {
        self.listener
            .set_nonblocking(true)
            .map_err(|_| Failure::Unavailable)?;
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(Failure::Cancelled);
            }
            if Instant::now() > self.until {
                return Err(Failure::Expired);
            }
            let Ok((mut stream, _)) = self.listener.accept() else {
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let read = BufReader::new(&stream).take(16 * 1024).read_line(&mut line);
            let found = read.ok().and_then(|_| returned(&line, &self.state));
            let Some(parameters) = found else {
                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                );
                continue;
            };
            let outcome = self.exchange(&parameters, cancelled);
            page(&mut stream, outcome.as_ref().err());
            return outcome;
        }
    }

    fn exchange(
        &self,
        parameters: &[(String, String)],
        cancelled: &AtomicBool,
    ) -> Result<(), Failure> {
        let value = |wanted: &str| {
            let found = parameters.iter().find(|(name, _)| name == wanted);
            found.map(|(_, value)| value.as_str())
        };
        if let Some(error) = value("error") {
            return Err(if error == "access_denied" {
                Failure::Denied
            } else {
                Failure::Refused
            });
        }
        // RFC 9207: a server that sends `iss` names itself; a wrong one is a mix-up attack.
        let required =
            self.server.metadata["authorization_response_iss_parameter_supported"] == json!(true);
        let issuer_is_right = value("iss").map_or(!required, |issuer| issuer == self.server.issuer);
        if !issuer_is_right {
            return Err(Failure::Refused);
        }
        let curl = self.store.curl();
        let net = Net {
            curl: &curl,
            resource: Address::read(&self.record.url).ok_or(Failure::Unsupported)?,
        };
        let endpoint = self.server.metadata["token_endpoint"]
            .as_str()
            .ok_or(Failure::Unsupported)?;
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", value("code").unwrap_or_default()),
            ("redirect_uri", self.record.client.redirect_uri.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("resource", self.record.resource.as_str()),
        ];
        let tokens = token_request(&net, endpoint, &self.record.client, &fields)
            .map_err(|_| Failure::Refused)?;
        let mut record = self.record.clone();
        record.take(&tokens);
        if record.access_token.is_none() {
            return Err(Failure::Refused);
        }
        let limited = record.refresh_token.is_none();
        let status = if limited {
            Status::Limited
        } else {
            Status::SignedIn
        };
        let store = &self.store;
        let committed = store.alone(|| {
            // Removed, pointed elsewhere or given up since this began: not ours.
            let still = crate::bot_tools::read(&store.home)
                .unwrap_or_default()
                .iter()
                .any(|tool| tool.name == self.name && tool.url.as_deref() == Some(&record.url));
            if !still {
                return Err(Failure::NoTool);
            }
            if cancelled.load(Ordering::Relaxed) {
                return Err(Failure::Cancelled);
            }
            store.keep(&self.name, &record)?;
            crate::bot_tools::set_sign_in(&store.home, &self.name, Some(status))
                .map_err(|_| Failure::Refused)
        });
        let committed = committed.map_err(|_| Failure::NoKeyring)?;
        if committed.is_err() {
            store.revoke(&record);
        }
        committed
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mcp_bridge::tests::{Asked, stand_in};

    /// A keyring that keeps each entry in a file of `root`, by its attributes.
    pub fn keyring(root: &Path) -> SecretTools {
        let program = root.join("secret-tool");
        crate::stand_in::write(
            &program,
            "#!/bin/sh\nverb=$1; shift\ncase $1 in --label=*) shift ;; esac\n\
             kept=$(dirname \"$0\")/kept-$(printf '%s ' \"$@\" | cksum | cut -d' ' -f1)\n\
             case $verb in store) cat > \"$kept\" ;; lookup) [ -f \"$kept\" ] && cat \"$kept\" ;; \
             clear) rm -f \"$kept\" ;; esac\n",
        );
        SecretTools {
            secret_tool: program,
            ..SecretTools::default()
        }
    }

    /// What the stand-in of an app remembers.
    #[derive(Default)]
    pub struct App {
        /// The access token it takes now.
        issued: u32,
        /// Refuses to renew.
        pub gone: bool,
        pub revoked: Vec<String>,
    }

    /// The address of the stand-in, what it knows and what it was asked.
    pub type StandIn = (String, Arc<Mutex<App>>, Arc<Mutex<Vec<Asked>>>);

    fn answer(app: &mut App, at: &str, request: &Asked) -> (String, String, String) {
        let json = "Content-Type: application/json\r\n".to_owned();
        let ok = |body: Value| ("200 OK".to_owned(), json.clone(), body.to_string());
        let path = request.line.split(' ').nth(1).unwrap_or_default();
        let field = |name: &str| {
            request
                .body
                .split('&')
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                .map_or_default(decoded)
        };
        match path {
            "/.well-known/oauth-protected-resource/mcp" => ok(json!({
                "resource": format!("{at}/mcp"),
                "authorization_servers": [at],
                "scopes_supported": ["read"],
            })),
            "/.well-known/oauth-authorization-server" => ok(json!({
                "issuer": at,
                "authorization_endpoint": format!("{at}/authorize"),
                "token_endpoint": format!("{at}/token"),
                "registration_endpoint": format!("{at}/register"),
                "revocation_endpoint": format!("{at}/revoke"),
                "response_types_supported": ["code"],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["none"],
                "authorization_response_iss_parameter_supported": true,
            })),
            "/register" => (
                "201 Created".into(),
                json.clone(),
                r#"{"client_id":"c1"}"#.into(),
            ),
            "/token" => {
                let renewing = field("grant_type") == "refresh_token";
                let right = if renewing {
                    !app.gone && field("refresh_token") == format!("r{}", app.issued)
                } else {
                    field("code") == "the-code" && !field("code_verifier").is_empty()
                };
                if !right {
                    let body = r#"{"error":"invalid_grant"}"#.to_owned();
                    return ("400 Bad Request".into(), json.clone(), body);
                }
                app.issued += 1;
                let n = app.issued;
                ok(
                    json!({"access_token": format!("a{n}"), "refresh_token": format!("r{n}"),
                    "token_type": "Bearer", "expires_in": 3600}),
                )
            }
            "/revoke" => {
                let token = field("token");
                app.revoked.push(token);
                ok(json!({}))
            }
            "/mcp" => {
                let wanted = format!("authorization: bearer a{}\r\n", app.issued);
                if app.issued == 0 || !request.headers.contains(&wanted) {
                    let challenge = format!(
                        "WWW-Authenticate: Bearer resource_metadata=\
                         \"{at}/.well-known/oauth-protected-resource/mcp\"\r\n"
                    );
                    return ("401 Unauthorized".into(), challenge, String::new());
                }
                let said: Value = serde_json::from_str(&request.body).unwrap_or_default();
                ok(json!({"jsonrpc": "2.0", "id": said["id"],
                    "result": {"protocolVersion": "2025-06-18"}}))
            }
            _ => ("404 Not Found".into(), json.clone(), String::new()),
        }
    }

    /// An app with its own sign-in: an MCP server that wants a token, and the documents and endpoints of OAuth.
    pub fn app() -> StandIn {
        let app: Arc<Mutex<App>> = Arc::default();
        let state = Arc::clone(&app);
        let address: Arc<Mutex<String>> = Arc::default();
        let own = Arc::clone(&address);
        let (at, asked) = stand_in(move |request| {
            let at = own.lock().expect("address").clone();
            answer(&mut state.lock().expect("app"), &at, request)
        });
        address.lock().expect("address").clone_from(&at);
        (at, app, asked)
    }

    /// Come back from the sign-in page of `authorization` as a browser would, with `code` and what `change` makes of
    /// the rest, and give the page that was shown.
    pub fn browser(authorization: &str, change: &str) -> String {
        let value = |name: &str| {
            authorization
                .split(['?', '&'])
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                .map_or_default(decoded)
        };
        let redirect = value("redirect_uri");
        let at = redirect
            .trim_start_matches("http://")
            .trim_end_matches("/callback")
            .to_owned();
        let issuer = authorization.split("/authorize").next().unwrap_or_default();
        let state = value("state");
        let query = change
            .replace("STATE", &state)
            .replace("ISSUER", &encoded(issuer));
        let mut stream = TcpStream::connect(at).expect("listening");
        write!(stream, "GET /callback?{query} HTTP/1.1\r\nHost: x\r\n\r\n").expect("sent");
        let mut shown = String::new();
        let _ = stream.read_to_string(&mut shown);
        shown
    }

    fn store(name: &str) -> (Store, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("orcxide-oauth-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let store = Store {
            home: root.join("home"),
            secrets: keyring(&root),
            curl: ["curl", "--noproxy", "*"].map(str::to_owned).to_vec(),
        };
        (store, root)
    }

    fn signed_in(store: &Store, at: &str) -> Result<(), Failure> {
        let url = format!("{at}/mcp");
        if crate::bot_tools::read(&store.home)
            .expect("read")
            .is_empty()
        {
            let source = bot_tools_source(&url);
            crate::bot_tool_paste::add(&store.home, &source, None, &[], true).expect("added");
        }
        let attempt = store.begin("app", &url)?;
        let authorization = attempt.authorization.clone();
        let back = thread::spawn(move || {
            browser(&authorization, "code=stray&state=other");
            browser(&authorization, "code=the-code&state=STATE&iss=ISSUER")
        });
        let outcome = attempt.wait(&AtomicBool::new(false));
        let shown = back.join().expect("came back");
        assert_eq!(shown.contains("Signed in"), outcome.is_ok(), "{shown}");
        outcome
    }

    fn bot_tools_source(url: &str) -> String {
        format!(r#"{{"app":{{"url":"{url}"}}}}"#)
    }

    #[test]
    fn a_tool_is_signed_in_to_renewed_and_signed_out() {
        let (store, root) = store("flow");
        let (at, app, asked) = app();
        signed_in(&store, &at).expect("signed in");
        let status = || crate::bot_tools::sign_ins(&store.home).get("app").copied();
        assert_eq!(status(), Some(Status::SignedIn));
        let file = fs::read_to_string(store.home.join(".orcxide/bot-tools.json")).expect("file");
        assert!(!file.contains("a1") && !file.contains("r1"), "{file}");
        let registered = asked.lock().expect("asked").clone();
        let registration = registered.iter().find(|one| one.line.contains("/register"));
        let registration = &registration.expect("registered").body;
        assert!(
            registration.contains("\"client_name\":\"orcxide\""),
            "{registration}"
        );

        assert_eq!(store.access_token("app", None).as_deref(), Some("a1"));
        // The app refuses it: it is renewed once, whoever else asks with the old one gets the new one.
        assert_eq!(store.access_token("app", Some("a1")).as_deref(), Some("a2"));
        assert_eq!(store.access_token("app", Some("a1")).as_deref(), Some("a2"));

        store.sign_out("app").expect("signed out");
        assert_eq!(store.access_token("app", None), None);
        assert_eq!(app.lock().expect("app").revoked, ["r2", "a2"]);

        // An app that no longer takes the grant ends the sign-in.
        signed_in(&store, &at).ok();
        let issued = app.lock().expect("app").issued;
        assert_eq!(issued, 3);
        app.lock().expect("app").gone = true;
        assert_eq!(store.access_token("app", Some("a3")), None);
        assert_eq!(status(), Some(Status::Lost));

        store.forget("app").expect("forgotten");
        assert!(store.record("app").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_sign_in_without_a_keyring_stops_before_the_browser() {
        let (mut store, root) = store("none");
        let (at, ..) = app();
        store.secrets.secret_tool = root.join("nothing");
        let url = format!("{at}/mcp");
        assert_eq!(store.begin("app", &url).err(), Some(Failure::NoKeyring));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_return_is_taken_only_from_its_own_sign_in() {
        let own = |target: &str| returned(&format!("GET {target} HTTP/1.1"), "s").is_some();
        assert!(own("/callback?code=c&state=s"));
        assert!(own("/callback?error=access_denied&state=s"));
        for stray in [
            "/callback?code=c&state=t",
            "/callback?state=s",
            "/callback?code=c&error=e&state=s",
            "/callback?code=c&code=d&state=s",
            "/other?code=c&state=s",
        ] {
            assert!(!own(stray), "{stray}");
        }
    }

    #[test]
    fn only_the_public_internet_is_public() {
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!public(private.parse().expect("an address")), "{private}");
        }
        for open in ["1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
            assert!(public(open.parse().expect("an address")), "{open}");
        }
        let curl = ["curl"];
        let net = Net {
            curl: &curl,
            resource: Address::read("https://93.184.216.34/mcp").expect("public"),
        };
        let inside = Address::read("https://10.0.0.1/token").expect("private");
        assert_eq!(
            net.check(&inside),
            Err(Failure::PrivateServer("https://10.0.0.1".to_owned()))
        );
        let plain = Address::read("http://93.184.216.34/token").expect("plain");
        assert_eq!(net.check(&plain), Err(Failure::Unsupported));
    }
}
