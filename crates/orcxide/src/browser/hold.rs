//! A process that stays connected to one tab, for what a page is told or heard only for as long as that connection
//! lasts: the capture of the console and the requests, and interception. `orcxide browser` starts it, tells it what to
//! hold through a file of the profile, and reads what it heard from another. It listens on no port: it ends when there
//! is nothing left to hold, or the tab is gone.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6, what is captured and held:
//! `src/main/browser/agent-browser/commands/agent-browser-network-commands.ts` and
//! `src/shared/browser/runtime/runtime-browser-contracts.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use orcxide_core::SecretTools;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tungstenite::{Error, Message};

use super::Session;
use crate::i18n::{tr, trf};

/// What orcxide runs itself with to hold a tab.
pub const COMMAND: &str = "browser-hold";

/// The directory of the profile that has the files of the holders.
const DIRECTORY: &str = "orcxide-hold";

/// How often what is to be held is looked at.
const TICK: Duration = Duration::from_millis(100);

/// How long a holder is waited for, to take up what it is told.
const PATIENCE: Duration = Duration::from_secs(10);

/// As many entries of each kind are kept.
const MOST: usize = 1000;

/// A text of the console is cut here.
const LONGEST: usize = 2000;

/// What is to be held.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Held {
    /// Counts the changes, for the one who made one to know when it was taken up.
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub capture: bool,
    /// The patterns of the requests that wait; none when none does.
    #[serde(default)]
    pub intercept: Option<Vec<String>>,
    #[serde(default)]
    pub viewport: Option<Viewport>,
    /// The latitude, the longitude and the accuracy.
    #[serde(default)]
    pub geolocation: Option<(f64, f64, f64)>,
    #[serde(default)]
    pub offline: bool,
    /// The keyring has the extra headers of this number of changes.
    #[serde(default)]
    pub headers: Option<u64>,
    /// The user of HTTP authentication; the keyring has the password. With the change that set it.
    #[serde(default)]
    pub credentials: Option<(String, u64)>,
    /// What the page takes the preferences for: the color scheme and reduced motion.
    #[serde(default)]
    pub media: Option<(String, String)>,
    /// How the dialog that is open is to be answered: the change, whether it is accepted, and what a prompt gets.
    #[serde(default)]
    pub answer: Option<(u64, bool, Option<String>)>,
}

/// The screen a page is shown as.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub mobile: bool,
}

impl Eq for Viewport {}

/// What the keyring has of a tab: `headers` or `password`.
pub fn secret_of<'a>(tab: &'a str, kind: &'a str) -> [(&'static str, &'a OsStr); 3] {
    [
        ("application", OsStr::new("orcxide")),
        ("browser-tab", OsStr::new(tab)),
        ("kind", OsStr::new(kind)),
    ]
}

/// How the holder reads what the keyring has of its tab.
type Secrets<'a> = &'a dyn Fn(&str) -> Result<String, String>;

impl Held {
    const fn idle(&self) -> bool {
        !self.capture
            && self.intercept.is_none()
            && self.viewport.is_none()
            && self.geolocation.is_none()
            && !self.offline
            && self.headers.is_none()
            && self.credentials.is_none()
            && self.media.is_none()
    }

    /// Whether the domain of the requests has to be on.
    const fn hears_requests(&self) -> bool {
        self.capture || self.offline || self.headers.is_some()
    }

    /// The patterns that requests are stopped for: all of them while a password may be asked for.
    fn stopped(&self) -> Option<Vec<String>> {
        if self.credentials.is_some() {
            return Some(vec!["*".to_owned()]);
        }
        self.intercept.clone()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
    pub timestamp: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkEntry {
    #[serde(skip)]
    id: String,
    pub url: String,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u64>,
    #[serde(rename = "mimeType", skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// When it was sent, in milliseconds since 1970.
    pub timestamp: f64,
}

/// A request that waits. What signs in is not written down.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Paused {
    pub id: String,
    pub url: String,
    pub method: String,
    pub headers: serde_json::Map<String, Value>,
    #[serde(rename = "resourceType")]
    pub resource_type: String,
}

/// What a holder heard.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Heard {
    /// The change that was taken up last.
    pub generation: u64,
    pub console: VecDeque<ConsoleEntry>,
    pub network: VecDeque<NetworkEntry>,
    pub paused: Vec<Paused>,
    /// The dialog that is open. Only one that opened while the holder was there can be answered.
    pub dialog: Option<String>,
    /// Entries were let go of, to keep no more than so many.
    pub console_dropped: bool,
    pub network_dropped: bool,
}

