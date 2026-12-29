//! What the pages download. The browser writes each file under a name of its own into a directory beside the others,
//! and a whole one is then given its name in the Downloads directory: one that no file has. Nothing is opened or run.
//!
//! The names and the writing of sizes are ported from Orca (<https://github.com/stablyai/orca>) at commit
//! f1b33602821c: `src/shared/browser/downloads/browser-download-filename.ts`,
//! `src/main/browser/downloads/browser-download-destination.ts` and
//! `src/renderer/src/components/browser-pane/navigate/browser-notices.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::{Error, Message};

use super::Session;
use crate::i18n::trf;

/// The directory, in the Downloads directory, of the files that are not whole yet.
const PARTIAL: &str = ".orcxide-downloads";
/// The most bytes a file system takes for a name.
const LONGEST: usize = 255;
/// How many names are tried before none is.
const ATTEMPTS: u32 = 1000;
/// How often a cancel is looked for while the browser says nothing.
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Running,
    /// Saved as this file.
    Done(PathBuf),
    Canceled,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    /// What the browser calls it.
    pub id: String,
    pub name: String,
    /// The scheme and host it comes from.
    pub origin: String,
    pub received: u64,
    /// 0 when the server does not say.
    pub total: u64,
    pub state: State,
}

/// The Downloads directory of the user, as the desktop names it.
pub fn directory(home: &Path, config: &Path) -> PathBuf {
    let dirs = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let named = dirs.lines().find_map(|line| {
        let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?;
        let value = value.trim_matches('"');
        let under_home = value.strip_prefix("$HOME/").map(|rest| home.join(rest));
        under_home.or_else(|| Some(PathBuf::from(value)).filter(|path| path.is_absolute()))
    });
    named.unwrap_or_else(|| home.join("Downloads"))
}

/// The Downloads directory of the person who runs orcxide; none without a home, and in tests.
pub fn of_user() -> Option<PathBuf> {
    let home = std::env::home_dir().filter(|_| !cfg!(test))?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.filter(|path| path.is_absolute());
    Some(directory(
        &home,
        &config.unwrap_or_else(|| home.join(".config")),
    ))
}

/// A number of bytes, in the largest unit that keeps it short.
pub fn bytes(count: u64) -> String {
    if count < 1024 {
        return format!("{count} B");
    }
    let units = ["KB", "MB", "GB", "TB"];
    #[allow(clippy::cast_precision_loss)]
    let mut value = count as f64 / 1024.;
    let mut unit = 0;
    while value.round() >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    let places = usize::from((value * 10.).round() < 100.);
    format!("{value:.places$} {}", units[unit])
}

/// Where the extension of a name begins; `.tar.gz` is one.
fn extension(name: &str) -> usize {
    let dot = |within: &str| within.rfind('.').filter(|&at| at > 0);
    let Some(last) = dot(name) else {
        return name.len();
    };
    let compressed = ["bz", "bz2", "gz", "lz", "lzma", "lzo", "xz", "z", "zst"];
    let double = compressed
        .iter()
        .any(|end| name[last + 1..].eq_ignore_ascii_case(end))
        || name.to_ascii_lowercase().ends_with(".user.js");
    dot(&name[..last])
        .filter(|&inner| double && (1..=4).contains(&(last - inner - 1)))
        .unwrap_or(last)
}

/// `name` with `suffix` before its extension, no longer than a file system takes.
fn fitted(name: &str, suffix: &str) -> String {
    let at = extension(name);
    let (stem, end) = name.split_at(at);
    // An extension that is itself too long is part of the stem.
    let (stem, end) = if end.len() + suffix.len() >= LONGEST {
        (name, "")
    } else {
        (stem, end)
    };
    let room = LONGEST - end.len() - suffix.len();
    let cut = stem.floor_char_boundary(room);
    format!("{}{suffix}{end}", &stem[..cut])
}

/// The name a file is saved under, from what a page calls it, which may be anything: no directory, nothing hidden.
pub fn name(said: &str) -> String {
    let base = said.rsplit(['/', '\\']).next().unwrap_or_default();
    let safe: String = base
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = safe.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let short = fitted(trimmed, "");
    let short = short.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if short.is_empty() {
        "download".to_owned()
    } else {
        short.to_owned()
    }
}

