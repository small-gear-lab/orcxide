//! The editor and the diffs as the settings say: the font, the minimap, the tree of the diff of all files, and who
//! last changed the line of the cursor.
//!
//! The list of fonts with ligatures and the words of the blame are ported from Orca
//! (<https://github.com/stablyai/orca>), commit 482c3f763:
//!   src/shared/terminal/appearance/terminal-ligatures.ts
//!   src/renderer/src/components/editor/blame/git-blame-presentation.ts
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{Diff, DiffState};
use gpui_kit::component::input::Editor;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::past::time_ago;
use super::recent_files::RecentFiles;
use super::{Overlay, Workbench};
use crate::config::{EditorConfig, Ligatures};
use crate::i18n::tr;

/// Without the spaces of their names.
const LIGATURE_FONTS: [&str; 19] = [
    "firacode",
    "firamono",
    "jetbrainsmono",
    "cascadiacode",
    "cascadiamono",
    "iosevka",
    "victormono",
    "hasklig",
    "monoid",
    "operatormono",
    "dankmono",
    "mononoki",
    "pragmatapro",
    "recursive",
    "monolisa",
    "commitmono",
    "geistmono",
    "maplemono",
    "departuremono",
];

#[derive(Default)]
pub(super) struct Editing {
    pub(super) config: EditorConfig,
    /// The line whose number in a file was last pressed with the right button.
    pub(super) pressed_line: std::rc::Rc<std::cell::Cell<usize>>,
    /// The file, the line and the text that the blame is of.
    blamed: Option<(PathBuf, u32, u64)>,
    /// Who last changed that line, and when.
    pub(super) blame: Option<SharedString>,
    blaming: Option<Task<()>>,
    /// The files that were shown, which quick open lists first.
    pub(super) recent: RecentFiles,
    /// The save that waits for the typing to stop.
    pub(super) saving: Option<Task<()>>,
    /// The encodings the user picked, by file.
    pub(super) encodings: HashMap<PathBuf, &'static str>,
}

impl Editing {
    pub(super) fn autosave_delay(&self) -> Duration {
        let (least, most) = crate::config::AUTOSAVE_DELAYS;
        Duration::from_secs_f64(
            f64::from(self.config.autosave_delay_ms).clamp(least, most) / 1000.0,
        )
    }
}

/// Who last changed a line, from what `git blame --porcelain` says of it.
fn said(porcelain: &str, now: u64) -> Option<String> {
    let commit = porcelain.split_whitespace().next()?;
    if commit.bytes().all(|digit| digit == b'0') {
        return Some(tr("Uncommitted changes").to_owned());
    }
    let field = |name: &str| porcelain.lines().find_map(|line| line.strip_prefix(name));
    let time = field("author-time ")?.parse::<u64>().ok()?;
    Some(format!("{}, {}", field("author ")?, time_ago(time, now)))
}

/// The blame of the line of the file that would hold `bytes`, which may not be saved yet.
fn blame(path: &Path, line: u32, bytes: &[u8]) -> Option<String> {
    let (directory, name) = (path.parent()?, path.file_name()?);
    let range = format!("{line},{line}");
    let mut git = Command::new("git")
        .args([
            "blame",
            "--porcelain",
            "--no-textconv",
            "-L",
            &range,
            "--contents",
            "-",
            "--",
        ])
        .arg(name)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // git reads all of it before it says anything.
    git.stdin.take()?.write_all(bytes).ok()?;
    let done = git.wait_with_output().ok()?;
    if !done.status.success() {
        return None;
    }
    said(&String::from_utf8_lossy(&done.stdout), super::now())
}

impl Workbench {
    pub fn set_editing(&mut self, config: EditorConfig, window: &Window, cx: &mut Context<Self>) {
        if self.editing.config == config {
            return;
        }
        let whitespace = self.editing.config.diff_whitespace != config.diff_whitespace
            || self.editing.config.reading() != config.reading();
        let schemas = config.remote_json_schemas;
        let checked = self.editing.config.remote_json_schemas != schemas;
        self.editing.config = config;
        self.code.schemas.set_enabled(schemas);
        if checked {
            self.check_files_again(cx);
        }
        // What is boxed in the editors follows the setting.
        self.redraw_editors(cx);
        self.set_diff_context(cx);
        self.refresh_changes(cx);
        if whitespace && self.diff.is_read() {
            self.read_changes(window, cx);
        }
        self.follow_blame(cx);
        cx.notify();
    }

