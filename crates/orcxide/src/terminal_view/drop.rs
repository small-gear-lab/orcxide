// How a dropped path is typed and how a picture of the clipboard is pasted are ported from Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/shell/launch/shell-argument-quoting.ts
//   src/shared/terminal/input/image-path-paste.ts
//   src/renderer/src/components/terminal-pane/input/file-drop/terminal-drop-path-writer.ts
//   src/renderer/src/components/terminal-pane/clipboard/terminal-clipboard-paste.ts
//   src/main/window/clipboard/clipboard-image-temp-file.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a terminal is given that is not text: files that are dropped onto it, and pictures of the clipboard.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::TerminalView;
use crate::i18n::trf;

/// A file of the explorer while it is dragged.
#[derive(Clone)]
pub struct DraggedFile(pub PathBuf);

impl Render for DraggedFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.0.file_name().unwrap_or(self.0.as_os_str());
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .bg(cx.theme().muted)
            .text_color(cx.theme().foreground)
            .child(name.to_string_lossy().into_owned())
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

/// Save a picture of the clipboard in a new file that only its owner reads.
fn save(picture: &Image) -> io::Result<PathBuf> {
    static SAVED: AtomicU32 = AtomicU32::new(0);
    let extension = match picture.format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let name = format!(
        "orcxide-paste-{now}-{}-{}.{extension}",
        std::process::id(),
        SAVED.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(&picture.bytes)?;
    Ok(path)
}

impl TerminalView {
    /// Type the paths of files that were dropped, each followed by a space. A picture is pasted instead, as a program
    /// that reads a prompt attaches it then.
    pub(super) fn drop_files(
        &self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.session else { return };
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
        self.focus(window, cx);
        cx.notify();
    }

    /// Save the picture and paste where it is.
    pub(super) fn paste_picture(&mut self, picture: &Image, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        match save(picture) {
            Ok(path) => session.paste(&path.to_string_lossy()),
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
