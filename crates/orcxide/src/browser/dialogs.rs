//! The dialogs of a page: `alert()`, `confirm()`, `prompt()` and the question before a page is left. Such a dialog
//! holds the page until it is answered, and only a connection that listened when it opened can answer it. So each
//! tab that is looked at has a connection of its own that does nothing else.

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

/// What happens on the tab `0`: a dialog opens, or the one there was is gone.
#[derive(Debug, PartialEq, Eq)]
pub struct Event(pub String, pub Option<Dialog>);

/// The connection that listens to one tab, for as long as this is kept and the tab is there.
pub struct Watcher {
    answers: Sender<(bool, String)>,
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
        session.timeout(TICK)?;
        let (answers, answered) = channel();
        let tab = tab.to_owned();
        std::thread::spawn(move || follow(session, &tab, &open, &events, &answered));
        Ok(Self { answers })
    }

    /// Answer the dialog that is open: `text` is what a prompt gives back.
    pub fn answer(&self, accept: bool, text: String) {
        // Without the thread there is no tab to answer.
        let _ = self.answers.send((accept, text));
    }
}

fn follow(
    mut session: Session,
    tab: &str,
    open: &AtomicUsize,
    events: &async_channel::Sender<Event>,
    answered: &Receiver<(bool, String)>,
) {
    let mut held = false;
    loop {
        match answered.try_recv() {
            Ok((accept, text)) => {
                let params = json!({ "accept": accept, "promptText": text });
                if session
                    .send("Page.handleJavaScriptDialog", &params)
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
        let params = &said["params"];
        let text = |name: &str| params[name].as_str().unwrap_or_default().to_owned();
        let dialog = match said["method"].as_str() {
            Some("Page.javascriptDialogOpening") => Some(Dialog {
                kind: match params["type"].as_str() {
                    Some("confirm") => Kind::Confirm,
                    Some("prompt") => Kind::Prompt,
                    Some("beforeunload") => Kind::Leave,
                    _ => Kind::Alert,
                },
                message: text("message"),
                url: text("url"),
                default: text("defaultPrompt"),
            }),
            Some("Page.javascriptDialogClosed") => None,
            Some("Target.detachedFromTarget" | "Inspector.detached") => break,
            _ => continue,
        };
        match (held, dialog.is_some()) {
            (false, true) => _ = open.fetch_add(1, Ordering::SeqCst),
            (true, false) => _ = open.fetch_sub(1, Ordering::SeqCst),
            _ => {}
        }
        held = dialog.is_some();
        if events.send_blocking(Event(tab.to_owned(), dialog)).is_err() {
            break;
        }
    }
    if held {
        open.fetch_sub(1, Ordering::SeqCst);
        let _ = events.send_blocking(Event(tab.to_owned(), None));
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
            for result in [json!({ "sessionId": "s" }), json!({})] {
                let id = asked(&mut socket)["id"].clone();
                tell(&mut socket, json!({ "id": id, "result": result }));
            }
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
        let Event(tab, dialog) = told.recv_blocking().expect("opened");
        let dialog = dialog.expect("a dialog");
        assert_eq!(
            (tab.as_str(), dialog.kind, dialog.default.as_str()),
            ("tab", Kind::Prompt, "me")
        );
        assert_eq!(open.load(Ordering::SeqCst), 1);
        watcher.answer(true, "you".to_owned());
        assert_eq!(told.recv_blocking(), Ok(Event("tab".to_owned(), None)));
        assert_eq!(open.load(Ordering::SeqCst), 0);
        let answer = browser.join().expect("the stand-in");
        assert_eq!(answer["method"], "Page.handleJavaScriptDialog");
        assert_eq!(
            answer["params"],
            json!({ "accept": true, "promptText": "you" })
        );
        let _ = std::fs::remove_dir_all(&profile);
    }
}