/// Give the whole file `from` the name `said` in `into`, or one with a number when that is taken. What is there is
/// never written over: each name is tried by making it, which fails when something has it.
pub fn save(from: &Path, into: &Path, said: &str) -> Result<PathBuf, String> {
    let name = name(said);
    for attempt in 0..ATTEMPTS {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!(" ({attempt})")
        };
        let to = into.join(fitted(&name, &suffix));
        let made = fs::hard_link(from, &to).or_else(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                return Err(error);
            }
            // A file system without links: the name is made, then filled.
            let mut file = fs::File::create_new(&to)?;
            std::io::copy(&mut fs::File::open(from)?, &mut file).map(drop)
        });
        match made {
            Ok(()) => {
                // Left behind, it is only room taken.
                let _ = fs::remove_file(from);
                return Ok(to);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("{}: {error}", to.display())),
        }
    }
    let taken = into.join(&name).display().to_string();
    Err(trf("{}: no name is free", &[&taken]))
}

/// The connection over which the browser says what it downloads, for as long as this is kept.
pub struct Watcher {
    canceled: Sender<String>,
    alive: std::sync::Arc<()>,
}

impl Watcher {
    pub fn watch(
        profile: &Path,
        into: &Path,
        events: async_channel::Sender<Download>,
    ) -> Result<Self, String> {
        let partial = into.join(PARTIAL);
        fs::create_dir_all(&partial).map_err(|error| format!("{}: {error}", partial.display()))?;
        let mut session = Session::connect(profile)?;
        session.call(
            "Browser.setDownloadBehavior",
            &json!({ "behavior": "allowAndName", "downloadPath": partial, "eventsEnabled": true }),
        )?;
        session.timeout(TICK)?;
        let (canceled, asked) = channel();
        let alive = std::sync::Arc::new(());
        let kept = alive.clone();
        let into = into.to_owned();
        std::thread::spawn(move || {
            follow(session, &into, &events, &asked);
            drop(kept);
        });
        Ok(Self { canceled, alive })
    }

    /// Whether the browser is still listened to.
    pub fn listens(&self) -> bool {
        std::sync::Arc::strong_count(&self.alive) > 1
    }

    pub fn cancel(&self, id: &str) {
        // Without the thread there is nothing to cancel.
        let _ = self.canceled.send(id.to_owned());
    }
}

fn origin(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.split(':').next().unwrap_or_default().to_owned() + ":";
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    format!("{scheme}://{host}")
}

