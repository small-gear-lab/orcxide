//! The dialogs of a page: `alert()`, `confirm()`, `prompt()` and the question before a page is left, and its file
//! chooser. Such a dialog holds the page until it is answered, and only a connection that listened when it opened can
//! answer it. So each tab that is looked at has a connection of its own that does nothing else.
//!
//! The chooser is taken from the browser, which has no window of its own to show it in, so that the window of orcxide
//! shows the one of the desktop, as the web view of Orca does.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::{Error, Message};

use super::Session;

/// How often an answer is looked for while the page says nothing.
const TICK: Duration = Duration::from_millis(100);
/// How long a tab may take to say that it is listened to. One that holds a dialog already says nothing.
const HELLO: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Alert,
    Confirm,
    Prompt,
    Leave,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub kind: Kind,
    pub message: String,
    /// The page that opened it.
    pub url: String,
    /// What a prompt starts with.
    pub default: String,
}

/// What the page asks the desktop for a file with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chooser {
    /// The connection of the frame that the field is in.
    frame: String,
    /// The field, as the browser numbers it.
    node: u64,
    pub multiple: bool,
    /// The field takes a folder, not files.
    pub folder: bool,
}

/// What happens on a tab.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// A dialog opens on the tab, or the one there was is gone.
    Dialog(String, Option<Dialog>),
    /// A field for files was pressed on the tab.
    Chooser(String, Chooser),
}

/// What the window says back.
enum Answer {
    /// Accept or refuse the dialog; the text is what a prompt gives back.
    Dialog(bool, String),
    /// The files that the person chose.
    Files(Chooser, Vec<String>),
}

/// The connection that listens to one tab, for as long as this is kept and the tab is there.
pub struct Watcher {
    answers: Sender<Answer>,
}

impl Watcher {
    /// `open` counts the dialogs that are open, for the connections that wait behind one.
    pub fn watch(
        profile: &Path,
        tab: &str,
        open: Arc<AtomicUsize>,
        events: async_channel::Sender<Event>,
    ) -> Result<Self, String> {
        let mut session = Session::connect(profile)?;
        session.timeout(HELLO)?;
        session.listen(tab)?;
        // Without it the chooser stays with the browser, which shows none: the dialogs are listened to all the same.
        let _ = take_choosers(&mut session);
        session.timeout(TICK)?;
        let (answers, answered) = channel();
        let tab = tab.to_owned();
        std::thread::spawn(move || follow(session, &tab, &open, &events, &answered));
        Ok(Self { answers })
    }

    /// Answer the dialog that is open: `text` is what a prompt gives back.
    pub fn answer(&self, accept: bool, text: String) {
        // Without the thread there is no tab to answer.
        let _ = self.answers.send(Answer::Dialog(accept, text));
    }

    /// Give the field that `chooser` is about the `files` that the person chose.
    pub fn choose(&self, chooser: Chooser, files: Vec<String>) {
        // Without the thread there is no page to give them to.
        let _ = self.answers.send(Answer::Files(chooser, files));
    }
}

const INTERCEPT: &str = "Page.setInterceptFileChooserDialog";

/// Have the chooser of the tab come here, and that of its frames that are of other sites, which have connections of
/// their own.
fn take_choosers(session: &mut Session) -> Result<(), String> {
    session.call(INTERCEPT, &json!({ "enabled": true }))?;
    // Sent without waiting: what it attaches is told of before its answer, and read by `follow`.
    session.send(
        "Target.setAutoAttach",
        &json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
    )
}

/// Say something to the connection `of`, whichever one `session` speaks to.
fn send_to(session: &mut Session, of: &str, method: &str, params: &Value) -> Result<(), String> {
    let own = session.page.replace(of.to_owned());
    let sent = session.send(method, params);
    session.page = own;
    sent
}

/// What a message of the browser says.
enum Heard {
    /// A dialog of the page opens, or is closed.
    Dialog(Option<Dialog>),
    Chooser(Chooser),
    Nothing,
    /// The tab is no longer there.
    Gone,
}

fn dialog_of(params: &Value) -> Dialog {
    let text = |name: &str| params[name].as_str().unwrap_or_default().to_owned();
    Dialog {
        kind: match params["type"].as_str() {
            Some("confirm") => Kind::Confirm,
            Some("prompt") => Kind::Prompt,
            Some("beforeunload") => Kind::Leave,
            _ => Kind::Alert,
        },
        message: text("message"),
        url: text("url"),
        default: text("defaultPrompt"),
    }
}

/// The choosers whose fields are being looked at, by the number of the question.
#[derive(Default)]
struct Choosers(BTreeMap<u64, Chooser>);

