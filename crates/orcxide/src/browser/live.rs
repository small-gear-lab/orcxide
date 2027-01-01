//! The page as it is, for the view of the window: the frames of the tab that is looked at, as the browser draws them
//! (`Page.startScreencast`), so that what moves in it is seen to move. Orca shows the web view itself.
//!
//! A frame is drawn by the window before the next is asked for: a window that nothing of is on a screen asks for
//! none. A page that changes nothing sends none either. Once it rests, one picture without the loss of the frames is
//! taken of it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tungstenite::{Error, Message};

use super::agent_cursor;
use super::failure::{self, Failure};
use super::{Place, Session, kagi, view};

/// The shortest time between two frames: thirty a second.
const FRAME: Duration = Duration::from_millis(33);
/// How long no frame has come when the page is at rest.
const QUIET: Duration = Duration::from_millis(500);
/// A frame that was drawn this late may be followed by none, though the page has changed since.
const LATE: Duration = Duration::from_millis(300);
/// Changes of the room of the page that come within this are one.
const RESIZED: Duration = Duration::from_millis(100);
/// How often the page is given its size again, where something else took it.
const AGAIN: Duration = Duration::from_millis(500);
/// How often the window is listened to while something waits for it, and while nothing does.
const BUSY_TICK: Duration = Duration::from_millis(10);
const IDLE_TICK: Duration = Duration::from_millis(100);
/// The size of the frames where no window has said one.
const USUAL: (u32, u32) = (1280, 800);

/// What the stream `stream`, of the tab `tab`, says.
#[derive(Debug)]
pub struct Told {
    pub stream: u64,
    pub tab: String,
    pub said: Said,
}

#[derive(Debug)]
pub enum Said {
    /// What the page shows, blue before red as it is drawn.
    Picture(image::RgbaImage),
    /// The page is at another address, or calls itself otherwise.
    Moved { place: Place, title: String },
    /// The page has loaded: what it says when it could not.
    Loaded(Option<Failure>),
    /// The page opened this tab.
    Opened(String),
    /// The page follows a link that another application is for.
    External(String),
    /// Where the link under the pointer leads; nothing where there is none.
    Link(String),
    /// An agent moved the mouse to a place of the page, in its pixels, and may have pressed there.
    Agent { x: f64, y: f64, press: bool },
    /// The tab is no more.
    Closed,
    /// The page is not to be had: its process ended, or the browser did.
    Lost,
}

/// The link at a point of the page, through its shadow roots.
const LINK_AT: &str = "(x, y) => { let e = document.elementFromPoint(x, y); \
    while (e && e.shadowRoot) { const i = e.shadowRoot.elementFromPoint(x, y); if (!i || i === e) break; e = i; } \
    const a = e && e.closest('a[href], area[href]'); return a ? String(a.href.baseVal ?? a.href) : ''; }";

enum Command {
    Drawn,
    Resized,
    /// The room of docked developer tools has changed.
    Room((u32, u32)),
    /// Something that is typed or pointed at, for the page to be told.
    Input(&'static str, Value),
    /// The pointer is at a point of the page, or has left it.
    Hover(Option<(f32, f32)>),
}

/// The stream of a tab, for as long as this is kept.
pub struct Live {
    commands: Sender<Command>,
}

impl Live {
    /// Follow the tab `tab` of the browser of `profile`, telling `events` what it shows. `open` counts the dialogs
    /// that are open, behind which a page answers nothing. The page is shown as the window shows pages, or, for docked
    /// developer tools, in the `room` given.
    pub fn start(
        profile: &Path,
        tab: &str,
        stream: u64,
        open: Arc<AtomicUsize>,
        events: async_channel::Sender<Told>,
        room: Option<(u32, u32)>,
    ) -> Self {
        let (commands, told) = channel();
        let profile = profile.to_owned();
        let tab = tab.to_owned();
        std::thread::spawn(move || {
            let said = Telling {
                stream,
                tab: tab.clone(),
                events,
            };
            if follow(&profile, &tab, open, room, &said, &told).is_err() {
                said.say(Said::Lost);
            }
        });
        Self { commands }
    }

