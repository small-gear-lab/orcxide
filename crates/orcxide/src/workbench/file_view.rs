//! A file in the window: an editor for text, and a way to look at Markdown, notebooks, images and blame. Which files
//! are open is in `file_tabs`.

mod aids;
mod ambiguous;
mod carousel;
mod commands;
mod conflicts;
mod default_app;
pub(super) mod diagrams;
mod drafts;
mod edit;
mod editing;
mod encoding;
mod export;
pub(in crate::workbench) use export::browser;
pub(super) mod external;
mod find;
mod formatting;
mod forms;
mod front_matter;
mod gutter;
mod json_problems;
mod language;
mod lightbox;
pub(super) mod linked;
#[cfg(test)]
mod markdown_tests;
pub(in crate::workbench) mod math;
mod media;
mod notebook;
pub(super) use notebook::bind_keys as bind_notebook_keys;
mod navigate;
pub(super) mod preview;
mod preview_search;
mod reading;
mod review;
mod rich;
mod rich_table;
mod rope;
mod search;
#[cfg(test)]
mod search_tests;
mod table;
mod untitled;
pub(in crate::workbench) mod viewer;
pub(in crate::workbench) use find::Find;
pub(in crate::workbench) use viewer::{Zoom, ZoomOf, svg_size};

pub(super) use drafts::{Drafts, When};
pub(super) use editing::bind_keys;
pub(super) use navigate::{GoToReferences, PeekDefinition, TriggerParameterHints};

use super::add_to_chat::context;
use super::add_to_chat::reference;
use super::code::{self, GoToSymbol, NavigateBack, NavigateForward};
use super::keybound::{CopyContext, ToggleChangesView};
use super::{AddSelectionToChat, ToggleMarkdownPreview};
use crate::config::MarkdownView;
use crate::groups::Item;
use crate::i18n::{tr, trf};
use crate::look::code_colored;
use crate::pages::{self, What};
use crate::pdf_form;
use crate::requests::{self, Asked};
use crate::saved::Untitled;
use crate::vim;
use encoding::read_text;
pub(in crate::workbench) use encoding::{append_line_end, cannot_hold};
pub(in crate::workbench) use external::Outside;
use preview::Preview;
use reading::Reading;
use rope::{Disk, unchanged};
use std::fs;
use std::ops::Range;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use crate::json_schemas::{self, Problem};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{
    Editor, EditorState, Escape, Position, Replace, ReplaceAll, ReplaceNext, Rope, Search, Undo,
    default_context_menu,
};
use gpui_kit::component::input::{IndentInline, OutdentInline};
use gpui_kit::component::text::{MarkdownExtensions, TextView};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::text_encoding::{self, Form};

use super::{Overlay, Workbench};
use crate::layout::Id;

/// The largest file that is edited, in bytes: Orca's `MAX_TEXT_FILE_SIZE`.
const LARGEST: u64 = 50 * 1024 * 1024;

/// The largest notebook: its outputs, with pictures, make it large. Orca's `MAX_NOTEBOOK_FILE_BYTES`.
const LARGEST_NOTEBOOK: u64 = 128 * 1024 * 1024;

/// A text above this is edited plain: what reads all of it at every change is left out, as Monaco leaves out
/// what costs too much in a large file.
const PLAIN_ABOVE: usize = 2 * 1024 * 1024;

/// Whether a text of `bytes` is edited without colors, a language server, a minimap and the like.
pub(super) const fn is_large(bytes: usize) -> bool {
    bytes > PLAIN_ABOVE
}

/// The largest Markdown that is previewed: Orca's `LARGE_MARKDOWN_PREVIEW_MAX_BYTES`.
const LARGEST_PREVIEWED: usize = 8 * 1024 * 1024;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod search_keys {
    gpui_kit::actions!(file_view, [FindInEditor, ReplaceInEditor]);
}
pub(super) use search_keys::{FindInEditor, ReplaceInEditor};

pub(super) const CONTEXT: &str = "FileView";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(file_view, [Save]);
}
pub(super) use keys::Save;

/// What is made of the file.
enum Content {
    Text {
        editor: Entity<EditorState>,
        /// What helps with its code.
        document: code::Document,
        /// As it was read or written last, with `\n` for every line end.
        disk: Disk,
        /// And how the file holds that.
        form: Form,
    },
    Image {
        /// Its width and height, when they could be read.
        size: Option<(f32, f32)>,
        bytes: u64,
    },
    /// Pictures that another program made of the file, with their sizes.
    Pages(Vec<(PathBuf, (f32, f32))>),
    /// A sound or a video, with its player.
    Media(Entity<media::Media>),
    /// Why it cannot be shown.
    Other(SharedString),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Source,
    Preview,
    Blame,
}

pub(super) struct FileView {
    /// Its tab.
    pub(super) id: Id,
    /// The workspace among whose tabs it is.
    pub(super) workspace: Option<PathBuf>,
    /// Gives its tab to the next file that is only looked at.
    pub(super) preview: bool,
    /// Comes before the others and is not closed with them.
    pub(super) pinned: bool,
    pub(super) path: PathBuf,
    content: Content,
    look: Look,
    /// Of a Markdown file.
    reading: Option<Reading>,
    zoom: viewer::Zoom,
    /// The form of a PDF that has one.
    form: Option<Box<forms::Filled>>,
    /// The bar that searches a PDF, while it is open.
    find: Option<find::Find>,
    /// The bar that finds in the source.
    search: Option<Box<search::Search>>,
    /// The bar that asks for a line, while it is open.
    goto: Option<editing::Goto>,
    cursors: editing::Cursors,
    /// The list of places and the signature that are open over the code.
    navigation: navigate::Navigation,
    /// The word that was selected to find more of it, which finds whole words only.
    word: Option<std::ops::Range<usize>>,
    blame: SharedString,
    pub(super) said: Option<SharedString>,
    /// The file on disk as it was looked at last.
    stamp: Option<external::Stamp>,
    /// What happened to it that the tab has not taken over.
    pub(super) outside: Outside,
    /// What is on disk beside what was typed, while that is asked for.
    compare: Option<Entity<DiffState>>,
    vim: vim::Vim,
    /// The cells and the kernel, of a notebook.
    notebook: Option<Box<notebook::NotebookView>>,
    /// It was made by "New Markdown" and has not been given a name: saving it asks for one.
    pub(super) untitled: Option<Untitled>,
    save_as: Option<Box<untitled::SaveAs>>,
    /// The picture of the preview that is shown large.
    lightbox: Option<Box<lightbox::Lightbox>>,
    /// The grid of a CSV or TSV file.
    table: Option<Box<table::Table>>,
    /// The picture of a diagram, once it was asked for.
    diagram: Option<Result<Vec<PathBuf>, String>>,
    /// What the schema of a JSON file finds wrong, and the text that was looked at.
    problems: (Rope, Vec<Problem>),
    /// The text as it was a moment ago, since when, and the one that autosave tried last.
    seen: Rope,
    seen_at: Option<Instant>,
    tried: Rope,
}

fn name(path: &Path) -> String {
    path.file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned())
}

/// A file of the workspace by its path inside it; any other by its whole path.
fn inside<'a>(path: &'a Path, workspace: Option<&Path>) -> &'a Path {
    workspace
        .and_then(|workspace| path.strip_prefix(workspace).ok())
        .unwrap_or(path)
}

/// The extension, as the editor and the viewers know it.
fn kind(path: &Path) -> String {
    path.extension()
        .map_or_default(|e| e.to_string_lossy().to_lowercase())
}

pub(super) fn is_image(kind: &str) -> bool {
    matches!(
        kind,
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "ico" | "svg"
    )
}

/// What is shown of a picture.
fn picture(path: &Path) -> Content {
    Content::Image {
        size: viewer::dimensions(path),
        bytes: fs::metadata(path).map_or(0, |file| file.len()),
    }
}