impl Choosers {
    fn heard(&mut self, session: &mut Session, said: &Value) -> Result<Heard, String> {
        let params = &said["params"];
        let frame = said["sessionId"].as_str().unwrap_or_default();
        if let Some(mut chooser) = said["id"].as_u64().and_then(|id| self.0.remove(&id)) {
            let attributes = said["result"]["node"]["attributes"].as_array();
            // Names and values in turn.
            chooser.folder = attributes.is_some_and(|attributes| {
                attributes
                    .iter()
                    .step_by(2)
                    .any(|name| name == "webkitdirectory")
            });
            return Ok(Heard::Chooser(chooser));
        }
        let own = session.page.clone();
        Ok(match said["method"].as_str() {
            Some("Page.javascriptDialogOpening") => Heard::Dialog(Some(dialog_of(params))),
            Some("Page.javascriptDialogClosed") => Heard::Dialog(None),
            Some("Page.fileChooserOpened") => {
                if let Some(node) = params["backendNodeId"].as_u64() {
                    let chooser = Chooser {
                        frame: frame.to_owned(),
                        node,
                        multiple: params["mode"] == "selectMultiple",
                        folder: false,
                    };
                    let asked = json!({ "backendNodeId": node });
                    send_to(session, frame, "DOM.describeNode", &asked)?;
                    self.0.insert(session.last, chooser);
                }
                Heard::Nothing
            }
            // A frame of another site, which the browser draws with a process of its own.
            Some("Target.attachedToTarget") if params["targetInfo"]["type"] == "iframe" => {
                let child = params["sessionId"].as_str().unwrap_or_default();
                send_to(session, child, INTERCEPT, &json!({ "enabled": true }))?;
                Heard::Nothing
            }
            // Only the end of the tab ends this, not that of a frame of it.
            Some("Target.detachedFromTarget") if own.as_deref() == params["sessionId"].as_str() => {
                Heard::Gone
            }
            Some("Inspector.detached") if own.as_deref() == Some(frame) => Heard::Gone,
            _ => Heard::Nothing,
        })
    }
}

