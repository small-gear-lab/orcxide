//! A Chromium of its own, with its own profile, driven over the `DevTools` protocol: for `orcxide browser` and for the
//! browser view of the window. The browser of the user and its profile are not touched.

use std::fs;
use std::net::TcpStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::i18n::{tr, trf};

/// How long the browser is waited for, to start or to load a page.
const PATIENCE: Duration = Duration::from_secs(30);

/// Numbers what can be pressed or filled, and lists it with the text around it.
pub const SNAPSHOT: &str = r"(() => {
  const acts = 'a[href],button,input,textarea,select,summary,[role=button],[onclick],[contenteditable=true]';
  let number = 0;
  const lines = [document.title + ' — ' + location.href];
  for (const element of document.querySelectorAll('[data-orcxide-ref]')) element.removeAttribute('data-orcxide-ref');
  for (const element of document.querySelectorAll(acts + ',h1,h2,h3,h4,p,li,td,th,label,pre')) {
    if (!element.getClientRects().length) continue;
    const act = element.matches(acts);
    if (!act && element.querySelector(acts + ',p,li')) continue;
    const secret = element.type === 'password';
    const said = (secret ? '' : element.value) || element.innerText || element.getAttribute('aria-label')
      || element.placeholder || element.name || '';
    const text = String(said).replace(/\s+/g, ' ').trim().slice(0, 200);
    const kind = element.tagName.toLowerCase() + (element.tagName === 'INPUT' ? ':' + element.type : '');
    if (act) {
      element.setAttribute('data-orcxide-ref', ++number);
      lines.push('[' + number + '] ' + kind + ' ' + JSON.stringify(text));
    } else if (text) {
      lines.push(kind + ' ' + text);
    }
  }
  return lines.join('\n');
})()";

/// A connection to the browser.
pub struct Session {
    socket: WebSocket<TcpStream>,
    last: u64,
    /// The page that is spoken to, once one is attached.
    page: Option<String>,
}