/// The files of the holder of one tab.
pub struct Files {
    directory: PathBuf,
    tab: String,
}

impl Files {
    pub fn of(profile: &Path, tab: &str) -> Result<Self, String> {
        // The name goes into a path.
        if tab.is_empty() || !tab.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(trf("`{}` is not the id of a tab", &[tab]));
        }
        let directory = profile.join(DIRECTORY);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            directory,
            tab: tab.to_owned(),
        })
    }

    fn at(&self, kind: &str) -> PathBuf {
        self.directory.join(format!("{}.{kind}", self.tab))
    }

    pub fn held(&self) -> Held {
        read(&self.at("held.json"))
    }

    pub fn heard(&self) -> Heard {
        read(&self.at("heard.json"))
    }

    /// The lock that the holder has for as long as it runs; nothing while another has it.
    fn lock(&self) -> Result<Option<File>, String> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.at("lock"))
            .map_err(|error| error.to_string())?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.to_string()),
        }
    }

    pub fn running(&self) -> Result<bool, String> {
        Ok(self.lock()?.is_none())
    }

    /// Change what is held with `change`, and wait until the holder has taken it up; `start` runs one when none does.
    pub fn tell(
        &self,
        change: impl FnOnce(&mut Held),
        start: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let running = self.running()?;
        // What a holder that is gone held went with it.
        let mut held = if running {
            self.held()
        } else {
            Held {
                generation: self.heard().generation,
                ..Held::default()
            }
        };
        let before = held.clone();
        change(&mut held);
        if !running && held.idle() {
            return write(&self.at("held.json"), &held);
        }
        held.generation = before.generation + 1;
        write(&self.at("held.json"), &held)?;
        if !running {
            start()?;
        }
        let until = Instant::now() + PATIENCE;
        while self.heard().generation < held.generation {
            if Instant::now() > until {
                return Err(tr("the tab did not take it up in time").to_owned());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}

/// What is held of `tab` now; nothing without a holder.
pub fn held_of(profile: &Path, tab: &str) -> Held {
    if !profile.join(DIRECTORY).is_dir() {
        return Held::default();
    }
    match Files::of(profile, tab) {
        Ok(files) if files.running().unwrap_or_default() => files.held(),
        _ => Held::default(),
    }
}

fn read<T: Default + for<'a> Deserialize<'a>>(file: &Path) -> T {
    let bytes = fs::read(file).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Write the whole of it at once, for who reads never to see a half.
fn write<T: Serialize>(file: &Path, value: &T) -> Result<(), String> {
    let next = file.with_extension("next");
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&next)
        .and_then(|mut open| open.write_all(&bytes))
        .and_then(|()| fs::rename(&next, file))
        .map_err(|error| format!("{}: {error}", file.display()))
}

/// Run a holder of `tab` on its own, which outlives who started it.
pub fn start(profile: &Path, tab: &str) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    Command::new(program)
        .arg(COMMAND)
        .arg(profile)
        .arg(tab)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|error| error.to_string())
}