/// The pictures of the pages with their sizes. A page of a PDF is made finer than it is shown.
pub(in crate::workbench) fn sized(what: What, pages: Vec<PathBuf>) -> Vec<(PathBuf, (f32, f32))> {
    let part = if what == What::Pdf {
        96.0 / pages::FINENESS
    } else {
        1.0
    };
    pages
        .into_iter()
        .filter_map(|page| {
            let (width, height) = viewer::dimensions(&page)?;
            Some((page, (width * part, height * part)))
        })
        .collect()
}

/// What `git blame` says of the file, its lines read in the encoding of the file.
fn blame(path: &Path, encoding: &str) -> String {
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return String::new();
    };
    let done = Command::new("git")
        .args(["blame", "--date=short", "--no-textconv", "--"])
        .arg(name)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .output();
    match done {
        Ok(out) if out.status.success() => blamed_lines(&out.stdout, encoding),
        Ok(out) => String::from_utf8_lossy(&out.stderr).into_owned(),
        Err(error) => error.to_string(),
    }
}

/// The output of `git blame`: who and when is UTF-8, the line after it is as the file has it.
pub(super) fn blamed_lines(out: &[u8], encoding: &str) -> String {
    let mut read = String::new();
    for line in out.split_inclusive(|&byte| byte == b'\n') {
        // The number of the line closes what git says before it.
        let at = line
            .windows(3)
            .position(|three| three[0].is_ascii_digit() && three[1..] == *b") ")
            .map_or(0, |at| at + 3);
        let (said, content) = line.split_at(at);
        read.push_str(&String::from_utf8_lossy(said));
        match text_encoding::decode_line(content, encoding) {
            Some(content) => read.push_str(&content),
            None => read.push_str(&String::from_utf8_lossy(content)),
        }
    }
    read
}

impl FileView {
    /// The encoding of the text of the file.
    pub(super) const fn encoding(&self) -> &'static str {
        match &self.content {
            Content::Text { form, .. } => form.encoding,
            _ => "utf8",
        }
    }

    /// The text of the editor of the file, when it is one.
    pub(super) fn source(&self, cx: &App) -> Option<String> {
        match &self.content {
            Content::Text { editor, .. } => Some(editor.read(cx).value().to_string()),
            _ => None,
        }
    }

    /// How many bytes its editor holds, when it is a text.
    pub(super) fn text_len(&self, cx: &App) -> Option<usize> {
        match &self.content {
            Content::Text { editor, .. } => Some(editor.read(cx).text().len()),
            _ => None,
        }
    }

    /// Whether it has changes that are not on disk.
    pub(super) fn unsaved(&self, cx: &App) -> bool {
        // This is asked at every frame, of files of many megabytes too.
        matches!(&self.content, Content::Text { editor, disk, .. } if !disk.holds(editor.read(cx).text()))
            // A cell that the file does not take yet would be lost with the tab too.
            || self.table.as_ref().is_some_and(|table| table.holds_unwritten())
            || self.form.as_ref().is_some_and(|form| form.unsaved())
    }

    /// The view that it has beside its source.
    /// Whether there is a Markdown preview of it.
    pub(super) fn is_markdown(&self) -> bool {
        self.preview_view() == Some(Preview::Markdown)
    }

    fn preview_view(&self) -> Option<Preview> {
        matches!(self.content, Content::Text { .. })
            .then(|| Preview::of(&self.path))
            .flatten()
    }
}

/// The address of the page that the in-app browser shows when the preview of a HTML file is asked for. As in Orca,
/// that preview is the page itself, as it is saved: it runs its scripts and follows its links, and the browser finds
/// in it and zooms it.
fn live_page(look: Look, view: Option<Preview>, path: &Path) -> Option<String> {
    (look == Look::Preview && view == Some(Preview::Html))
        .then(|| crate::browser::address::address(&path.to_string_lossy()))
}

/// Whether `path` names a file that has a Markdown preview.
pub(super) fn is_markdown(path: &Path) -> bool {
    Preview::of(path) == Some(Preview::Markdown)
}

impl Workbench {
    /// The file that was shown last, when its tab is of the workspace that is shown.
    pub(super) fn file(&self) -> Option<&FileView> {
        if let Some(note) = self.floating_note() {
            return self.files.iter().find(|file| file.id == note);
        }
        self.files_here()
            .find(|file| Some(file.id) == self.shown_file)
    }

    pub(super) fn file_mut(&mut self) -> Option<&mut FileView> {
        let id = self.file()?.id;
        self.files.iter_mut().find(|file| file.id == id)
    }

    /// Take what the command line asks of this window from `listener`.
    pub fn listen(&mut self, listener: UnixListener) {
        self.requests = Some(listener);
    }

