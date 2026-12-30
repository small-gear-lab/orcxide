//! A page that an agent wrote, running in a browser of orcxide's own: its frames are drawn in the chat, and what is
//! done to the drawing is done to the page. Orca shows the page in a frame of its window.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use orcxide_core::visual_browser_arguments;
use serde_json::{Value, json};
use tungstenite::{Error, Message};

use super::{Key, Session, start_private};

/// How often what the window says is looked for while the browser says nothing.
const TICK: Duration = Duration::from_millis(15);
/// The name the host page speaks to.
const BINDING: &str = "orcxideVisual";

#[derive(Debug)]
pub enum Heard {
    /// What the page shows, blue before red as it is drawn.
    Picture(image::RgbaImage),
    /// What the host page said.
    Said(String),
    /// The page is not to be had.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    Press,
    Release,
    /// With whether the button is held.
    Move(bool),
}

#[derive(Debug)]
pub enum Do {
    /// The picture was drawn: the next may come.
    Drawn,
    Mouse {
        kind: Mouse,
        x: f32,
        y: f32,
        count: usize,
        modifiers: u32,
    },
    Wheel {
        x: f32,
        y: f32,
        right: f32,
        down: f32,
        modifiers: u32,
    },
    Key(Key),
    /// Text that an input method or a paste puts in.
    Text(String),
    /// The room of the page.
    Size {
        width: u32,
        height: u32,
    },
    Script(String),
}

/// The page, for as long as this is kept.
#[derive(Debug)]
pub struct Page {
    does: Sender<Do>,
}

/// Where the browser of the pages keeps its own, and the host page it opens.
#[derive(Debug, Clone)]
pub struct Open {
    pub profile: PathBuf,
    pub program: Option<PathBuf>,
    pub host: PathBuf,
    pub size: (u32, u32, f32),
}

impl Page {
    pub fn open(open: Open, events: async_channel::Sender<Heard>) -> Self {
        let (does, asked) = channel();
        std::thread::spawn(move || {
            if follow(&open, &events, &asked).is_err() {
                // Without the window there is no one to tell.
                let _ = events.send_blocking(Heard::Lost);
            }
        });
        Self { does }
    }

    pub fn tell(&self, what: Do) {
        // Without the thread the page is lost, which was said.
        let _ = self.does.send(what);
    }
}

/// The browser of the pages, started when none answers.
fn connect(open: &Open) -> Result<Session, String> {
    // Pages that are seen at once must not each start one.
    static STARTING: Mutex<()> = Mutex::new(());
    let _one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Ok(mut session) = Session::connect(&open.profile)
        && session.pages().is_ok()
    {
        return Ok(session);
    }
    let program = open.program.as_ref().map(|p| p.to_string_lossy());
    // The scale of the screen is the browser's from its start: under an emulated one, a sandboxed frame gets another
    // size than its page.
    let mut arguments = visual_browser_arguments();
    arguments.push(format!("--force-device-scale-factor={}", open.size.2));
    start_private(&open.profile, program.as_deref(), &arguments)?;
    Session::connect(&open.profile)
}

/// The room of the page, at the scale of the browser.
fn size(session: &mut Session, width: u32, height: u32) -> Result<(), String> {
    session.send(
        "Emulation.setDeviceMetricsOverride",
        &json!({ "width": width, "height": height, "deviceScaleFactor": 0, "mobile": false }),
    )
}

fn cast(session: &mut Session) -> Result<(), String> {
    session.send("Page.stopScreencast", &json!({}))?;
    session.send(
        "Page.startScreencast",
        &json!({ "format": "jpeg", "quality": 90 }),
    )
}

fn follow(
    open: &Open,
    events: &async_channel::Sender<Heard>,
    asked: &Receiver<Do>,
) -> Result<(), String> {
    let mut session = connect(open)?;
    // A window of its own, so that it draws while others do.
    let new = json!({ "url": "about:blank", "newWindow": true });
    let target = session.call("Target.createTarget", &new)?["targetId"].clone();
    let done = show(&mut session, &target, open, events, asked);
    session.page = None;
    // A browser that is gone has no tab left to close.
    let _ = session.send("Target.closeTarget", &json!({ "targetId": target }));
    done
}

