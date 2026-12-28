//! The connection that looks after the passwords of one tab. It puts `detector.js` into a world of its own in the
//! page, which the page's scripts cannot reach, follows its reports and the navigations, and fills a login that was
//! picked. The origin of a report is that of the document it came from, asked of that world: never one that the page
//! wrote. A fill is sent to that document alone, so that one that was left in the meantime cannot get it.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-guest-service.ts` and `browser-password-guest-payloads.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::{Error, Message};

use super::login::{Capture, Form, MAX_FORMS, Outcome, Tracker};
use super::origin::origin;
use crate::browser::Session;

const DETECTOR: &str = include_str!("detector.js");
/// The world of the page that the detector lives in, and the one way out of it.
const WORLD: &str = "orcxide-passwords";
const BINDING: &str = "orcxidePasswordReport";
/// How often what was asked is looked for, and time is noticed.
const TICK: Duration = Duration::from_millis(100);
const HELLO: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Username,
    Password,
    NewPassword,
}

/// A box in the pixels of the page.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The field of a sign-in form that has the keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The document it is in; a fill goes there and nowhere else.
    pub document: String,
    pub origin: String,
    pub token: String,
    pub role: Role,
    pub rect: Rect,
    /// The width of the page, to scale its pixels to those of the window.
    pub viewport_width: f64,
}

pub enum Event {
    Focused(Box<Field>),
    Blurred(String),
    /// The page was left, or another is being loaded.
    Left,
    Login(Outcome),
    /// The login `entry` was filled in.
    Filled(String),
}

/// What is to be filled into the form of a field.
struct Fill {
    document: String,
    token: String,
    entry: String,
    username: Option<String>,
    password: String,
}

// A password is never written where it could be read.
impl fmt::Debug for Fill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fill").finish_non_exhaustive()
    }
}

pub struct Watcher {
    fills: Sender<Fill>,
}

impl Watcher {
    pub fn watch(
        profile: &Path,
        tab: &str,
        events: async_channel::Sender<(String, Event)>,
    ) -> Result<Self, String> {
        let mut session = Session::connect(profile)?;
        session.timeout(HELLO)?;
        session.listen(tab)?;
        let frame = session.call("Page.getFrameTree", &json!({}))?;
        let frame = frame["frameTree"]["frame"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        session.call("Network.enable", &json!({}))?;
        session.timeout(TICK)?;
        let (fills, asked) = channel();
        let mut follower = Follower {
            session,
            tab: tab.to_owned(),
            frame,
            events,
            tracker: Tracker::default(),
            documents: BTreeMap::new(),
            current: None,
            waiting: BTreeMap::new(),
            queued: VecDeque::new(),
            by_page: false,
            loading: None,
        };
        // These come after the reading has started: the contexts that are there are told at once.
        follower.ask("Runtime.enable", &json!({}), Waiting::Nothing)?;
        follower.ask(
            "Runtime.addBinding",
            &json!({ "name": BINDING, "executionContextName": WORLD }),
            Waiting::Nothing,
        )?;
        follower.ask(
            "Page.addScriptToEvaluateOnNewDocument",
            &json!({ "source": DETECTOR, "worldName": WORLD, "runImmediately": true }),
            Waiting::Nothing,
        )?;
        std::thread::spawn(move || follower.follow(&asked));
        Ok(Self { fills })
    }

    pub fn fill(
        &self,
        document: String,
        token: String,
        entry: String,
        username: Option<String>,
        password: String,
    ) {
        // Without the thread there is no page to fill.
        let _ = self.fills.send(Fill {
            document,
            token,
            entry,
            username,
            password,
        });
    }
}

/// What an answer is awaited for.
enum Waiting {
    Nothing,
    /// The origin of the context with this number.
    Origin(u64, String),
    /// Whether the document was read already when the listening began.
    Ready(String),
    Filled(String),
}

/// A document of the page, by the context the detector has in it.
struct Document {
    unique: String,
    /// Unknown until the world said where it is.
    origin: Option<String>,
}

struct Follower {
    session: Session,
    tab: String,
    /// The frame of the page itself: what is in it is heard, and nothing of the frames in it.
    frame: String,
    events: async_channel::Sender<(String, Event)>,
    tracker: Tracker,
    documents: BTreeMap<u64, Document>,
    current: Option<u64>,
    waiting: BTreeMap<u64, Waiting>,
    /// Reports of a document whose origin is not yet known.
    queued: VecDeque<(u64, String)>,
    /// The page said that it navigates, and the request for it has not been seen.
    by_page: bool,
    /// The request of the document that is being loaded.
    loading: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Focused {
    field_token: String,
    role: Role,
    rect: Rect,
    viewport_width: f64,
}

#[derive(Deserialize)]
struct Forms {
    forms: Vec<Form>,
}

impl Follower {
    fn ask(&mut self, method: &str, params: &Value, waiting: Waiting) -> Result<(), String> {
        self.session.send(method, params)?;
        self.waiting.insert(self.session.last, waiting);
        Ok(())
    }