fn follow(
    mut session: Session,
    tab: &str,
    open: &AtomicUsize,
    events: &async_channel::Sender<Event>,
    answered: &Receiver<Answer>,
) {
    let mut held = false;
    let mut choosers = Choosers::default();
    loop {
        match answered.try_recv() {
            Ok(Answer::Dialog(accept, text)) => {
                let params = json!({ "accept": accept, "promptText": text });
                if session
                    .send("Page.handleJavaScriptDialog", &params)
                    .is_err()
                {
                    break;
                }
            }
            // A page that was left in the meantime has no such field: the browser refuses, and nothing gets them.
            Ok(Answer::Files(chooser, files)) => {
                let params = json!({ "backendNodeId": chooser.node, "files": files });
                if send_to(
                    &mut session,
                    &chooser.frame,
                    "DOM.setFileInputFiles",
                    &params,
                )
                .is_err()
                {
                    break;
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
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
        let dialog = match choosers.heard(&mut session, &said) {
            Ok(Heard::Dialog(dialog)) => dialog,
            Ok(Heard::Chooser(chooser)) => {
                let asked = Event::Chooser(tab.to_owned(), chooser);
                if events.send_blocking(asked).is_err() {
                    break;
                }
                continue;
            }
            Ok(Heard::Nothing) => continue,
            Ok(Heard::Gone) | Err(_) => break,
        };
        match (held, dialog.is_some()) {
            (false, true) => _ = open.fetch_add(1, Ordering::SeqCst),
            (true, false) => _ = open.fetch_sub(1, Ordering::SeqCst),
            _ => {}
        }
        held = dialog.is_some();
        if events
            .send_blocking(Event::Dialog(tab.to_owned(), dialog))
            .is_err()
        {
            break;
        }
    }
    if held {
        open.fetch_sub(1, Ordering::SeqCst);
        let _ = events.send_blocking(Event::Dialog(tab.to_owned(), None));
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn a_dialog_is_told_of_and_answered() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        let profile = std::env::temp_dir().join(format!("orcxide-dialogs-{}", std::process::id()));
        std::fs::create_dir_all(&profile).expect("directory");
        std::fs::write(
            profile.join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x"),
        )
        .expect("write");
        let browser = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("handshake");
            let asked = |socket: &mut tungstenite::WebSocket<_>| -> Value {
                let text = socket.read().expect("read").into_text().expect("text");
                serde_json::from_str(&text).expect("json")
            };
            let tell = |socket: &mut tungstenite::WebSocket<_>, said: Value| {
                socket.send(Message::text(said.to_string())).expect("send");
            };
            for result in [json!({ "sessionId": "s" }), json!({}), json!({})] {
                let id = asked(&mut socket)["id"].clone();
                tell(&mut socket, json!({ "id": id, "result": result }));
            }
            let id = asked(&mut socket)["id"].clone();
            tell(&mut socket, json!({ "id": id, "result": {} }));
            tell(
                &mut socket,
                json!({ "method": "Page.javascriptDialogOpening", "params": {
                    "type": "prompt", "message": "Name?", "url": "http://localhost/", "defaultPrompt": "me",
                } }),
            );
            let answer = asked(&mut socket);
            tell(
                &mut socket,
                json!({ "method": "Page.javascriptDialogClosed", "params": {} }),
            );
            answer
        });
        let open = Arc::new(AtomicUsize::new(0));
        let (events, told) = async_channel::unbounded();
        let watcher = Watcher::watch(&profile, "tab", open.clone(), events).expect("watch");
        let Event::Dialog(tab, dialog) = told.recv_blocking().expect("opened") else {
            panic!("not a dialog");
        };
        let dialog = dialog.expect("a dialog");
        assert_eq!(
            (tab.as_str(), dialog.kind, dialog.default.as_str()),
            ("tab", Kind::Prompt, "me")
        );
        assert_eq!(open.load(Ordering::SeqCst), 1);
        watcher.answer(true, "you".to_owned());
        assert_eq!(
            told.recv_blocking(),
            Ok(Event::Dialog("tab".to_owned(), None))
        );
        assert_eq!(open.load(Ordering::SeqCst), 0);
        let answer = browser.join().expect("the stand-in");
        assert_eq!(answer["method"], "Page.handleJavaScriptDialog");
        assert_eq!(
            answer["params"],
            json!({ "accept": true, "promptText": "you" })
        );
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn the_field_that_is_pressed_gets_the_files_that_are_chosen() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        let profile = std::env::temp_dir().join(format!("orcxide-chooser-{}", std::process::id()));
        std::fs::create_dir_all(&profile).expect("directory");
        std::fs::write(
            profile.join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x"),
        )
        .expect("write");
        let browser = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut socket = tungstenite::accept(stream).expect("handshake");
            let mut all = Vec::new();
            let mut asked = |socket: &mut tungstenite::WebSocket<_>, result: Value| {
                let text = socket.read().expect("read").into_text().expect("text");
                let request: Value = serde_json::from_str(&text).expect("json");
                let answer = json!({ "id": request["id"], "result": result });
                socket
                    .send(Message::text(answer.to_string()))
                    .expect("send");
                all.push(request);
            };
            let tell = |socket: &mut tungstenite::WebSocket<_>, said: Value| {
                socket.send(Message::text(said.to_string())).expect("send");
            };
            for result in [json!({ "sessionId": "s" }), json!({}), json!({}), json!({})] {
                asked(&mut socket, result);
            }
            // A frame of another site comes, and its field is pressed.
            tell(
                &mut socket,
                json!({ "sessionId": "s", "method": "Target.attachedToTarget",
                    "params": { "sessionId": "f", "targetInfo": { "type": "iframe" } } }),
            );
            asked(&mut socket, json!({}));
            tell(
                &mut socket,
                json!({ "sessionId": "f", "method": "Page.fileChooserOpened",
                    "params": { "mode": "selectMultiple", "backendNodeId": 7 } }),
            );
            asked(
                &mut socket,
                json!({ "node": { "attributes": ["type", "file", "webkitdirectory", ""] } }),
            );
            // The frame goes: the tab is still listened to.
            tell(
                &mut socket,
                json!({ "sessionId": "s", "method": "Target.detachedFromTarget",
                    "params": { "sessionId": "other" } }),
            );
            asked(&mut socket, json!({}));
            all
        });
        let (events, told) = async_channel::unbounded();
        let watcher = Watcher::watch(&profile, "tab", Arc::default(), events).expect("watch");
        let Event::Chooser(tab, chooser) = told.recv_blocking().expect("opened") else {
            panic!("not a chooser");
        };
        assert_eq!(
            (tab.as_str(), chooser.multiple, chooser.folder),
            ("tab", true, true)
        );
        watcher.choose(chooser, vec!["/tmp/a".to_owned()]);
        let asked = browser.join().expect("the stand-in");
        let methods: Vec<&str> = asked
            .iter()
            .filter_map(|request| request["method"].as_str())
            .collect();
        assert_eq!(
            methods,
            [
                "Target.attachToTarget",
                "Page.enable",
                INTERCEPT,
                "Target.setAutoAttach",
                INTERCEPT,
                "DOM.describeNode",
                "DOM.setFileInputFiles",
            ]
        );
        let set = &asked[6];
        assert_eq!(set["sessionId"], "f");
        assert_eq!(
            set["params"],
            json!({ "backendNodeId": 7, "files": ["/tmp/a"] })
        );
        let _ = std::fs::remove_dir_all(&profile);
    }
}