/// `orcxide browser-hold <profile> <tab>`.
pub fn command(mut words: impl Iterator<Item = String>) -> ExitCode {
    let (Some(profile), Some(tab)) = (words.next(), words.next()) else {
        return ExitCode::FAILURE;
    };
    match hold(Path::new(&profile), &tab) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("orcxide: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Hold what the files say for `tab`, until there is nothing to hold or the tab is gone.
pub fn hold(profile: &Path, tab: &str) -> Result<(), String> {
    let keyring = SecretTools::default();
    let read = |kind: &str| keyring.lookup_entry(&secret_of(tab, kind));
    let held = hold_with(profile, tab, &read);
    // What was given for the tab goes with its holder. Without a keyring there is nothing to take out.
    for kind in ["headers", "password"] {
        let _ = keyring.clear_entry(&secret_of(tab, kind));
    }
    held
}

fn hold_with(profile: &Path, tab: &str, secrets: Secrets<'_>) -> Result<(), String> {
    let files = Files::of(profile, tab)?;
    // One that was started a moment before holds it already.
    let Some(_lock) = files.lock()? else {
        return Ok(());
    };
    let mut session = Session::connect(profile)?;
    session.listen(tab)?;
    let mut held = Held::default();
    let mut heard = Heard {
        generation: files.heard().generation,
        ..Heard::default()
    };
    session.timeout(TICK)?;
    let mut looked = None::<Instant>;
    let mut changed = false;
    let mut secret = Signing::default();
    loop {
        if looked.is_none_or(|at| at.elapsed() >= TICK) {
            looked = Some(Instant::now());
            let wanted = files.held();
            if wanted.generation > heard.generation {
                apply(
                    &mut session,
                    &held,
                    &wanted,
                    &mut heard,
                    secrets,
                    &mut secret,
                )?;
                held = wanted;
                heard.generation = held.generation;
                changed = true;
            }
            if changed {
                write(&files.at("heard.json"), &heard)?;
                changed = false;
            }
            // Only what was told counts: at the start nothing is held yet.
            if held.generation > 0 && held.idle() {
                return Ok(());
            }
        }
        let said: Value = match session.socket.read() {
            Ok(Message::Text(text)) => serde_json::from_str(&text).unwrap_or_default(),
            Ok(_) => continue,
            Err(Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(_) => break,
        };
        match said["method"].as_str() {
            Some("Target.detachedFromTarget" | "Inspector.targetCrashed") => break,
            Some("Fetch.authRequired") => secret.answer(&mut session, &held, &said["params"])?,
            Some("Fetch.requestPaused") if !waits(&held, &said["params"]) => {
                let request = json!({ "requestId": said["params"]["requestId"] });
                session.send("Fetch.continueRequest", &request)?;
            }
            Some(method) => changed |= hear(&mut heard, &held, method, &said["params"]),
            None => {}
        }
    }
    // The tab is gone: what was heard of it stays to be read.
    heard.paused.clear();
    heard.dialog = None;
    write(&files.at("heard.json"), &heard)
}

/// The password of HTTP authentication, and what it was given to already.
#[derive(Default)]
struct Signing {
    password: String,
    answered: HashSet<String>,
}

impl Signing {
    /// Give the password to a server that asks for it, once for each request: asked again, it was wrong.
    fn answer(&mut self, session: &mut Session, held: &Held, params: &Value) -> Result<(), String> {
        let id = params["requestId"].as_str().unwrap_or_default();
        let answer = match &held.credentials {
            Some((user, _)) if self.answered.insert(id.to_owned()) => {
                json!({ "response": "ProvideCredentials", "username": user, "password": self.password })
            }
            Some(_) => json!({ "response": "CancelAuth" }),
            // It is another's to answer: the window asks.
            None => json!({ "response": "Default" }),
        };
        let params = json!({ "requestId": id, "authChallengeResponse": answer });
        session.send("Fetch.continueWithAuth", &params)
    }
}

/// Whether the request that is stopped is one that is to wait.
fn waits(held: &Held, params: &Value) -> bool {
    let url = params["request"]["url"].as_str().unwrap_or_default();
    held.intercept
        .as_ref()
        .is_some_and(|patterns| patterns.iter().any(|pattern| matches(pattern, url)))
}

/// Whether `text` is of the pattern, where `*` stands for anything and `?` for one sign, as the browser reads it.
fn matches(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut at, mut of) = (0, 0);
    // Where to go back to when what follows a `*` does not fit.
    let mut star = None;
    while of < text.len() {
        if pattern.get(at) == Some(&'*') {
            star = Some((at, of));
            at += 1;
        } else if pattern.get(at).is_some_and(|c| *c == '?' || *c == text[of]) {
            at += 1;
            of += 1;
        } else if let Some((back, from)) = star {
            star = Some((back, from + 1));
            at = back + 1;
            of = from + 1;
        } else {
            return false;
        }
    }
    pattern[at..].iter().all(|c| *c == '*')
}

/// Tell the page what changed between `before` and `after`.
fn apply(
    session: &mut Session,
    before: &Held,
    after: &Held,
    heard: &mut Heard,
    secrets: Secrets<'_>,
    signing: &mut Signing,
) -> Result<(), String> {
    if after.hears_requests() && !before.hears_requests() {
        session.send("Network.enable", &json!({}))?;
    }
    if after.capture != before.capture {
        // A capture that starts has nothing of the one before.
        if after.capture {
            heard.console.clear();
            heard.network.clear();
            heard.console_dropped = false;
            heard.network_dropped = false;
        }
        for domain in ["Runtime", "Log"] {
            let enable = if after.capture { "enable" } else { "disable" };
            session.send(&format!("{domain}.{enable}"), &json!({}))?;
        }
    }
    if after.headers != before.headers {
        let headers = match after.headers {
            Some(_) => {
                serde_json::from_str(&secrets("headers")?).map_err(|error| error.to_string())?
            }
            None => json!({}),
        };
        session.send(
            "Network.setExtraHTTPHeaders",
            &json!({ "headers": headers }),
        )?;
    }
    if after.offline != before.offline {
        session.send(
            "Network.emulateNetworkConditions",
            &json!({ "offline": after.offline, "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1 }),
        )?;
    }
    if !after.hears_requests() && before.hears_requests() {
        session.send("Network.disable", &json!({}))?;
    }
    if after.credentials != before.credentials && after.credentials.is_some() {
        signing.password = secrets("password")?;
        signing.answered.clear();
    }
    if after.stopped() != before.stopped() || after.credentials != before.credentials {
        heard.paused.clear();
        match after.stopped() {
            Some(patterns) => {
                let patterns: Vec<Value> = patterns
                    .iter()
                    .map(|pattern| json!({ "urlPattern": pattern }))
                    .collect();
                session.send(
                    "Fetch.enable",
                    &json!({ "patterns": patterns, "handleAuthRequests": after.credentials.is_some() }),
                )?;
            }
            // What waits goes on.
            None => session.send("Fetch.disable", &json!({}))?,
        }
    }
    if after.answer != before.answer
        && let Some((_, accept, text)) = &after.answer
    {
        let mut answer = json!({ "accept": accept });
        if let Some(text) = text {
            answer["promptText"] = json!(text);
        }
        session.send("Page.handleJavaScriptDialog", &answer)?;
    }
    emulate(session, before, after)
}

/// [`apply`] for what the page is shown as.
fn emulate(session: &mut Session, before: &Held, after: &Held) -> Result<(), String> {
    if after.viewport != before.viewport {
        match &after.viewport {
            Some(viewport) => {
                session.send(
                    "Emulation.setDeviceMetricsOverride",
                    &json!({ "width": viewport.width, "height": viewport.height,
                        "deviceScaleFactor": viewport.scale, "mobile": viewport.mobile }),
                )?;
            }
            None => session.send("Emulation.clearDeviceMetricsOverride", &json!({}))?,
        }
        let mobile = after
            .viewport
            .as_ref()
            .is_some_and(|viewport| viewport.mobile);
        let was = before
            .viewport
            .as_ref()
            .is_some_and(|viewport| viewport.mobile);
        if mobile != was {
            session.touch(mobile)?;
            session.identity(mobile)?;
        }
    }
    if after.geolocation != before.geolocation {
        match after.geolocation {
            Some((latitude, longitude, accuracy)) => {
                // Without it the page is refused before it learns the position that was made up. The browser may
                // not know the permission; the position is told all the same.
                let grant = json!({ "permissions": ["geolocation"] });
                let _ = session.of_browser("Browser.grantPermissions", &grant);
                session.send(
                    "Emulation.setGeolocationOverride",
                    &json!({ "latitude": latitude, "longitude": longitude, "accuracy": accuracy }),
                )?;
            }
            None => session.send("Emulation.clearGeolocationOverride", &json!({}))?,
        }
    }
    if after.media != before.media {
        let (scheme, motion) = after.media.clone().unwrap_or_default();
        session.send(
            "Emulation.setEmulatedMedia",
            &json!({ "features": [
                { "name": "prefers-color-scheme", "value": scheme },
                { "name": "prefers-reduced-motion", "value": motion },
            ] }),
        )?;
    }
    Ok(())
}

fn push<T>(entries: &mut VecDeque<T>, entry: T, dropped: &mut bool) {
    entries.push_back(entry);
    while entries.len() > MOST {
        entries.pop_front();
        *dropped = true;
    }
}

fn cut(text: &str) -> String {
    text.chars().take(LONGEST).collect()
}

/// An argument of `console.log` as the console of a browser says it.
fn argument(value: &Value) -> String {
    match &value["value"] {
        Value::String(text) => text.clone(),
        Value::Null => value["description"]
            .as_str()
            .or_else(|| value["type"].as_str())
            .unwrap_or("null")
            .to_owned(),
        other => other.to_string(),
    }
}

/// Note what the page said. Whether anything was noted.
fn hear(heard: &mut Heard, held: &Held, method: &str, params: &Value) -> bool {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let dropped = &mut heard.console_dropped;
    match method {
        "Runtime.consoleAPICalled" if held.capture => {
            let said: Vec<String> = params["args"]
                .as_array()
                .into_iter()
                .flatten()
                .map(argument)
                .collect();
            let frame = &params["stackTrace"]["callFrames"][0];
            let entry = ConsoleEntry {
                level: text(&params["type"]),
                text: cut(&said.join(" ")),
                timestamp: params["timestamp"].as_f64().unwrap_or_default(),
                url: frame["url"].as_str().map(str::to_owned),
                line: frame["lineNumber"].as_u64(),
            };
            push(&mut heard.console, entry, dropped);
        }
        "Runtime.exceptionThrown" if held.capture => {
            let details = &params["exceptionDetails"];
            let said = details["exception"]["description"]
                .as_str()
                .or_else(|| details["text"].as_str());
            let entry = ConsoleEntry {
                level: "error".to_owned(),
                text: cut(said.unwrap_or_default()),
                timestamp: params["timestamp"].as_f64().unwrap_or_default(),
                url: details["url"].as_str().map(str::to_owned),
                line: details["lineNumber"].as_u64(),
            };
            push(&mut heard.console, entry, dropped);
        }
        "Log.entryAdded" if held.capture => {
            let said = &params["entry"];
            let entry = ConsoleEntry {
                level: text(&said["level"]),
                text: cut(said["text"].as_str().unwrap_or_default()),
                timestamp: said["timestamp"].as_f64().unwrap_or_default(),
                url: said["url"].as_str().map(str::to_owned),
                line: said["lineNumber"].as_u64(),
            };
            push(&mut heard.console, entry, dropped);
        }
        "Network.requestWillBeSent" if held.capture => {
            let entry = NetworkEntry {
                id: text(&params["requestId"]),
                url: cut(params["request"]["url"].as_str().unwrap_or_default()),
                method: text(&params["request"]["method"]),
                status: None,
                mime_type: None,
                size: None,
                timestamp: (params["wallTime"].as_f64().unwrap_or_default() * 1000.0).floor(),
            };
            push(&mut heard.network, entry, &mut heard.network_dropped);
        }
        "Network.responseReceived" | "Network.loadingFinished" if held.capture => {
            let id = params["requestId"].as_str().unwrap_or_default();
            let Some(entry) = heard.network.iter_mut().rev().find(|entry| entry.id == id) else {
                return false;
            };
            if method == "Network.responseReceived" {
                entry.status = params["response"]["status"].as_u64();
                entry.mime_type = params["response"]["mimeType"].as_str().map(str::to_owned);
            } else {
                entry.size = params["encodedDataLength"].as_f64().map(whole);
            }
        }
        "Page.javascriptDialogOpening" => heard.dialog = Some(text(&params["message"])),
        "Page.javascriptDialogClosed" => heard.dialog = None,
        "Fetch.requestPaused" if held.intercept.is_some() => {
            let request = &params["request"];
            let mut headers = request["headers"].as_object().cloned().unwrap_or_default();
            for (name, value) in &mut headers {
                let name = name.to_ascii_lowercase();
                if ["authorization", "cookie", "proxy-authorization"].contains(&name.as_str()) {
                    *value = json!("<redacted>");
                }
            }
            heard.paused.push(Paused {
                id: text(&params["requestId"]),
                url: cut(request["url"].as_str().unwrap_or_default()),
                method: text(&request["method"]),
                headers,
                resource_type: text(&params["resourceType"]),
            });
            if heard.paused.len() > MOST {
                heard.paused.remove(0);
            }
        }
        _ => return false,
    }
    true
}

/// A length, which the browser says as a number with a point.
fn whole(length: f64) -> u64 {
    format!("{:.0}", length.max(0.0))
        .parse()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// A browser with one tab that says `events` once the capture is on, and notes what it was told.
    fn browser(name: &str, events: Vec<Value>) -> (PathBuf, std::thread::JoinHandle<Vec<String>>) {
        let profile =
            std::env::temp_dir().join(format!("orcxide-hold-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        fs::create_dir_all(&profile).expect("directory");
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        fs::write(profile.join("DevToolsActivePort"), format!("{port}\n/x\n")).expect("write");
        let browser = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("handshake");
            let mut told = Vec::new();
            while let Ok(message) = socket.read() {
                let Ok(request) =
                    serde_json::from_str::<Value>(message.to_text().unwrap_or_default())
                else {
                    break;
                };
                let method = request["method"].as_str().unwrap_or_default().to_owned();
                let answer = json!({ "id": request["id"], "result": { "sessionId": "s" } });
                let _ = socket.send(Message::text(answer.to_string()));
                if method == "Network.enable" || method == "Fetch.enable" {
                    for event in &events {
                        let _ = socket.send(Message::text(event.to_string()));
                    }
                }
                told.push(method);
            }
            told
        });
        (profile, browser)
    }

    fn until(files: &Files, done: impl Fn(&Heard) -> bool) -> Heard {
        let started = Instant::now();
        loop {
            let heard = files.heard();
            if done(&heard) || started.elapsed() > PATIENCE {
                return heard;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn what_a_page_says_is_kept_while_captured_and_the_holder_ends_with_nothing_to_hold() {
        let events = vec![
            json!({ "method": "Runtime.consoleAPICalled", "params": { "type": "log", "timestamp": 5.0,
                "args": [{ "type": "string", "value": "hello" }, { "type": "number", "value": 2 }] } }),
            json!({ "method": "Network.requestWillBeSent", "params": { "requestId": "1", "wallTime": 2.0,
                "request": { "url": "https://example.com/a", "method": "GET" } } }),
            json!({ "method": "Network.responseReceived", "params": { "requestId": "1",
                "response": { "status": 404, "mimeType": "text/html" } } }),
        ];
        let (profile, browser) = browser("capture", events);
        let files = Files::of(&profile, "T1").expect("files");
        let holder = std::cell::Cell::new(None);
        let start = || {
            let profile = profile.clone();
            holder.set(Some(std::thread::spawn(move || {
                hold_with(&profile, "T1", &|_| Err("no keyring in a test".to_owned()))
            })));
            Ok(())
        };
        files
            .tell(|held| held.capture = true, start)
            .expect("start");
        let heard = until(&files, |heard| {
            heard
                .network
                .front()
                .is_some_and(|entry| entry.status.is_some())
        });
        assert_eq!(heard.console[0].text, "hello 2");
        assert_eq!(heard.network[0].status, Some(404));
        files
            .tell(|held| held.capture = false, start)
            .expect("stop");
        let holder = holder.take().expect("one was started");
        holder.join().expect("the thread").expect("held");
        assert!(!files.running().expect("lock"));
        // What was captured stays to be read.
        assert_eq!(files.heard().console.len(), 1);
        let told = browser.join().expect("the stand-in");
        assert!(told.iter().any(|method| method == "Network.disable"));
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_request_that_waits_is_listed_without_what_signs_in() {
        let mut heard = Heard::default();
        let held = Held {
            intercept: Some(vec!["*".to_owned()]),
            ..Held::default()
        };
        let params = json!({ "requestId": "r", "resourceType": "XHR", "request": { "url": "https://example.com/",
            "method": "POST", "headers": { "Authorization": "Bearer abc", "Accept": "*/*" } } });
        assert!(hear(&mut heard, &held, "Fetch.requestPaused", &params));
        assert_eq!(heard.paused[0].headers["Authorization"], "<redacted>");
        assert_eq!(heard.paused[0].headers["Accept"], "*/*");
    }

    /// Serves one page at every path, on this computer, for as long as the test runs.
    fn site() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = format!("http://{}/", listener.local_addr().expect("address"));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut asked = [0; 4096];
                let _ = std::io::Read::read(&mut stream, &mut asked);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>hi</p>");
            }
        });
        address
    }

    #[test]
    #[ignore = "starts the browser of this computer"]
    fn a_real_browser_is_heard_and_intercepted() {
        let program = std::env::var("ORCXIDE_CHROMIUM").unwrap_or_else(|_| "chromium".into());
        let profile =
            std::env::temp_dir().join(format!("orcxide-hold-real-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        let address = site();
        let mut browser = Command::new(program)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--remote-debugging-port=0",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(&address)
            .stderr(Stdio::null())
            .spawn()
            .expect("start");
        for _ in 0..600 {
            if profile.join("DevToolsActivePort").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let heard = (|| -> Result<(Heard, Heard), String> {
            let mut session = Session::connect(&profile)?;
            session.attach()?;
            let tab = session.shown();
            let files = Files::of(&profile, &tab)?;
            let start = || {
                let (profile, tab) = (profile.clone(), tab.clone());
                std::thread::spawn(move || {
                    hold_with(&profile, &tab, &|_| Ok("{\"x-test\":\"1\"}".to_owned()))
                });
                Ok(())
            };
            files.tell(|held| held.capture = true, start)?;
            session.evaluate(&format!("console.log('said', 1); fetch('{address}a')"))?;
            let captured = until(&files, |heard| {
                !heard.console.is_empty()
                    && heard.network.iter().any(|entry| entry.status.is_some())
            });
            files.tell(|held| held.intercept = Some(vec!["*/b".to_owned()]), start)?;
            session.evaluate(&format!("fetch('{address}b'); 1"))?;
            let paused = until(&files, |heard| !heard.paused.is_empty());
            files.tell(
                |held| {
                    held.intercept = None;
                    held.viewport = Some(Viewport {
                        width: 321,
                        height: 654,
                        scale: 1.,
                        mobile: false,
                    });
                    held.media = Some(("dark".to_owned(), String::new()));
                },
                start,
            )?;
            let mut other = Session::connect(&profile)?;
            other.attach_quietly(&tab)?;
            let shown = other.evaluate(
                "[innerWidth, matchMedia('(prefers-color-scheme: dark)').matches].join()",
            )?;
            // The holder, which was there when the dialog opened, answers it.
            session.evaluate("setTimeout(() => { window.said = confirm('sure?') }, 0); 1")?;
            let asked = until(&files, |heard| heard.dialog.is_some());
            files.tell(|held| held.answer = Some((1, true, None)), start)?;
            until(&files, |heard| heard.dialog.is_none());
            let said = other.evaluate("window.said")?;
            let mut downloads = Session::connect(&profile)?;
            downloads.call(
                "Browser.setDownloadBehavior",
                &json!({"behavior": "allowAndName", "downloadPath": &profile, "eventsEnabled": true}),
            )?;
            other.evaluate(
                "const a = document.createElement('a'); a.href = 'data:text/plain,got'; a.download = 'x'; \
                 document.body.append(a); a.click(); 1",
            )?;
            let guid = downloads.download(Instant::now() + PATIENCE)?;
            let got = fs::read_to_string(profile.join(guid)).unwrap_or_default();
            files.tell(
                |held| {
                    *held = Held {
                        generation: held.generation,
                        ..Held::default()
                    };
                },
                start,
            )?;
            assert_eq!(shown, "321,true");
            assert_eq!(asked.dialog.as_deref(), Some("sure?"));
            assert_eq!(said, true);
            assert_eq!(got, "got");
            Ok((captured, paused))
        })();
        let _ = browser.kill();
        let _ = browser.wait();
        std::thread::sleep(Duration::from_millis(500));
        let _ = fs::remove_dir_all(&profile);
        let (captured, paused) = heard.expect("the browser");
        assert_eq!(captured.console[0].text, "said 1");
        assert_eq!(captured.network[0].status, Some(200));
        assert!(paused.paused[0].url.ends_with("/b"));
    }

    #[test]
    fn a_pattern_stands_for_what_the_browser_takes_it_for() {
        assert!(matches("*", "https://example.com/"));
        assert!(matches("*/api/*", "https://example.com/api/a"));
        assert!(matches("*.png", "https://example.com/a.png"));
        assert!(matches("https://example.com/?", "https://example.com/a"));
        assert!(!matches("*.png", "https://example.com/a.png?x"));
        assert!(!matches("*/b", "https://example.com/a"));
    }

    #[test]
    fn the_name_of_a_tab_cannot_leave_the_directory() {
        assert!(Files::of(Path::new("/nonexistent"), "../x").is_err());
    }
}