    fn evaluate(&mut self, document: &str, expression: &str, waiting: Waiting) {
        // A tab that is gone ends the reading.
        let _ = self.ask(
            "Runtime.evaluate",
            &json!({ "expression": expression, "uniqueContextId": document, "returnByValue": true }),
            waiting,
        );
    }

    fn tell(&self, event: Event) -> bool {
        self.events.send_blocking((self.tab.clone(), event)).is_ok()
    }

    fn outcome(&self, outcome: Option<Outcome>) -> bool {
        outcome.is_none_or(|outcome| self.tell(Event::Login(outcome)))
    }

    /// Have the detector of the current document look; it says the forms of a page that a login navigated to.
    fn enable(&mut self) {
        let Some(document) = self.current.and_then(|at| self.documents.get(&at)) else {
            return;
        };
        let unique = document.unique.clone();
        let report = self.tracker.wants_forms();
        self.evaluate(
            &unique,
            &format!("__orcxidePasswords.enable({{ reportPageForms: {report} }})"),
            Waiting::Nothing,
        );
    }

    fn follow(mut self, fills: &Receiver<Fill>) {
        loop {
            match fills.try_recv() {
                Ok(fill) => self.fill(fill),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => break,
            }
            let tick = self.tracker.tick(Instant::now());
            if !self.outcome(tick) {
                break;
            }
            let said: Value = match self.session.socket.read() {
                Ok(Message::Text(text)) => serde_json::from_str(&text).unwrap_or_default(),
                Ok(_) => continue,
                Err(Error::Io(error))
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    continue;
                }
                Err(_) => break,
            };
            if !self.heard(&said) {
                break;
            }
        }
    }

    fn fill(&mut self, fill: Fill) {
        let request = json!({
            "requestId": fill.entry,
            "fieldToken": fill.token,
            "username": fill.username,
            "password": fill.password,
        });
        self.evaluate(
            &fill.document,
            &format!("__orcxidePasswords.fill({request})"),
            Waiting::Filled(fill.entry),
        );
    }

    /// Whether to go on.
    fn heard(&mut self, said: &Value) -> bool {
        if let Some(id) = said["id"].as_u64() {
            return self.answered(id, &said["result"]);
        }
        let params = &said["params"];
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let own = params["frameId"].as_str() == Some(self.frame.as_str());
        match said["method"].as_str() {
            Some("Runtime.executionContextCreated") => {
                let context = &params["context"];
                let aux = &context["auxData"];
                if context["name"] == WORLD && aux["frameId"].as_str() == Some(&self.frame) {
                    let (Some(at), unique) = (context["id"].as_u64(), text(&context["uniqueId"]))
                    else {
                        return true;
                    };
                    self.documents.insert(
                        at,
                        Document {
                            unique: unique.clone(),
                            origin: None,
                        },
                    );
                    self.current = Some(at);
                    // The world's own word for where it is; `null` for a document of no origin.
                    self.evaluate(&unique, "self.origin", Waiting::Origin(at, unique.clone()));
                    self.evaluate(
                        &unique,
                        "document.readyState",
                        Waiting::Ready(unique.clone()),
                    );
                }
            }
            Some("Runtime.executionContextDestroyed") => {
                if let Some(at) = params["executionContextId"].as_u64() {
                    self.documents.remove(&at);
                }
            }
            Some("Runtime.executionContextsCleared") => self.documents.clear(),
            Some("Runtime.bindingCalled") if params["name"] == BINDING => {
                if let Some(at) = params["executionContextId"].as_u64() {
                    return self.reported(at, &text(&params["payload"]));
                }
            }
            Some("Page.frameRequestedNavigation")
                if own && params["disposition"] == "currentTab" =>
            {
                self.by_page = true;
                self.tracker.navigation_started(true, Instant::now());
                return self.tell(Event::Left);
            }
            Some("Network.requestWillBeSent")
                if own
                    && params["type"] == "Document"
                    && params.get("redirectResponse").is_none() =>
            {
                self.loading = Some(text(&params["requestId"]));
                if !std::mem::take(&mut self.by_page) {
                    self.tracker.navigation_started(false, Instant::now());
                    return self.tell(Event::Left);
                }
            }
            Some("Network.responseReceived") if own && params["type"] == "Document" => {
                self.tracker
                    .navigated(params["response"]["status"].as_u64().unwrap_or_default());
            }
            Some("Network.loadingFailed")
                if self.loading.is_some()
                    && params["requestId"].as_str() == self.loading.as_deref() =>
            {
                self.loading = None;
                self.tracker.navigation_failed();
            }
            Some("Page.domContentEventFired") => {
                self.by_page = false;
                self.tracker.document_ready(Instant::now());
                self.enable();
            }
            Some("Target.detachedFromTarget" | "Inspector.detached") => return false,
            _ => {}
        }
        true
    }

