//! The chat of an agent on an SSH host. Its conversation is a file of the host, whose path its hooks say through the
//! terminal; what is new in it is fetched into a file of this machine, which is then read as that of a local agent.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui_kit::{AppContext as _, Context, Window};
use orcxide_core::pasted_path;

use super::super::Workbench;
use crate::remotes::{Reach, quoted};
use crate::terminal_view::HostFiles;

/// The most of a conversation that is fetched when it is opened; its start is left out when it is longer.
const MOST: u64 = 8 * 1024 * 1024;

/// Say how long the file is and from where it is given, then give that: all that is new, or the end of a long one.
const FETCH: &str = r#"f=$1; h=$2; c=$3; s=$(wc -c < "$f") || exit 1; s=$((s)); [ "$s" -ge "$h" ] || h=0; from=$h; if [ "$h" -eq 0 ] && [ "$s" -gt "$c" ]; then from=$((s - c)); fi; echo "$s $from"; tail -c "+$((from + 1))" "$f" | head -c "$((s - from))""#;

/// What was fetched of the conversation.
#[derive(Debug, Default)]
pub(in crate::workbench) struct Mirror {
    /// Where the conversation is on the host.
    there: String,
    /// How many bytes of it were seen.
    have: u64,
}

/// What the chat of an agent on a host needs besides.
pub(in crate::workbench) struct OnHostChat {
    pub(in crate::workbench) files: HostFiles,
    mirror: Arc<Mutex<Mirror>>,
}

impl OnHostChat {
    pub(super) fn new(files: HostFiles) -> Self {
        Self {
            files,
            mirror: Arc::default(),
        }
    }

    pub(super) fn mirror(&self) -> (Reach, PathBuf, Arc<Mutex<Mirror>>) {
        (
            self.files.reach.clone(),
            self.files.ssh.clone(),
            Arc::clone(&self.mirror),
        )
    }
}

/// Where what an agent on a host says of its conversation is kept, beside its status.
fn said_path(status_file: &Path) -> PathBuf {
    status_file.with_extension("remote")
}

/// The copy of the conversation on this machine.
pub(super) fn copy_of(status_file: &Path) -> PathBuf {
    status_file.with_extension("mirror")
}

/// Remove what was kept of a conversation on a host.
pub(in crate::workbench) fn forget(status_file: &Path) {
    for file in [said_path(status_file), copy_of(status_file)] {
        // It may never have been there.
        let _ = fs::remove_file(file);
    }
}

/// Whether what came through the terminal can be the path of a conversation.
fn is_conversation(path: &str) -> bool {
    path.starts_with('/')
        && Path::new(path).extension().is_some_and(|e| e == "jsonl")
        && path.len() < 4096
        && !path.chars().any(char::is_control)
}

/// Add to the copy what is new on the host; `copy` is there afterwards. A fetch waits for the one before it.
pub(super) fn fetch(
    reach: &Reach,
    ssh: &Path,
    mirror: &Mutex<Mirror>,
    status_file: &Path,
) -> Option<PathBuf> {
    let there = fs::read_to_string(said_path(status_file)).ok()?;
    // One after another: what was said last must not be missed because an earlier fetch still ran.
    let mut mirror = mirror.lock().ok()?;
    let copy = copy_of(status_file);
    if mirror.there != there {
        *mirror = Mirror { there, have: 0 };
    }
    let command = format!(
        "sh -c {} sh {} {} {MOST}",
        quoted(FETCH),
        quoted(&mirror.there),
        mirror.have
    );
    // A host that does not answer now is asked again at the next turn of the agent.
    let given = reach.run(ssh, &command).ok()?;
    keep(&copy, &given, &mut mirror.have).ok()?;
    // What reads whether a turn was interrupted looks for the conversation here.
    fs::write(
        status_file.with_extension("transcript"),
        copy.to_str()?.as_bytes(),
    )
    .ok()?;
    // Held until here: two fetches would write the same bytes twice.
    drop(mirror);
    Some(copy)
}

