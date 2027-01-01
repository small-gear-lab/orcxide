//! A process that stays connected to one tab, for what a page is told or heard only for as long as that connection
//! lasts: the capture of the console and the requests, and interception. `orcxide browser` starts it, tells it what to
//! hold through a file of the profile, and reads what it heard from another. It listens on no port: it ends when there
//! is nothing left to hold, or the tab is gone.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6, what is captured and held:
//! `src/main/browser/agent-browser/commands/agent-browser-network-commands.ts` and
//! `src/shared/browser/runtime/runtime-browser-contracts.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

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
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// Counts the changes, for the one who made one to know when it was taken up.
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub capture: bool,
    /// The patterns of the requests that wait; none when none does.
    #[serde(default)]
    pub intercept: Option<Vec<String>>,
}

impl Held {
    const fn idle(&self) -> bool {
        !self.capture && self.intercept.is_none()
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
    loop {
        if looked.is_none_or(|at| at.elapsed() >= TICK) {
            looked = Some(Instant::now());
            let wanted = files.held();
            if wanted.generation > heard.generation {
                apply(&mut session, &held, &wanted, &mut heard)?;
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
            Some(method) => changed |= hear(&mut heard, &held, method, &said["params"]),
            None => {}
        }
    }
    // The tab is gone: what was heard of it stays to be read.
    heard.paused.clear();
    write(&files.at("heard.json"), &heard)
}

/// Tell the page what changed between `before` and `after`.
fn apply(
    session: &mut Session,
    before: &Held,
    after: &Held,
    heard: &mut Heard,
) -> Result<(), String> {
    if after.capture != before.capture {
        // A capture that starts has nothing of the one before.
        if after.capture {
            heard.console.clear();
            heard.network.clear();
            heard.console_dropped = false;
            heard.network_dropped = false;
        }
        for domain in ["Runtime", "Log", "Network"] {
            let enable = if after.capture { "enable" } else { "disable" };
            session.send(&format!("{domain}.{enable}"), &json!({}))?;
        }
    }
    if after.intercept != before.intercept {
        heard.paused.clear();
        match &after.intercept {
            Some(patterns) => {
                let patterns: Vec<Value> = patterns
                    .iter()
                    .map(|pattern| json!({ "urlPattern": pattern }))
                    .collect();
                session.send("Fetch.enable", &json!({ "patterns": patterns }))?;
            }
            // What waits goes on.
            None => session.send("Fetch.disable", &json!({}))?,
        }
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
            holder.set(Some(std::thread::spawn(move || hold(&profile, "T1"))));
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
                std::thread::spawn(move || hold(&profile, &tab));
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
                    held.capture = false;
                    held.intercept = None;
                },
                start,
            )?;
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
    fn the_name_of_a_tab_cannot_leave_the_directory() {
        assert!(Files::of(Path::new("/nonexistent"), "../x").is_err());
    }
}