impl Session {
    /// Connect to the browser that says where it listens in `profile`.
    pub fn connect(profile: &Path) -> Result<Self, String> {
        let gone = || tr("no browser is running: `orcxide browser open URL` starts one").to_owned();
        let said = fs::read_to_string(profile.join("DevToolsActivePort")).map_err(|_| gone())?;
        let (port, path) = said.trim().split_once('\n').ok_or_else(gone)?;
        let port: u16 = port.parse().map_err(|_| gone())?;
        let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|_| gone())?;
        stream
            .set_read_timeout(Some(PATIENCE))
            .map_err(|error| error.to_string())?;
        let (socket, _) = tungstenite::client(format!("ws://127.0.0.1:{port}{path}"), stream)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            socket,
            last: 0,
            page: None,
        })
    }

    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        self.last += 1;
        let mut request = json!({ "id": self.last, "method": method, "params": params });
        if let Some(page) = &self.page {
            request["sessionId"] = json!(page);
        }
        self.socket
            .send(Message::text(request.to_string()))
            .map_err(|error| error.to_string())?;
        loop {
            let message = self.socket.read().map_err(|error| error.to_string())?;
            let Message::Text(text) = message else {
                continue;
            };
            let answer: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
            // What the browser says on its own has no number.
            if answer["id"] != self.last {
                continue;
            }
            if let Some(error) = answer["error"]["message"].as_str() {
                return Err(format!("{method}: {error}"));
            }
            return Ok(answer["result"].clone());
        }
    }

    /// Speak to the first page from here on.
    pub fn attach(&mut self) -> Result<(), String> {
        let targets = self.call("Target.getTargets", &json!({}))?;
        let page = targets["targetInfos"]
            .as_array()
            .and_then(|all| all.iter().find(|target| target["type"] == "page"))
            .map(|target| target["targetId"].clone());
        let target = match page {
            Some(target) => target,
            None => self.call("Target.createTarget", &json!({ "url": "about:blank" }))?["targetId"]
                .clone(),
        };
        let attached = self.call(
            "Target.attachToTarget",
            &json!({ "targetId": target, "flatten": true }),
        )?;
        self.page = attached["sessionId"].as_str().map(str::to_owned);
        Ok(())
    }

    pub fn evaluate(&mut self, script: &str) -> Result<Value, String> {
        let answer = self.call(
            "Runtime.evaluate",
            &json!({ "expression": script, "returnByValue": true }),
        )?;
        if let Some(thrown) = answer["exceptionDetails"]["exception"]["description"].as_str() {
            return Err(thrown.to_owned());
        }
        Ok(answer["result"]["value"].clone())
    }

    pub fn wait_for_the_page(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + PATIENCE;
        while self.evaluate("document.readyState")? != "complete" {
            if Instant::now() > deadline {
                return Err(tr("the page did not finish loading").to_owned());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Run `then` on the element that the last snapshot numbered `reference`.
    pub fn on_element(&mut self, reference: &str, then: &str) -> Result<(), String> {
        let number: u32 = reference
            .trim_matches(['[', ']'])
            .parse()
            .map_err(|_| trf("{} is not a number of the snapshot", &[reference]))?;
        let script = format!(
            "(() => {{ const e = document.querySelector('[data-orcxide-ref=\"{number}\"]'); \
             if (!e) return false; e.scrollIntoView({{block: 'center'}}); {then}; return true; }})()"
        );
        if self.evaluate(&script)? == true {
            Ok(())
        } else {
            Err(trf(
                "there is no [{}]: take a snapshot again",
                &[&number.to_string()],
            ))
        }
    }
}

/// The first of these that is installed, when the configuration names none.
const PROGRAMS: [&str; 4] = [
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
];

pub fn start(profile: &Path, program: Option<&str>) -> Result<(), String> {
    fs::create_dir_all(profile).map_err(|error| error.to_string())?;
    let said = profile.join("DevToolsActivePort");
    let _ = fs::remove_file(&said);
    let search = std::env::var_os("PATH").unwrap_or_default();
    let program = program
        .map(PathBuf::from)
        .or_else(|| {
            PROGRAMS
                .iter()
                .find_map(|name| orcxide_core::find_command(name, &search))
        })
        .ok_or_else(|| tr("no Chromium is installed: set browser.program"))?;
    let mut command = Command::new(&program);
    command
        .arg(format!("--user-data-dir={}", profile.display()))
        // A port of the browser that only this machine reaches; it chooses the number.
        .args(["--remote-debugging-port=0", "--no-first-run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if !set("WAYLAND_DISPLAY") && !set("DISPLAY") {
        command.arg("--headless=new");
    }
    command
        .arg("about:blank")
        .spawn()
        .map_err(|error| format!("{}: {error}", program.display()))?;
    let deadline = Instant::now() + PATIENCE;
    while !fs::read_to_string(&said).is_ok_and(|text| text.trim().contains('\n')) {
        if Instant::now() > deadline {
            return Err(tr("the browser did not say where it listens").to_owned());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// The directory of the profile named in the configuration.
pub fn profile_directory(name: Option<&str>) -> Result<PathBuf, String> {
    let runtime = orcxide_protocol::runtime_directory()
        .ok_or_else(|| tr("there is no home directory").to_owned())?;
    let name = name.filter(|name| {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        !name.is_empty() && name.chars().all(plain)
    });
    Ok(runtime
        .path()
        .join("browser")
        .join(name.unwrap_or("default")))
}

/// A connection to a page of the browser, which is started first when it does not run.
pub fn session(profile: &Path, program: Option<&str>) -> Result<Session, String> {
    if Session::connect(profile).is_err() {
        start(profile, program)?;
    }
    let mut session = Session::connect(profile)?;
    session.attach()?;
    Ok(session)
}

impl Session {
    pub fn navigate(&mut self, url: &str) -> Result<(), String> {
        let answer = self.call("Page.navigate", &json!({ "url": url }))?;
        if let Some(error) = answer["errorText"].as_str() {
            return Err(format!("{url}: {error}"));
        }
        self.wait_for_the_page()
    }

    /// A picture of what the page shows, as PNG.
    pub fn picture(&mut self) -> Result<Vec<u8>, String> {
        let picture = self.call("Page.captureScreenshot", &json!({ "format": "png" }))?;
        base64::engine::general_purpose::STANDARD
            .decode(picture["data"].as_str().unwrap_or_default())
            .map_err(|error| error.to_string())
    }

    /// Give the page the size it is shown at, one pixel of the picture for one of the window.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            &json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        )
        .map(drop)
    }

    /// Press and release the left button at a point of the page.
    pub fn press(&mut self, x: f32, y: f32) -> Result<(), String> {
        for kind in ["mousePressed", "mouseReleased"] {
            self.call(
                "Input.dispatchMouseEvent",
                &json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 }),
            )?;
        }
        self.wait_for_the_page()
    }

    /// Type where the page has the keyboard, then press Enter.
    pub fn enter(&mut self, text: &str) -> Result<(), String> {
        self.call("Input.insertText", &json!({ "text": text }))?;
        for kind in ["keyDown", "keyUp"] {
            self.call(
                "Input.dispatchKeyEvent",
                &json!({ "type": kind, "key": "Enter", "code": "Enter", "text": "\r",
                    "windowsVirtualKeyCode": 13 }),
            )?;
        }
        self.wait_for_the_page()
    }

    /// What is at a point of the page, said for an agent: where it is and how it is written.
    pub fn element_at(&mut self, x: f32, y: f32) -> Result<String, String> {
        let script = format!("({ELEMENT})({x}, {y})");
        let said = self.evaluate(&script)?;
        said.as_str()
            .map(str::to_owned)
            .ok_or_else(|| tr("there is no element there").to_owned())
    }
}

/// The address, the selector and the markup of the element at a point.
const ELEMENT: &str = r"(x, y) => {
  let element = document.elementFromPoint(x, y);
  if (!element) return null;
  const path = [];
  for (let e = element; e && e.nodeType === 1; e = e.parentElement) {
    if (e.id) { path.unshift('#' + CSS.escape(e.id)); break; }
    const same = e.parentElement ? [...e.parentElement.children].filter(c => c.tagName === e.tagName) : [e];
    path.unshift(e.tagName.toLowerCase() + (same.length > 1 ? ':nth-of-type(' + (same.indexOf(e) + 1) + ')' : ''));
  }
  const secret = element.matches('input[type=password]');
  const markup = secret ? '<input type=password>' : element.outerHTML.slice(0, 2000);
  return location.href + '\n' + path.join(' > ') + '\n' + markup;
}";

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn no_string_of_the_scripts_is_broken_over_lines() {
        for script in [SNAPSHOT, ELEMENT] {
            for line in script.lines() {
                assert_eq!(line.matches('\'').count() % 2, 0, "{line}");
            }
        }
    }

    #[test]
    fn the_answer_of_a_call_is_told_apart_from_what_else_is_said() {
        let profile = std::env::temp_dir().join(format!("orcxide-cdp-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        fs::write(
            profile.join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x\n"),
        )
        .expect("write");
        // Stands in for the browser.
        let browser = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("handshake");
            for answers in [
                [
                    r#"{"method":"Page.loaded"}"#,
                    r#"{"id":1,"result":{"value":7}}"#,
                ],
                [
                    r#"{"id":1,"result":{}}"#,
                    r#"{"id":2,"error":{"message":"no"}}"#,
                ],
            ] {
                socket.read().expect("a request");
                for answer in answers {
                    socket.send(Message::text(answer)).expect("answer");
                }
            }
        });
        let mut session = Session::connect(&profile).expect("connect");
        assert_eq!(session.call("A.a", &json!({})), Ok(json!({"value": 7})));
        assert_eq!(session.call("B.b", &json!({})), Err("B.b: no".to_owned()));
        browser.join().expect("the stand-in");
        fs::remove_dir_all(&profile).expect("remove");
    }
}
