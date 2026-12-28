//! The connection that watches one tab for what would be lost if its page were unloaded: what was typed, a page that
//! was sent with POST, sound. It also unloads it.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/guest-lifecycle/browser-guest-freeing.ts` and
//! `manager/registration/browser-guest-post-latch.ts`, `browser-guest-idle-protection.ts`,
//! `browser-guest-discard-protection.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::{Error, Message};

use crate::browser::Session;

const SCRIPT: &str = include_str!("guard.js");
/// The world that the script is in, which the scripts of the page do not reach.
const WORLD: &str = "orcxide-guard";
/// How often what was asked of the thread is looked at.
const TICK: Duration = Duration::from_millis(100);
/// How long a tab may take to answer: one that does not is left as it is.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long after the last sound a page is still one that plays.
const RECENT_AUDIO: Duration = Duration::from_mins(1);

/// Why a page is not unloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// It did not say, or not all of it.
    Unknown,
    Edits,
    Loading,
    Post,
    Audio,
    Capture,
    PictureInPicture,
    Pdf,
    /// Only web and data pages can be loaded again as they were.
    Url,
    Notifications,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)]
struct Report {
    edits: bool,
    loading: bool,
    url: String,
    pdf: bool,
    picture_in_picture: bool,
    audio: bool,
    capture: bool,
    notifications: bool,
}

enum Asked {
    Check(Sender<Result<(), Kept>>),
    Unload,
}

pub struct Guard {
    asked: Sender<Asked>,
}

impl Guard {
    pub fn watch(profile: &Path, tab: &str) -> Result<Self, String> {
        let mut session = Session::connect(profile)?;
        session.timeout(PATIENCE)?;
        session.listen(tab)?;
        let mut follower = Follower::new(session, tab);
        let own = follower.session.page.clone().unwrap_or_default();
        follower.set_up(&own)?;
        follower.session.timeout(TICK)?;
        let (asked, to_do) = channel();
        std::thread::spawn(move || follower.follow(&to_do));
        Ok(Self { asked })
    }

    /// Whether the page can be unloaded and loaded again without losing anything.
    pub fn check(&self) -> Result<(), Kept> {
        let (answer, answered) = channel();
        self.asked
            .send(Asked::Check(answer))
            .map_err(|_| Kept::Unknown)?;
        answered
            .recv_timeout(PATIENCE * 2)
            .unwrap_or(Err(Kept::Unknown))
    }

    /// End the process that draws the page. The tab, its number and its history stay; a reload brings the page back.
    pub fn unload(&self) {
        // Without the thread the tab is gone.
        let _ = self.asked.send(Asked::Unload);
    }

    /// Whether the connection still is there.
    pub fn alive(&self) -> bool {
        self.asked.send(Asked::Check(channel().0)).is_ok()
    }
}

struct Follower {
    session: Session,
    /// The session of the tab itself; the others are those of its frames in processes of their own.
    own: String,
    /// The main frame of a tab has the number of the tab.
    tab: String,
    /// The sessions of the frames that have a process of their own.
    frames: BTreeSet<String>,
    /// The worlds of the script: by their number, the session and the frame.
    worlds: BTreeMap<String, (String, String)>,
    /// The document of each frame, and whether each document that was seen to be asked for came of a POST.
    documents: BTreeMap<String, String>,
    posted: BTreeMap<String, bool>,
    playing: BTreeSet<String>,
    sounded: Option<Instant>,
    over: bool,
}

impl Follower {
    fn new(session: Session, tab: &str) -> Self {
        Self {
            own: session.page.clone().unwrap_or_default(),
            session,
            tab: tab.to_owned(),
            frames: BTreeSet::new(),
            worlds: BTreeMap::new(),
            documents: BTreeMap::new(),
            posted: BTreeMap::new(),
            playing: BTreeSet::new(),
            sounded: None,
            over: false,
        }
    }

    fn send(&mut self, session: &str, method: &str, params: &Value) -> Result<u64, String> {
        self.session.page = Some(session.to_owned());
        self.session.send(method, params)?;
        Ok(self.session.last)
    }