    /// The last picture was drawn: the next may come.
    pub fn drawn(&self) {
        // Without the thread no more come.
        let _ = self.commands.send(Command::Drawn);
    }

    /// The room of the page has changed, as was kept for [`view::apply_to`].
    pub fn resized(&self) {
        let _ = self.commands.send(Command::Resized);
    }

    /// The room of docked developer tools is now `size`.
    pub fn room(&self, size: (u32, u32)) {
        let _ = self.commands.send(Command::Room(size));
    }

    /// Ask what link the page has at `point`, where the pointer is; none when it left the page.
    pub fn hover(&self, point: Option<(f32, f32)>) {
        let _ = self.commands.send(Command::Hover(point));
    }

    /// Tell the page of a key, the mouse or a text.
    pub fn input(&self, method: &'static str, params: Value) {
        let _ = self.commands.send(Command::Input(method, params));
    }
}

struct Telling {
    stream: u64,
    tab: String,
    events: async_channel::Sender<Told>,
}

impl Telling {
    /// Whether there is still someone to hear it.
    fn say(&self, said: Said) -> bool {
        let told = Told {
            stream: self.stream,
            tab: self.tab.clone(),
            said,
        };
        self.events.send_blocking(told).is_ok()
    }
}

/// Where the stream stands.
struct Stream {
    session: Session,
    profile: PathBuf,
    /// The room of docked developer tools; none for a tab.
    room: Option<(u32, u32)>,
    /// The size of the page as the browser gives it with its frames, once one has come.
    size: Option<(String, String)>,
    /// The frames that the browser was not yet told were taken. It sends few more than these.
    unacked: Vec<Value>,
    /// The newest frame that waits for the one before it to be drawn.
    waiting: Option<String>,
    /// The last frame, to know it when it is sent once more.
    last: String,
    /// When the picture that the window has not drawn yet was given to it, and whether it was a frame.
    shown: Option<(Instant, bool)>,
    ack_at: Option<Instant>,
    apply_at: Option<Instant>,
    applied: Instant,
    frame_at: Instant,
    /// A picture without loss is to be taken once the page rests.
    still_due: bool,
    /// The number of the request for it, and when it was made.
    still: Option<(u64, Instant)>,
    history: Option<u64>,
    /// The number of the request for what the page that has loaded says of it.
    loaded: Option<u64>,
    /// Where the pointer is, until the page is asked about it.
    hover: Option<(f32, f32)>,
    /// The number of that request.
    hovering: Option<u64>,
    /// The link that was told of last.
    link: String,
    place: Place,
    title: String,
    /// When the last note of an agent that was told of was made.
    agent: u64,
}

impl Stream {
    /// Give the page its size and have it send what it shows.
    fn cast(&mut self, tab: &str) -> Result<(), String> {
        self.session.send("Page.stopScreencast", &json!({}))?;
        let size = if let Some((width, height)) = self.room {
            self.session.resize(width, height, 100, None)?;
            if let Some(view) = view::kept(&self.profile) {
                self.session.color_scheme(view.scheme)?;
            }
            (width, height)
        } else {
            view::apply_to(&mut self.session, &self.profile, tab)?.unwrap_or(USUAL)
        };
        self.applied = Instant::now();
        self.apply_at = None;
        self.size = None;
        self.unacked.clear();
        self.waiting = None;
        self.last.clear();
        // Sent without waiting: the frames must all be read by `hear`.
        self.session.send(
            "Page.startScreencast",
            &json!({ "format": "jpeg", "quality": 90, "maxWidth": size.0, "maxHeight": size.1 }),
        )
    }

    fn ack(&mut self) -> Result<(), String> {
        for frame in std::mem::take(&mut self.unacked) {
            self.session
                .send("Page.screencastFrameAck", &json!({ "sessionId": frame }))?;
        }
        Ok(())
    }

    /// Give the window the picture in `data`.
    fn show(&mut self, data: &str, frame: bool, to: &Telling) -> bool {
        let pixels = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()
            .and_then(|read| image::load_from_memory(&read).ok());
        let Some(pixels) = pixels else {
            return true;
        };
        let mut pixels = pixels.into_rgba8();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        self.shown = Some((Instant::now(), frame));
        to.say(Said::Picture(pixels))
    }

