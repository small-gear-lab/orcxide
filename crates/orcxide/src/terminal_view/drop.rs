// How a dropped path is typed and how a picture of the clipboard is pasted are ported from Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/shell/launch/shell-argument-quoting.ts
//   src/shared/terminal/input/image-path-paste.ts
//   src/renderer/src/components/terminal-pane/input/file-drop/terminal-drop-path-writer.ts
//   src/renderer/src/components/terminal-pane/clipboard/terminal-clipboard-paste.ts
//   src/main/window/clipboard/clipboard-image-temp-file.ts
// and, at commit 482c3f76, where files dropped for a host go:
//   src/shared/file-import/drop-staging-ignore.ts
// and, at commit ac959917b, what is dragged out of the explorer and what stands beside the pointer:
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/file-explorer-drag-out.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/file-explorer-multi-drag-image.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a terminal is given that is not text: files that are dropped onto it, and pictures of the clipboard.

use std::fmt::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::TerminalView;
use crate::i18n::{tr, trf};
use crate::pictures;
use crate::remotes::{Reach, clean, quoted as shell_word};

/// The largest file that is copied to a host, in bytes.
const LARGEST_SENT: u64 = 256 * 1024 * 1024;

/// Writes its input to a file of its own under the drops of the workspace `$1`, or of the home, that git does not
/// see, and prints where. `$2` is its name and `$3` its size: a connection that drops ends the input early.
const RECEIVE: &str = r#"d=; if [ -n "$1" ]; then b=$1/.orcxide/drops; else b=$HOME/.orcxide-remote/drops; fi; mkdir -p "$b" && { [ -e "$b/.gitignore" ] || printf '*\n' > "$b/.gitignore"; } && d=$(mktemp -d "$b/XXXXXX") && cat > "$d/$2" && [ "$(wc -c < "$d/$2")" -eq "$3" ] && printf %s "$d/$2" || { [ -z "$d" ] || rm -rf -- "$d"; exit 1; }"#;

/// Where the program of a terminal runs when that is a host: what is given to it is copied there first.
#[derive(Debug, Clone)]
pub struct HostFiles {
    pub reach: Reach,
    pub ssh: PathBuf,
    /// The workspace; nothing for a shell of the host that is in none.
    pub directory: Option<PathBuf>,
}

impl HostFiles {
    /// Copy the file to the host and say where it is there.
    pub(crate) fn send(&self, path: &Path) -> Result<PathBuf, String> {
        let name = path.file_name().and_then(|name| name.to_str());
        let name = name.ok_or_else(|| tr("The path is not UTF-8").to_owned())?;
        let directory = match &self.directory {
            Some(directory) => directory
                .to_str()
                .ok_or_else(|| tr("The path is not UTF-8").to_owned())?,
            None => "",
        };
        let found = std::fs::metadata(path).map_err(|error| error.to_string())?;
        if !found.is_file() {
            return Err(trf("{} is not a file: it is not copied to a host", &[name]));
        }
        if found.len() > LARGEST_SENT {
            return Err(trf("{} is too large to be copied to a host", &[name]));
        }
        let content = std::fs::read(path).map_err(|error| error.to_string())?;
        let command = format!(
            "sh -c {} sh {} {} {}",
            shell_word(RECEIVE),
            shell_word(directory),
            shell_word(name),
            content.len()
        );
        let said = self.reach.send(&self.ssh, &command, content)?;
        let there = String::from_utf8(said).ok();
        let there = there.filter(|there| there.starts_with('/'));
        there
            .map(PathBuf::from)
            .ok_or_else(|| tr("Empty response from remote").to_owned())
    }
}

/// How many of the dragged files are named beside the pointer.
const SHOWN: usize = 5;

/// The files of the explorer while they are dragged.
#[derive(Clone)]
pub struct DraggedFile {
    /// The one that was taken hold of.
    pub path: PathBuf,
    /// All the chosen ones, when it is one of several.
    pub chosen: Option<Rc<[PathBuf]>>,
}

impl DraggedFile {
    pub fn paths(&self) -> &[PathBuf] {
        self.chosen
            .as_deref()
            .unwrap_or_else(|| std::slice::from_ref(&self.path))
    }

    /// What another program is given when they are dragged out of the window: a single file, as in Orca.
    pub fn outside(&self) -> Option<ExternalDragPayload> {
        let one = self.paths().len() == 1 && self.path.is_file();
        one.then(|| ExternalDragPayload::Files(FileDragPaths::new([(self.path.clone(), false)])))
    }
}

impl Render for DraggedFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let named = |path: &PathBuf| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(cx.theme().muted)
                .text_color(cx.theme().foreground)
                .child(name.to_string_lossy().into_owned())
        };
        let paths = self.paths();
        let more = paths.len().saturating_sub(SHOWN);
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(1.))
            .text_sm()
            .children(paths.iter().take(SHOWN).map(named))
            .children((more > 0).then(|| {
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .text_color(cx.theme().muted_foreground)
                    .child(trf("+{} more", &[&more.to_string()]))
            }))
    }
}

/// A word that parses the same bare in every shell.
fn plain(path: &[u8]) -> bool {
    !path.is_empty()
        && path
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"_./@:-".contains(&b))
}