fn show(
    session: &mut Session,
    target: &Value,
    open: &Open,
    events: &async_channel::Sender<Heard>,
    asked: &Receiver<Do>,
) -> Result<(), String> {
    let attached = session.call(
        "Target.attachToTarget",
        &json!({ "targetId": target, "flatten": true }),
    )?;
    session.page = attached["sessionId"].as_str().map(str::to_owned);
    session.call("Page.enable", &json!({}))?;
    session.call("Runtime.enable", &json!({}))?;
    session.call("Runtime.addBinding", &json!({ "name": BINDING }))?;
    size(session, open.size.0, open.size.1)?;
    let address = url::Url::from_file_path(&open.host).map_err(|()| "address".to_owned())?;
    // The frames are asked for once it has loaded: a page that is being swapped takes no such request.
    session.send("Page.navigate", &json!({ "url": address.as_str() }))?;
    // The frame that the window has not drawn yet.
    let mut unacked: Option<Value> = None;
    loop {
        session.timeout(super::PATIENCE)?;
        match asked.try_recv() {
            Ok(Do::Drawn) => {
                if let Some(frame) = unacked.take() {
                    session.send("Page.screencastFrameAck", &json!({ "sessionId": frame }))?;
                }
                continue;
            }
            Ok(Do::Size { width, height }) => {
                size(session, width, height)?;
                unacked = None;
                cast(session)?;
                continue;
            }
            Ok(what) => {
                act(session, what)?;
                continue;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return Ok(()),
        }
        session.timeout(TICK)?;
        let said: Value = match session.socket.read() {
            Ok(Message::Text(text)) => serde_json::from_str(&text).unwrap_or_default(),
            Ok(_) => continue,
            Err(Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(error) => return Err(error.to_string()),
        };
        let params = &said["params"];
        let heard = match said["method"].as_str() {
            Some("Page.screencastFrame") => {
                unacked = Some(params["sessionId"].clone());
                picture(params["data"].as_str().unwrap_or_default()).map(Heard::Picture)
            }
            Some("Page.loadEventFired") => {
                cast(session)?;
                None
            }
            Some("Runtime.bindingCalled") if params["name"] == BINDING => params["payload"]
                .as_str()
                .map(str::to_owned)
                .map(Heard::Said),
            Some("Inspector.targetCrashed" | "Target.detachedFromTarget")
                if said["sessionId"].as_str() == session.page.as_deref() =>
            {
                return Err("the page ended".to_owned());
            }
            _ => None,
        };
        if let Some(heard) = heard
            && events.send_blocking(heard).is_err()
        {
            return Ok(());
        }
    }
}

/// The tallest page that is drawn as a picture.
const TALLEST_PICTURE: f64 = 4000.0;

/// A picture of `document`, `width` wide at `scale`, and at least as tall as the room of a preview. Nothing of it
/// runs, and the browser of `profile`, which draws nothing else, reaches nothing.
pub fn snapshot(
    profile: &Path,
    program: Option<&Path>,
    document: &str,
    (width, scale): (u32, f32),
) -> Result<image::RgbaImage, String> {
    static STARTING: Mutex<()> = Mutex::new(());
    let mut session = {
        let _one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        let running = Session::connect(profile)
            .ok()
            .and_then(|mut session| session.pages().ok().map(|_| session));
        if let Some(session) = running {
            session
        } else {
            let program = program.map(Path::to_string_lossy);
            // No name is looked up, and what needs none goes to a proxy that is not there.
            let arguments = [
                "--host-resolver-rules=MAP * ~NOTFOUND",
                "--proxy-server=http://127.0.0.1:9",
                "--proxy-bypass-list=<-loopback>",
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            ];
            start_private(profile, program.as_deref(), &arguments.map(str::to_owned))?;
            Session::connect(profile)?
        }
    };
    let new = json!({ "url": "about:blank", "newWindow": true });
    let target = session.call("Target.createTarget", &new)?["targetId"].clone();
    let drawn = draw(&mut session, &target, document, (width, scale));
    session.page = None;
    let _ = session.send("Target.closeTarget", &json!({ "targetId": target }));
    drawn
}

fn draw(
    session: &mut Session,
    target: &Value,
    document: &str,
    (width, scale): (u32, f32),
) -> Result<image::RgbaImage, String> {
    let attached = session.call(
        "Target.attachToTarget",
        &json!({ "targetId": target, "flatten": true }),
    )?;
    session.page = attached["sessionId"].as_str().map(str::to_owned);
    session.timeout(super::PATIENCE)?;
    session.call("Page.enable", &json!({}))?;
    session.call(
        "Emulation.setScriptExecutionDisabled",
        &json!({ "value": true }),
    )?;
    let metrics = |height: u32| json!({ "width": width, "height": height, "deviceScaleFactor": scale, "mobile": false });
    session.call("Emulation.setDeviceMetricsOverride", &metrics(200))?;
    let frame = session.call("Page.getFrameTree", &json!({}))?["frameTree"]["frame"]["id"].clone();
    session.call(
        "Page.setDocumentContent",
        &json!({ "frameId": frame, "html": document }),
    )?;
    let size = session.call("Page.getLayoutMetrics", &json!({}))?;
    let height = size["cssContentSize"]["height"]
        .as_f64()
        .unwrap_or_default();
    let shot = session.call(
        "Page.captureScreenshot",
        &json!({
            "format": "png", "captureBeyondViewport": true,
            "clip": { "x": 0, "y": 0, "width": width, "height": height.clamp(200.0, TALLEST_PICTURE), "scale": 1 },
        }),
    )?;
    picture(shot["data"].as_str().unwrap_or_default()).ok_or_else(String::new)
}

fn act(session: &mut Session, what: Do) -> Result<(), String> {
    let (method, params) = match what {
        Do::Mouse {
            kind,
            x,
            y,
            count,
            modifiers,
        } => {
            let (kind, held) = match kind {
                Mouse::Press => ("mousePressed", true),
                Mouse::Release => ("mouseReleased", false),
                Mouse::Move(held) => ("mouseMoved", held),
            };
            let button = if held || kind == "mouseReleased" {
                "left"
            } else {
                "none"
            };
            (
                "Input.dispatchMouseEvent",
                json!({ "type": kind, "x": x, "y": y, "button": button, "buttons": i32::from(held),
                    "clickCount": count, "modifiers": modifiers }),
            )
        }
        Do::Wheel {
            x,
            y,
            right,
            down,
            modifiers,
        } => (
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": right,
                "deltaY": down,
                "modifiers": modifiers }),
        ),
        Do::Key(key) => return press(session, &key),
        Do::Text(text) => ("Input.insertText", json!({ "text": text })),
        Do::Script(script) => ("Runtime.evaluate", json!({ "expression": script })),
        Do::Drawn | Do::Size { .. } => return Ok(()),
    };
    // Not waited for: the frames that come meanwhile must be read.
    session.send(method, &params)
}