    /// A frame has come. Whether there is still someone to show it to.
    /// One question at a time: the moves that come meanwhile are answered by the last of them.
    fn ask_of_link(&mut self) -> Result<(), String> {
        if self.hovering.is_some() {
            return Ok(());
        }
        let Some((x, y)) = self.hover.take() else {
            return Ok(());
        };
        let asked = json!({ "expression": format!("({LINK_AT})({x},{y})"), "returnByValue": true });
        self.session.send("Runtime.evaluate", &asked)?;
        self.hovering = Some(self.session.last);
        Ok(())
    }

    fn frame(&mut self, params: &Value, to: &Telling) -> Result<bool, String> {
        self.unacked.push(params["sessionId"].clone());
        let data = params["data"].as_str().unwrap_or_default();
        let metadata = &params["metadata"];
        let size = (
            metadata["deviceWidth"].to_string(),
            metadata["deviceHeight"].to_string(),
        );
        // Another connection that gave the page a size takes ours with it when it closes.
        if self.size.as_ref().is_some_and(|own| *own != size) {
            let soonest = self.applied + AGAIN;
            self.apply_at = Some(soonest.max(Instant::now()));
            return self.ack().map(|()| true);
        }
        self.size = Some(size);
        // Taking a picture of a page makes it send the frame it sent last once more.
        if data == self.last {
            if self.shown.is_none() {
                self.ack()?;
            }
            return Ok(true);
        }
        data.clone_into(&mut self.last);
        self.frame_at = Instant::now();
        self.still_due = true;
        if self.shown.is_some() {
            self.waiting = Some(data.to_owned());
            return Ok(true);
        }
        Ok(self.show(data, true, to))
    }

    fn drawn(&mut self) {
        if let Some((at, frame)) = self.shown.take() {
            self.still_due |= frame && at.elapsed() > LATE;
            self.ack_at = Some((at + FRAME).max(Instant::now()));
        }
    }

    /// Tell of where an agent acts, once for each note.
    fn point(&mut self, tab: &str, to: &Telling) -> bool {
        let Some(mark) = agent_cursor::read(&self.profile, tab) else {
            return true;
        };
        if mark.at == self.agent {
            return true;
        }
        self.agent = mark.at;
        to.say(Said::Agent {
            x: mark.x,
            y: mark.y,
            press: mark.press,
        })
    }

    /// Do what is due. Whether there is still someone to show it to.
    fn step(&mut self, tab: &str, to: &Telling) -> Result<bool, String> {
        let now = Instant::now();
        if self.apply_at.is_some_and(|at| at <= now) {
            self.cast(tab)?;
        }
        if self.ack_at.is_some_and(|at| at <= now) {
            self.ack_at = None;
            self.ack()?;
            if let Some(data) = self.waiting.take() {
                return Ok(self.show(&data, true, to));
            }
        }
        if self.still_due
            && self.shown.is_none()
            && self.still.is_none()
            && self.frame_at.elapsed() >= QUIET
        {
            self.still_due = false;
            self.session
                .send("Page.captureScreenshot", &json!({ "format": "png" }))?;
            self.still = Some((self.session.last, now));
        }
        Ok(true)
    }

    fn moved(&self, to: &Telling) -> bool {
        to.say(Said::Moved {
            place: self.place.clone(),
            title: self.title.clone(),
        })
    }

