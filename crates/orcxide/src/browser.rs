//! A Chromium of its own, with its own profile, driven over the `DevTools` protocol: for `orcxide browser` and for the
//! browser view of the window. The browser of the user and its profile are not touched.

use std::fs;
use std::io::Read as _;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::Serialize;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::design::{self, Picked};
use crate::i18n::{tr, trf};
use display::Scheme;
use viewport::Preset;

pub mod address;
pub mod agent_cursor;
pub mod context;
pub mod cookies;
pub mod dialogs;
pub mod display;
pub mod downloads;
pub mod extensions;
pub mod external;
pub mod failure;
pub mod favicon;
pub mod history;
pub mod hold;
pub mod import;
pub mod kagi;
pub mod links;
pub mod live;
pub mod memory;
pub mod owner;
pub mod passwords;
pub mod profile;
pub mod profiles;
pub mod route;
pub mod site_permissions;
pub mod socks;
pub mod tabs;
pub mod view;
pub mod viewport;
pub mod visual;
pub mod zoom;

/// How long the browser is waited for, to start or to load a page.
const PATIENCE: Duration = Duration::from_secs(30);

macro_rules! snapshot_script {
    () => {
        r"((how) => {
  const acts = 'a[href],button,input,textarea,select,summary,[role=button],[onclick],[contenteditable=true]';
  const root = how.selector ? document.querySelector(how.selector) : document.documentElement;
  if (!root) return null;
  let number = 0;
  const lines = [document.title + ' — ' + location.href];
  for (const element of document.querySelectorAll('[data-orcxide-ref]')) element.removeAttribute('data-orcxide-ref');
  const wanted = acts + ',h1,h2,h3,h4,p,li,td,th,label,pre';
  const found = [...root.querySelectorAll(wanted)];
  if (root.matches(wanted)) found.unshift(root);
  const depth = (element) => {
    let count = 0;
    for (let at = element; at && at !== document.body && at !== root; at = at.parentElement) {
      if (!(/^(DIV|SPAN)$/.test(at.tagName) && !at.hasAttribute('role'))) count += 1;
    }
    return count;
  };
  for (const element of found) {
    if (!element.getClientRects().length) continue;
    const act = element.matches(acts);
    if (!act && (how.interactive || element.querySelector(acts + ',p,li'))) continue;
    if (how.depth && depth(element) > how.depth) continue;
    const secret = element.type === 'password';
    const said = (secret ? '' : element.value) || element.innerText || element.getAttribute('aria-label')
      || element.placeholder || element.name || '';
    const text = String(said).replace(/\s+/g, ' ').trim().slice(0, 200);
    const kind = element.tagName.toLowerCase() + (element.tagName === 'INPUT' ? ':' + element.type : '');
    if (act) {
      element.setAttribute('data-orcxide-ref', ++number);
      const url = how.urls && element.tagName === 'A' ? ' url=' + element.href : '';
      lines.push('[' + number + '] ' + kind + ' ' + JSON.stringify(text) + url);
    } else if (text) {
      lines.push(kind + ' ' + text);
    }
  }
  return lines.join('\n');
})"
    };
}

/// Lists a page as `SNAPSHOT` does, narrowed by what it is given: `interactive`, `depth`, `selector` and `urls`. Gives
/// nothing when no element matches the selector.
pub const SNAPSHOT_WITH: &str = snapshot_script!();

/// Numbers what can be pressed or filled, and lists it with the text around it.
pub const SNAPSHOT: &str = concat!(snapshot_script!(), "({})");

/// Draws a box with its number over everything `SNAPSHOT` numbered, which has to have run, and says what each one is.
/// With `whole`, those out of sight too.
pub const ANNOTATE: &str = r"((whole) => {
  const layer = document.createElement('div');
  layer.setAttribute('data-orcxide-annotations', '');
  layer.style.cssText = 'position:absolute;left:0;top:0;width:0;height:0;z-index:2147483647;pointer-events:none';
  const found = [];
  const roles = { a: 'link', button: 'button', summary: 'button', select: 'combobox', textarea: 'textbox' };
  const inputs = { checkbox: 'checkbox', radio: 'radio', button: 'button', submit: 'button', reset: 'button',
    range: 'slider', search: 'searchbox' };
  for (const element of document.querySelectorAll('[data-orcxide-ref]')) {
    const box = element.getBoundingClientRect();
    if (!box.width || !box.height) continue;
    if (!whole && (box.bottom < 0 || box.right < 0 || box.top > innerHeight || box.left > innerWidth)) continue;
    const number = Number(element.getAttribute('data-orcxide-ref'));
    const tag = element.tagName.toLowerCase();
    const role = element.getAttribute('role') || (tag === 'input' ? inputs[element.type] || 'textbox' : roles[tag] || tag);
    const own = tag === 'input' || tag === 'textarea' || tag === 'select' ? '' : element.innerText;
    const said = element.getAttribute('aria-label') || own || (element.labels && element.labels[0]
      && element.labels[0].innerText) || element.placeholder || element.name || '';
    const name = String(said).replace(/\s+/g, ' ').trim().slice(0, 100);
    const left = box.left + scrollX, top = box.top + scrollY;
    const outline = document.createElement('div');
    outline.style.cssText = `position:absolute;left:${left}px;top:${top}px;width:${box.width}px;`
      + `height:${box.height}px;box-sizing:border-box;border:2px solid #e5484d`;
    const label = document.createElement('div');
    label.textContent = '[' + number + ']';
    label.style.cssText = `position:absolute;left:${left}px;top:${Math.max(0, top - 14)}px;`
      + 'font:bold 11px/14px monospace;color:#fff;background:#e5484d;padding:0 2px';
    layer.append(outline, label);
    found.push({ ref: 'e' + number, number, role, name,
      box: { x: left, y: top, width: box.width, height: box.height } });
  }
  document.documentElement.append(layer);
  return found;
})";