    /// Something of the editor of the file that is shown changed: its text, or where the cursor is.
    pub(super) fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_place(cx);
        self.note_cursors(cx);
        self.follow_signature(window, cx);
        self.follow_blame(cx);
        self.autosave_soon(window, cx);
    }

    fn follow_blame(&mut self, cx: &mut Context<Self>) {
        let wanted = self.editing.config.status_bar_blame || self.editing.config.inline_blame;
        // All of the text is given to git at every line: not that of a large file.
        let wanted = wanted
            && !self
                .file()
                .is_some_and(|file| file.text_len(cx).is_some_and(super::file_view::is_large));
        let shown = wanted
            .then(|| self.cursor_in_file(cx).zip(self.bytes_in_file(cx)))
            .flatten();
        let Some(((path, line, _), bytes)) = shown else {
            self.editing.blamed = None;
            if self.editing.blame.take().is_some() {
                cx.notify();
            }
            return;
        };
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = (path.clone(), line, hasher.finish());
        if self.editing.blamed.as_ref() == Some(&key) {
            return;
        }
        // Not of the line before, while that of this one is asked for.
        if self
            .editing
            .blamed
            .as_ref()
            .is_none_or(|old| (&old.0, old.1) != (&key.0, key.1))
        {
            self.editing.blame = None;
            cx.notify();
        }
        self.editing.blamed = Some(key);
        self.editing.blaming = Some(cx.spawn(async move |this, cx| {
            // Not for each line that the cursor passes.
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let found = cx
                .background_spawn(async move { blame(&path, line, &bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.editing.blame = found.map(SharedString::from);
                cx.notify();
            });
        }));
    }

    /// The family of the font of the editor and the diffs, when one is chosen.
    fn editor_family(&self) -> Option<SharedString> {
        let own = &self.editing.config.font_family;
        if own.is_empty() {
            self.font.family.clone().map(SharedString::from)
        } else {
            Some(own.clone().into())
        }
    }

    /// `editor` with the font of the settings.
    pub(super) fn styled_editor(&self, editor: Editor, cx: &App) -> Editor {
        let config = &self.editing.config;
        let family = self.editor_family();
        let name = family
            .clone()
            .unwrap_or_else(|| cx.theme().mono_font_family.clone());
        let joined = match config.ligatures {
            Ligatures::On => true,
            Ligatures::Off => false,
            Ligatures::Auto => {
                let name = name.to_lowercase().replace(' ', "");
                LIGATURE_FONTS.iter().any(|font| name.contains(font))
            }
        };
        let size = if config.font_size > 0.0 {
            config.font_size
        } else {
            self.font.size
        };
        let mut editor = editor
            .when_some(family, Styled::font_family)
            .text_size(px(size))
            .when(config.font_weight > 0.0, |editor| {
                editor.font_weight(FontWeight(config.font_weight))
            })
            .when(config.line_height > 0.0, |editor| {
                // As in Orca, 8 and above is a height in pixels.
                let height = config.line_height;
                let times = if height >= 8.0 { height / size } else { height };
                editor.line_height(relative(times.clamp(1.0, 3.0)))
            });
        if !joined {
            editor.style().text.font_features =
                Some(FontFeatures(Arc::new(vec![("calt".to_owned(), 0)])));
        }
        editor
    }

    pub(super) fn styled_diff(&self, diff: Diff) -> Diff {
        diff.when_some(self.editor_family(), Styled::font_family)
    }

    /// The diff of all files always leaves out what is far from the changes, as in Orca.
    pub(super) fn diff_context(&self) -> Option<usize> {
        (self.diff.all || self.editing.config.collapse_unchanged).then_some(3)
    }

    fn set_diff_context(&self, cx: &mut Context<Self>) {
        let lines = self.diff_context();
        if let Some(view) = &self.diff.view {
            view.update(cx, |view, cx| view.set_context_lines(lines, cx));
        }
    }

    /// The files of the diff of all files, under their folders; a press goes to one.
    pub(super) fn diff_tree(
        &self,
        view: &Entity<DiffState>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !self.diff.all || !self.editing.config.diff_file_tree {
            return None;
        }
        let mut paths: Vec<&str> = self
            .diff
            .shown
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        paths.sort_unstable();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut open: Vec<&str> = Vec::new();
        for (index, path) in paths.into_iter().enumerate() {
            let mut folders: Vec<&str> = path.split('/').collect();
            let name = folders.pop().unwrap_or(path);
            let common = open
                .iter()
                .zip(&folders)
                .take_while(|(a, b)| a == b)
                .count();
            let indent =
                |depth: usize| px(f32::from(u8::try_from(depth).unwrap_or(u8::MAX)) * 10.0);
            for (depth, folder) in folders.iter().enumerate().skip(common) {
                rows.push(
                    div()
                        .pl(indent(depth))
                        .truncate()
                        .opacity(0.6)
                        .child(format!("{folder}/"))
                        .into_any_element(),
                );
            }
            let (view, to) = (view.clone(), path.to_owned());
            rows.push(
                div()
                    .id(("diff-file", index))
                    .debug_selector(move || format!("diff-file-{index}"))
                    .pl(indent(folders.len()))
                    .truncate()
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().accent))
                    .child(name.to_owned())
                    .on_click(move |_, _, cx| {
                        view.update(cx, |view, cx| view.scroll_to_file(&to, cx));
                    })
                    .into_any_element(),
            );
            open = folders;
        }
        Some(
            div()
                .id("diff-tree")
                .w(px(220.))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .children(rows),
        )
    }

    /// The same beside the editor, while the source is looked at.
    pub(super) fn inline_blame(&self, source: bool) -> Option<impl IntoElement + use<>> {
        let shown = source && self.editing.config.inline_blame;
        let blame = self.editing.blame.clone().filter(|_| shown)?;
        Some(
            div()
                .debug_selector(|| "inline-blame".to_owned())
                .opacity(0.6)
                .child(blame),
        )
    }

    /// Who last changed the line of the cursor, for the status bar.
    pub(super) fn blame_segment(&self) -> Option<impl IntoElement + use<>> {
        let shown = self.overlay == Some(Overlay::File) && self.editing.config.status_bar_blame;
        let blame = self.editing.blame.clone().filter(|_| shown)?;
        Some(
            div()
                .debug_selector(|| "status-blame".to_owned())
                .child(blame),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use orcxide_core::text_encoding;

    use super::{blame, said};

    #[test]
    fn a_committed_line_in_another_encoding_is_blamed_on_its_author() {
        let root = std::env::temp_dir().join(format!("orcxide-blame-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("made");
        let file = root.join("sjis.txt");
        // "日本語" in Shift_JIS, with the line ends of Windows.
        let bytes = b"\x93\xfa\x96\x7b\x8c\xea\r\n";
        std::fs::write(&file, bytes).expect("written");
        for words in [
            &["init", "-q"][..],
            &["add", "-A"],
            &["commit", "-qm", "start"],
        ] {
            let done = Command::new("git")
                .args(["-c", "user.name=Ada", "-c", "user.email=a@example.com"])
                .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"])
                .args(words)
                .current_dir(&root)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .status()
                .expect("git");
            assert!(done.success(), "{words:?}");
        }
        let (text, form) = text_encoding::decode_as(bytes, "shiftjis").expect("read");
        let back = text_encoding::encode(&text, &form, "\n").expect("held");
        let said = blame(&file, 1, &back).expect("blamed");
        assert!(said.starts_with("Ada, "), "{said}");
        let said = crate::workbench::file_view::blamed_lines(
            b"1a2b (Ada 2026-01-01 1) \x93\xfa\x96\x7b\x8c\xea\n",
            "shiftjis",
        );
        assert_eq!(said, "1a2b (Ada 2026-01-01 1) \u{65e5}\u{672c}\u{8a9e}\n");
        std::fs::remove_dir_all(&root).expect("removed");
    }

    #[test]
    fn who_changed_a_line_is_read_from_git() {
        let porcelain =
            "1a2b 3 3 1\nauthor Ada Lovelace\nauthor-mail <a@example.com>\nauthor-time 1000\n\tx\n";
        assert_eq!(
            said(porcelain, 1000 + 3 * 86_400).unwrap(),
            "Ada Lovelace, 3d ago"
        );
        assert_eq!(
            said("0000 1 1 1\nauthor x\n", 0).unwrap(),
            "Uncommitted changes"
        );
    }
}