    pub(super) fn open_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.requests.as_ref().map(requests::take);
        let asked = asked.unwrap_or_default();
        for request in asked {
            match request {
                Asked::Front => window.activate_window(),
                Asked::Launched {
                    token,
                    command,
                    directory,
                } => {
                    if let Some(token) = token {
                        gpui_platform_linux::activate_next_with(token);
                    }
                    window.activate_window();
                    if command.is_some() {
                        let options = orcxide_terminal::SpawnOptions {
                            command,
                            working_directory: directory,
                            ..orcxide_terminal::SpawnOptions::default()
                        };
                        self.open_tab(options, None, window, cx);
                    }
                }
                Asked::File(file) => {
                    self.view_file(&file, window, cx);
                    window.activate_window();
                }
                // What a team of agents does is not a reason to come to the front.
                Asked::Split {
                    beside,
                    below,
                    session,
                } => self.show_beside(beside, below, session, window, cx),
                Asked::Focus(session) => self.go_to_session(session, window, cx),
                Asked::Float(session) => self.float_session(session, window, cx),
                Asked::Show(session) => {
                    self.show_session(session, window, cx);
                    window.activate_window();
                }
                Asked::Rename { session, title } => self.name_session(session, &title),
                Asked::Tab {
                    session,
                    workspace,
                    title,
                    focus,
                } => self.tab_asked(session, workspace, title, focus, window, cx),
                Asked::Browser {
                    workspace,
                    beside,
                    split,
                } => self.browser_asked(workspace, beside, split, window, cx),
                Asked::NewWindow(claim) => self.open_claimed(claim, window, cx),
                asked @ (Asked::Windows { .. }
                | Asked::FocusWindow { .. }
                | Asked::Notes { .. }
                | Asked::MoveTab { .. }) => self.asked_of_windows(asked, cx),
                Asked::NewChat { home } => {
                    self.new_home_chat(home, window, cx);
                    window.activate_window();
                }
                Asked::Unread { path, unread } => self.mark_unread(&path, unread, cx),
                Asked::PaneTitle { session, title } => self.name_pane_of(session, &title),
                Asked::Activate(path) => {
                    self.show_workspace(Some(path), window, cx);
                    window.activate_window();
                }
                Asked::Chat { home, session } => {
                    self.show_bot_chat(home, &session, window, cx);
                    window.activate_window();
                }
                Asked::Open {
                    workspace,
                    path,
                    line,
                    column,
                    focus,
                } => {
                    if focus {
                        if workspace.is_some() {
                            self.show_workspace(workspace, window, cx);
                        }
                        self.view_file_at(&path, line, column, window, cx);
                        window.activate_window();
                    } else {
                        self.open_unseen(workspace, &path, (line, column), window, cx);
                    }
                }
                Asked::Diff {
                    workspace,
                    path,
                    focus,
                } => {
                    self.open_diff_asked(workspace, path, focus, window, cx);
                }
            }
            cx.notify();
        }
    }

    /// Give a workspace a tab of a file, leaving what is looked at as it is.
    fn open_unseen(
        &mut self,
        workspace: Option<PathBuf>,
        path: &Path,
        (line, column): (Option<u32>, Option<u32>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One file has one editor: a tab that there is stays where it is.
        let at = self.files.iter().position(|file| file.path == path);
        let at = at.unwrap_or_else(|| {
            let mut read = self.load(path.to_owned(), window, cx);
            if workspace.is_some() {
                read.workspace = workspace;
            }
            self.files.push(read);
            self.files.len() - 1
        });
        self.go_to_line(at, line, column, window, cx);
    }

    /// Open the diff of a file as `orcxide file diff` asks.
    fn open_diff_asked(
        &mut self,
        workspace: PathBuf,
        path: String,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A repository of a task folder is shown as the pick of that workspace.
        let owner = self.task_folder_of_checkout(&workspace);
        if let Some(owner) = &owner {
            let picked = &mut self.sidebar.picked_members;
            picked.insert(owner.clone(), workspace.clone());
        }
        let shown = owner.unwrap_or_else(|| workspace.clone());
        if focus {
            self.show_workspace(Some(shown), window, cx);
            if self.open_changes(window, cx) {
                self.show_file(path, window, cx);
            }
            window.activate_window();
            return;
        }
        // It is chosen when the changes of that workspace are read.
        self.diff.asked.insert(workspace, path);
        let at = self.workspace_of(Some(shown));
        self.workspaces[at].groups.add(Item::Diff);
        if at == self.active {
            self.open_changes(window, cx);
        }
    }

    /// Show a file with the cursor on a line of it, both counted from 1.
    pub(super) fn view_file_at(
        &mut self,
        path: &Path,
        line: Option<u32>,
        column: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view_file(path, window, cx);
        let shown = self.file().map(|file| file.id);
        let at = self
            .files
            .iter()
            .position(|file| Some(file.id) == shown && file.path == path);
        if let Some(at) = at {
            self.go_to_line(at, line, column, window, cx);
        }
    }

    /// Put the cursor of the file at `at` on a line of it, both counted from 1.
    fn go_to_line(
        &mut self,
        at: usize,
        line: Option<u32>,
        column: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = line else {
            return;
        };
        let Some(file) = self.files.get_mut(at) else {
            return;
        };
        let Content::Text { editor, .. } = &file.content else {
            return;
        };
        let position = Position::new(
            line.saturating_sub(1),
            column.map_or(0, |c| c.saturating_sub(1)),
        );
        // The text of a notebook is not for reading.
        if Preview::of(&file.path) != Some(Preview::Notebook) {
            file.look = Look::Source;
        }
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(position, window, cx);
        });
    }

    /// The line and column of the cursor of the file that is open, counted from 1.
    /// What the editor of the file that is shown, or of the only one, holds.
    #[cfg(test)]
    pub(super) fn file_text(&self, cx: &App) -> String {
        let file = self.file().or_else(|| self.files.first());
        match file.map(|file| &file.content) {
            Some(Content::Text { editor, .. }) => editor.read(cx).value().to_string(),
            _ => String::new(),
        }
    }

    pub(super) fn cursor_in_file(&self, cx: &App) -> Option<(PathBuf, u32, u32)> {
        let file = self.file()?;
        let Content::Text { editor, .. } = &file.content else {
            return None;
        };
        let at = editor.read(cx).cursor_position();
        Some((file.path.clone(), at.line + 1, at.character + 1))
    }

    /// What is selected in the editor of the file that is open.
    #[cfg(test)]
    pub(super) fn selection_in_file(&self, cx: &App) -> Option<String> {
        match &self.file()?.content {
            Content::Text { editor, .. } => {
                let editor = editor.read(cx);
                Some(editor.value()[editor.selected_range()].to_owned())
            }
            _ => None,
        }
    }

    /// The text of the editor of the file that is open.
    #[cfg(test)]
    pub(super) fn text_in_file(&self, cx: &App) -> Option<String> {
        match &self.file()?.content {
            Content::Text { editor, .. } => Some(editor.read(cx).value().to_string()),
            _ => None,
        }
    }

    /// The text of the file that is open as its bytes would be on disk.
    pub(super) fn bytes_in_file(&self, cx: &App) -> Option<Vec<u8>> {
        let file = self.file()?;
        let Content::Text { editor, form, .. } = &file.content else {
            return None;
        };
        let text = editor.read(cx).value();
        let end = self.editing.config.end_of_line.end();
        // A character that the encoding cannot hold is of a line that is not committed anyway.
        Some(
            text_encoding::encode(&text, form, end)
                .unwrap_or_else(|_| text.to_string().into_bytes()),
        )
    }

    #[cfg(test)]
    pub(super) fn problems_marked(&self, cx: &App) -> Vec<String> {
        let Some(Content::Text { editor, .. }) = self.file().map(|file| &file.content) else {
            return Vec::new();
        };
        let mut said = Vec::new();
        if let Some(marks) = editor.read(cx).diagnostics() {
            for mark in marks.iter() {
                said.push(mark.message.to_string());
            }
        }
        said
    }

    /// What the editor of the file that is shown has.
    #[cfg(test)]
    pub(super) fn shown_source(&self, cx: &App) -> String {
        match self.file().map(|file| &file.content) {
            Some(Content::Text { editor, .. }) => editor.read(cx).value().to_string(),
            _ => String::new(),
        }
    }

    /// Press a check box of the preview of the file that is shown.
    #[cfg(test)]
    pub(super) fn toggle_shown_task(
        &mut self,
        marker: std::ops::Range<usize>,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.file().map(|file| file.id) {
            self.toggle_task(id, marker, checked, window, cx);
        }
    }

    /// The first block of the Markdown preview that is in view.
    #[cfg(test)]
    pub(super) fn preview_top(&self, cx: &App) -> Option<usize> {
        let state = self.file()?.reading.as_ref()?.state.read(cx);
        Some(state.list_state().logical_scroll_top().item_ix)
    }

    /// Show the source of the file that is shown.
    pub(super) fn show_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_at(Look::Source, window, cx);
    }

    /// Whether the file that is open shows its source rather than another view.
    #[cfg(test)]
    pub(super) fn shows_source(&self) -> bool {
        self.file().is_some_and(|file| file.look == Look::Source)
    }

    /// The grammar that colors the file at `path`.
    pub(super) fn language_of(path: &Path, text: &str) -> SharedString {
        let name = path.file_name().map_or_default(|n| n.to_string_lossy());
        // Coloring a file of many megabytes takes too long.
        let language = if is_large(text.len()) {
            "plaintext"
        } else {
            language::detect(&name, text)
        };
        language::grammar(language, &name).into()
    }

    /// Open a tab for `path` without going to it, unless it has one, and give its editor.
    pub(super) fn open_behind(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Id, Entity<EditorState>)> {
        let here = self.workspace().path.clone();
        if let Some(file) = self.files.iter_mut().find(|file| file.path == path) {
            file.workspace = here;
            file.preview = false;
        } else {
            let read = self.load(path.to_owned(), window, cx);
            if !matches!(read.content, Content::Text { .. }) {
                return None;
            }
            self.files.push(read);
            self.sync_groups();
        }
        let file = self.files.iter().find(|file| file.path == path)?;
        match &file.content {
            Content::Text { editor, .. } => Some((file.id, editor.clone())),
            _ => None,
        }
    }

    /// What a tab of a Markdown file keeps for its preview.
    fn reading_of(
        content: &Content,
        preview: Option<Preview>,
        cx: &mut Context<Self>,
    ) -> Option<Reading> {
        let (Content::Text { disk, .. }, Some(Preview::Markdown)) = (content, preview) else {
            return None;
        };
        let shown = if disk.len() <= LARGEST_PREVIEWED {
            disk.to_string()
        } else {
            String::new()
        };
        Some(Reading::new(shown, cx))
    }

    /// The editor of a tab of the file at `path`, which this window's own bar searches.
    pub(super) fn new_file_editor(
        &self,
        path: &Path,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let editor = self.new_editor(path, text, window, cx);
        editor.update(cx, |editor, cx| editor.set_searchable(false, cx));
        editor
    }

    /// Read the file for a tab of the workspace that is shown.
    /// The editor of the file at `path`, holding `text`.
    pub(super) fn new_editor(
        &self,
        path: &Path,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let grammar = Self::language_of(path, text);
        // Wrapping a large text goes over all of it, for many frames: Monaco does not wrap one either.
        let wrap = !self.kept.view.no_wrap && !is_large(text.len());
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(grammar)
                .line_number(true)
                .searchable(true)
                .soft_wrap(wrap)
                .default_value(text.to_owned())
        });
        conflicts::follow(&editor, cx);
        ambiguous::follow(path, &editor, cx);
        if Preview::of(path) == Some(Preview::Markdown) {
            let here = self.workspace().path.clone();
            let beside = path.parent().map(Path::to_path_buf);
            if let Some(root) = here.filter(|root| path.starts_with(root)).or(beside) {
                linked::complete(&editor, root, cx);
            }
        }
        editor
    }

    pub(super) fn load(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FileView {
        let kind = kind(&path);
        // Before it is read, so that what is written meanwhile is seen.
        let stamp = external::stamp(&path);
        // An SVG is text that is also a picture.
        let content = if is_image(&kind) && kind != "svg" {
            // It may have been drawn before, as it was then.
            ImageSource::from(path.clone()).remove_asset(cx);
            picture(&path)
        } else if media::audio_only(&kind).is_some() {
            // The player is made once the tab has its id.
            Content::Other(SharedString::default())
        } else if let Some(what) = What::of(&kind).filter(|&what| what != What::Diagram) {
            if what == What::Pdf {
                Self::read_pages(path.clone(), window, cx);
            } else {
                Self::render_pages(what, path.clone(), window, cx);
            }
            Content::Other(tr("Making the pages…").into())
        } else {
            match read_text(&path, self.how_to_read(&path)) {
                Ok((disk, form)) => {
                    let editor = self.new_file_editor(&path, &disk, window, cx);
                    let document = self.attend(&path, &editor, window, cx);
                    Content::Text {
                        editor,
                        document,
                        disk: disk.into(),
                        form,
                    }
                }
                Err(_) if kind == "svg" => picture(&path),
                Err(why) => Content::Other(why.into()),
            }
        };
        let preview = Preview::of(&path).filter(|_| matches!(content, Content::Text { .. }));
        let source_first = self.editing.config.markdown_default_view == MarkdownView::Source;
        let look = if preview.is_some_and(|preview| {
            preview.first() && !(source_first && preview == Preview::Markdown)
        }) {
            Look::Preview
        } else {
            Look::Source
        };
        if look == Look::Preview && preview == Some(Preview::Mermaid) {
            Self::render_pages(What::Diagram, path.clone(), window, cx);
        }
        let reading = Self::reading_of(&content, preview, cx);
        let mut cursors = editing::Cursors::default();
        if let Content::Text { editor, .. } = &content {
            cursors.note(editor.read(cx));
        }
        let navigation = match &content {
            Content::Text { editor, .. } => navigate::Navigation::of(editor.read(cx).text()),
            _ => navigate::Navigation::default(),
        };
        let mut view = FileView {
            id: self.next_id(),
            workspace: self.workspace().path.clone(),
            preview: false,
            pinned: false,
            path,
            content,
            look,
            reading,
            zoom: viewer::Zoom::default(),
            form: None,
            find: None,
            search: None,
            goto: None,
            cursors,
            navigation,
            word: None,
            blame: SharedString::default(),
            said: None,
            stamp,
            outside: Outside::default(),
            compare: None,
            vim: vim::Vim::default(),
            notebook: None,
            lightbox: None,
            untitled: None,
            save_as: None,
            table: None,
            diagram: None,
            problems: (Rope::default(), Vec::new()),
            seen: Rope::default(),
            seen_at: None,
            tried: Rope::default(),
        };
        if let Some(audio) = media::audio_only(&kind) {
            let player = media::Media::new(view.id, &view.path, audio, cx);
            view.content = Content::Media(player);
        }
        self.make_table(&mut view, window, cx);
        view
    }

    /// Check the JSON again when its text changed.
    pub(super) fn check_file(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file_mut() else {
            return;
        };
        let Content::Text {
            editor, document, ..
        } = &file.content
        else {
            return;
        };
        document.follow(editor, cx);
        if let Some(reading) = &mut file.reading
            && file.look == Look::Preview
            && editor.read(cx).text().len() <= LARGEST_PREVIEWED
        {
            reading.set_text(editor.read(cx).value().to_string(), cx);
        }
        if kind(&file.path) != "json" {
            return;
        }
        let text = editor.read(cx).text().clone();
        if unchanged(&text, &file.problems.0) {
            return;
        }
        file.problems.0 = text.clone();
        let (id, path) = (file.id, file.path.clone());
        let schemas = self.code.schemas.clone();
        let checked = text.clone();
        let checking = cx.background_spawn(async move {
            json_schemas::problems(&schemas, &path, &checked.to_string())
        });
        cx.spawn(async move |this, cx| {
            let found = checking.await;
            let _ = this.update(cx, |this, cx| {
                let file = this.files.iter_mut().find(|file| file.id == id);
                if let Some(file) = file.filter(|file| unchanged(&file.problems.0, &text)) {
                    file.problems.1 = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Check every JSON file again, as when what a schema is taken from changed.
    pub(super) fn check_files_again(&mut self, cx: &mut Context<Self>) {
        for file in &mut self.files {
            file.problems = (Rope::default(), Vec::new());
        }
        self.check_file(cx);
    }

    /// Read how large the pages of a PDF are, aside. Their pictures are made as they come into view.
    fn read_pages(path: PathBuf, window: &Window, cx: &Context<Self>) {
        let Some(runtime) = orcxide_protocol::runtime_directory() else {
            return;
        };
        let into = pages::next_directory(&runtime.path().join("pages"));
        let reading = cx.background_spawn({
            let path = path.clone();
            async move {
                let sizes = pages::pdf_sizes("pdfinfo".as_ref(), &path);
                // A form that cannot be read is not filled in; the pages are shown all the same.
                let form = fs::read(&path)
                    .ok()
                    .and_then(|bytes| Some((pdf_form::read(&bytes).ok()?, bytes)))
                    .map(|(form, bytes)| (bytes, form));
                (sizes, form)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (read, form) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(file) = this.files.iter_mut().find(|file| file.path == path) else {
                    return;
                };
                let id = file.id;
                file.content = match read {
                    Ok(sizes) => {
                        file.zoom
                            .lazy
                            .borrow_mut()
                            .take_from(path.clone(), into.clone());
                        let sizes = sizes.into_iter().enumerate();
                        let pages = sizes.map(|(number, (width, height))| {
                            // A point is 1/72 of an inch, and a pixel of the screen 1/96.
                            let size = (width * 96.0 / 72.0, height * 96.0 / 72.0);
                            (pages::page_file(&into, number), size)
                        });
                        Content::Pages(pages.collect())
                    }
                    Err(why) => Content::Other(why.into()),
                };
                if let Some(form) = form {
                    this.take_form(id, form, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Make the pictures of a PDF aside, and show them when the file is still the one looked at.
    fn render_pages(what: What, path: PathBuf, window: &Window, cx: &Context<Self>) {
        let Some(runtime) = orcxide_protocol::runtime_directory() else {
            return;
        };
        let into = pages::next_directory(&runtime.path().join("pages"));
        let making = cx.background_spawn({
            let path = path.clone();
            async move { pages::render(what, what.program().as_ref(), &path, &into) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = making.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(file) = this.files.iter_mut().find(|file| file.path == path) {
                    if what == What::Diagram {
                        // The text stays, to be edited beside its picture.
                        file.diagram = Some(made);
                    } else {
                        file.content = match made {
                            Ok(pages) => Content::Pages(sized(what, pages)),
                            Err(why) => Content::Other(why.into()),
                        };
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Turn the keys of Vim in the editor on or off.
    pub fn set_vim(&mut self, on: bool, window: &Window, cx: &mut Context<Self>) {
        if !on {
            self.vim = None;
        } else if self.vim.is_none() {
            let this = cx.weak_entity();
            let own = window.window_handle();
            // Before the editor and its key bindings see the key.
            self.vim = Some(cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() == own {
                    let _ = this.update(cx, |this, cx| this.vim_key(&event.keystroke, window, cx));
                }
            }));
        }
    }

    fn vim_key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let held = stroke.modifiers;
        if held.control || held.alt || held.platform || self.overlay != Some(Overlay::File) {
            return;
        }
        let Some(id) = self.file().map(|file| file.id) else {
            return;
        };
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let (Content::Text { editor, .. }, Look::Source) = (&file.content, file.look) else {
            return;
        };
        let editor = editor.clone();
        if !editor.focus_handle(cx).is_focused(window) {
            return;
        }
        let typed = stroke
            .key_char
            .as_deref()
            .filter(|typed| !typed.chars().any(char::is_control));
        let state = editor.read(cx);
        let action = file
            .vim
            .key(&stroke.key, typed, &state.value(), state.cursor());
        match action {
            vim::Action::Pass => return,
            vim::Action::Nothing => {}
            vim::Action::MoveTo(to) => {
                editor.update(cx, |editor, cx| editor.set_selected_range(to..to, cx));
            }
            vim::Action::Replace {
                range,
                text,
                cursor,
            } => editor.update(cx, |editor, cx| {
                editor.set_selected_range(range, cx);
                editor.replace(text, window, cx);
                editor.set_selected_range(cursor..cursor, cx);
            }),
            vim::Action::Undo => window.dispatch_action(Box::new(Undo), cx),
            vim::Action::Save => self.save_file(window, cx),
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn focus_file(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.file() {
            Some(FileView {
                table: Some(table),
                look: Look::Preview,
                ..
            }) => table.focus().focus(window, cx),
            Some(FileView {
                content: Content::Text { editor, .. },
                look: Look::Source,
                ..
            }) => editor.update(cx, |editor, cx| editor.focus(window, cx)),
            _ => self.overlay_focus.focus(window, cx),
        }
    }

    /// Read the file of a tab again, throwing away what was typed there.
    pub(super) fn reload_file(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.reread_file(id, window, cx);
        self.focus_active(window, cx);
    }

    /// The same, leaving the focus where it is.
    fn reread_file(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.files.iter().position(|file| file.id == id) else {
            return;
        };
        let path = self.files[at].path.clone();
        let mut read = self.load(path, window, cx);
        let old = &mut self.files[at];
        if let (Some(new), Some(kept)) = (read.reading.as_mut(), old.reading.take()) {
            new.keep_choices(kept);
        }
        if let (Some(new), Some(kept)) = (read.table.as_mut(), old.table.take()) {
            new.keep_choices(*kept);
        }
        let shown = matches!(old.content, Content::Text { .. });
        let searched = old.search.take();
        // A video that changed on disk keeps its notes, and goes on from where it was.
        if let (Content::Media(new), Content::Media(old)) = (&read.content, &old.content) {
            new.update(cx, |new, cx| new.take_over(old, cx));
        }
        *old = FileView {
            id,
            workspace: old.workspace.take(),
            preview: old.preview,
            // It stays in the view that was chosen.
            look: if shown { old.look } else { read.look },
            blame: std::mem::take(&mut old.blame),
            untitled: old.untitled,
            // And the kernel of a notebook stays.
            notebook: old.notebook.take(),
            ..read
        };
        self.sync_table(id, cx);
        self.sync_notebook(id, window, cx);
        if let Some(searched) = searched {
            self.carry_search(id, &searched, window, cx);
        }
        cx.notify();
    }

    pub(super) fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.file().filter(|file| file.untitled.is_some()) {
            return self.ask_name(file.id, window, cx);
        }
        if let Some(id) = self.file().map(|file| file.id)
            && self.write_file(id, window, cx)
        {
            self.format_file(id, window, cx);
        }
    }

    /// Save once the typing stops, when autosave is on and the text of the file that is shown changed.
    pub(super) fn autosave_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.autosave
            && self.file().is_some_and(|file| {
                matches!(&file.content, Content::Text { editor, .. }
                    if !unchanged(&file.seen, editor.read(cx).text()))
                    && file.unsaved(cx)
            });
        if !typed {
            return;
        }
        self.save_when_quiet(window, cx);
        let delay = self.editing.autosave_delay();
        self.editing.saving = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update_in(cx, Self::save_when_quiet);
        }));
    }

    /// Save what has not changed for as long as the settings say, and format it as an asked for save does.
    pub(super) fn save_when_quiet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.autosave {
            return;
        }
        let mut quiet_ones = Vec::new();
        let now = cx.background_executor().now();
        let delay = self.editing.autosave_delay();
        for file in &mut self.files {
            // What was written to disk meanwhile waits for an answer, and what was removed is not made again.
            if !file.unsaved(cx) || file.outside != Outside::Same {
                continue;
            }
            let Content::Text { editor, .. } = &file.content else {
                continue;
            };
            let text = editor.read(cx).text().clone();
            if !unchanged(&file.seen, &text) || file.seen_at.is_none() {
                file.seen = text.clone();
                file.seen_at = Some(now);
            }
            let quiet = file
                .seen_at
                .is_some_and(|at| now.duration_since(at) >= delay);
            // A save that failed is not tried again for the same text.
            if quiet && !unchanged(&file.tried, &text) {
                file.tried = text;
                quiet_ones.push(file.id);
            }
        }
        for id in quiet_ones {
            if self.write_file(id, window, cx) {
                self.format_file(id, window, cx);
            }
        }
    }

    /// Write the text of a tab to its file, and say whether that was done.
    pub(super) fn write_file(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let config = self.editing.config.clone();
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return false;
        };
        if file.form.is_some() {
            return self.write_form(id, cx);
        }
        let Content::Text {
            editor, disk, form, ..
        } = &mut file.content
        else {
            return false;
        };
        let mut text = editor.read(cx).value().to_string();
        // An agent may have written it in the meantime.
        let gone = file.outside == Outside::Deleted && !file.path.exists();
        if !gone && !encoding::still_holds(&file.path, disk, form) {
            file.outside = Outside::Changed;
            file.said =
                Some(tr("Changed on disk since it was read: reload to see that, then save").into());
            cx.notify();
            return false;
        }
        if config.insert_final_newline
            && file.notebook.is_none()
            && let Some(ended) = text_encoding::with_final_newline(&text)
        {
            append_line_end(editor, &ended, window, cx);
            text = ended;
        }
        let written = match text_encoding::encode(&text, form, config.end_of_line.end()) {
            Ok(written) => written,
            Err(lost) => {
                file.said = Some(cannot_hold(lost, form).into());
                cx.notify();
                return false;
            }
        };
        if let Err(error) = fs::write(&file.path, &written) {
            file.said = Some(trf("Not saved: {}", &[&error.to_string()]).into());
            cx.notify();
            return false;
        }
        form.bytes = written.into();
        *disk = text.into();
        file.outside = Outside::Same;
        file.compare = None;
        // A file that was changed is more than looked at.
        file.preview = false;
        file.said = Some(tr("Saved").into());
        cx.notify();
        true
    }

    /// Tell the editors of the tabs that a setting of theirs changed.
    pub(super) fn redraw_editors(&self, cx: &mut Context<Self>) {
        for file in &self.files {
            if let Content::Text { editor, .. } = &file.content {
                editor.update(cx, |_, cx| cx.notify());
            }
        }
    }

    /// The name the header of a file has.
    fn shown_path(&self, path: &Path) -> String {
        inside(path, self.workspace().path.as_deref())
            .display()
            .to_string()
    }

    #[cfg(test)]
    pub(super) fn shows_preview(&self) -> bool {
        self.file().is_some_and(|file| file.look == Look::Preview)
    }

    /// Open a Markdown file as its preview.
    pub(super) fn preview_markdown(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view_file(path, window, cx);
        self.look_at(Look::Preview, window, cx);
    }

    fn look_at(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        let page = self
            .file()
            .and_then(|file| live_page(look, file.preview_view(), &file.path));
        if let Some(address) = page {
            self.preview_in_browser(address, window, cx);
            return;
        }
        if let Some(file) = self.file_mut() {
            if look == Look::Blame {
                file.blame = blame(&file.path, file.encoding()).into();
            }
            file.look = look;
            if look == Look::Preview && What::of(&kind(&file.path)) == Some(What::Diagram) {
                file.diagram = None;
                Self::render_pages(What::Diagram, file.path.clone(), window, cx);
            }
            let id = file.id;
            self.sync_table(id, cx);
        }
        self.check_file(cx);
        self.follow_notebooks(window, cx);
        self.focus_active(window, cx);
    }

    /// The editor, whose menu can quote the selection into a chat.
    fn source_editor(&self, editor: &Entity<EditorState>, cx: &App) -> Editor {
        let state = editor.clone();
        let pressed = self.editing.pressed_line.clone();
        self.styled_editor(Editor::new(editor), cx)
            .h(relative(1.0))
            .context_menu(move |menu, _, cx| {
                let state = state.read(cx);
                let menu = match gutter::menu(menu, state, &pressed) {
                    Ok(of_line) => return of_line,
                    Err(menu) => menu,
                };
                let nothing = state.selected_range().is_empty();
                default_context_menu(menu, state.context_menu_capabilities())
                    .separator()
                    .menu(tr("Peek Definition"), Box::new(PeekDefinition))
                    .menu(tr("Go to References"), Box::new(GoToReferences))
                    .separator()
                    .menu_with_disabled(tr("Add to chat"), nothing, Box::new(AddSelectionToChat))
            })
    }

    /// The selection of the shown file with where it is from, as `text_of` words it.
    fn selected_reference(
        &self,
        text_of: fn(&str, &str, &str, Range<usize>) -> String,
        cx: &App,
    ) -> Option<String> {
        let file = self.file()?;
        let Content::Text { editor, .. } = &file.content else {
            return None;
        };
        let editor = editor.read(cx);
        let selected = editor.selected_range();
        if selected.is_empty() {
            return None;
        }
        let path = inside(&file.path, self.workspace().path.as_deref());
        let language = language::detect(&name(&file.path), &editor.value());
        let path = path.display().to_string();
        Some(text_of(&path, language, &editor.value(), selected))
    }

    fn add_selection_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_reference(reference, cx) {
            self.add_to_chat(&text, window, cx);
        }
    }

    fn copy_context(&mut self, _: &CopyContext, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_reference(context, cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Show the preview of the Markdown file of the tab `id`.
    pub(super) fn open_markdown_preview(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_file_tab(id, window, cx);
        self.look_at(Look::Preview, window, cx);
    }

    fn toggle_markdown_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file() else {
            return;
        };
        if file.preview_view() != Some(Preview::Markdown) {
            return;
        }
        let look = if file.look == Look::Preview {
            Look::Source
        } else {
            Look::Preview
        };
        self.look_at(look, window, cx);
    }

    /// Wrap the long lines of every file that is open, or no longer.
    pub(super) fn set_editors_wrap(&self, wrap: bool, window: &mut Window, cx: &mut Context<Self>) {
        for file in &self.files {
            if let Content::Text { editor, .. } = &file.content {
                let wrap = wrap && !is_large(editor.read(cx).text().len());
                editor.update(cx, |editor, cx| editor.set_soft_wrap(wrap, window, cx));
            }
        }
    }

    fn file_body(&self, file: &FileView, cx: &Context<Self>) -> AnyElement {
        let scrolled = || {
            div()
                .id(("file-body", file.id))
                .size_full()
                .overflow_scroll()
        };
        match (&file.content, file.look) {
            (Content::Image { size, bytes }, _) => Self::image_view(file, *size, *bytes, cx),
            (Content::Pages(pages), _) => {
                let pdf =
                    (What::of(&kind(&file.path)) == Some(What::Pdf)).then(|| tr("PDF preview"));
                let about = (name(&file.path), None);
                Self::pages_view(
                    (("file-body", file.id).into(), ZoomOf::File),
                    &file.zoom,
                    (
                        file.find.as_ref(),
                        file.form.as_deref().map(|form| (file.id, form)),
                    ),
                    pages,
                    pdf,
                    about,
                    cx,
                )
            }
            (Content::Media(media), _) => Self::media_body(file.id, media, cx),
            // The way out of a file that cannot be shown; not of one whose pages are on their way.
            (Content::Other(why), _) => scrolled()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(
                    div()
                        .debug_selector(|| "cannot-show".to_owned())
                        .px_2()
                        .child(why.clone()),
                )
                .when(*why != tr("Making the pages…"), |view| {
                    view.child(Self::default_app_button(file.id, cx))
                })
                .into_any_element(),
            (Content::Text { editor, .. }, Look::Source) => div()
                .size_full()
                .flex()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(code_colored(self.source_editor(editor, cx), cx)),
                )
                .children(
                    (self.editing.config.minimap && !is_large(editor.read(cx).text().len()))
                    .then(|| Self::minimap(editor, cx)),
                )
                .into_any_element(),
            (Content::Text { .. }, Look::Preview) if file.table.is_some() => {
                Self::table_view(file, cx)
            }
            (Content::Text { .. }, Look::Preview) if file.notebook.is_some() => {
                self.notebook_view(file, cx)
            }
            (Content::Text { editor, .. }, Look::Preview)
                if file.reading.is_some() && editor.read(cx).text().len() > LARGEST_PREVIEWED =>
            {
                scrolled()
                    .debug_selector(|| "preview-too-large".to_owned())
                    .child(trf(
                        "File is larger than the {} preview limit. Open the file to view its source.",
                        &["8.00 MB"],
                    ))
                    .into_any_element()
            }
            (Content::Text { editor, .. }, Look::Preview) => file.reading.as_ref().map_or_else(
                || {
                    Self::preview_body(file, editor.read(cx).value().to_string(), cx)
                },
                |reading| self.markdown_body(file, reading, cx),
            ),
            (Content::Text { .. }, Look::Blame) => scrolled()
                .whitespace_nowrap()
                .children(file.blame.lines().map(|line| div().child(line.to_owned())))
                .into_any_element(),
        }
    }

    /// What the preview draws besides Markdown itself.
    fn extensions(
        file: &FileView,
        reading: &Reading,
        this: WeakEntity<Self>,
    ) -> MarkdownExtensions {
        let id = file.id;
        math::extensions()
            .frontmatter()
            .plugin(carousel::Carousel {
                directory: file.path.parent().map_or_default(Path::to_path_buf),
                view: this.clone(),
                id,
                shown: reading.slides.clone(),
            })
            .plugin(diagrams::Diagrams {
                view: this,
                id: Some(id),
                drawn: reading.diagrams.clone(),
            })
            .plugin(front_matter::Block {
                name: "yaml-front-matter",
                shown: !reading.front_matter_hidden,
            })
            .plugin(front_matter::Block {
                name: "toml-front-matter",
                shown: !reading.front_matter_hidden,
            })
    }

    /// The Markdown preview, with its table of contents when that is shown, and the block that is being edited.
    fn markdown_body(&self, file: &FileView, reading: &Reading, cx: &Context<Self>) -> AnyElement {
        let id = file.id;
        let directory = file.path.parent().map_or_default(Path::to_path_buf);
        let this = cx.weak_entity();
        let shown = TextView::new(&reading.state)
            .scrollable(true)
            .image_source(move |uri| preview::picture(&directory, uri))
            .code_block_actions(move |block, _, _| {
                let start = block.span.map_or(0, |span| span.start);
                // Shown while the pointer is on the preview.
                div()
                    .debug_selector(|| "copy-code".to_owned())
                    .invisible()
                    .group_hover("markdown-preview", Styled::visible)
                    .child(
                        Clipboard::new(ElementId::Name(format!("file-code-{id}-{start}").into()))
                            .value(block.code())
                            .tooltip(tr("Copy code")),
                    )
            })
            .markdown_extensions(Self::extensions(file, reading, this.clone()))
            .on_link_click({
                let this = this.clone();
                move |url, _, window, cx| {
                    let _ = this.update(cx, |this, cx| this.follow_link(id, url, window, cx));
                }
            })
            .on_task_toggle(move |event, window, cx| {
                let (marker, checked) = (event.marker_range(), event.checked());
                let _ = this.update(cx, |this, cx| {
                    this.toggle_task(id, marker, checked, window, cx);
                });
            });
        let preview = div()
            .id(("markdown-preview", id))
            .debug_selector(|| "markdown-preview".to_owned())
            .group("markdown-preview")
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 1 && !event.modifiers().modified() {
                    this.show_picture_at(id, event.position(), window, cx);
                }
            }))
            .flex_1()
            .min_h_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 2 {
                        this.edit_block(id, event.position, window, cx);
                    }
                }),
            )
            .child(shown);
        let preview = if self.noted_file(id, cx).is_some() {
            Self::with_note_menu(id, preview, cx).into_any_element()
        } else {
            preview.into_any_element()
        };
        div()
            .id(("file-body", id))
            .size_full()
            .flex()
            .gap_2()
            .children(
                reading
                    .contents_shown
                    .then(|| Self::contents(id, reading, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(
                        reading
                            .search
                            .as_ref()
                            .map(|search| Self::preview_search_bar(id, search, cx)),
                    )
                    .child(preview)
                    .children(self.preview_notes(id, cx))
                    .children(
                        reading
                            .editing
                            .as_ref()
                            .map(|editing| Self::edit_field(id, editing, cx)),
                    ),
            )
            .into_any_element()
    }

    /// The text of `file` as what it is of.
    fn preview_body(file: &FileView, text: String, cx: &Context<Self>) -> AnyElement {
        let scrolled = div()
            .id(("file-body", file.id))
            .size_full()
            .overflow_scroll();
        let id = ("preview", file.id);
        let directory = file.path.parent().map_or_default(Path::to_path_buf);
        let shown = match Preview::of(&file.path) {
            Some(Preview::Svg) => {
                let size = viewer::svg_size(&text);
                let bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
                let picture = Image::from_bytes(ImageFormat::Svg, text.into_bytes());
                let source = ImageSource::from(Arc::new(picture));
                let Some(size) = size else {
                    return scrolled.child(img(source).max_w_full()).into_any_element();
                };
                let about = (name(&file.path), bytes);
                let of = (("file-body", file.id).into(), ZoomOf::File);
                return Self::picture_view(of, &file.zoom, source, size, true, about, cx);
            }
            Some(Preview::Mermaid) => return Self::diagram(file, cx),
            Some(Preview::Markdown | Preview::Html | Preview::Notebook | Preview::Table(_))
            | None => TextView::markdown(id, text),
        };
        let shown = shown.image_source(move |uri| preview::picture(&directory, uri));
        scrolled.child(shown).into_any_element()
    }

    /// A file that is a picture and no text.
    fn image_view(
        file: &FileView,
        size: Option<(f32, f32)>,
        bytes: u64,
        cx: &Context<Self>,
    ) -> AnyElement {
        let source = ImageSource::from(file.path.clone());
        if let Some(size) = size {
            let about = (name(&file.path), bytes);
            let of = (("file-body", file.id).into(), ZoomOf::File);
            return Self::picture_view(of, &file.zoom, source, size, false, about, cx);
        }
        let shown = div()
            .id(("file-body", file.id))
            .size_full()
            .overflow_scroll();
        // An SVG that is too large to be a text has no size here.
        if kind(&file.path) == "svg" {
            return shown.child(img(source).max_w_full()).into_any_element();
        }
        shown
            .child(tr("Failed to load file preview"))
            .child(name(&file.path))
            .into_any_element()
    }

    /// All of the text in small; a press goes to that place.
    fn minimap(editor: &Entity<EditorState>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let color = cx.theme().muted_foreground.opacity(0.5);
        let rows = aids::picture(&editor.read(cx).value());
        let rows = rows.into_iter().map(|row| {
            let editor = editor.clone();
            div()
                .id(("minimap", row.line))
                .relative()
                .h(px(3.))
                .flex_shrink(1.)
                .min_h_0()
                .w_full()
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h(px(2.))
                        .left(relative(row.from))
                        .w(relative(row.to - row.from))
                        .bg(color),
                )
                .on_click(cx.listener(move |_, _, window, cx| {
                    editor.update(cx, |editor, cx| {
                        let at = aids::start_of(&editor.value(), row.line);
                        editor.set_selected_range(at..at, cx);
                        editor.focus(window, cx);
                    });
                }))
        });
        div()
            .w(px(72.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(rows)
    }

    /// The picture of a diagram as it was saved last.
    fn diagram(file: &FileView, cx: &Context<Self>) -> AnyElement {
        let id = file.id;
        let shown = div().id(("file-body", id)).size_full().overflow_scroll();
        match &file.diagram {
            None => shown.child(tr("Making the pages…")),
            Some(Err(why)) => shown.child(why.clone()),
            Some(Ok(pictures)) => {
                shown.children(pictures.iter().enumerate().map(|(number, picture)| {
                    let large = picture.clone();
                    div()
                        .id(("diagram", number))
                        .debug_selector(|| "diagram".to_owned())
                        .flex_none()
                        .cursor_pointer()
                        .child(img(picture.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_diagram(id, &large, window, cx);
                        }))
                }))
            }
        }
        .into_any_element()
    }

    fn look_button(look: Look, name: &'static str, shown: Look, cx: &Context<Self>) -> AnyElement {
        div()
            .id(name)
            .px_2()
            .opacity(if look == shown { 1.0 } else { 0.5 })
            .child(name)
            .on_click(cx.listener(move |this, _, window, cx| this.look_at(look, window, cx)))
            .into_any_element()
    }

    /// Search the source of the file, and replace in it, with the bar of this window. Where a preview is shown that
    /// cannot be searched, show the source and search there. A PDF has a bar of its own.
    fn find_in_file(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file_mut() else {
            return;
        };
        let pdf = What::of(&kind(&file.path)) == Some(What::Pdf);
        if !replace && pdf && matches!(file.content, Content::Pages(_)) {
            self.open_pdf_find(ZoomOf::File, window, cx);
            cx.stop_propagation();
            return;
        }
        if !matches!(file.content, Content::Text { .. }) {
            return;
        }
        // The text of a notebook is not for reading.
        if file.look == Look::Preview && Preview::of(&file.path) == Some(Preview::Notebook) {
            // Another editor of this view, as a cell of a notebook, has a search of its own.
            let search: Box<dyn Action> = if replace {
                Box::new(Replace)
            } else {
                Box::new(Search)
            };
            window.dispatch_action(search, cx);
            return;
        }
        // A preview that can be searched is searched as it is.
        if !replace && file.look == Look::Preview && file.reading.is_some() {
            let id = file.id;
            self.open_preview_search(id, window, cx);
            cx.stop_propagation();
            return;
        }
        file.look = Look::Source;
        self.open_file_search(replace, window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    /// What a Markdown preview has in the bar of its file.
    fn reading_buttons(file: &FileView, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let id = file.id;
        let Some(reading) = &file.reading else {
            return Vec::new();
        };
        if file.look != Look::Preview {
            return Vec::new();
        }
        let button = |name: &'static str, label: &'static str| {
            div()
                .id(name)
                .debug_selector(move || name.to_owned())
                .px_2()
                .child(tr(label))
        };
        let front_matter = front_matter::has(&reading.text).then(|| {
            button("front-matter-button", "Front Matter")
                .when(!reading.front_matter_hidden, |button| {
                    button.rounded_sm().bg(cx.theme().accent)
                })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_front_matter(id, cx)))
        });
        let mut buttons = vec![
            button("contents-button", "Table of Contents")
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_contents(id, cx))),
            button("export-pdf", "Export as PDF")
                .on_click(cx.listener(move |this, _, window, cx| this.export_pdf(id, window, cx))),
        ];
        buttons.extend(front_matter);
        buttons
    }

    pub(super) fn file_view(&self, cx: &Context<Self>) -> AnyElement {
        self.file().map_or_else(
            || div().into_any_element(),
            |file| self.file_view_of(file, true, cx),
        )
    }

    /// The keys that go from place to place in the code.
    fn code_actions(view: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        view.on_action(
            cx.listener(|this, _: &NavigateBack, window, cx| this.navigate(false, window, cx)),
        )
        .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
            this.navigate(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &GoToSymbol, window, cx| this.find_symbol(window, cx)))
    }

    /// The keys of the bar that finds in the source, which come before those of the editor.
    fn search_actions(view: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        view.capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if this.search_key(&event.keystroke, window, cx) {
                cx.stop_propagation();
            }
        }))
        // Tab goes between the two fields of the bar, as in Monaco.
        .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
            if this.tab_in_bar(true, window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|this, _: &OutdentInline, window, cx| {
            if this.tab_in_bar(false, window, cx) {
                cx.stop_propagation();
            }
        }))
        // The actions of the component's panel, which a key may be bound to, do the same in the bar.
        .on_action(cx.listener(|this, _: &ReplaceNext, window, cx| {
            if !this.replace_in_bar(false, window, cx) {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &ReplaceAll, window, cx| {
            if !this.replace_in_bar(true, window, cx) {
                cx.propagate();
            }
        }))
        // The editor and the fields of the bar pass Escape on when there is nothing else to leave.
        .on_action(cx.listener(|this, _: &Escape, window, cx| {
            if !this.escape_search(window, cx) {
                cx.propagate();
            }
        }))
    }

    /// The bar over a file with conflict markers, where its source is shown.
    fn conflicts_of(file: &FileView, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        match &file.content {
            Content::Text { editor, .. } if file.look == Look::Source => {
                Self::conflict_bar(editor, cx)
            }
            _ => None,
        }
    }

    /// The keys that a player or a picture of the preview takes.
    fn viewer_key(&mut self, id: Id, stroke: &Keystroke, cx: &mut Context<Self>) {
        if self.media_key(id, stroke, cx) || self.preview_picture_key(id, stroke, cx) {
            cx.stop_propagation();
        }
    }

    fn markdown_button(file: &FileView, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let id = file.id;
        file.is_markdown().then(|| {
            div()
                .id("copy-markdown")
                .debug_selector(|| "copy-markdown".to_owned())
                .px_2()
                .child(tr("Copy as Markdown"))
                .on_click(cx.listener(move |this, _, _, cx| this.copy_as_markdown(id, cx)))
        })
    }

    /// Put the whole text of a Markdown file on the clipboard, with what is not saved.
    fn copy_as_markdown(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        if let Some(text) = file.source(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            file.said = Some(tr("Copied Markdown").into());
            cx.notify();
        }
    }

    /// The line over a file: its path, the ways to look at it and what can be done with it.
    fn file_bar(&self, file: &FileView, cx: &Context<Self>) -> Div {
        let id = file.id;
        let text = matches!(file.content, Content::Text { .. });
        let preview = file.preview_view();
        let path = file.path.clone();
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .child(format!(
                        "{}{}",
                        self.shown_path(&file.path),
                        if file.unsaved(cx) { " •" } else { "" }
                    )),
            )
            .children(text.then(|| Self::look_button(Look::Source, tr("Source"), file.look, cx)))
            .children(
                preview.map(|view| Self::look_button(Look::Preview, view.name(), file.look, cx)),
            )
            .children(text.then(|| Self::look_button(Look::Blame, tr("Blame"), file.look, cx)))
            .children(Self::encoding_button(file, cx))
            .children(Self::reading_buttons(file, cx))
            .children(Self::markdown_button(file, cx))
            .child(div().id("reload").px_2().child(tr("Reload")).on_click(
                cx.listener(move |this, _, window, cx| this.reload_from_disk(id, window, cx)),
            ))
            .child(
                div()
                    .id("in-terminal")
                    .px_2()
                    .child(tr("Open in $EDITOR"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_file(&path, None, window, cx);
                    })),
            )
            .children(self.artifact_buttons(file, cx))
            .children(self.vim.is_some().then(|| match file.vim.mode {
                _ if !file.vim.pending.is_empty() => file.vim.pending.clone(),
                vim::Mode::Normal => "NORMAL".to_owned(),
                vim::Mode::Insert => "INSERT".to_owned(),
            }))
            .children(file.said.clone())
            .children(self.inline_blame(file.look == Look::Source))
    }

    /// A file in its group: the keys of files go to the one of the focused group.
    pub(super) fn file_view_of(
        &self,
        file: &FileView,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = file.id;
        let bar = self.file_bar(file, cx);
        let view = Self::code_actions(Self::editing_actions(div().id("file"), cx), cx);
        let view = Self::navigation_actions(view, id, cx);
        let view = Self::search_actions(Self::gutter_actions(view, cx), cx);
        view.when(focused, |view| {
            view.key_context(CONTEXT).track_focus(&self.overlay_focus)
        })
        .on_action(cx.listener(|this, _: &Save, window, cx| this.save_file(window, cx)))
        .on_action(cx.listener(Self::toggle_word_wrap))
        .on_action(cx.listener(Self::copy_context))
        .on_action(cx.listener(|this, _: &ToggleChangesView, window, cx| {
            this.toggle_changes_view(window, cx);
        }))
        .on_action(cx.listener(|this, _: &AddSelectionToChat, window, cx| {
            this.add_selection_to_chat(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleMarkdownPreview, window, cx| {
            this.toggle_markdown_preview(window, cx);
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            this.viewer_key(id, &event.keystroke, cx);
        }))
        .on_action(cx.listener(|this, _: &FindInEditor, window, cx| {
            this.find_in_file(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ReplaceInEditor, window, cx| {
            this.find_in_file(true, window, cx);
        }))
        .size_full()
        .flex()
        .flex_col()
        .p_2()
        .gap_2()
        .text_sm()
        .child(bar)
        .children(Self::goto_bar(file, cx))
        .children(external::bar(file, cx))
        .children(Self::conflicts_of(file, cx))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    external::compared(file, cx)
                        .map_or_else(|| self.file_body(file, cx), IntoElement::into_any_element),
                )
                .children(Self::json_problems(file, cx))
                .children(Self::search_bar(file, cx))
                .children(Self::lightbox(file, cx))
                .children(Self::save_as_dialog(file, cx)),
        )
        .children(Self::signature_bar(file, cx))
        .children(self.peek_panel(file, cx))
        .into_any_element()
    }
}

#[cfg(test)]
mod live_page_tests {
    use std::path::Path;

    use super::{Look, Preview, live_page};

    #[test]
    fn the_preview_of_a_page_of_html_is_opened_in_the_browser() {
        let path = Path::new("/w/a page#1.html");
        assert_eq!(
            live_page(Look::Preview, Preview::of(path), path).as_deref(),
            Some("file:///w/a%20page%231.html")
        );
        assert_eq!(live_page(Look::Source, Preview::of(path), path), None);
        let notes = Path::new("/w/notes.md");
        assert_eq!(live_page(Look::Preview, Preview::of(notes), notes), None);
    }
}