/// Write what `given` adds to the copy: the line of [`FETCH`] and the bytes after it.
fn keep(copy: &Path, given: &[u8], have: &mut u64) -> io::Result<()> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let end = given.iter().position(|&b| b == b'\n').ok_or_else(bad)?;
    let said = std::str::from_utf8(&given[..end]).map_err(|_| bad())?;
    let (size, from) = said.split_once(' ').ok_or_else(bad)?;
    let size: u64 = size.parse().map_err(|_| bad())?;
    let from: u64 = from.parse().map_err(|_| bad())?;
    let mut bytes = &given[end + 1..];
    let anew = from != *have || *have == 0;
    // Nothing new: the copy is left alone, so that it is not read again.
    if !anew && bytes.is_empty() {
        return Ok(());
    }
    if anew && from > 0 {
        // It starts in the middle of a line.
        let first = bytes.iter().position(|&b| b == b'\n');
        bytes = first.map_or(&[], |at| &bytes[at + 1..]);
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!anew)
        .truncate(anew)
        .mode(0o600)
        .open(copy)?;
    file.write_all(bytes)?;
    *have = size;
    Ok(())
}

impl Workbench {
    /// Keep the path of the conversation that the agent in `pane` says, when that pane is of a host.
    pub(in crate::workbench) fn told_conversation(
        &self,
        pane: super::super::Id,
        path: &str,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let on_host = self.workspaces.iter().flat_map(|w| &w.tabs).any(|tab| {
            let agent = tab.host.as_ref().is_some_and(|host| host.agent.is_some());
            agent && tab.layout.panes().contains(&pane)
        });
        let file = self.panes.get(&pane).and_then(|p| p.status_file.clone());
        if let Some(file) = file
            && on_host
            && is_conversation(path)
            && fs::write(said_path(&file), path).is_ok()
        {
            self.read_chat(window, cx);
        }
    }

    /// Copy files to the host of the chat, then attach them by where they are there.
    pub(in crate::workbench) fn attach_on_host(
        &mut self,
        files: HostFiles,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.as_mut() else {
            return;
        };
        let pane = chat.pane;
        chat.composer.copying += 1;
        let sending = cx.background_spawn(async move {
            let sent = paths.iter().map(|path| files.send(path));
            sent.collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let sent = sending.await;
            let _ = this.update(cx, |this, cx| {
                let mut chats = this.chat.iter_mut().chain(&mut this.care.beside);
                let Some(chat) = chats.find(|chat| chat.pane == pane) else {
                    return;
                };
                chat.composer.copying = chat.composer.copying.saturating_sub(1);
                for sent in sent {
                    match sent {
                        Ok(there) if pasted_path(&there).is_some() => {
                            chat.composer.attached.push(there);
                        }
                        Ok(there) => this.sidebar.report(crate::i18n::trf(
                            "{} cannot be attached",
                            &[&format!("{:?}", there.display().to_string())],
                        )),
                        Err(why) => this.sidebar.report(crate::i18n::trf(
                            "Not copied to the host: {}",
                            &[&crate::remotes::clean(&why)],
                        )),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{is_conversation, keep};

    #[test]
    fn what_is_new_is_added_and_a_cut_start_is_left_out() {
        let copy = std::env::temp_dir().join(format!("orcxide-mirror-{}", std::process::id()));
        let _ = std::fs::remove_file(&copy);
        let read = || std::fs::read_to_string(&copy).expect("copy");
        let mut have = 0;
        keep(&copy, b"4 0\none\n", &mut have).expect("first");
        keep(&copy, b"8 4\ntwo\n", &mut have).expect("more");
        keep(&copy, b"8 8\n", &mut have).expect("nothing");
        assert_eq!((read().as_str(), have), ("one\ntwo\n", 8));
        // It became shorter, and is long: from the middle of a line.
        keep(&copy, b"6 2\ne\nsix\n", &mut have).expect("anew");
        assert_eq!((read().as_str(), have), ("six\n", 6));
        assert!(keep(&copy, b"nothing", &mut have).is_err());
        std::fs::remove_file(&copy).expect("removed");
    }

    #[test]
    fn only_a_path_of_a_conversation_is_taken() {
        assert!(is_conversation("/home/u/.claude/projects/p/s.jsonl"));
        assert!(!is_conversation("s.jsonl"));
        assert!(!is_conversation("/etc/passwd"));
        assert!(!is_conversation("/a/\u{7}.jsonl"));
    }
}