/// The path as one word of a POSIX shell. Control characters, and bytes that are no UTF-8, are written as escapes, so
/// that none of them is typed.
fn quoted(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
    let text = path.to_str();
    if plain(bytes) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    if let Some(text) = text.filter(|text| !text.chars().any(char::is_control)) {
        return format!("'{}'", text.replace('\'', "'\\''"));
    }
    let mut word = "$'".to_owned();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' | '\'' => word.extend(['\\', c]),
                '\t' => word.push_str("\\t"),
                '\n' => word.push_str("\\n"),
                '\r' => word.push_str("\\r"),
                c if c.is_control() => {
                    for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                        let _ = write!(word, "\\x{byte:02x}");
                    }
                }
                c => word.push(c),
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(word, "\\x{byte:02x}");
        }
    }
    word.push('\'');
    word
}

/// The text that attaches a picture to a program that reads a prompt, which takes a pasted path for one: as it is, or
/// with backslashes, which those programs take off again. None when the path cannot be pasted.
fn pasted_picture(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    if !matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico"
    ) {
        return None;
    }
    let text = path
        .to_str()
        .filter(|text| !text.chars().any(char::is_control))?;
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"_./@:-".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    Some(escaped)
}

impl TerminalView {
    /// Type the paths of files that were dropped, each followed by a space. A picture is pasted instead, as a program
    /// that reads a prompt attaches it then. For a program of a host, the files are copied there first.
    pub(crate) fn drop_files(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.host.is_some() {
            self.send_files(paths.to_vec(), false, cx);
            self.focus(window, cx);
            return;
        }
        self.type_paths(paths);
        for path in paths {
            self.remember_picture(path, false);
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// Copy the files to the host of the terminal, then give it their paths there; `alone` pastes the one path as it
    /// is, as for a picture of the clipboard.
    fn send_files(&mut self, paths: Vec<PathBuf>, alone: bool, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else {
            return;
        };
        self.error = None;
        let sending = cx.background_spawn(async move {
            let mut sent = Vec::new();
            let mut refused = None;
            for path in paths {
                match host.send(&path) {
                    Ok(there) => sent.push(there),
                    Err(why) => refused = Some(clean(&why)),
                }
            }
            (sent, refused)
        });
        cx.spawn(async move |this, cx| {
            let (sent, refused) = sending.await;
            let _ = this.update(cx, |this, cx| {
                match (&this.session, sent.first()) {
                    (Some(session), Some(path)) if alone => {
                        session.paste(&path.to_string_lossy());
                    }
                    _ => this.type_paths(&sent),
                }
                this.error = refused.map(|why| trf("Not copied to the host: {}", &[&why]).into());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn type_paths(&self, paths: &[PathBuf]) {
        let Some(session) = &self.session else { return };
        self.life.put();
        self.echo.reset();
        let marked = session.takes_paste();
        for (at, path) in paths.iter().enumerate() {
            match pasted_picture(path) {
                Some(text) => {
                    session.paste(&text);
                    // Between two marked pictures nothing is needed; anything else would be glued to it.
                    let next = paths.get(at + 1);
                    if next.is_some_and(|next| !marked || pasted_picture(next).is_none()) {
                        session.input(b" ".to_vec());
                    }
                }
                None => session.input(format!("{} ", quoted(path)).into_bytes()),
            }
        }
    }

    /// Save the picture and paste where it is.
    pub(super) fn paste_picture(&mut self, picture: &Image, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        self.life.put();
        self.echo.reset();
        match pictures::save(&std::env::temp_dir(), picture, true) {
            Ok(path) if self.host.is_some() => self.send_files(vec![path], true, cx),
            Ok(path) => {
                session.paste(&path.to_string_lossy());
                self.remember_picture(&path, true);
                cx.notify();
            }
            Err(error) => {
                self.error = Some(trf("Not saved: {}", &[&error.to_string()]).into());
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    use super::{pasted_picture, quoted};

    #[test]
    fn a_dropped_path_is_one_word_of_the_shell() {
        let word = |path: &str| quoted(Path::new(path));
        assert_eq!(word("/home/me/a-b_c.txt"), "/home/me/a-b_c.txt");
        assert_eq!(word("/x/it's $(here)"), "'/x/it'\\''s $(here)'");
        assert_eq!(word("/x/日本"), "'/x/日本'");
        assert_eq!(word("/x/a\nb\u{3}'"), "$'/x/a\\nb\\x03\\''");
        let odd = Path::new(OsStr::from_bytes(b"/x/\xff"));
        assert_eq!(quoted(odd), "$'/x/\\xff'");
    }

    #[test]
    fn a_picture_is_pasted_with_backslashes() {
        let pasted = |path: &str| pasted_picture(Path::new(path));
        assert_eq!(pasted("/x/a.PNG").as_deref(), Some("/x/a.PNG"));
        assert_eq!(
            pasted("/x/a shot (1).png").as_deref(),
            Some("/x/a\\ shot\\ \\(1\\).png")
        );
        assert_eq!(pasted("/x/a.txt"), None);
        assert_eq!(pasted("/x/a\nb.png"), None);
    }
}
