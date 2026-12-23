//! `orcxide browser`: a Chromium of its own, with its own profile, that an agent drives over the `DevTools` protocol:
//! open a page, list what is on it, press and fill what was listed, take a picture. The browser of the user and its
//! profile are not touched.

use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use super::usage;
use crate::config::Config;

/// How long the browser is waited for, to start or to load a page.
const PATIENCE: Duration = Duration::from_secs(30);

/// Numbers what can be pressed or filled, and lists it with the text around it.
const SNAPSHOT: &str = r"(() => {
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
struct Session {
    socket: WebSocket<TcpStream>,
    last: u64,
    /// The page that is spoken to, once one is attached.
    page: Option<String>,
}

impl Session {
    /// Connect to the browser that says where it listens in `profile`.
    fn connect(profile: &Path) -> Result<Self, String> {
        let gone = || "no browser is running: `orcxide browser open URL` starts one".to_owned();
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

    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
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
    fn attach(&mut self) -> Result<(), String> {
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

    fn evaluate(&mut self, script: &str) -> Result<Value, String> {
        let answer = self.call(
            "Runtime.evaluate",
            &json!({ "expression": script, "returnByValue": true }),
        )?;
        if let Some(thrown) = answer["exceptionDetails"]["exception"]["description"].as_str() {
            return Err(thrown.to_owned());
        }
        Ok(answer["result"]["value"].clone())
    }

    fn wait_for_the_page(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + PATIENCE;
        while self.evaluate("document.readyState")? != "complete" {
            if Instant::now() > deadline {
                return Err("the page did not finish loading".to_owned());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Run `then` on the element that the last snapshot numbered `reference`.
    fn on_element(&mut self, reference: &str, then: &str) -> Result<(), String> {
        let number: u32 = reference
            .trim_matches(['[', ']'])
            .parse()
            .map_err(|_| usage())?;
        let script = format!(
            "(() => {{ const e = document.querySelector('[data-orcxide-ref=\"{number}\"]'); \
             if (!e) return false; e.scrollIntoView({{block: 'center'}}); {then}; return true; }})()"
        );
        if self.evaluate(&script)? == true {
            Ok(())
        } else {
            Err(format!("there is no [{number}]: take a snapshot again"))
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

fn start(profile: &Path, program: Option<&str>) -> Result<(), String> {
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
        .ok_or("no Chromium is installed: set browser.program")?;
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
            return Err("the browser did not say where it listens".to_owned());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

pub fn run(here: &Path, words: &[String], out: &mut impl Write) -> Result<(), String> {
    let runtime = orcxide_protocol::runtime_directory().ok_or("there is no home directory")?;
    let profile = runtime.path().join("browser");
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let said = |error: std::io::Error| error.to_string();
    if let ["open", url] = words[..] {
        if Session::connect(&profile).is_err() {
            start(&profile, Config::load()?.browser.program.as_deref())?;
        }
        let mut session = Session::connect(&profile)?;
        session.attach()?;
        // A file of the directory the command is given in may be named without a scheme.
        let file = here.join(url);
        let url = if file.is_file() {
            format!("file://{}", file.display())
        } else {
            url.to_owned()
        };
        let answer = session.call("Page.navigate", &json!({ "url": url }))?;
        if let Some(error) = answer["errorText"].as_str() {
            return Err(format!("{url}: {error}"));
        }
        return session.wait_for_the_page();
    }
    let mut session = Session::connect(&profile)?;
    if words == ["stop"] {
        return session.call("Browser.close", &json!({})).map(drop);
    }
    session.attach()?;
    match words[..] {
        ["snapshot"] => {
            let listed = session.evaluate(SNAPSHOT)?;
            writeln!(out, "{}", listed.as_str().unwrap_or_default()).map_err(said)
        }
        ["click", reference] => {
            session.on_element(reference, "e.click()")?;
            session.wait_for_the_page()
        }
        ["fill", reference, text] => {
            session.on_element(reference, "e.focus(); if (e.select) e.select()")?;
            session.call("Input.insertText", &json!({ "text": text }))?;
            session.on_element(
                reference,
                "e.dispatchEvent(new Event('change', {bubbles: true}))",
            )
        }
        ["screenshot", file] => {
            let picture = session.call("Page.captureScreenshot", &json!({ "format": "png" }))?;
            let picture = base64::engine::general_purpose::STANDARD
                .decode(picture["data"].as_str().unwrap_or_default())
                .map_err(|error| error.to_string())?;
            fs::write(here.join(file), picture).map_err(said)
        }
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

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