fn press(session: &mut Session, key: &Key) -> Result<(), String> {
    let mut event = json!({ "key": key.name, "windowsVirtualKeyCode": key.code,
        "modifiers": key.modifiers, "type": if key.text.is_some() { "keyDown" } else { "rawKeyDown" } });
    if let Some(text) = &key.text {
        event["text"] = json!(text);
    }
    // Without a window of a desktop, the editing keys are named for the page.
    if key.modifiers == 2 {
        let command = match key.name.as_str() {
            "a" => Some("selectAll"),
            "c" => Some("copy"),
            "x" => Some("cut"),
            "z" => Some("undo"),
            _ => None,
        };
        if let Some(command) = command {
            event["commands"] = json!([command]);
        }
    }
    session.send("Input.dispatchKeyEvent", &event)?;
    event["type"] = json!("keyUp");
    if let Some(fields) = event.as_object_mut() {
        fields.remove("text");
        fields.remove("commands");
    }
    session.send("Input.dispatchKeyEvent", &event)
}

fn picture(data: &str) -> Option<image::RgbaImage> {
    let read = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let mut pixels = image::load_from_memory(&read).ok()?.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::net::TcpListener;
    use std::time::Instant;

    use orcxide_core::{
        ShownVisual, VisualLabels, VisualSaid, read_visual_message, visual_document,
    };

    use super::*;

    /// What the page says until `wanted` is among it.
    fn until(
        events: &async_channel::Receiver<Heard>,
        page: &Page,
        wanted: impl Fn(&VisualSaid) -> bool,
    ) -> VisualSaid {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match events.try_recv() {
                Ok(Heard::Picture(_)) => page.tell(Do::Drawn),
                Ok(Heard::Said(text)) => {
                    if let Some(said) = read_visual_message(&text, "chan").filter(&wanted) {
                        return said;
                    }
                }
                Ok(Heard::Lost) => panic!("lost"),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("nothing came");
    }

    /// Closes the browser of the test and removes what it kept, also when the test fails.
    struct Closed(PathBuf);

    impl Drop for Closed {
        fn drop(&mut self) {
            if let Ok(mut browser) = Session::connect(&self.0.join("profile")) {
                let _ = browser.call("Browser.close", &json!({}));
            }
            std::thread::sleep(Duration::from_secs(1));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[ignore = "starts a real browser"]
    fn a_real_browser_draws_a_page_without_running_it_or_letting_it_out() {
        let root = std::env::temp_dir().join(format!("orcxide-preview-run-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        let _closed = Closed(root.clone());
        let listener = TcpListener::bind("127.0.0.1:0").expect("bound");
        listener.set_nonblocking(true).expect("set");
        let port = listener.local_addr().expect("bound").port();
        // Red on top; the script would paint it green, and the last block stands below the room of a preview.
        let document = format!(
            "<!doctype html><body style=\"margin:0\"><div id=\"a\" style=\"height:300px;background:#f00\"></div>\
             <div style=\"height:100px;background:#00f\"></div><img src=\"http://127.0.0.1:{port}/i\">\
             <script>document.getElementById('a').style.background='#0f0'</script>"
        );
        let drawn = snapshot(&root.join("profile"), None, &document, (100, 2.0)).expect("drawn");
        assert_eq!(drawn.width(), 200);
        assert!(drawn.height() >= 800, "{}", drawn.height());
        // Blue before red.
        assert!(drawn.get_pixel(10, 10).0[2] > 200 && drawn.get_pixel(10, 10).0[1] < 60);
        assert!(drawn.get_pixel(10, 700).0[0] > 200);
        std::thread::sleep(Duration::from_secs(1));
        assert!(listener.accept().is_err(), "the page reached this computer");
    }

    #[test]
    #[ignore = "starts a real browser"]
    fn a_real_browser_runs_a_page_that_is_clicked_typed_into_and_kept_from_the_rest() {
        let root = std::env::temp_dir().join(format!("orcxide-visual-run-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        let _closed = Closed(root.clone());
        // The button and the field say what happened, and what the page could reach, as copies.
        let html = "<body style=\"margin:0\"><button style=\"width:200px;height:50px\" \
            onclick=\"tell('clicked')\">b</button><br><input style=\"width:200px;height:50px\" \
            oninput=\"tell(this.value)\"><a href=\"https://example.com/\" style=\"display:block;height:50px\">l</a>\
            <script>function tell(t){window.parent.postMessage({channel:'chan',type:'orcxide-visual-copy',text:t},'*')}\
            var out=[];try{parent.document.title;out.push('parent')}catch(e){}\
            try{localStorage.setItem('a','1')}catch(e){out.push('nostorage')}\
            new Image().src='http://127.0.0.1:PORT/image';\
            fetch('http://127.0.0.1:PORT/').then(()=>out.push('net'),()=>{}).finally(()=>tell('reach:'+out.join()))\
            </script>";
        // Something of this computer that would hear the page.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bound");
        listener.set_nonblocking(true).expect("set");
        let port = listener.local_addr().expect("bound").port().to_string();
        let html = &html.replace("PORT", &port);
        let labels = VisualLabels {
            not_found: "",
            not_an_image: "",
            too_large: "",
            unavailable: "",
        };
        let document = visual_document(&ShownVisual {
            html,
            folder: &root,
            tokens: &[("--background", "#ffffff".to_owned())],
            dark: false,
            channel: "chan",
            nonce: "0123456789abcdef",
            labels,
        });
        let host = root.join("host.html");
        fs::write(&host, document.host).expect("written");
        let (tell, events) = async_channel::unbounded();
        let open = Open {
            profile: root.join("profile"),
            program: None,
            host,
            size: (400, 200, 2.),
        };
        let page = Page::open(open, tell);
        let copy = |text: &'static str| {
            move |said: &VisualSaid| *said == VisualSaid::Copy(text.to_owned())
        };
        until(&events, &page, copy("reach:"));
        // A person clicks what is drawn; a page takes no click before the frame has been painted. The picture
        // has every pixel of a screen at twice the scale.
        let settled = Instant::now() + Duration::from_secs(1);
        let mut drawn = (0, 0);
        while Instant::now() < settled {
            if let Ok(Heard::Picture(picture)) = events.try_recv() {
                drawn = picture.dimensions();
                page.tell(Do::Drawn);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(drawn, (800, 400));
        let click = |x: f32, y: f32| {
            for kind in [Mouse::Press, Mouse::Release] {
                page.tell(Do::Mouse {
                    kind,
                    x,
                    y,
                    count: 1,
                    modifiers: 0,
                });
            }
        };
        click(20., 20.);
        until(&events, &page, copy("clicked"));
        click(20., 75.);
        page.tell(Do::Key(Key {
            name: "h".to_owned(),
            code: 72,
            text: Some("h".to_owned()),
            modifiers: 0,
        }));
        page.tell(Do::Text("いい".to_owned()));
        until(&events, &page, copy("hいい"));
        click(20., 125.);
        until(&events, &page, |said| {
            *said == VisualSaid::Link("https://example.com/".to_owned())
        });
        drop(page);
        assert!(listener.accept().is_err(), "the page reached this computer");
    }
}