    /// What the browser said. Whether the stream goes on.
    fn hear(&mut self, said: &Value, tab: &str, to: &Telling) -> Result<bool, String> {
        let params = &said["params"];
        let id = said["id"].as_u64();
        if let Some((_, asked)) = self.still.take_if(|(still, _)| Some(*still) == id) {
            let data = said["result"]["data"].as_str();
            // A frame that came since is newer than the picture.
            if let Some(data) = data.filter(|_| self.frame_at < asked) {
                return Ok(self.show(data, false, to));
            }
            return Ok(true);
        }
        if self.history.take_if(|asked| Some(*asked) == id).is_some() {
            let history = &said["result"];
            let entries = history["entries"].as_array().cloned().unwrap_or_default();
            let at = history["currentIndex"].as_u64().unwrap_or_default();
            let at = usize::try_from(at).unwrap_or_default();
            let url = entries.get(at).and_then(|entry| entry["url"].as_str());
            self.place = Place {
                url: kagi::redacted(url.unwrap_or_default()).into_owned(),
                back: at > 0,
                forward: at + 1 < entries.len(),
            };
            return Ok(self.moved(to));
        }
        if self.loaded.take_if(|asked| Some(*asked) == id).is_some() {
            let failed = failure::failure_of(&said["result"]["result"]["value"]);
            return Ok(to.say(Said::Loaded(failed)));
        }
        if self.hovering.take_if(|asked| Some(*asked) == id).is_some() {
            let link = said["result"]["result"]["value"]
                .as_str()
                .unwrap_or_default();
            if link != self.link {
                link.clone_into(&mut self.link);
                return Ok(to.say(Said::Link(link.to_owned())));
            }
            return Ok(true);
        }
        let own = self.session.page.clone();
        let of_own = |value: &Value| own.as_deref() == value.as_str();
        match said["method"].as_str() {
            Some("Page.screencastFrame") => return self.frame(params, to),
            Some("Page.frameRequestedNavigation") if of_own(&said["sessionId"]) => {
                let url = params["url"].as_str().unwrap_or_default();
                if super::external::scheme_of(url).is_some() {
                    return Ok(to.say(Said::External(url.to_owned())));
                }
            }
            Some("Page.loadEventFired") if of_own(&said["sessionId"]) => {
                self.session
                    .send("Runtime.evaluate", &failure::question())?;
                self.loaded = Some(self.session.last);
            }
            Some("Target.targetInfoChanged") if params["targetInfo"]["targetId"] == tab => {
                let info = &params["targetInfo"];
                let url = info["url"].as_str().unwrap_or_default();
                let title = info["title"].as_str().unwrap_or_default();
                let elsewhere = kagi::redacted(url) != self.place.url.as_str();
                let renamed = title != self.title;
                title.clone_into(&mut self.title);
                if elsewhere {
                    // Told once it is known whether the history goes on from there.
                    self.session.send("Page.getNavigationHistory", &json!({}))?;
                    self.history = Some(self.session.last);
                } else if renamed {
                    return Ok(self.moved(to));
                }
            }
            Some("Target.targetCreated") if params["targetInfo"]["openerId"] == tab => {
                let opened = params["targetInfo"]["targetId"].as_str();
                if params["targetInfo"]["type"] == "page" {
                    return Ok(to.say(Said::Opened(opened.unwrap_or_default().to_owned())));
                }
            }
            Some("Target.targetDestroyed") if params["targetId"] == tab => {
                to.say(Said::Closed);
                return Ok(false);
            }
            Some("Inspector.targetCrashed") if of_own(&said["sessionId"]) => {
                return Err("the page ended".to_owned());
            }
            Some("Target.detachedFromTarget") if of_own(&params["sessionId"]) => {
                return Err("the page was left".to_owned());
            }
            _ => {}
        }
        Ok(true)
    }
}

/// Follow the tab until the window lets go of the stream. An error is a page that is lost.
fn follow(
    profile: &Path,
    tab: &str,
    open: Arc<AtomicUsize>,
    room: Option<(u32, u32)>,
    to: &Telling,
    commands: &Receiver<Command>,
) -> Result<(), String> {
    let mut session = Session::connect(profile)?;
    session.wait_behind(open);
    // Before the page is attached: the tabs that there are already are told of, and none of them is news.
    session.call("Target.setDiscoverTargets", &json!({ "discover": true }))?;
    session.listen(tab)?;
    let now = Instant::now();
    let mut stream = Stream {
        session,
        profile: profile.to_owned(),
        room,
        size: None,
        unacked: Vec::new(),
        waiting: None,
        last: String::new(),
        shown: None,
        ack_at: None,
        apply_at: None,
        applied: now,
        frame_at: now,
        still_due: false,
        still: None,
        history: None,
        loaded: None,
        hover: None,
        hovering: None,
        link: String::new(),
        agent: agent_cursor::read(profile, tab).map_or(0, |mark| mark.at),
        place: Place::default(),
        title: String::new(),
    };
    stream.cast(tab)?;
    loop {
        match commands.try_recv() {
            Ok(Command::Drawn) => {
                stream.drawn();
                continue;
            }
            Ok(Command::Resized) => {
                stream.apply_at = Some(Instant::now() + RESIZED);
                continue;
            }
            Ok(Command::Room(size)) => {
                stream.room = Some(size);
                stream.apply_at = Some(Instant::now() + RESIZED);
                continue;
            }
            Ok(Command::Input(method, params)) => {
                stream.session.send(method, &params)?;
                continue;
            }
            Ok(Command::Hover(point)) => {
                stream.hover = point;
                if point.is_none() {
                    // A late answer is not to bring the link back.
                    stream.hovering = None;
                    stream.link.clear();
                }
                continue;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                // The page stops sending for nobody; the connection closes after it.
                let _ = stream.session.send("Page.stopScreencast", &json!({}));
                return Ok(());
            }
        }
        stream.ask_of_link()?;
        if !stream.step(tab, to)? || !stream.point(tab, to) {
            return Ok(());
        }
        // Docked developer tools are typed into through here.
        let busy = stream.shown.is_some() || stream.ack_at.is_some() || stream.room.is_some();
        let tick = if busy { BUSY_TICK } else { IDLE_TICK };
        stream.session.timeout(tick)?;
        let said: Value = match stream.session.socket.read() {
            Ok(Message::Text(text)) => serde_json::from_str(&text).unwrap_or_default(),
            Ok(_) => continue,
            Err(Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(error) => return Err(error.to_string()),
        };
        // While a command is waited for, as by `cast`, the usual patience holds.
        stream.session.timeout(super::PATIENCE)?;
        if !stream.hear(&said, tab, to)? {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use tungstenite::WebSocket;

    use super::*;

    fn jpeg(shade: u8) -> String {
        let pixels = image::RgbImage::from_pixel(2, 2, image::Rgb([shade, 0, 0]));
        let mut written = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut written, image::ImageFormat::Jpeg)
            .expect("encode");
        base64::engine::general_purpose::STANDARD.encode(written.into_inner())
    }

    struct Browser(WebSocket<TcpStream>);

    impl Browser {
        /// The next request, which is answered with `result`.
        fn answer(&mut self, result: &Value) -> Value {
            let request = self.asked();
            self.tell(&json!({ "id": request["id"], "result": result }));
            request
        }

        fn asked(&mut self) -> Value {
            let text = self.0.read().expect("read").into_text().expect("text");
            serde_json::from_str(&text).expect("json")
        }

        fn tell(&mut self, said: &Value) {
            self.0.send(Message::text(said.to_string())).expect("send");
        }

        fn frame(&mut self, id: u64, data: &str, width: u64) {
            self.tell(&json!({ "sessionId": "s", "method": "Page.screencastFrame",
                "params": { "sessionId": id, "data": data,
                    "metadata": { "deviceWidth": width, "deviceHeight": 2 } } }));
        }
    }

    fn stand_in(name: &str) -> (PathBuf, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        let profile =
            std::env::temp_dir().join(format!("orcxide-live-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&profile).expect("directory");
        std::fs::write(
            profile.join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x"),
        )
        .expect("write");
        (profile, listener)
    }

    fn picture(told: &async_channel::Receiver<Told>) -> u8 {
        match told.recv_blocking().expect("told").said {
            // Blue before red.
            Said::Picture(pixels) => pixels.get_pixel(0, 0)[2],
            other => panic!("not a picture: {other:?}"),
        }
    }

    #[test]
    fn a_frame_is_asked_for_after_the_one_before_it_was_drawn() {
        let (profile, listener) = stand_in("frames");
        let (frames, sent) = (jpeg(200), jpeg(40));
        let (drawn, wait) = channel::<()>();
        let browser = std::thread::spawn(move || {
            let (socket, _) = listener.accept().expect("accept");
            let mut browser = Browser(tungstenite::accept(socket).expect("handshake"));
            browser.answer(&json!({}));
            browser.answer(&json!({ "sessionId": "s" }));
            browser.answer(&json!({}));
            assert_eq!(browser.asked()["method"], "Page.stopScreencast");
            let start = browser.asked();
            assert_eq!(start["method"], "Page.startScreencast");
            assert_eq!(start["params"]["maxWidth"], USUAL.0);
            browser.frame(1, &frames, 2);
            browser.frame(2, &sent, 2);
            wait.recv().expect("drawn");
            let acked = [browser.asked(), browser.asked()];
            assert_eq!(acked[0]["params"]["sessionId"], 1);
            assert_eq!(acked[1]["params"]["sessionId"], 2);
            // Another size than before: the page is given its own again, and the frame is not shown.
            browser.frame(3, &frames, 9);
            loop {
                if browser.asked()["method"] == "Page.startScreencast" {
                    break;
                }
            }
            browser.tell(&json!({ "method": "Target.targetCreated", "params": {
                "targetInfo": { "targetId": "new", "openerId": "tab", "type": "page" } } }));
            browser.tell(&json!({ "method": "Target.targetDestroyed",
                "params": { "targetId": "tab" } }));
        });
        let (events, told) = async_channel::unbounded();
        let live = Live::start(&profile, "tab", 7, Arc::default(), events, None);
        assert!(picture(&told) > 150);
        assert!(told.is_empty(), "the second waits");
        live.drawn();
        drawn.send(()).expect("the stand-in waits");
        assert!(picture(&told) < 100);
        live.drawn();
        let opened = told.recv_blocking().expect("opened");
        assert!(matches!(opened.said, Said::Opened(tab) if tab == "new"));
        assert_eq!((opened.stream, opened.tab.as_str()), (7, "tab"));
        assert!(matches!(
            told.recv_blocking().expect("closed").said,
            Said::Closed
        ));
        browser.join().expect("the stand-in");
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn a_page_that_rests_is_pictured_without_loss_and_an_address_is_followed() {
        let (profile, listener) = stand_in("still");
        let frame = jpeg(200);
        let still = jpeg(40);
        let browser = std::thread::spawn(move || {
            let (socket, _) = listener.accept().expect("accept");
            let mut browser = Browser(tungstenite::accept(socket).expect("handshake"));
            browser.answer(&json!({}));
            browser.answer(&json!({ "sessionId": "s" }));
            browser.answer(&json!({}));
            browser.asked();
            browser.asked();
            browser.frame(1, &frame, 2);
            assert_eq!(browser.asked()["method"], "Page.screencastFrameAck");
            let shot = browser.answer(&json!({ "data": still }));
            assert_eq!(shot["method"], "Page.captureScreenshot");
            // The frame that the picture makes the page send again is taken and not shown.
            browser.frame(2, &frame, 2);
            assert_eq!(browser.asked()["method"], "Page.screencastFrameAck");
            browser.tell(&json!({ "method": "Target.targetInfoChanged", "params": {
                "targetInfo": { "targetId": "tab", "url": "http://localhost/b", "title": "B" } } }));
            let history = browser.answer(&json!({ "currentIndex": 1, "entries": [
                { "url": "http://localhost/a" }, { "url": "http://localhost/b" } ] }));
            assert_eq!(history["method"], "Page.getNavigationHistory");
        });
        let (events, told) = async_channel::unbounded();
        let live = Live::start(&profile, "tab", 1, Arc::default(), events, None);
        picture(&told);
        live.drawn();
        picture(&told);
        live.drawn();
        let Said::Moved { place, title } = told.recv_blocking().expect("moved").said else {
            panic!("not moved");
        };
        assert_eq!(
            (
                place.url.as_str(),
                place.back,
                place.forward,
                title.as_str()
            ),
            ("http://localhost/b", true, false, "B")
        );
        browser.join().expect("the stand-in");
        drop(live);
        let _ = std::fs::remove_dir_all(&profile);
    }
}