fn follow(
    mut session: Session,
    into: &Path,
    events: &async_channel::Sender<Download>,
    canceled: &Receiver<String>,
) {
    let mut running: BTreeMap<String, Download> = BTreeMap::new();
    loop {
        match canceled.try_recv() {
            Ok(guid) => {
                if session
                    .send("Browser.cancelDownload", &json!({ "guid": guid }))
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
        if let Some(download) = heard(&mut running, &said, into)
            && events.send_blocking(download).is_err()
        {
            break;
        }
    }
    // What was running is not heard of again.
    for mut download in running.into_values() {
        download.state = State::Failed(String::new());
        let _ = events.send_blocking(download);
    }
}

/// What a message of the browser says of a download, which is saved when it says that it is whole.
fn heard(running: &mut BTreeMap<String, Download>, said: &Value, into: &Path) -> Option<Download> {
    let params = &said["params"];
    let guid = params["guid"].as_str()?;
    // The browser makes the name of the file of it: nothing but what such a name is made of is taken.
    if !guid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let text = |name: &str| params[name].as_str().unwrap_or_default();
    match said["method"].as_str()? {
        "Browser.downloadWillBegin" => {
            let download = Download {
                id: guid.to_owned(),
                name: name(text("suggestedFilename")),
                origin: origin(text("url")),
                received: 0,
                total: 0,
                state: State::Running,
            };
            running.insert(guid.to_owned(), download.clone());
            Some(download)
        }
        "Browser.downloadProgress" => {
            let download = running.get_mut(guid)?;
            // Said as a number that may have a point.
            let bytes = |name: &str| {
                let bytes = params[name].as_f64().unwrap_or_default().max(0.);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let bytes = bytes as u64;
                bytes
            };
            download.received = bytes("receivedBytes");
            download.total = bytes("totalBytes");
            let from = into.join(PARTIAL).join(guid);
            match text("state") {
                "completed" => {
                    download.state = match save(&from, into, &download.name) {
                        Ok(to) => {
                            if let Some(name) = to.file_name() {
                                download.name = name.to_string_lossy().into_owned();
                            }
                            State::Done(to)
                        }
                        Err(problem) => State::Failed(problem),
                    };
                }
                "canceled" => download.state = State::Canceled,
                _ => return Some(download.clone()),
            }
            running.remove(guid)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).expect("directory");
        path
    }

    #[test]
    fn a_size_is_written_as_orca_writes_it() {
        for (count, written) in [
            (512, "512 B"),
            (1536, "1.5 KB"),
            (10 * 1024 - 1, "10 KB"),
            (1023 * 1024, "1023 KB"),
            (1024 * 1024 - 1, "1.0 MB"),
        ] {
            assert_eq!(bytes(count), written);
        }
    }

    #[test]
    fn a_page_cannot_choose_where_a_file_goes() {
        for (said, meant) in [
            ("a.txt", "a.txt"),
            ("../../.bashrc", "bashrc"),
            ("C:\\x\\a?.txt", "a_.txt"),
            ("  ..  ", "download"),
            ("", "download"),
            ("a\nb.", "a_b"),
        ] {
            assert_eq!(name(said), meant, "{said:?}");
        }
        let long = name(&format!("{}.tar.gz", "é".repeat(200)));
        assert!(
            long.len() <= LONGEST && long.ends_with("é.tar.gz"),
            "{long}"
        );
    }

    #[test]
    fn a_file_that_is_there_is_never_written_over() {
        let into = temporary("save");
        fs::write(into.join("a.tar.gz"), "mine").expect("write");
        std::os::unix::fs::symlink(into.join("nowhere"), into.join("a (1).tar.gz")).expect("link");
        fs::write(into.join("new"), "theirs").expect("write");
        let saved = save(&into.join("new"), &into, "a.tar.gz").expect("saved");
        assert_eq!(saved, into.join("a (2).tar.gz"));
        assert_eq!(
            fs::read_to_string(into.join("a.tar.gz")).expect("read"),
            "mine"
        );
        assert_eq!(fs::read_to_string(saved).expect("read"), "theirs");
        assert!(!into.join("new").exists() && !into.join("nowhere").exists());
        fs::remove_dir_all(into).expect("remove");
    }

    #[test]
    fn the_downloads_directory_is_the_one_the_desktop_names() {
        let config = temporary("dirs");
        let home = Path::new("/h");
        assert_eq!(directory(home, &config), Path::new("/h/Downloads"));
        fs::write(
            config.join("user-dirs.dirs"),
            "XDG_DOWNLOAD_DIR=\"$HOME/dl\"\n",
        )
        .expect("write");
        assert_eq!(directory(home, &config), Path::new("/h/dl"));
        fs::remove_dir_all(config).expect("remove");
    }

    #[test]
    fn a_whole_download_is_saved_and_a_canceled_one_is_not() {
        let into = temporary("heard");
        fs::create_dir_all(into.join(PARTIAL)).expect("directory");
        let mut running = BTreeMap::new();
        let begin = |guid: &str| {
            json!({ "method": "Browser.downloadWillBegin", "params": {
                "guid": guid, "url": "http://localhost:1/x?y", "suggestedFilename": "x.txt" } })
        };
        let progress = |guid: &str, state: &str| {
            json!({ "method": "Browser.downloadProgress", "params": {
                "guid": guid, "receivedBytes": 3, "totalBytes": 3.0, "state": state } })
        };
        assert!(heard(&mut running, &begin("../x"), &into).is_none());
        let first = heard(&mut running, &begin("a-1"), &into).expect("begun");
        assert_eq!(first.origin, "http://localhost:1");
        fs::write(into.join(PARTIAL).join("a-1"), "abc").expect("write");
        let done = heard(&mut running, &progress("a-1", "completed"), &into).expect("done");
        assert_eq!(done.state, State::Done(into.join("x.txt")));
        assert_eq!((done.received, done.total), (3, 3));
        heard(&mut running, &begin("b-2"), &into);
        let gone = heard(&mut running, &progress("b-2", "canceled"), &into).expect("gone");
        assert_eq!(gone.state, State::Canceled);
        assert!(running.is_empty());
        fs::remove_dir_all(into).expect("remove");
    }
}