    fn answered(&mut self, id: u64, result: &Value) -> bool {
        let value = &result["result"]["value"];
        match self.waiting.remove(&id) {
            Some(Waiting::Origin(at, unique)) => {
                let found = value.as_str().and_then(origin);
                if let Some(document) = self.documents.get_mut(&at).filter(|d| d.unique == unique) {
                    document.origin = found;
                }
                let held = std::mem::take(&mut self.queued);
                for (of, payload) in held {
                    if of != at {
                        self.queued.push_back((of, payload));
                    } else if !self.reported(of, &payload) {
                        return false;
                    }
                }
            }
            Some(Waiting::Ready(unique)) => {
                let current = self.current.and_then(|at| self.documents.get(&at));
                if current.is_some_and(|d| d.unique == unique)
                    && value.as_str().is_some_and(|state| state != "loading")
                {
                    self.enable();
                }
            }
            Some(Waiting::Filled(entry)) => {
                if value["ok"] == true {
                    return self.tell(Event::Filled(entry));
                }
            }
            Some(Waiting::Nothing) | None => {}
        }
        true
    }

    /// A report of the detector in the context `at`: `[what, payload]`.
    fn reported(&mut self, at: u64, payload: &str) -> bool {
        let Some(document) = self.documents.get(&at) else {
            return true;
        };
        let Some(origin) = document.origin.clone() else {
            // Kept until the origin is known; one that has none is never heard.
            if self.queued.len() < MAX_FORMS
                && self
                    .waiting
                    .values()
                    .any(|w| matches!(w, Waiting::Origin(of, _) if *of == at))
            {
                self.queued.push_back((at, payload.to_owned()));
            }
            return true;
        };
        let unique = document.unique.clone();
        let Ok((what, payload)) = serde_json::from_str::<(String, Value)>(payload) else {
            return true;
        };
        let now = Instant::now();
        let capture = |payload: Value| {
            serde_json::from_value::<Capture>(payload)
                .ok()
                .filter(Capture::within_limits)
        };
        match what.as_str() {
            "typed" => {
                if let Some(capture) = capture(payload) {
                    self.tracker.typed(&origin, capture);
                }
            }
            "submitted" => {
                if let Some(capture) = capture(payload) {
                    self.tracker.submitted(&origin, capture, now);
                }
            }
            "pageForms" => {
                if let Ok(Forms { forms }) = serde_json::from_value(payload)
                    && forms.len() <= MAX_FORMS
                    && forms.iter().all(Form::within_limits)
                {
                    self.tracker.page_forms(&forms);
                }
            }
            "formGone" => {
                let outcome = payload["formSignature"]
                    .as_str()
                    .and_then(|signature| self.tracker.form_gone(signature, now));
                return self.outcome(outcome);
            }
            "formReturned" => {
                let outcome = payload["formSignature"]
                    .as_str()
                    .and_then(|signature| self.tracker.form_returned(signature, now));
                return self.outcome(outcome);
            }
            "fieldFocused" => {
                if let Ok(focused) = serde_json::from_value::<Focused>(payload)
                    && focused.field_token.len() <= 2048
                {
                    return self.tell(Event::Focused(Box::new(Field {
                        document: unique,
                        origin,
                        token: focused.field_token,
                        role: focused.role,
                        rect: focused.rect,
                        viewport_width: focused.viewport_width,
                    })));
                }
            }
            "fieldBlurred" => {
                if let Some(token) = payload["fieldToken"].as_str() {
                    return self.tell(Event::Blurred(token.to_owned()));
                }
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;

    use super::*;
    use crate::browser::import::sources::tests::scratch;

    /// A site with a sign-in form that answers a login with a page without one.
    fn site() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = listener.local_addr().expect("address");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    let mut request = String::new();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(said) = line.to_lowercase().strip_prefix("content-length:") {
                            length = said.trim().parse().unwrap_or(0);
                        }
                        request.push_str(&line);
                    }
                    let mut body = vec![0; length];
                    let _ = reader.read_exact(&mut body);
                    let answer = if request.starts_with("POST ") {
                        "HTTP/1.1 303 See Other\r\nLocation: /home\r\nContent-Length: 0\r\n\
                         Connection: close\r\n\r\n"
                            .to_owned()
                    } else {
                        let page = if request.starts_with("GET /home") {
                            "<!doctype html><p>Signed in</p>"
                        } else {
                            "<!doctype html><form method=post action=/login>\
                             <input id=user name=username autocomplete=username><br>\
                             <input id=pass name=password type=password><br>\
                             <button id=go>Sign in</button></form>"
                        };
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                             Connection: close\r\n\r\n{page}",
                            page.len()
                        )
                    };
                    let _ = reader.get_mut().write_all(answer.as_bytes());
                });
            }
        });
        format!("http://{address}")
    }

    fn next<T>(
        told: &async_channel::Receiver<(String, Event)>,
        mut wanted: impl FnMut(Event) -> Option<T>,
    ) -> Option<T> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(12) {
            match told.try_recv() {
                Ok((_, event)) => {
                    if let Some(found) = wanted(event) {
                        return Some(found);
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        None
    }

    fn press(session: &mut Session, id: &str) {
        let at = session
            .evaluate(&format!(
                "(() => {{ const r = document.getElementById('{id}').getBoundingClientRect(); \
                 return [r.x + r.width / 2, r.y + r.height / 2] }})()"
            ))
            .expect("there");
        #[allow(clippy::cast_possible_truncation)]
        let of = |at: &Value| at.as_f64().expect("a number") as f32;
        session.press(of(&at[0]), of(&at[1]), 1).expect("pressed");
    }

    fn focused(told: &async_channel::Receiver<(String, Event)>, role: Role) -> Field {
        next(told, |event| match event {
            Event::Focused(field) if field.role == role => Some(*field),
            _ => None,
        })
        .expect("the field is told of")
    }

    /// Run by hand: it starts the browser that `ORCXIDE_REAL_CHROMIUM` names, in a temporary home.
    #[test]
    #[ignore = "starts a real browser"]
    fn a_real_browser_tells_of_a_login_and_takes_a_fill() {
        let program = std::env::var("ORCXIDE_REAL_CHROMIUM").expect("a browser is named");
        let root = scratch("real-passwords");
        let profile = root.join("profile");
        let mut browser = std::process::Command::new(program)
            .env("HOME", root.join("home"))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--password-store=basic",
                "--no-first-run",
                "about:blank",
            ])
            .spawn()
            .expect("a browser");
        let started = Instant::now();
        while !std::fs::read_to_string(profile.join("DevToolsActivePort"))
            .is_ok_and(|said| said.trim().contains('\n'))
        {
            assert!(started.elapsed().as_secs() < 30, "no browser");
            std::thread::sleep(Duration::from_millis(100));
        }
        let site = site();
        let mut session = Session::connect(&profile).expect("a session");
        session.open_page().expect("a tab");
        let (events, told) = async_channel::unbounded();
        let watcher = Watcher::watch(&profile, &session.shown(), events).expect("watched");
        session.navigate(&format!("{site}/")).expect("loaded");
        std::thread::sleep(Duration::from_secs(1));
        press(&mut session, "user");
        let field = focused(&told, Role::Username);
        assert_eq!(field.origin, site);
        session.insert("marta").expect("typed");
        press(&mut session, "pass");
        focused(&told, Role::Password);
        session.insert("made-up-password").expect("typed");
        press(&mut session, "go");
        let login = next(&told, |event| match event {
            Event::Login(Outcome::Succeeded(login)) => Some(login),
            _ => None,
        })
        .expect("a login that worked");
        assert_eq!(login.origin, site);
        assert_eq!(login.username.as_deref(), Some("marta"));
        assert_eq!(login.capture.secret(), Some("made-up-password"));
        // The page's own scripts see neither the detector nor its way out.
        session.navigate(&format!("{site}/")).expect("loaded");
        std::thread::sleep(Duration::from_secs(1));
        let seen = session
            .evaluate("typeof orcxidePasswordReport + ' ' + typeof __orcxidePasswords")
            .expect("told");
        assert_eq!(seen, "undefined undefined");
        press(&mut session, "pass");
        let field = focused(&told, Role::Password);
        watcher.fill(
            field.document.clone(),
            field.token.clone(),
            "entry".to_owned(),
            Some("marta".to_owned()),
            "made-up-password".to_owned(),
        );
        next(&told, |event| match event {
            Event::Filled(entry) => Some(entry),
            _ => None,
        })
        .expect("filled");
        let values = session
            .evaluate("document.getElementById('user').value + ':' + document.getElementById('pass').value")
            .expect("told");
        assert_eq!(values, "marta:made-up-password");
        // What was offered to a document that was left is not filled into the next.
        session.navigate(&format!("{site}/?again")).expect("loaded");
        std::thread::sleep(Duration::from_secs(1));
        watcher.fill(
            field.document,
            field.token,
            "late".to_owned(),
            None,
            "made-up-password".to_owned(),
        );
        std::thread::sleep(Duration::from_secs(1));
        let value = session
            .evaluate("document.getElementById('pass').value")
            .expect("told");
        assert_eq!(value, "");
        let _ = browser.kill();
        let _ = browser.wait();
    }
}