/// Takes away what `ANNOTATE` drew.
pub const UNANNOTATE: &str = r"(() => {
  for (const layer of document.querySelectorAll('[data-orcxide-annotations]')) layer.remove();
})()";

/// A box over the page, in the coordinates of the whole page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Outline {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// It stays where it is in the screen when the page is scrolled.
    pub fixed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<usize>,
}

/// How long the page is given to begin what an input asked of it, before it is waited for and looked at.
const SETTLE: Duration = Duration::from_millis(200);

/// Where a page is, and whether its history goes on from there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub url: String,
    pub back: bool,
    pub forward: bool,
}

/// A key as the page is told it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// What the page reads as the `key` of the event.
    pub name: String,
    /// The number Windows has for the key, which is what Chromium edits by. 0 for a key that has none.
    pub code: u32,
    /// What the key types, if it types.
    pub text: Option<String>,
    /// Alt 1, Control 2, Meta 4, Shift 8.
    pub modifiers: u32,
}

/// The file of the profile that names the page the view shows: the one that is spoken to, also by `orcxide browser`.
const SHOWN: &str = "orcxide-page";

/// The file of the profile that says when something other than the view spoke to the browser last.
const DRIVEN: &str = "orcxide-driven";

/// Note that the browser of `profile` is driven from the command line, as agents do.
pub fn mark_driven(profile: &Path) {
    // Without the note the person may be offered an import on a page an agent opened, which changes nothing by itself.
    let _ = fs::write(profile.join(DRIVEN), "");
}

/// When the browser of `profile` was last driven from the command line.
pub fn driven_at(profile: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(profile.join(DRIVEN)).ok()?.modified().ok()
}

/// A tab of the browser. Its title and address are what the page says: they are shown and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTab {
    pub id: String,
    pub title: String,
    pub url: String,
    /// The tab whose page opened this one.
    pub opener: Option<String>,
}

/// What the browser is told to press a key and release it.
pub fn key_events(key: &Key) -> [Value; 2] {
    let mut down = json!({ "key": key.name, "windowsVirtualKeyCode": key.code,
        "modifiers": key.modifiers });
    let mut up = down.clone();
    // A key that types nothing is "raw": Chromium does not wait for what it types.
    down["type"] = json!(if key.text.is_some() {
        "keyDown"
    } else {
        "rawKeyDown"
    });
    if let Some(text) = &key.text {
        down["text"] = json!(text);
    }
    up["type"] = json!("keyUp");
    [down, up]
}