    /// Listen to the target of `session`, and to the frames that get a process of their own under it.
    fn set_up(&mut self, session: &str) -> Result<(), String> {
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Network.enable", json!({})),
            ("Media.enable", json!({})),
            ("WebAudio.enable", json!({})),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": SCRIPT, "worldName": WORLD, "runImmediately": true }),
            ),
            (
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
            ),
        ] {
            self.send(session, method, &params)?;
        }
        Ok(())
    }

    /// Read one thing that the browser says; the answer to the request `id` is given back.
    fn read(&mut self, id: u64) -> Option<Value> {
        let said: Value = match self.session.socket.read() {
            Ok(Message::Text(text)) => serde_json::from_str(&text).unwrap_or_default(),
            Ok(_) => return None,
            Err(Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                return None;
            }
            Err(_) => {
                self.over = true;
                return None;
            }
        };
        if said["id"] == id && id > 0 {
            return Some(said);
        }
        self.hear(&said);
        None
    }

    fn hear(&mut self, said: &Value) {
        let params = &said["params"];
        let session = said["sessionId"].as_str().unwrap_or_default();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match said["method"].as_str().unwrap_or_default() {
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                if context["name"] == WORLD {
                    let frame = text(&context["auxData"]["frameId"]);
                    self.worlds
                        .insert(text(&context["uniqueId"]), (session.to_owned(), frame));
                }
            }
            "Runtime.executionContextDestroyed" => {
                self.worlds
                    .remove(&text(&params["executionContextUniqueId"]));
            }
            "Runtime.executionContextsCleared" => {
                self.worlds.retain(|_, (of, _)| of != session);
            }
            "Target.attachedToTarget" => {
                // A frame that cannot be listened to says nothing when asked, and the tab is kept.
                let of = text(&params["sessionId"]);
                let _ = self.set_up(&of);
                self.frames.insert(of);
            }
            "Target.detachedFromTarget" => {
                let gone = text(&params["sessionId"]);
                if gone == self.own {
                    self.over = true;
                }
                self.worlds.retain(|_, (of, _)| *of != gone);
                self.frames.remove(&gone);
            }
            "Inspector.detached" => self.over = true,
            "Network.requestWillBeSent" if params["type"] == "Document" => {
                // After a redirect it is the request that was redirected to that the document came of.
                self.posted.insert(
                    text(&params["loaderId"]),
                    params["request"]["method"] == "POST",
                );
            }
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                self.documents
                    .insert(text(&frame["id"]), text(&frame["loaderId"]));
            }
            "Page.frameDetached" => {
                self.documents.remove(&text(&params["frameId"]));
            }
            "Media.playerEventsAdded" => {
                let player = format!("{session}/{}", text(&params["playerId"]));
                for event in params["events"].as_array().into_iter().flatten() {
                    let value: Value =
                        serde_json::from_str(event["value"].as_str().unwrap_or_default())
                            .unwrap_or_default();
                    match value["event"].as_str() {
                        Some("kPlay") => self.sounds(player.clone(), true),
                        Some("kPause" | "kEnded" | "kWebMediaPlayerDestroyed") => {
                            self.sounds(player.clone(), false);
                        }
                        _ => {}
                    }
                }
            }
            "WebAudio.contextCreated" | "WebAudio.contextChanged" => {
                let context = &params["context"];
                let id = text(&context["contextId"]);
                self.sounds(id, context["contextState"] == "running");
            }
            "WebAudio.contextWillBeDestroyed" => {
                self.sounds(text(&params["contextId"]), false);
            }
            _ => {}
        }
    }

    fn sounds(&mut self, what: String, on: bool) {
        if on {
            self.playing.insert(what);
        } else if self.playing.remove(&what) {
            self.sounded = Some(Instant::now());
        }
    }

    /// Ask and wait for the answer, hearing what else is said meanwhile.
    fn call(&mut self, session: &str, method: &str, params: &Value) -> Option<Value> {
        let id = self.send(session, method, params).ok()?;
        let deadline = Instant::now() + PATIENCE;
        while !self.over && Instant::now() < deadline {
            if let Some(answer) = self.read(id) {
                return answer.get("result").cloned();
            }
        }
        None
    }

    fn check(&mut self) -> Result<(), Kept> {
        // An answer comes after what was said before it: what there is of frames and worlds is then known.
        let sessions: Vec<String> = std::iter::once(&self.own)
            .chain(&self.frames)
            .cloned()
            .collect();
        for session in &sessions {
            self.call(session, "Runtime.evaluate", &json!({ "expression": "0" }))
                .ok_or(Kept::Unknown)?;
        }
        // A frame whose world is not there has not said what it holds.
        let silent = |session: &String| self.worlds.values().all(|(of, _)| of != session);
        if sessions.iter().any(silent) {
            return Err(Kept::Unknown);
        }
        let worlds: Vec<(String, (String, String))> = self
            .worlds
            .iter()
            .map(|(id, of)| (id.clone(), of.clone()))
            .collect();
        let mut main = None;
        for (world, (session, frame)) in worlds {
            let asked = json!({ "expression": "__orcxideGuard()", "uniqueContextId": world,
                "awaitPromise": true, "returnByValue": true });
            let answer = self
                .call(&session, "Runtime.evaluate", &asked)
                .ok_or(Kept::Unknown)?;
            let report: Report = serde_json::from_value(answer["result"]["value"].clone())
                .map_err(|_| Kept::Unknown)?;
            for (kept, why) in [
                (report.edits, Kept::Edits),
                (report.loading, Kept::Loading),
                (report.picture_in_picture, Kept::PictureInPicture),
                (report.pdf, Kept::Pdf),
                (report.audio, Kept::Audio),
                (report.capture, Kept::Capture),
                (report.notifications, Kept::Notifications),
            ] {
                if kept {
                    return Err(why);
                }
            }
            if frame == self.tab {
                main = Some(report.url);
            }
        }
        // Without an answer of the page itself nothing is known of it.
        let url = main.ok_or(Kept::Unknown)?;
        let web = ["http:", "https:", "data:"];
        if !web.iter().any(|scheme| url.starts_with(scheme)) {
            return Err(Kept::Url);
        }
        let recent = self.sounded.is_some_and(|at| at.elapsed() < RECENT_AUDIO);
        if !self.playing.is_empty() || recent {
            return Err(Kept::Audio);
        }
        self.posts()
    }

    /// A page is loaded again with GET, so what came of a POST would come back as another page, or be sent again.
    fn posts(&mut self) -> Result<(), Kept> {
        let of = |document: &String| self.posted.get(document) == Some(&true);
        if self.documents.values().any(of) {
            return Err(Kept::Post);
        }
        let known = self
            .documents
            .get(&self.tab)
            .is_some_and(|document| self.posted.contains_key(document));
        if known {
            return Ok(());
        }
        // The page was there before this listened: whether it came of a form is all that the history says.
        let own = self.own.clone();
        let history = self
            .call(&own, "Page.getNavigationHistory", &json!({}))
            .ok_or(Kept::Unknown)?;
        let current = history["currentIndex"]
            .as_u64()
            .and_then(|at| usize::try_from(at).ok())
            .ok_or(Kept::Unknown)?;
        if history["entries"][current]["transitionType"] == "form_submit" {
            return Err(Kept::Post);
        }
        Ok(())
    }

    fn follow(mut self, asked: &Receiver<Asked>) {
        while !self.over {
            match asked.try_recv() {
                Ok(Asked::Check(answer)) => {
                    // Nobody waits for the answer of one that only asked whether this is there.
                    let checked = self.check();
                    let _ = answer.send(checked);
                }
                Ok(Asked::Unload) => {
                    let own = self.own.clone();
                    // The answer is that the load was aborted: the process of the page is ended first.
                    let _ = self.call(&own, "Page.navigate", &json!({ "url": "chrome://kill" }));
                    break;
                }
                Err(TryRecvError::Empty) => _ = self.read(0),
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }
}
