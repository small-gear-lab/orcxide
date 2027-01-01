//! What the command line asks of the window that is open, over a socket in the runtime directory.

use crate::i18n::tr;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::groups::Side;
use serde::{Deserialize, Serialize};

/// What is asked of the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Asked {
    /// Come to the front.
    Front,
    /// orcxide was started again: come to the front, with the leave to take the focus that the launcher gave the
    /// new process, and run its program if it was given one.
    Launched {
        token: Option<String>,
        command: Option<(String, Vec<String>)>,
        directory: Option<PathBuf>,
    },
    /// Show a file.
    File(PathBuf),
    /// Show the browser of a workspace, without going to it; with `split`, in a pane on that side of the terminal of
    /// the session `beside`.
    Browser {
        workspace: Option<PathBuf>,
        beside: Option<u64>,
        split: Option<Side>,
    },
    /// Move what is named to a window of its own, or come to the window that holds it.
    NewWindow(Claim),
    /// Show the terminal of `session` in a new pane beside that of `beside`.
    Split {
        beside: u64,
        below: bool,
        session: u64,
    },
    /// Go to the pane of a session.
    Focus(u64),
    /// Make the terminal of a session a tab of the floating terminal.
    Float(u64),
    /// Give the terminal of a session a tab of a workspace, or of the one that is shown; `focus` goes there.
    Tab {
        session: u64,
        workspace: Option<PathBuf>,
        title: Option<String>,
        focus: bool,
    },
    /// Show the tab of a session, in whichever workspace it is.
    Show(u64),
    /// Give the tab of a session a title, or with none the one it has of itself.
    Rename { session: u64, title: String },
    /// Give the pane of a session a title, or with none the one it has of itself.
    PaneTitle { session: u64, title: String },
    /// Show the workspace of a directory.
    Activate(PathBuf),
    /// Mark the workspace of a directory unread, or read.
    Unread { path: PathBuf, unread: bool },
    /// Start a new Home Chat of the bot whose home this is.
    NewChat { home: PathBuf },
    /// Say which windows are open, in the file `reply` beside the socket.
    Windows { reply: String },
    /// Say what is noted on a page of the browser and not sent yet, in the file `reply` beside the socket.
    Notes { page: String, reply: String },
    /// Come to the window of that key.
    FocusWindow { window: String, reply: String },
    /// Move a tab of a workspace to a window of its own, to another window, or back.
    MoveTab {
        tab: String,
        to: TabTarget,
        focus: bool,
        reply: String,
    },
    /// Show the chat of a bot, `session` of its agent, in a tab of the home of the bot.
    Chat { home: PathBuf, session: String },
    /// Open a file as a tab of a workspace, or of the one that is shown; `focus` goes there.
    Open {
        workspace: Option<PathBuf>,
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
        focus: bool,
    },
    /// Open the diff of a changed file of a workspace; `focus` goes there.
    Diff {
        workspace: PathBuf,
        path: String,
        focus: bool,
    },
}

/// Where `tab move` takes a tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabTarget {
    NewWindow,
    /// The window of a key.
    Window(String),
    Back,
}

/// How long a window is given to answer.
const ANSWER: Duration = Duration::from_secs(5);

/// Ask the window something that it answers; nothing when it did not.
pub fn request(
    socket: &Path,
    asked: impl FnOnce(String) -> Asked,
) -> Result<Option<serde_json::Value>, String> {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let number = ASKED.fetch_add(1, Ordering::Relaxed);
    let reply = format!("reply-{}-{number}.json", std::process::id());
    let file = socket.with_file_name(&reply);
    let _ = fs::remove_file(&file);
    tell(socket, &asked(reply))?;
    let since = Instant::now();
    loop {
        if let Ok(said) = fs::read(&file) {
            let _ = fs::remove_file(&file);
            return Ok(serde_json::from_slice(&said).ok());
        }
        if since.elapsed() > ANSWER {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Answer what was asked by [`request`]. The file is written beside the socket of `listener` and nowhere else.
pub fn answer(listener: &UnixListener, reply: &str, said: &serde_json::Value) {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    if !reply.starts_with("reply-") || !reply.chars().all(plain) {
        return;
    }
    let socket = listener.local_addr().ok();
    let Some(socket) = socket.as_ref().and_then(|address| address.as_pathname()) else {
        return;
    };
    // Renamed into place, so that it is not read half written.
    let written = socket.with_file_name(format!("{reply}.part"));
    if fs::write(&written, said.to_string()).is_ok() {
        let _ = fs::rename(&written, socket.with_file_name(reply));
    }
}

/// What `open --new-window` names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Claim {
    /// A project, by the directory of its repository.
    Project(PathBuf),
    /// A workspace, by its directory.
    Workspace(PathBuf),
    /// A bot, by its home.
    Bot(PathBuf),
}

/// Where the window listens.
pub fn socket() -> Option<PathBuf> {
    Some(
        orcxide_protocol::runtime_directory()?
            .path()
            .join("window.sock"),
    )
}

/// Listen for requests. Only the one window of a profile does: see `instance`.
pub fn listen(socket: &Path) -> std::io::Result<UnixListener> {
    if let Some(directory) = socket.parent() {
        fs::create_dir_all(directory)?;
    }
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn write(socket: &Path, said: &[u8]) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket).map_err(|_| tr("no window is open").to_owned())?;
    stream.write_all(said).map_err(|error| error.to_string())
}

/// Ask the window to show `file`, in the form that is a path and nothing else.
#[cfg(test)]
pub fn ask(socket: &Path, file: &Path) -> Result<(), String> {
    write(socket, file.as_os_str().as_encoded_bytes())
}

/// Ask the window for something that is not a file.
pub fn tell(socket: &Path, asked: &Asked) -> Result<(), String> {
    let said = serde_json::to_vec(asked).map_err(|error| error.to_string())?;
    write(socket, &said)
}

/// A request is the name of a file, or else JSON: an object, or a word alone. No absolute path starts like either.
fn understood(said: String) -> Option<Asked> {
    if said.starts_with(['{', '"']) {
        return serde_json::from_str(&said)
            .ok()
            .filter(|asked| !matches!(asked, Asked::File(_)));
    }
    let file = PathBuf::from(said);
    file.is_absolute().then_some(Asked::File(file))
}

/// What was asked for since the last look.
pub fn take(listener: &UnixListener) -> Vec<Asked> {
    std::iter::from_fn(|| listener.accept().ok())
        .filter_map(|(stream, _)| {
            stream.set_nonblocking(false).ok()?;
            stream
                .set_read_timeout(Some(Duration::from_millis(100)))
                .ok()?;
            let mut said = String::new();
            stream.take(65536).read_to_string(&mut said).ok()?;
            understood(said)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_asked_for_arrives() {
        let socket = std::env::temp_dir()
            .join(format!("orcxide-requests-{}", std::process::id()))
            .join("window.sock");
        assert_eq!(
            ask(&socket, Path::new("/a")),
            Err("no window is open".into())
        );
        let listener = listen(&socket).expect("listen");
        assert_eq!(take(&listener), Vec::<Asked>::new());
        ask(&socket, Path::new("/a b")).expect("asked");
        ask(&socket, Path::new("relative")).expect("asked");
        tell(&socket, &Asked::Focus(7)).expect("told");
        tell(&socket, &Asked::Front).expect("told");
        tell(&socket, &Asked::File("relative".into())).expect("told");
        assert_eq!(
            take(&listener),
            [Asked::File("/a b".into()), Asked::Focus(7), Asked::Front]
        );
        fs::remove_dir_all(socket.parent().expect("directory")).expect("remove");
    }
}