/// A connection to the browser.
pub struct Session {
    socket: WebSocket<TcpStream>,
    last: u64,
    profile: PathBuf,
    /// The page that is spoken to, once one is attached.
    page: Option<String>,
    /// The tab that `page` is of.
    tab: String,
    /// The workspace whose tabs are spoken to; none for a connection that is of no workspace.
    workspace: Option<String>,
    /// How many dialogs are open: while one is, a page answers nothing, however long it takes a person.
    open: Arc<AtomicUsize>,
    /// Who speaks is an agent: the tabs that it uses are left loaded.
    agent: bool,
    /// The developer tools that were docked when the tabs were listed last, as `(tab, tools)`.
    docked: Vec<(String, String)>,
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
            profile: profile.to_owned(),
            page: None,
            tab: String::new(),
            workspace: None,
            open: Arc::default(),
            agent: false,
            docked: Vec::new(),
        })
    }

    /// Speak of the tabs of `workspace` from here on: what is opened is its own, and of the others none is shown
    /// without being asked for.
    pub fn in_workspace(&mut self, workspace: String) {
        self.workspace = Some(workspace);
    }

    /// Speak as an agent from here on.
    pub const fn for_agent(&mut self) {
        self.agent = true;
    }

    /// Give the tab `id` to the workspace of this connection, whatever it was of: it is one that is brought back.
    pub fn claim(&self, id: &str) -> Result<(), String> {
        let Some(workspace) = &self.workspace else {
            return Ok(());
        };
        let mut kept = tabs::Tabs::read(&self.profile);
        kept.give(id, workspace);
        kept.keep(&self.profile)
    }

    /// The tabs of the workspace this connection is of; all of them without one.
    pub fn own_pages(&mut self) -> Result<Vec<BrowserTab>, String> {
        let pages = self.pages()?;
        let Some(workspace) = &self.workspace else {
            return Ok(pages);
        };
        let mut kept = tabs::Tabs::read(&self.profile);
        kept.follow(&pages);
        Ok(kept.of(workspace, &pages).cloned().collect())
    }

    /// Wait for the answers of the page as long as one of the `open` dialogs may hold it.
    pub fn wait_behind(&mut self, open: Arc<AtomicUsize>) {
        self.open = open;
    }

    /// Do `then` with `patience` for each answer.
    fn within<T>(
        &mut self,
        patience: Duration,
        then: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        self.timeout(patience)?;
        let done = then(self);
        self.timeout(PATIENCE)?;
        done
    }

    fn timeout(&self, patience: Duration) -> Result<(), String> {
        self.socket
            .get_ref()
            .set_read_timeout(Some(patience))
            .map_err(|error| error.to_string())
    }

    /// Listen to the dialogs of the tab `id`, without making it the one that is shown.
    fn listen(&mut self, id: &str) -> Result<(), String> {
        let attached = self.call(
            "Target.attachToTarget",
            &json!({ "targetId": id, "flatten": true }),
        )?;
        self.page = attached["sessionId"].as_str().map(str::to_owned);
        id.clone_into(&mut self.tab);
        self.call("Page.enable", &json!({})).map(drop)
    }

    /// Speak to the tab `id` from here on, asking its page nothing.
    #[cfg(test)]
    pub fn attach_quietly(&mut self, id: &str) -> Result<(), String> {
        self.page = None;
        let attached = self.call(
            "Target.attachToTarget",
            &json!({ "targetId": id, "flatten": true }),
        )?;
        self.page = attached["sessionId"].as_str().map(str::to_owned);
        Ok(())
    }

    /// Wait for a download to be done, and give the name its file has.
    pub fn download(&mut self, until: Instant) -> Result<String, String> {
        self.timeout(Duration::from_millis(200))?;
        let done = loop {
            if Instant::now() > until {
                break Err(tr("no download was done in time").to_owned());
            }
            let said: Value = match self.socket.read() {
                Ok(Message::Text(text)) => serde_json::from_str(&text).unwrap_or_default(),
                Ok(_) => continue,
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(error) => break Err(error.to_string()),
            };
            if said["method"] != "Browser.downloadProgress" {
                continue;
            }
            match said["params"]["state"].as_str() {
                Some("completed") => {
                    break Ok(said["params"]["guid"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned());
                }
                Some("canceled") => break Err(tr("the download was canceled").to_owned()),
                _ => {}
            }
        };
        self.timeout(PATIENCE)?;
        done
    }

    /// Say something to the page, or to the browser when none is attached.
    fn send(&mut self, method: &str, params: &Value) -> Result<(), String> {
        self.last += 1;
        let mut request = json!({ "id": self.last, "method": method, "params": params });
        if let Some(page) = &self.page {
            request["sessionId"] = json!(page);
        }
        self.socket
            .send(Message::text(request.to_string()))
            .map_err(|error| error.to_string())
    }

    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        self.send(method, params)?;
        loop {
            let message = match self.socket.read() {
                Err(tungstenite::Error::Io(_)) if self.open.load(Ordering::SeqCst) > 0 => continue,
                read => read.map_err(|error| error.to_string())?,
            };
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

    /// Speak to the tab `id` for as long as `then` takes, without making it the one that is shown.
    fn on_target<T>(
        &mut self,
        id: &Value,
        then: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let page = self.page.take();
        let done = self
            .call(
                "Target.attachToTarget",
                &json!({ "targetId": id, "flatten": true }),
            )
            .and_then(|attached| {
                self.page = attached["sessionId"].as_str().map(str::to_owned);
                then(self)
            });
        self.page = page;
        done
    }

    /// Say something to the browser itself, whatever page is attached.
    pub fn of_browser(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let page = self.page.take();
        let answer = self.call(method, params);
        self.page = page;
        answer
    }

    /// Every tab there is, in no order that means anything.
    pub fn pages(&mut self) -> Result<Vec<BrowserTab>, String> {
        let targets = self.of_browser("Target.getTargets", &json!({}));
        let said = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let unloaded = memory::unloaded(&self.profile);
        let targets = targets?;
        let targets = targets["targetInfos"].as_array().into_iter().flatten();
        self.docked = targets.clone().filter_map(context::docked).collect();
        Ok(targets
            .filter(|target| target["type"] == "page" && context::docked(target).is_none())
            .map(|target| {
                let id = said(&target["targetId"]);
                // The browser lists what ended the process of an unloaded one.
                let (title, url) = unloaded.get(&id).map_or_else(
                    || (said(&target["title"]), said(&target["url"])),
                    |page| (page.title.clone(), page.url.clone()),
                );
                BrowserTab {
                    title,
                    url: kagi::redacted(&url).into_owned(),
                    opener: target["openerId"].as_str().map(str::to_owned),
                    id,
                }
            })
            .collect())
    }

    /// Speak to the page that is shown from here on: the first one when none has been chosen or it is gone. In a
    /// workspace, the one it showed last, another of its own, or an empty one.
    pub fn attach(&mut self) -> Result<(), String> {
        let pages = self.pages()?;
        let shown = self.shown();
        let found = if let Some(workspace) = &self.workspace {
            let mut kept = tabs::Tabs::read(&self.profile);
            kept.follow(&pages);
            kept.keep(&self.profile)?;
            let own: Vec<&BrowserTab> = kept.of(workspace, &pages).collect();
            let of = |id: Option<&str>| own.iter().find(|page| Some(page.id.as_str()) == id);
            let found = of(kept.shown(workspace))
                .or_else(|| of(Some(&shown)))
                .or_else(|| own.first());
            found.map(|page| page.id.clone())
        } else {
            let found = pages.iter().find(|page| page.id == shown);
            found.or_else(|| pages.first()).map(|page| page.id.clone())
        };
        match found {
            Some(id) => self.show(&id),
            None => self.open_page(),
        }
    }

    /// The tab that the workspace of this connection shows; without one, the page shown last.
    pub fn front(&self) -> String {
        let workspace = self.workspace.as_deref();
        let kept = workspace.map(|workspace| {
            let kept = tabs::Tabs::read(&self.profile);
            kept.shown(workspace).map(str::to_owned)
        });
        kept.flatten().unwrap_or_else(|| self.shown())
    }

    /// Speak to the page `id` from here on, and remember it as the one that is shown.
    /// Have the window show that the mouse is at `at` on the tab that is spoken to, and pressed there.
    pub fn point_at(&self, at: (f64, f64), press: bool) {
        agent_cursor::note(&self.profile, &self.tab, at, press);
    }

    pub fn show(&mut self, id: &str) -> Result<(), String> {
        self.page = None;
        let attached = self.call(
            "Target.attachToTarget",
            &json!({ "targetId": id, "flatten": true }),
        )?;
        self.page = attached["sessionId"].as_str().map(str::to_owned);
        if let Some(workspace) = &self.workspace {
            let mut kept = tabs::Tabs::read(&self.profile);
            kept.take(id, workspace);
            kept.show(id);
            kept.keep(&self.profile)?;
        }
        fs::write(self.profile.join(SHOWN), id).map_err(|error| error.to_string())?;
        if self.agent {
            memory::hold(&self.profile, id);
        }
        memory::wake(self, id)
    }

    /// The page that is shown, as it was chosen last.
    pub fn shown(&self) -> String {
        fs::read_to_string(self.profile.join(SHOWN)).unwrap_or_default()
    }

    /// Open an empty tab and show it.
    pub fn open_page(&mut self) -> Result<(), String> {
        self.page = None;
        // A window for each: of the tabs of one window only that in front draws, and each workspace has its own in
        // front. With windows on the desktop they stay tabs, not to fill it with windows.
        let new = json!({ "url": "about:blank", "newWindow": !has_window() });
        let created = self.call("Target.createTarget", &new)?;
        self.show(created["targetId"].as_str().unwrap_or_default())
    }

    /// Close the tab `id` and open nothing for it, as when it went to another profile. A browser whose last tab is
    /// closed ends.
    pub fn discard_page(&mut self, id: &str) -> Result<(), String> {
        self.page = None;
        // A browser without a window does not end by itself, and would be given an empty tab when next looked at.
        if self.pages()?.iter().all(|page| page.id == id) {
            profiles::close(&self.profile);
            return Ok(());
        }
        self.close_tools(id)?;
        self.call("Target.closeTarget", &json!({ "targetId": id }))
            .map(drop)
    }

    /// Close the tab `id`. When it is the one shown, `next` is shown instead, or another, or an empty one.
    pub fn close_page(&mut self, id: &str, next: Option<&str>) -> Result<(), String> {
        // Without any tab the browser ends, and a workspace keeps one as the window shows one.
        if self.own_pages()?.iter().all(|page| page.id == id) {
            self.open_page()?;
        }
        let shown = self.shown();
        self.page = None;
        self.close_tools(id)?;
        self.call("Target.closeTarget", &json!({ "targetId": id }))?;
        let deadline = Instant::now() + PATIENCE;
        let pages = loop {
            let pages = self.pages()?;
            if pages.iter().all(|page| page.id != id) {
                break pages;
            }
            if Instant::now() > deadline {
                return Err(tr("the page did not close").to_owned());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let own = match &self.workspace {
            Some(workspace) => {
                let mut kept = tabs::Tabs::read(&self.profile);
                kept.follow(&pages);
                kept.of(workspace, &pages).cloned().collect()
            }
            None => pages,
        };
        let here = |wanted: &str| own.iter().any(|page| page.id == wanted);
        let to = [Some(shown.as_str()), next]
            .into_iter()
            .flatten()
            .find(|wanted| here(wanted));
        match to {
            Some(to) => self.show(to),
            None => self.attach(),
        }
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

    /// Whether the page shows a field to sign in with. It is asked in a world of its own: what the page's scripts
    /// changed does not answer.
    pub fn shows_sign_in_field(&mut self) -> Result<bool, String> {
        let tree = self.call("Page.getFrameTree", &json!({}))?;
        let frame = &tree["frameTree"]["frame"]["id"];
        let world = self.call("Page.createIsolatedWorld", &json!({ "frameId": frame }))?;
        let asked = json!({ "expression": import::sign_in::FIELD_PROBE, "returnByValue": true,
            "contextId": world["executionContextId"] });
        let answer = self.call("Runtime.evaluate", &asked)?;
        Ok(answer["result"]["value"] == true)
    }

    pub fn wait_for_the_page(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match self.evaluate("document.readyState") {
                Ok(state) if state == "complete" => return Ok(()),
                // While one document gives way to another there is none to ask.
                Ok(_) => {}
                Err(error) if error.starts_with("Runtime.evaluate:") => {
                    // A page may close itself: then there is nothing to wait for.
                    let shown = self.shown();
                    if !shown.is_empty() && self.pages()?.iter().all(|page| page.id != shown) {
                        return Ok(());
                    }
                }
                Err(error) => return Err(error),
            }
            if Instant::now() > deadline {
                return Err(tr("the page did not finish loading").to_owned());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Wait until the page says that it did not load, which it does a moment after the browser does.
    pub fn wait_for_failure(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            self.wait_for_the_page()?;
            if self.failure()?.is_some() || Instant::now() > deadline {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Wait for what an input has set off.
    pub fn settle(&mut self) -> Result<(), String> {
        std::thread::sleep(SETTLE);
        self.wait_for_the_page()
    }

    /// The history of the page: its entries and the one it is at.
    fn history(&mut self) -> Result<(Vec<Value>, usize), String> {
        let history = self.call("Page.getNavigationHistory", &json!({}))?;
        let entries = history["entries"].as_array().cloned().unwrap_or_default();
        let at = history["currentIndex"]
            .as_u64()
            .and_then(|at| usize::try_from(at).ok())
            .unwrap_or_default();
        Ok((entries, at))
    }

    pub fn place(&mut self) -> Result<Place, String> {
        let (entries, at) = self.history()?;
        let url = entries.get(at).and_then(|entry| entry["url"].as_str());
        Ok(Place {
            url: kagi::redacted(url.unwrap_or_default()).into_owned(),
            back: at > 0,
            forward: at + 1 < entries.len(),
        })
    }

    /// Go `by` entries through the history: -1 is back. Past either end nothing happens.
    pub fn go(&mut self, by: isize) -> Result<(), String> {
        let (entries, at) = self.history()?;
        let Some(to) = at.checked_add_signed(by).filter(|&to| to < entries.len()) else {
            return Ok(());
        };
        self.call(
            "Page.navigateToHistoryEntry",
            &json!({ "entryId": entries[to]["id"] }),
        )?;
        let deadline = Instant::now() + PATIENCE;
        loop {
            match self.history() {
                Ok((_, at)) if at == to => break,
                // While one process of the browser gives way to another there is no page to ask.
                Ok(_) => {}
                Err(error) if error.contains("Not attached to an active page") => {}
                Err(error) => return Err(error),
            }
            if Instant::now() > deadline {
                return Err(tr("the page did not finish loading").to_owned());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.settle()
    }

    pub fn reload(&mut self) -> Result<(), String> {
        self.call("Page.reload", &json!({}))?;
        self.settle()
    }

    /// Load the page again from where it is, not from what was kept of it.
    pub fn hard_reload(&mut self) -> Result<(), String> {
        self.call("Page.reload", &json!({ "ignoreCache": true }))?;
        self.settle()
    }

    /// Copy or cut what is selected in the page, giving the text. None where the page is to be given the key.
    pub fn copy(&mut self, cut: bool) -> Result<Option<String>, String> {
        let (command, key, code) = if cut {
            ("cut", "x", 88)
        } else {
            ("copy", "c", 67)
        };
        let chord = json!({ "key": key, "keyCode": code, "which": code, "ctrlKey": true });
        let script = include_str!("browser/copy.js");
        // The script is a function, after its comment.
        let answer = self.evaluate(&format!("({script})({}, {chord})", json!(command)))?;
        if answer["forward"] == true {
            return Ok(None);
        }
        Ok(Some(answer["text"].as_str().unwrap_or_default().to_owned()))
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

/// The browser that is started: the one the configuration names, or the first that is installed.
fn installed(named: Option<&str>) -> Option<PathBuf> {
    let search = std::env::var_os("PATH").unwrap_or_default();
    let found = |name: &str| orcxide_core::find_command(name, &search);
    match named {
        // A name alone is looked for as the system would.
        Some(named) if !named.contains('/') => Some(found(named).unwrap_or_else(|| named.into())),
        Some(named) => Some(named.into()),
        None => PROGRAMS.iter().find_map(|name| found(name)),
    }
}

/// Whether the browser is to have a window of its own: only where the settings ask for one and there is a desktop.
fn has_window() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    (set("WAYLAND_DISPLAY") || set("DISPLAY"))
        && crate::config::Config::load()
            .unwrap_or_default()
            .browser
            .window
}

/// Whether the browser of `profile` is started for its extensions: it has had some, and the settings do not turn
/// them off.
fn extensions_of(profile: &Path) -> bool {
    !extensions::list(profile).is_empty()
        && crate::config::Config::load()
            .unwrap_or_default()
            .browser
            .extensions
            .unwrap_or(true)
}

/// What starts `program` without a window. Its pages go on drawing when nothing of it is on a screen, which those of
/// a hidden window of Wayland do not. It names itself as with a window: some sites refuse a browser that does not, as
/// Orca takes the names of its own shell out of what it says it is.
fn without_window(program: &Path) -> Vec<String> {
    let mut arguments = vec![
        "--headless=new".to_owned(),
        // The size of a page that no window of orcxide has given one.
        "--window-size=1280,800".to_owned(),
    ];
    let version = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let version = version.map(|run| String::from_utf8_lossy(&run.stdout).into_owned());
    if let Some(major) = version.ok().as_deref().and_then(major_version) {
        arguments.push(format!(
            "--user-agent=Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
             Chrome/{major}.0.0.0 Safari/537.36"
        ));
    }
    arguments
}

/// The major version of the browser that is started for `program`.
pub fn major_of(program: Option<&str>) -> Option<u32> {
    let version = Command::new(installed(program)?)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    major_version(&String::from_utf8_lossy(&version.stdout))
}

/// The first number of the version in what a browser says to `--version`.
fn major_version(said: &str) -> Option<u32> {
    let version = said.split_whitespace().find(|word| {
        word.contains('.') && word.starts_with(|first: char| first.is_ascii_digit())
    })?;
    version.split('.').next()?.parse().ok()
}

/// Start the browser of `profile`; through `route`, when it is that of an SSH workspace.
pub fn start(
    profile: &Path,
    program: Option<&str>,
    route: Option<&route::Route>,
) -> Result<(), String> {
    // What a host was given to remember is never used from this computer.
    if route.is_none() && route::is_routed(profile) {
        return Err(tr("SSH browser routing unavailable").to_owned());
    }
    fs::create_dir_all(profile).map_err(|error| error.to_string())?;
    let said = profile.join("DevToolsActivePort");
    let _ = fs::remove_file(&said);
    memory::forget(profile);
    let program =
        installed(program).ok_or_else(|| tr("no Chromium is installed: set browser.program"))?;
    let window = has_window();
    // Orca's browser ends with its app: a guard of this program ends ours with what it was started for.
    // This program as it runs, also when its file has been replaced.
    let mut command = Command::new("/proc/self/exe");
    command.arg(owner::COMMAND);
    if let Some(route) = route {
        let written = serde_json::to_string(route).map_err(|error| error.to_string())?;
        command.args([owner::ROUTE, &written]);
    }
    // Those of a host's browser are not loaded: its profile is another directory.
    if route.is_none() && extensions_of(profile) {
        command.arg(owner::EXTENSIONS);
    }
    command
        .arg(profile)
        .arg(&program)
        .arg(format!("--user-data-dir={}", profile.display()))
        // A port of the browser that only this machine reaches; it chooses the number.
        .args(["--remote-debugging-port=0", "--no-first-run"])
        // Memory Saver unloads a tab by ending its process, which must not draw another tab.
        .arg("--process-per-tab");
    if !window {
        command.args(without_window(&program));
    }
    owned(command, &program, &said, "about:blank")
}

/// Run `command`, which starts the browser `program`, and wait until it says where it listens in the file `said`.
fn owned(mut command: Command, program: &Path, said: &Path, page: &str) -> Result<(), String> {
    let mut child = owner::quiet(&mut command)
        // What kept the guard from starting the browser.
        .stderr(Stdio::piped())
        .arg(page)
        .spawn()
        .map_err(|error| format!("{}: {error}", program.display()))?;
    let deadline = Instant::now() + PATIENCE;
    while !fs::read_to_string(said).is_ok_and(|text| text.trim().contains('\n')) {
        let failed = child
            .try_wait()
            .is_ok_and(|ended| ended.is_some_and(|how| !how.success()));
        if failed {
            let mut why = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                // Without its words the failure is still told.
                let _ = stderr.read_to_string(&mut why);
            }
            return Err(format!("{}: {}", program.display(), why.trim()));
        }
        if Instant::now() > deadline {
            return Err(tr("the browser did not say where it listens").to_owned());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // A window goes on after the browser has ended, and reads how it did so that nothing of it is left.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Start a browser of orcxide's own at `profile`, without a window whatever the settings say, with `arguments`. It
/// ends with this program.
pub fn start_private(
    profile: &Path,
    program: Option<&str>,
    arguments: &[String],
) -> Result<(), String> {
    fs::create_dir_all(profile).map_err(|error| error.to_string())?;
    let said = profile.join("DevToolsActivePort");
    let _ = fs::remove_file(&said);
    let program =
        installed(program).ok_or_else(|| tr("no Chromium is installed: set browser.program"))?;
    owner::held_by_this_process(profile)?;
    // A test has no guard to run: this program is the test.
    let mut command = if cfg!(test) {
        Command::new(&program)
    } else {
        let mut command = Command::new("/proc/self/exe");
        command.arg(owner::COMMAND).arg(profile).arg(&program);
        command
    };
    command
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--remote-debugging-port=0",
            "--no-first-run",
            "--headless=new",
        ])
        .args(arguments);
    owned(command, &program, &said, "about:blank")
}

/// The data of this instance, and where the browser `program` may keep profiles for it: they differ for a snap.
fn data_of(program: Option<&str>) -> Result<(PathBuf, PathBuf), String> {
    let nowhere = || tr("there is no home directory").to_owned();
    let places = orcxide_core::Places::of_user().ok_or_else(nowhere)?;
    let data = places.registry.parent().ok_or_else(nowhere)?.to_owned();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let snap = installed(program)
        .and_then(|program| profile::snap_of(&program, Path::new("/snap")))
        .zip(home);
    let kept = snap.map_or_else(
        || data.clone(),
        |(name, home)| profile::snap_data(&home, &name, &data),
    );
    Ok((data, kept))
}

/// The directory of the profile named in the configuration, for the browser `program` of the configuration.
pub fn profile_directory(name: Option<&str>, program: Option<&str>) -> Result<PathBuf, String> {
    let (data, kept) = data_of(program)?;
    let name = name.filter(|name| {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        !name.is_empty() && name.chars().all(plain)
    });
    let name = name.unwrap_or("default");
    let new = profile::directory(&kept)?.join(name);
    // A data directory of this run only does not take the profile from the others of the runtime directory.
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let keep = set("ORCXIDE_DATA_DIR") && !set("ORCXIDE_RUNTIME_DIR");
    let runtime = orcxide_protocol::runtime_directory();
    let runtime = runtime.map(|runtime| runtime.path().join("browser").join(name));
    profile::brought(
        &new,
        &data.join("browser").join(name),
        runtime.as_deref(),
        keep,
    )
}

/// The directory of the profile as it goes through the SSH host `host`, for the browser `program`.
pub fn routed_directory(
    name: Option<&str>,
    program: Option<&str>,
    host: &str,
) -> Result<PathBuf, String> {
    let (_, kept) = data_of(program)?;
    let id = name.filter(|name| profiles::plain(name));
    let root = profile::directory(&kept)?;
    let directory = route::directory(&root, id.unwrap_or(profiles::DEFAULT), host);
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

/// Where the profiles are for the browser `program`, and where ones that were not used since they moved are left.
pub fn profile_roots(program: Option<&str>) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let (data, kept) = data_of(program)?;
    let root = kept.join("browser");
    let runtime = orcxide_protocol::runtime_directory();
    let left = [
        Some(data.join("browser")),
        runtime.map(|runtime| runtime.path().join("browser")),
    ];
    let left = left.into_iter().flatten().filter(|at| *at != root);
    Ok((root.clone(), left.collect()))
}

/// A connection to a page of the browser, which is started first when it does not run.
pub fn session(profile: &Path, program: Option<&str>) -> Result<Session, String> {
    if Session::connect(profile).is_err() {
        start(profile, program, None)?;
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

    /// Give the page the size it is shown at, one pixel of the picture for one of the window, or that of the `screen`
    /// it is to be shown as. At a zoom of `percent` the page has that much less room in its own pixels, and each of
    /// them is drawn that much larger.
    pub fn resize(
        &mut self,
        width: u32,
        height: u32,
        percent: u16,
        screen: Option<&Preset>,
    ) -> Result<(), String> {
        let zoom = f64::from(percent) / 100.;
        let (width, height, scale, mobile) = screen.map_or((width, height, 1, false), |screen| {
            (screen.width, screen.height, screen.scale, screen.mobile)
        });
        let own = |length: u32| (f64::from(length) / zoom).round();
        self.call(
            "Emulation.setDeviceMetricsOverride",
            &json!({ "width": own(width), "height": own(height),
                "deviceScaleFactor": zoom * f64::from(scale), "mobile": mobile }),
        )?;
        if screen.is_some() {
            self.touch(mobile)?;
            self.identity(mobile)?;
        }
        // The page is typed into while another window has the keyboard of the desktop.
        self.call(
            "Emulation.setFocusEmulationEnabled",
            &json!({ "enabled": true }),
        )
        .map(drop)
    }

    /// Have the page take the mouse for a finger, or no longer.
    pub fn touch(&mut self, on: bool) -> Result<(), String> {
        let params = if on {
            json!({ "enabled": true, "maxTouchPoints": viewport::TOUCH_POINTS })
        } else {
            // Chromium refuses a number of pointers of 0.
            json!({ "enabled": false })
        };
        self.call("Emulation.setTouchEmulationEnabled", &params)
            .map(drop)
    }

    /// Have the page told it is shown on a phone, or by the browser as it is.
    pub fn identity(&mut self, mobile: bool) -> Result<(), String> {
        let params = if mobile {
            // It is the browser that is asked, not a page.
            let page = self.page.take();
            let version = self.call("Browser.getVersion", &json!({}));
            self.page = page;
            let version = version?;
            let major = version["product"]
                .as_str()
                .and_then(|product| product.split_once('/'))
                .and_then(|(_, version)| version.split('.').next())
                .unwrap_or("134");
            viewport::mobile_identity(major)
        } else {
            json!({ "userAgent": "" })
        };
        self.call("Emulation.setUserAgentOverride", &params)
            .map(drop)
    }

    /// Have the page take `scheme` for what the person prefers. It holds while this connection does.
    pub fn color_scheme(&mut self, scheme: Scheme) -> Result<(), String> {
        let features = json!([{ "name": "prefers-color-scheme", "value": scheme.name() }]);
        self.call(
            "Emulation.setEmulatedMedia",
            &json!({ "features": features }),
        )
        .map(drop)
    }

    /// Scale the page of `site` to the width of its room, or give it back its own size.
    pub fn fit_width(&mut self, fit: bool, site: &str) -> Result<(), String> {
        let script = format!("({})({fit}, {})", display::FIT_WIDTH, json!(site));
        self.evaluate(&script).map(drop)
    }

    fn mouse(&mut self, kind: &str, (x, y): (f32, f32), count: usize) -> Result<(), String> {
        self.call(
            "Input.dispatchMouseEvent",
            &json!({ "type": kind, "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": count }),
        )
        .map(drop)
    }

    /// Press and release the left button at a point of the page, as the `count`th click of a row of them.
    pub fn press(&mut self, x: f32, y: f32, count: usize) -> Result<(), String> {
        self.mouse("mousePressed", (x, y), count)?;
        self.mouse("mouseReleased", (x, y), count)?;
        self.settle()
    }

    /// Press at `from` and let go at `to`, which selects what lies between.
    pub fn drag(&mut self, from: (f32, f32), to: (f32, f32)) -> Result<(), String> {
        self.mouse("mousePressed", from, 1)?;
        self.mouse("mouseMoved", to, 1)?;
        self.mouse("mouseReleased", to, 1)?;
        self.settle()
    }

    /// Turn the wheel over a point of the page: down and to the right for positive amounts.
    pub fn scroll(&mut self, x: f32, y: f32, right: f32, down: f32) -> Result<(), String> {
        self.call(
            "Input.dispatchMouseEvent",
            &json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": right, "deltaY": down }),
        )
        .map(drop)
    }

    /// Type where the page has the keyboard, then press Enter.
    pub fn enter(&mut self, text: &str) -> Result<(), String> {
        self.insert(text)?;
        self.key(&Key {
            name: "Enter".to_owned(),
            code: 13,
            text: Some("\r".to_owned()),
            modifiers: 0,
        })?;
        self.settle()
    }

    /// Put `text` where the page has the keyboard, as a paste does.
    pub fn insert(&mut self, text: &str) -> Result<(), String> {
        self.call("Input.insertText", &json!({ "text": text }))
            .map(drop)
    }

    /// Press and release a key.
    pub fn key(&mut self, key: &Key) -> Result<(), String> {
        for event in key_events(key) {
            self.call("Input.dispatchKeyEvent", &event)?;
        }
        Ok(())
    }

    /// Mark what is `sought` in the page and go `by` occurrences on: which one is marked, from 1, and how many
    /// there are. Nothing sought takes the marks away.
    pub fn find(&mut self, sought: &str, by: i32) -> Result<(u64, u64), String> {
        let script = include_str!("browser/find.js");
        let found = self.evaluate(&format!("({script})({}, {by})", json!(sought)))?;
        let number = |name: &str| found[name].as_u64().unwrap_or_default();
        Ok((number("active"), number("total")))
    }

    /// The element at a point of the page, described for an agent.
    pub fn element_at(&mut self, x: f32, y: f32, steps: &str) -> Result<Picked, String> {
        let script = format!("({})({x}, {y}, {})", design::GRAB, json!(steps));
        let said = self.evaluate(&script)?;
        said.as_str()
            .and_then(Picked::read)
            .ok_or_else(|| tr("there is no element there").to_owned())
    }

    /// Draw outlines and numbers over the page, or take them away with none.
    pub fn draw_layer(&mut self, boxes: &[Outline]) -> Result<(), String> {
        let script = format!("({})({})", design::LAYER.trim_end(), json!(boxes));
        self.evaluate(&script).map(drop)
    }

    /// A picture of what of the element the page shows, as PNG; none when it shows nothing of it or it is large.
    pub fn element_picture(&mut self, picked: &Picked) -> Option<Vec<u8>> {
        let (area, page) = (picked.target.rect_viewport, &picked.page);
        let x = area.x.max(0.);
        let y = area.y.max(0.);
        let width = (area.x + area.width).min(page.viewport_width) - x;
        let height = (area.y + area.height).min(page.viewport_height) - y;
        if width < 1. || height < 1. {
            return None;
        }
        let clip = json!({ "x": x + page.scroll_x, "y": y + page.scroll_y,
            "width": width, "height": height, "scale": 1 });
        let picture = self
            .call(
                "Page.captureScreenshot",
                &json!({ "format": "png", "clip": clip }),
            )
            .ok()?;
        let picture = base64::engine::general_purpose::STANDARD
            .decode(picture["data"].as_str()?)
            .ok()?;
        (picture.len() <= design::PICTURE_BYTES).then_some(picture)
    }
}

#[cfg(test)]
pub mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn the_version_of_a_browser_is_read_from_what_it_says() {
        assert_eq!(major_version("Google Chrome 159.0.8154.112 \n"), Some(159));
        assert_eq!(major_version("Chromium 158.0.7922.43 snap\n"), Some(158));
        assert_eq!(major_version("Brave Browser 141.1.83.108"), Some(141));
        assert_eq!(major_version("no version here."), None);
    }

    #[test]
    fn no_string_of_the_scripts_is_broken_over_lines() {
        for script in [SNAPSHOT] {
            for line in script.lines() {
                assert_eq!(line.matches('\'').count() % 2, 0, "{line}");
            }
        }
    }

    /// Stands in for the browser: each request is answered with the next of `results`. Gives the profile that
    /// names it, and the requests once all are answered.
    pub fn stand_in(
        name: &str,
        results: Vec<Value>,
    ) -> (PathBuf, std::thread::JoinHandle<Vec<Value>>) {
        let profile =
            std::env::temp_dir().join(format!("orcxide-cdp-{name}-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        fs::write(
            profile.join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x\n"),
        )
        .expect("write");
        let browser = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("handshake");
            let mut asked = Vec::new();
            for result in results {
                let message = socket.read().expect("a request");
                let request: Value =
                    serde_json::from_str(message.to_text().expect("text")).expect("JSON");
                let answer = json!({ "id": request["id"], "result": result });
                socket
                    .send(Message::text(answer.to_string()))
                    .expect("answer");
                asked.push(request);
            }
            asked
        });
        (profile, browser)
    }

    #[test]
    fn back_goes_to_the_entry_before_and_no_further_than_the_first() {
        let history = |at: u32| {
            json!({ "currentIndex": at, "entries": [
                { "id": 4, "url": "file:///a" }, { "id": 9, "url": "file:///b" },
            ] })
        };
        let complete = json!({ "result": { "value": "complete" } });
        let (profile, browser) = stand_in(
            "back",
            vec![
                history(1),
                json!({}),
                history(0),
                complete,
                history(0),
                history(0),
            ],
        );
        let mut session = Session::connect(&profile).expect("connect");
        session.go(-1).expect("back");
        assert_eq!(
            session.place().expect("place"),
            Place {
                url: "file:///a".to_owned(),
                back: false,
                forward: true,
            }
        );
        // There is nothing before the first: only the history is asked.
        session.go(-1).expect("no further");
        let asked = browser.join().expect("the stand-in");
        assert_eq!(asked[1]["method"], "Page.navigateToHistoryEntry");
        assert_eq!(asked[1]["params"]["entryId"], 4);
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn only_a_key_that_types_carries_text_and_only_when_it_goes_down() {
        let (profile, browser) = stand_in("key", vec![json!({}); 4]);
        let mut session = Session::connect(&profile).expect("connect");
        let a = |text: Option<&str>, modifiers| Key {
            name: "a".to_owned(),
            code: 65,
            text: text.map(str::to_owned),
            modifiers,
        };
        session.key(&a(Some("a"), 0)).expect("type");
        session.key(&a(None, 2)).expect("control");
        let asked = browser.join().expect("the stand-in");
        let said: Vec<_> = asked
            .iter()
            .map(|request| {
                (
                    request["params"]["type"].clone(),
                    request["params"]["text"].clone(),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                (json!("keyDown"), json!("a")),
                (json!("keyUp"), Value::Null),
                (json!("rawKeyDown"), Value::Null),
                (json!("keyUp"), Value::Null),
            ]
        );
        assert_eq!(asked[2]["params"]["modifiers"], 2);
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn the_last_tab_is_replaced_by_an_empty_one_when_it_is_closed() {
        let targets = |ids: &[&str]| {
            let infos: Vec<Value> = ids
                .iter()
                .map(|id| json!({ "targetId": id, "type": "page", "title": "", "url": "" }))
                .collect();
            json!({ "targetInfos": infos })
        };
        let attached = json!({ "sessionId": "s" });
        let (profile, browser) = stand_in(
            "close",
            vec![
                targets(&["old"]),
                json!({ "targetId": "new" }),
                attached.clone(),
                json!({}),
                targets(&["new"]),
                attached,
            ],
        );
        let mut session = Session::connect(&profile).expect("connect");
        session.close_page("old", None).expect("close");
        assert_eq!(session.shown(), "new");
        let asked = browser.join().expect("the stand-in");
        let methods: Vec<&str> = asked.iter().filter_map(|r| r["method"].as_str()).collect();
        assert_eq!(
            methods[1..4],
            [
                "Target.createTarget",
                "Target.attachToTarget",
                "Target.closeTarget"
            ]
        );
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_workspace_is_shown_its_own_tabs_and_gets_one_when_it_has_none() {
        let page = |id: &str| json!({ "targetId": id, "type": "page", "title": "", "url": "" });
        let targets = |ids: &[&str]| json!({ "targetInfos": ids.iter().map(|id| page(id)).collect::<Vec<_>>() });
        let attached = json!({ "sessionId": "s" });
        let (profile, browser) = stand_in(
            "workspaces",
            vec![
                // The first workspace takes the tab there is.
                targets(&["first"]),
                attached.clone(),
                // The second does not take it over: it gets one of its own.
                targets(&["first"]),
                json!({ "targetId": "second" }),
                attached.clone(),
                // And the first is shown its own again.
                targets(&["first", "second"]),
                attached,
                targets(&["first", "second"]),
            ],
        );
        let here = std::env::temp_dir().display().to_string();
        let mut session = Session::connect(&profile).expect("connect");
        session.in_workspace(String::new());
        session.attach().expect("first");
        assert_eq!(session.front(), "first");
        session.in_workspace(here);
        session.attach().expect("second");
        assert_eq!(session.front(), "second");
        session.in_workspace(String::new());
        session.attach().expect("back");
        assert_eq!(session.front(), "first");
        let own: Vec<String> = session
            .own_pages()
            .expect("pages")
            .into_iter()
            .map(|tab| tab.id)
            .collect();
        assert_eq!(own, ["first"]);
        browser.join().expect("the stand-in");
        fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_zoomed_page_has_less_room_and_a_search_says_where_it_is() {
        let found = json!({ "result": { "value": { "active": 2, "total": 3 } } });
        let (profile, browser) = stand_in("zoom", vec![json!({}), json!({}), found]);
        let mut session = Session::connect(&profile).expect("connect");
        session.resize(900, 600, 150, None).expect("resize");
        assert_eq!(session.find("a \"b\"", -1), Ok((2, 3)));
        let asked = browser.join().expect("the stand-in");
        assert_eq!(asked[0]["params"]["width"], 600.);
        assert_eq!(asked[0]["params"]["height"], 400.);
        assert_eq!(asked[0]["params"]["deviceScaleFactor"], 1.5);
        let script = asked[2]["params"]["expression"].as_str().expect("script");
        assert!(script.ends_with("(\"a \\\"b\\\"\", -1)"), "{script}");
        fs::remove_dir_all(&profile).expect("remove");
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
